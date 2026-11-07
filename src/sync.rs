//! Comparing two folders by what's in their files, and planning how to bring them into line.
//! Everything here runs off the UI thread; the plan is carried out as an ordinary job.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering as AtomicOrdering};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::Duration;

use eframe::egui;

use crate::fsops::{describe_error, SyncStep};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Difference {
    OnlyLeft,
    OnlyRight,
    LeftNewer,
    RightNewer,
    /// Changed on both sides as far as can be told, or a folder on one side and a file on the other.
    Conflict,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// From the top of both folders.
    pub relative: PathBuf,
    pub is_dir: bool,
    pub difference: Difference,
    pub why: &'static str,
    /// How each side looked when compared, or None if nothing was there.
    pub left: Option<crate::fsops::Snapshot>,
    pub right: Option<crate::fsops::Snapshot>,
}

/// Two modified times this close count as the same, since FAT and many network drives keep times
/// to two seconds.
const SAME_TIME_SLACK: Duration = Duration::from_secs(2);
const COMPARE_PIECE: usize = 256 << 10;

#[derive(Default)]
pub struct Counter {
    pub items: AtomicU64,
    pub bytes: AtomicU64,
}

const STOPPED: &str = "Stopped.";

/// Everything that differs between two folders, by name, kind and the bytes in each file. Files
/// that match aren't listed. A folder on only one side is listed once, not item by item.
pub fn compare(left: &Path, right: &Path, stop: &AtomicBool, counter: &Counter) -> Result<Vec<Item>, String> {
    let mut found = Vec::new();
    compare_dirs(left, right, Path::new(""), 0, stop, counter, &mut found)?;
    Ok(found)
}

fn listing(dir: &Path) -> Result<BTreeMap<OsString, fs::Metadata>, String> {
    let read = fs::read_dir(dir).map_err(|e| format!("{}: {}", dir.display(), describe_error(&e)))?;
    Ok(read
        .flatten()
        // A copy still being written isn't part of either side yet.
        .filter(|item| !crate::fsops::is_leftover_name(&item.file_name().to_string_lossy()))
        .filter_map(|item| Some((item.file_name(), item.metadata().ok()?)))
        .collect())
}

const CASE_TWIN: &str = "The same name in different letters on each side (such as A and a); rename one to sync it";

fn compare_dirs(left: &Path, right: &Path, relative: &Path, depth: usize, stop: &AtomicBool, counter: &Counter, found: &mut Vec<Item>) -> Result<(), String> {
    if stop.load(AtomicOrdering::Relaxed) {
        return Err(STOPPED.into());
    }
    // Links are compared as links, never followed, so only a folder mounted inside itself could
    // loop; this stops that.
    if depth > crate::fsguard::MOST_DEPTH {
        return Err(format!("{} goes deeper than {} folders, which usually means a loop.", relative.display(), crate::fsguard::MOST_DEPTH));
    }
    let (on_left, on_right) = (listing(left)?, listing(right)?);
    let names: BTreeSet<&OsString> = on_left.keys().chain(on_right.keys()).collect();
    // "Report.txt" on one side and "report.txt" on the other are one file to a disk that ignores
    // case (Windows, most Macs) and two to one that doesn't. Copying either way could replace the
    // other, so such pairs are left for the person to sort out.
    let folded = |side: &BTreeMap<OsString, fs::Metadata>| side.keys().map(|name| name.to_string_lossy().to_lowercase()).collect::<std::collections::HashSet<String>>();
    let (left_folded, right_folded) = (folded(&on_left), folded(&on_right));
    let case_twin = |name: &OsString, other: &std::collections::HashSet<String>| other.contains(&name.to_string_lossy().to_lowercase());
    for name in names {
        counter.items.fetch_add(1, AtomicOrdering::Relaxed);
        let path = relative.join(name);
        let item = |is_dir: bool, difference: Difference, why: &'static str| Item {
            relative: path.clone(),
            is_dir,
            difference,
            why,
            left: crate::fsops::snapshot(&left.join(name)),
            right: crate::fsops::snapshot(&right.join(name)),
        };
        match (on_left.get(name), on_right.get(name)) {
            (Some(a), None) if case_twin(name, &right_folded) => found.push(item(a.is_dir(), Difference::Conflict, CASE_TWIN)),
            (None, Some(b)) if case_twin(name, &left_folded) => found.push(item(b.is_dir(), Difference::Conflict, CASE_TWIN)),
            (Some(a), None) => found.push(item(a.is_dir(), Difference::OnlyLeft, "Only on the left")),
            (None, Some(b)) => found.push(item(b.is_dir(), Difference::OnlyRight, "Only on the right")),
            (Some(a), Some(b)) if a.is_dir() && b.is_dir() => compare_dirs(&left.join(name), &right.join(name), &path, depth + 1, stop, counter, found)?,
            (Some(a), Some(b)) if a.is_dir() != b.is_dir() => found.push(item(a.is_dir(), Difference::Conflict, "A folder on one side and a file on the other")),
            (Some(a), Some(b)) => {
                if !same_file(&left.join(name), &right.join(name), a, b, stop, counter)? {
                    let (difference, why) = match newer(a, b) {
                        Ordering::Greater => (Difference::LeftNewer, "Different; newer on the left"),
                        Ordering::Less => (Difference::RightNewer, "Different; newer on the right"),
                        Ordering::Equal => (Difference::Conflict, "Different, but changed at the same time"),
                    };
                    found.push(item(false, difference, why));
                }
            }
            (None, None) => {}
        }
    }
    Ok(())
}

fn same_file(a: &Path, b: &Path, meta_a: &fs::Metadata, meta_b: &fs::Metadata, stop: &AtomicBool, counter: &Counter) -> Result<bool, String> {
    if meta_a.file_type().is_symlink() || meta_b.file_type().is_symlink() {
        return Ok(fs::read_link(a).ok() == fs::read_link(b).ok());
    }
    if meta_a.len() != meta_b.len() {
        return Ok(false);
    }
    same_contents(a, b, stop, counter)
}

/// Reads both files side by side and stops at the first difference.
pub fn same_contents(a: &Path, b: &Path, stop: &AtomicBool, counter: &Counter) -> Result<bool, String> {
    let open = |path: &Path| fs::File::open(path).map_err(|e| format!("{}: {}", path.display(), describe_error(&e)));
    let (mut file_a, mut file_b) = (open(a)?, open(b)?);
    let (mut piece_a, mut piece_b) = (vec![0u8; COMPARE_PIECE], vec![0u8; COMPARE_PIECE]);
    loop {
        if stop.load(AtomicOrdering::Relaxed) {
            return Err(STOPPED.into());
        }
        let read_a = fill(&mut file_a, &mut piece_a).map_err(|e| describe_error(&e))?;
        let read_b = fill(&mut file_b, &mut piece_b).map_err(|e| describe_error(&e))?;
        if read_a != read_b || piece_a[..read_a] != piece_b[..read_b] {
            return Ok(false);
        }
        if read_a == 0 {
            return Ok(true);
        }
        counter.bytes.fetch_add(read_a as u64, AtomicOrdering::Relaxed);
    }
}

/// Reads until the piece is full or the file ends.
fn fill(file: &mut fs::File, piece: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < piece.len() {
        match file.read(&mut piece[filled..]) {
            Ok(0) => break,
            Ok(read) => filled += read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(filled)
}

fn newer(a: &fs::Metadata, b: &fs::Metadata) -> Ordering {
    match (a.modified(), b.modified()) {
        (Ok(left), Ok(right)) => {
            let gap = left.duration_since(right).or_else(|_| right.duration_since(left)).unwrap_or_default();
            if gap <= SAME_TIME_SLACK {
                Ordering::Equal
            } else {
                left.cmp(&right)
            }
        }
        _ => Ordering::Equal,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Direction {
    LeftToRight,
    RightToLeft,
    Both,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Choice {
    ToRight,
    ToLeft,
    TrashLeft,
    TrashRight,
    Skip,
}

impl Choice {
    pub fn label(self) -> &'static str {
        match self {
            Choice::ToRight => "Copy to the right",
            Choice::ToLeft => "Copy to the left",
            Choice::TrashLeft => "Trash on the left",
            Choice::TrashRight => "Trash on the right",
            Choice::Skip => "Leave alone",
        }
    }
}

/// What can be done with one difference.
pub fn choices_for(item: &Item) -> &'static [Choice] {
    match item.difference {
        Difference::OnlyLeft => &[Choice::ToRight, Choice::TrashLeft, Choice::Skip],
        Difference::OnlyRight => &[Choice::ToLeft, Choice::TrashRight, Choice::Skip],
        _ => &[Choice::ToRight, Choice::ToLeft, Choice::Skip],
    }
}

/// What syncing does with each difference unless a person picks otherwise. Nothing newer is ever
/// replaced by default, and conflicts are left for a person to decide.
pub fn default_choice(item: &Item, direction: Direction, remove_extra: bool) -> Choice {
    use Difference::*;
    match (direction, item.difference) {
        (_, Conflict) => Choice::Skip,
        (Direction::LeftToRight | Direction::Both, OnlyLeft | LeftNewer) => Choice::ToRight,
        (Direction::RightToLeft | Direction::Both, OnlyRight | RightNewer) => Choice::ToLeft,
        (Direction::LeftToRight, OnlyRight) if remove_extra => Choice::TrashRight,
        (Direction::RightToLeft, OnlyLeft) if remove_extra => Choice::TrashLeft,
        _ => Choice::Skip,
    }
}

/// Turns the choices into steps for the job that carries them out.
pub fn steps(items: &[(Item, Choice)], left: &Path, right: &Path) -> Vec<SyncStep> {
    items
        .iter()
        .filter_map(|(item, choice)| {
            let (on_left, on_right) = (left.join(&item.relative), right.join(&item.relative));
            match choice {
                Choice::ToRight => Some(SyncStep::Copy { from: on_left, to: on_right, from_was: item.left?, to_was: item.right }),
                Choice::ToLeft => Some(SyncStep::Copy { from: on_right, to: on_left, from_was: item.right?, to_was: item.left }),
                Choice::TrashLeft => Some(SyncStep::Trash { path: on_left, was: item.left? }),
                Choice::TrashRight => Some(SyncStep::Trash { path: on_right, was: item.right? }),
                Choice::Skip => None,
            }
        })
        .collect()
}

/// A comparison running in the background.
pub struct CompareRun {
    pub rx: Receiver<Result<Vec<Item>, String>>,
    pub stop: Arc<AtomicBool>,
    pub counter: Arc<Counter>,
}

impl Drop for CompareRun {
    fn drop(&mut self) {
        self.stop.store(true, AtomicOrdering::Relaxed);
    }
}

pub fn spawn_compare(left: PathBuf, right: PathBuf, ctx: egui::Context) -> CompareRun {
    let (tx, rx) = std::sync::mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let counter = Arc::new(Counter::default());
    let (halt, count) = (stop.clone(), counter.clone());
    std::thread::spawn(move || {
        let outcome = compare(&left, &right, &halt, &count);
        let _ = tx.send(outcome);
        ctx.request_repaint();
    });
    CompareRun { rx, stop, counter }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Sandbox(PathBuf);

    impl Sandbox {
        fn new(name: &str) -> Sandbox {
            let dir = std::env::temp_dir().join(format!("waypoint-sync-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(dir.join("left")).unwrap();
            fs::create_dir_all(dir.join("right")).unwrap();
            Sandbox(dir)
        }

        fn put(&self, relative: &str, text: &str) -> PathBuf {
            let path = self.0.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
            path
        }

        fn age(&self, relative: &str, seconds: u64) {
            let file = fs::OpenOptions::new().write(true).open(self.0.join(relative)).unwrap();
            file.set_modified(std::time::SystemTime::now() - Duration::from_secs(seconds)).unwrap();
        }

        fn compare(&self) -> Vec<Item> {
            compare(&self.0.join("left"), &self.0.join("right"), &AtomicBool::new(false), &Counter::default()).unwrap()
        }
    }

    impl Drop for Sandbox {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn found(items: &[Item]) -> Vec<(String, Difference)> {
        items.iter().map(|item| (item.relative.to_string_lossy().replace('\\', "/"), item.difference)).collect()
    }

    /// "Report.txt" and "report.txt" are one file to Windows and most Macs, so neither is copied
    /// over the other: both are shown as needing a decision.
    #[test]
    fn names_differing_only_in_case_are_conflicts() {
        let sandbox = Sandbox::new("case");
        sandbox.put("left/Report.txt", "left version");
        sandbox.put("right/report.txt", "right version, newer");
        let items = sandbox.compare();
        assert!(!items.is_empty());
        assert!(items.iter().all(|item| item.difference == Difference::Conflict), "{:?}", found(&items));
    }

    #[test]
    fn contents_are_compared_not_just_names_and_sizes() {
        let sandbox = Sandbox::new("contents");
        sandbox.put("left/same.txt", "hello");
        sandbox.put("right/same.txt", "hello");
        sandbox.put("left/sub/changed.txt", "aaaa");
        sandbox.put("right/sub/changed.txt", "aaab");
        sandbox.age("right/sub/changed.txt", 3600);
        sandbox.put("left/only here.txt", "x");
        sandbox.put("right/new folder/inside.txt", "x");
        sandbox.put("left/clash", "a file");
        fs::create_dir_all(sandbox.0.join("right/clash")).unwrap();
        assert_eq!(
            found(&sandbox.compare()),
            [
                ("clash".to_owned(), Difference::Conflict),
                ("new folder".to_owned(), Difference::OnlyRight),
                ("only here.txt".to_owned(), Difference::OnlyLeft),
                ("sub/changed.txt".to_owned(), Difference::LeftNewer),
            ]
        );
    }

    #[test]
    fn the_same_size_and_time_but_different_bytes_is_a_conflict() {
        let sandbox = Sandbox::new("conflict");
        sandbox.put("left/a.bin", "1234");
        sandbox.put("right/a.bin", "1243");
        assert_eq!(found(&sandbox.compare()), [("a.bin".to_owned(), Difference::Conflict)]);
    }

    #[test]
    fn by_default_nothing_newer_is_replaced_and_conflicts_wait() {
        let item = |difference| Item { relative: PathBuf::from("x"), is_dir: false, difference, why: "", left: None, right: None };
        use Difference::*;
        assert_eq!(default_choice(&item(LeftNewer), Direction::LeftToRight, false), Choice::ToRight);
        assert_eq!(default_choice(&item(RightNewer), Direction::LeftToRight, false), Choice::Skip);
        assert_eq!(default_choice(&item(OnlyRight), Direction::LeftToRight, false), Choice::Skip);
        assert_eq!(default_choice(&item(OnlyRight), Direction::LeftToRight, true), Choice::TrashRight);
        assert_eq!(default_choice(&item(RightNewer), Direction::Both, false), Choice::ToLeft);
        assert_eq!(default_choice(&item(OnlyLeft), Direction::Both, true), Choice::ToRight);
        assert_eq!(default_choice(&item(Conflict), Direction::Both, false), Choice::Skip);
    }

    #[test]
    fn steps_say_what_is_replaced() {
        let left = Path::new("L");
        let right = Path::new("R");
        let shot = |size| Some(crate::fsops::Snapshot { is_dir: false, size, modified: None, items: 1, digest: [0; 32] });
        let item = |name: &str, difference, left, right| Item { relative: name.into(), is_dir: false, difference, why: "", left, right };
        let items = [
            (item("new.txt", Difference::OnlyLeft, shot(1), None), Choice::ToRight),
            (item("old.txt", Difference::RightNewer, shot(2), shot(3)), Choice::ToLeft),
            (item("skip.txt", Difference::Conflict, shot(4), shot(5)), Choice::Skip),
            (item("gone.txt", Difference::OnlyRight, None, shot(6)), Choice::TrashRight),
        ];
        assert_eq!(
            steps(&items, left, right),
            [
                SyncStep::Copy { from: left.join("new.txt"), to: right.join("new.txt"), from_was: shot(1).unwrap(), to_was: None },
                SyncStep::Copy { from: right.join("old.txt"), to: left.join("old.txt"), from_was: shot(3).unwrap(), to_was: shot(2) },
                SyncStep::Trash { path: right.join("gone.txt"), was: shot(6).unwrap() },
            ]
        );
    }
}
