//! The operation history: every job the Transfers window lists, kept between runs so it can be
//! looked back on, tried again and undone, and so a job cut off by a crash is noticed at the next
//! start.
//!
//! It's kept as compressed JSON in Waypoint's data folder, saved on its own thread whenever a job
//! is asked for, starts or ends. Only what's needed to describe, retry and undo a job is written:
//! names, places, times, messages, and fingerprints of what a job made (sizes, times and a digest
//! of some bytes), never the contents of any file and never a password. A file that can't be read
//! is put aside and a new history started.

use std::ffi::OsStr;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::fsops::{self, Job, JobKind, Snapshot, SyncStep, Transfer, TransferState, UndoStep};

/// The layout of the saved file. A newer one is put aside rather than overwritten.
pub const VERSION: u32 = 1;
/// The most finished jobs kept; the oldest go first.
pub const MOST_ENTRIES: usize = 500;
/// Finished jobs older than this are forgotten.
pub const KEPT_DAYS: i64 = 90;
/// Problems kept per job in the saved file.
pub const MOST_SAVED_FAILURES: usize = 50;
/// Items kept per job for showing and searching. The job itself, for retrying, keeps them all.
pub const MOST_SHOWN_SOURCES: usize = 200;
/// A job with more items than this is listed, but what's needed to retry or undo it isn't saved.
pub const MOST_SAVED_ITEMS: usize = 20_000;
/// Results fingerprinted by their bytes when a job ends; the rest by size and time only.
pub const MOST_DIGESTS: usize = 200;
/// No history is anywhere near this big; a file claiming more is damaged.
const LARGEST_BODY: u64 = 256 << 20;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// Where the history is kept, beside the search index.
pub fn default_file() -> Option<PathBuf> {
    dirs::data_local_dir().map(|dir| dir.join("Waypoint").join("history.json.gz"))
}

/// Milliseconds since 1970.
pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_millis() as i64)
}

// ------------------------------------------------------------------------------------------------
// Undoing safely

/// What a finished job did, and how each result looked when it ended, in the order the step
/// lists them, so an undo can refuse if anything has changed since.
#[derive(Clone, PartialEq, Debug)]
pub struct UndoRecord {
    pub step: UndoStep,
    pub shots: Vec<Option<Snapshot>>,
}

/// An undo waiting or running: the job it takes back, by id and title.
#[derive(Clone, PartialEq, Debug)]
pub struct UndoJob {
    pub of: u64,
    pub title: String,
    pub record: UndoRecord,
}

/// For renames only the kind of item matters: renaming back loses nothing even if it was edited.
fn shallow_shot(path: &Path) -> Option<Snapshot> {
    fs::symlink_metadata(path).ok().map(|meta| Snapshot { is_dir: meta.is_dir(), ..Snapshot::default() })
}

impl UndoRecord {
    /// Looks at each result as it is now. The first `MOST_DIGESTS` files are fingerprinted by their
    /// bytes as well, so a later edit that keeps the size and time is still noticed.
    pub fn taken(step: UndoStep) -> UndoRecord {
        let renaming = matches!(step, UndoStep::Renamed(_));
        let shots = step.results().iter().enumerate().map(|(at, path)| if renaming { shallow_shot(path) } else { fsops::snapshot_with(path, at < MOST_DIGESTS) }).collect();
        UndoRecord { step, shots }
    }
}

/// The same as when the job ended. A record made without a fingerprint ignores the bytes.
fn matches_recorded(was: &Snapshot, now: &Snapshot) -> bool {
    if was.digest == [0; 32] {
        Snapshot { digest: [0; 32], ..*now } == *was
    } else {
        now == was
    }
}

fn shown(path: &Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

/// Two paths name the same place: Windows and Mac disks usually ignore case.
pub(crate) fn same_place(a: &Path, b: &Path) -> bool {
    if cfg!(any(windows, target_os = "macos")) {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

/// Says why an undo would be unsafe, if it would. Every result must still be there and look as it
/// did when the job ended, and nothing may be where an item would go back to. Nothing is changed.
pub fn check_undo(record: &UndoRecord) -> Result<(), String> {
    let results = record.step.results();
    if results.len() != record.shots.len() {
        return Err("What this job did wasn't fully written down, so it can't be checked.".into());
    }
    let (renaming, done) = match record.step {
        UndoStep::Renamed(_) => (true, "renamed"),
        UndoStep::Moved(_) | UndoStep::Placed(_) => (false, "moved"),
        UndoStep::Created(_) => (false, "made"),
    };
    for (path, was) in results.iter().zip(&record.shots) {
        let name = shown(path);
        let Some(was) = was else {
            return Err(format!("\"{name}\" wasn't there when the job ended, so it can't be checked."));
        };
        let now = if renaming { shallow_shot(path) } else { fsops::snapshot_with(path, was.digest != [0; 32]) };
        let Some(now) = now else {
            return Err(format!("\"{name}\" isn't there any more."));
        };
        let same = if renaming { now.is_dir == was.is_dir } else { matches_recorded(was, &now) };
        if !same {
            return Err(format!("\"{name}\" has changed since it was {done}, so it's left as it is."));
        }
    }
    match &record.step {
        UndoStep::Created(_) => {}
        UndoStep::Moved(list) => {
            for (now, from) in list {
                let name = shown(now);
                if !from.is_dir() {
                    return Err(format!("The folder \"{name}\" came from, {}, isn't there any more.", from.display()));
                }
                if fs::symlink_metadata(from.join(&name)).is_ok() {
                    return Err(format!("Something called \"{name}\" is now where it came from, and it's never replaced."));
                }
            }
        }
        UndoStep::Placed(list) => {
            for (now, was) in list {
                let name = shown(now);
                let folder = was.parent().unwrap_or(was);
                if !folder.is_dir() {
                    return Err(format!("The folder \"{name}\" came from, {}, isn't there any more.", folder.display()));
                }
                if fs::symlink_metadata(was).is_ok() {
                    return Err(format!("Something called \"{}\" is now where \"{name}\" came from, and it's never replaced.", shown(was)));
                }
            }
        }
        UndoStep::Renamed(list) => {
            for (now, old) in list {
                let back = now.with_file_name(old);
                // Taken by another item of the same rename is fine: they all go back together.
                let ours = same_place(&back, now) || list.iter().any(|(other, _)| same_place(other, &back));
                if !ours && fs::symlink_metadata(&back).is_ok() {
                    return Err(format!("Something else is now called \"{old}\", and it's never replaced."));
                }
            }
        }
    }
    Ok(())
}

// ------------------------------------------------------------------------------------------------
// Retrying, and what was done before a crash

/// Kinds that can be run again from the history.
fn repeatable(job: Job) -> Option<Job> {
    let nothing = job.sources.is_empty() && job.steps.is_empty() && job.items.is_empty();
    (!nothing && !matches!(job.kind, JobKind::Rename | JobKind::Undo)).then_some(job)
}

fn is_there(path: &Path) -> bool {
    match crate::archive::split(path) {
        Some((archive, _)) => archive.is_file(),
        None => fs::symlink_metadata(path).is_ok(),
    }
}

/// What can be retried of a job now: only what's still there, and only if where it was going is
/// still there too. A delete only goes on with items that look as they did when they were noted,
/// so something new that has taken an item's place is never deleted; those it leaves alone are
/// given back, described. Says why if nothing can be retried. Reads the disk.
pub fn usable_retry(job: &Job) -> Result<(Job, Vec<String>), String> {
    if matches!(job.kind, JobKind::Rename | JobKind::Undo) {
        return Err("This can't be repeated from the history.".into());
    }
    if matches!(job.kind, JobKind::Restore | JobKind::Purge) {
        return if job.items.is_empty() { Err("What was in the trash isn't known any more.".into()) } else { Ok((job.clone(), Vec::new())) };
    }
    if job.needs_dest() && job.dest.is_none() {
        return Err("It isn't known where this was going, so it can't be tried again.".into());
    }
    if let Some(dest) = job.dest.as_deref().filter(|dest| !dest.is_dir()) {
        return Err(format!("The folder it was going to, {}, isn't there any more.", dest.display()));
    }
    let mut left_alone = Vec::new();
    let mut sources: Vec<PathBuf> = job.sources.iter().filter(|path| is_there(path)).cloned().collect();
    if job.kind == JobKind::Delete {
        let noted: std::collections::HashMap<&PathBuf, (&Snapshot, Option<fsops::FileId>)> = job.before.iter().map(|(path, shot, id)| (path, (shot, *id))).collect();
        sources.retain(|path| {
            let now = fsops::snapshot_with(path, false);
            let why = match (noted.get(path), now) {
                (None, _) => "how it looked wasn't noted, so it can't be checked",
                (Some(_), None) => "it couldn't be looked at",
                (Some((was, _)), Some(now)) if !matches_recorded(was, &now) => "it has changed since",
                // The same size and time, but another file put in its place.
                (Some((_, Some(id))), Some(_)) if fsops::identity_of(path) != Some(*id) => "something else has taken its place",
                _ => return true,
            };
            left_alone.push(format!("{}: left alone, as {why}", shown(path)));
            false
        });
    }
    let steps: Vec<SyncStep> = job
        .steps
        .iter()
        .filter(|step| match step {
            SyncStep::Copy { from, .. } => is_there(from),
            SyncStep::Trash { path, .. } => is_there(path),
        })
        .cloned()
        .collect();
    if sources.is_empty() && steps.is_empty() {
        if !left_alone.is_empty() {
            let what = if left_alone.len() == 1 { "It has changed since, or couldn't be checked" } else { "Every item still there has changed since, or couldn't be checked" };
            return Err(format!("{what}, so nothing is deleted."));
        }
        let what = if job.item_count() == 1 { "It isn't there any more" } else { "None of the items are there any more" };
        return Err(format!("{what}, so there's nothing to try again."));
    }
    Ok((Job { sources, steps, ..job.clone() }, left_alone))
}

/// Gives every entry its own number again if a damaged or hand-edited history has two the same,
/// or numbers so big the next ones would run out, keeping their order.
pub fn renumber_if_needed(list: &mut [Transfer]) {
    let mut seen = std::collections::HashSet::new();
    let clashing = list.iter().any(|transfer| !seen.insert(transfer.id));
    let too_big = list.iter().any(|transfer| transfer.id > u64::MAX / 2);
    if clashing || too_big {
        for (at, transfer) in list.iter_mut().enumerate() {
            transfer.id = at as u64 + 1;
        }
    }
}

fn gone(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err()
}

/// Works out from the disk which items of a job cut off part way look done, and what's left. None
/// when that can't be told for this kind of job.
pub fn what_was_done(job: &Job) -> Option<(Vec<(PathBuf, bool)>, Job)> {
    let mut checked: Vec<(PathBuf, bool)> = Vec::new();
    let mut steps_left = Vec::new();
    match job.kind {
        JobKind::Copy => {
            let dest = job.dest.as_deref()?;
            for source in &job.sources {
                let name = job.wanted_name(source).map(std::ffi::OsStr::new).or(source.file_name());
                // Something under the name isn't enough: a folder is made before what's in it is
                // copied, and the name may have been taken before the copy began (it then went to
                // "name - Copy"). It counts as done only if it matches the original and nothing
                // inside is still a half-written leftover.
                let there = name.is_some_and(|name| {
                    let copy = dest.join(name);
                    // A copy into the original's own folder went under another name; the original
                    // itself never counts as its copy.
                    if same_place(&copy, source) {
                        return false;
                    }
                    match (fsops::snapshot_with(source, false), fsops::snapshot_with(&copy, false)) {
                        (Some(original), Some(now)) => {
                            now.is_dir == original.is_dir && now.size == original.size && now.items == original.items && (!now.is_dir || fsops::find_leftovers(&copy).is_empty())
                        }
                        _ => false,
                    }
                });
                checked.push((source.clone(), there));
            }
        }
        // Moving and binning take the original away, and only once the item is safely elsewhere.
        JobKind::Move | JobKind::Trash | JobKind::Delete => checked.extend(job.sources.iter().map(|source| (source.clone(), gone(source)))),
        JobKind::Sync => {
            for step in &job.steps {
                let (path, done) = match step {
                    SyncStep::Copy { from, to, from_was, to_was } => {
                        let now = fsops::snapshot_with(to, false);
                        let mut done = now.is_some_and(|now| now.is_dir == from_was.is_dir && now.size == from_was.size);
                        // Replacing something the same size: only the bytes tell.
                        if done && !from_was.is_dir && to_was.is_some_and(|was| was.size == from_was.size) {
                            done = fsops::content_digest(to, from_was.size) == from_was.digest;
                        }
                        (from, done)
                    }
                    SyncStep::Trash { path, .. } => (path, gone(path)),
                };
                if !done {
                    steps_left.push(step.clone());
                }
                checked.push((path.clone(), done));
            }
        }
        _ => return None,
    }
    let sources_left = if job.kind == JobKind::Sync { Vec::new() } else { checked.iter().filter(|(_, done)| !done).map(|(path, _)| path.clone()).collect() };
    Some((checked, Job { sources: sources_left, steps: steps_left, ..job.clone() }))
}

/// Where an interrupted copy may have left unfinished files.
fn leftover_folder(job: &Job) -> Option<PathBuf> {
    match job.kind {
        JobKind::Copy | JobKind::Move => job.dest.clone(),
        JobKind::Duplicate => job.sources.first().and_then(|source| source.parent()).map(Path::to_path_buf),
        JobKind::Sync => job.steps.iter().find_map(|step| match step {
            SyncStep::Copy { to, .. } => to.parent().map(Path::to_path_buf),
            SyncStep::Trash { .. } => None,
        }),
        _ => None,
    }
}

fn plural(count: usize) -> &'static str {
    if count == 1 {
        "item"
    } else {
        "items"
    }
}

/// An entry read back at start. One still waiting or running then was cut off: it's marked as
/// interrupted, with what's known about how far it got, and what's left offered to retry. Nothing
/// is ever run again by itself.
pub fn revive(record: Record) -> Transfer {
    let mut transfer = transfer_of(record);
    transfer.earlier = true;
    if !transfer.state.is_active() {
        return transfer;
    }
    let started = transfer.state == TransferState::Running;
    transfer.state = TransferState::Interrupted;
    let Some(job) = transfer.job.take() else {
        transfer.message = "Waypoint closed before this finished. What it was doing wasn't kept, so it can't be tried again from here.".into();
        return transfer;
    };
    if !started {
        transfer.message = "Waypoint closed before this started, so nothing was done.".into();
        transfer.retry = repeatable(job);
        return transfer;
    }
    transfer.leftovers_in = leftover_folder(&job);
    match what_was_done(&job) {
        Some((checked, left)) => {
            let done = checked.iter().filter(|(_, done)| *done).count();
            let total = checked.len();
            transfer.message = if done == total {
                "Waypoint closed before this finished, but everything in it looks done.".to_owned()
            } else {
                format!("Waypoint closed before this finished. {done} of {total} {} look done; the other {} can be tried again.", plural(total), total - done)
            };
            transfer.checked = checked.into_iter().take(MOST_SHOWN_SOURCES).collect();
            transfer.retry = repeatable(left);
        }
        None => {
            transfer.message = "Waypoint closed before this finished, and how far it got can't be told. Check what's there before trying it again.".into();
            transfer.retry = repeatable(job);
        }
    }
    transfer
}

/// Forgets finished jobs older than `KEPT_DAYS`, then the oldest beyond `MOST_ENTRIES`. Jobs
/// waiting or running always stay.
pub fn prune(list: &mut Vec<Transfer>, now: i64) {
    let oldest = now - KEPT_DAYS * DAY_MS;
    list.retain(|transfer| transfer.state.is_active() || transfer.finished_at.unwrap_or(transfer.queued_at) >= oldest);
    let finished = list.iter().filter(|transfer| !transfer.state.is_active()).count();
    let mut extra = finished.saturating_sub(MOST_ENTRIES);
    list.retain(|transfer| {
        let drop_it = extra > 0 && !transfer.state.is_active();
        extra -= usize::from(drop_it);
        !drop_it
    });
}

// ------------------------------------------------------------------------------------------------
// The saved form

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
struct SavedShot {
    dir: bool,
    size: u64,
    /// Seconds and nanoseconds from 1970, both negative before it.
    #[serde(default)]
    modified: Option<(i64, i64)>,
    items: u64,
    /// Hex, or empty when there's no fingerprint.
    #[serde(default)]
    digest: String,
}

fn time_parts(time: SystemTime) -> (i64, i64) {
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => (after.as_secs() as i64, i64::from(after.subsec_nanos())),
        Err(before) => {
            let before = before.duration();
            (-(before.as_secs() as i64), -i64::from(before.subsec_nanos()))
        }
    }
}

fn time_from((seconds, nanos): (i64, i64)) -> Option<SystemTime> {
    let span = Duration::new(seconds.unsigned_abs(), u32::try_from(nanos.unsigned_abs()).ok().filter(|nanos| *nanos < 1_000_000_000)?);
    // Within a second of 1970, only the sign of the nanoseconds tells which side it was.
    if seconds < 0 || nanos < 0 {
        UNIX_EPOCH.checked_sub(span)
    } else {
        UNIX_EPOCH.checked_add(span)
    }
}

fn saved_shot(shot: &Snapshot) -> SavedShot {
    let digest = if shot.digest == [0; 32] { String::new() } else { shot.digest.iter().map(|byte| format!("{byte:02x}")).collect() };
    SavedShot { dir: shot.is_dir, size: shot.size, modified: shot.modified.map(time_parts), items: shot.items, digest }
}

fn shot_of(saved: &SavedShot) -> Snapshot {
    let mut digest = [0u8; 32];
    if saved.digest.len() == 64 && saved.digest.is_ascii() {
        for (at, byte) in digest.iter_mut().enumerate() {
            match u8::from_str_radix(&saved.digest[at * 2..at * 2 + 2], 16) {
                Ok(value) => *byte = value,
                // A damaged fingerprint is no fingerprint: the size and time still count.
                Err(_) => {
                    digest = [0; 32];
                    break;
                }
            }
        }
    }
    Snapshot { is_dir: saved.dir, size: saved.size, modified: saved.modified.and_then(time_from), items: saved.items, digest }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
enum SavedStep {
    Copy { from: PathBuf, to: PathBuf, from_was: SavedShot, to_was: Option<SavedShot> },
    Trash { path: PathBuf, was: SavedShot },
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
struct SavedJob {
    kind: JobKind,
    #[serde(default)]
    sources: Vec<PathBuf>,
    #[serde(default)]
    dest: Option<PathBuf>,
    #[serde(default)]
    steps: Vec<SavedStep>,
    #[serde(default)]
    resize: Option<crate::resize::ResizeSpec>,
    /// The names some sources get where they land.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    names: Vec<(PathBuf, String)>,
    /// For a delete: how each item looked when it was noted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    before: Vec<SavedNote>,
}

/// One delete note as saved. Early ones were kept without what the disk calls the file; they're
/// still read, and checked by size and time alone.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(untagged)]
enum SavedNote {
    WithId(PathBuf, SavedShot, Option<fsops::FileId>),
    Plain(PathBuf, SavedShot),
}

impl SavedNote {
    fn parts(&self) -> (&PathBuf, &SavedShot, Option<fsops::FileId>) {
        match self {
            SavedNote::WithId(path, shot, id) => (path, shot, *id),
            SavedNote::Plain(path, shot) => (path, shot, None),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
struct SavedUndo {
    step: UndoStep,
    shots: Vec<Option<SavedShot>>,
}

/// One entry as it's saved.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Record {
    pub id: u64,
    pub title: String,
    pub kind: JobKind,
    pub state: TransferState,
    #[serde(default)]
    pub queued_at: i64,
    #[serde(default)]
    pub started_at: Option<i64>,
    #[serde(default)]
    pub finished_at: Option<i64>,
    #[serde(default)]
    pub took_ms: Option<u64>,
    #[serde(default)]
    pub bytes: u64,
    #[serde(default)]
    pub sources: Vec<PathBuf>,
    #[serde(default)]
    pub source_count: usize,
    #[serde(default)]
    pub dest: Option<PathBuf>,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub errors: usize,
    #[serde(default)]
    pub failures: Vec<String>,
    #[serde(default)]
    pub checked: Vec<(PathBuf, bool)>,
    #[serde(default)]
    pub leftovers_in: Option<PathBuf>,
    /// The whole job while it waits or runs.
    #[serde(default)]
    job: Option<SavedJob>,
    #[serde(default)]
    retry: Option<SavedJob>,
    #[serde(default)]
    undo: Option<SavedUndo>,
    #[serde(default)]
    pub undone: bool,
}

/// Jobs that can be saved: what's in the trash is known only to this run, and very big jobs are
/// left out so the file stays small.
fn saved_job(job: &Job) -> Option<SavedJob> {
    if matches!(job.kind, JobKind::Restore | JobKind::Purge | JobKind::Rename | JobKind::Undo) || job.sources.len() + job.steps.len() > MOST_SAVED_ITEMS {
        return None;
    }
    let steps = job
        .steps
        .iter()
        .map(|step| match step {
            SyncStep::Copy { from, to, from_was, to_was } => SavedStep::Copy { from: from.clone(), to: to.clone(), from_was: saved_shot(from_was), to_was: to_was.as_ref().map(saved_shot) },
            SyncStep::Trash { path, was } => SavedStep::Trash { path: path.clone(), was: saved_shot(was) },
        })
        .collect();
    Some(SavedJob { kind: job.kind, sources: job.sources.clone(), dest: job.dest.clone(), steps, resize: job.resize.clone(), names: job.names.clone(), before: job.before.iter().map(|(path, shot, id)| SavedNote::WithId(path.clone(), saved_shot(shot), *id)).collect() })
}

fn job_of(saved: SavedJob) -> Job {
    let steps = saved
        .steps
        .iter()
        .map(|step| match step {
            SavedStep::Copy { from, to, from_was, to_was } => SyncStep::Copy { from: from.clone(), to: to.clone(), from_was: shot_of(from_was), to_was: to_was.as_ref().map(shot_of) },
            SavedStep::Trash { path, was } => SyncStep::Trash { path: path.clone(), was: shot_of(was) },
        })
        .collect();
    let before = saved.before.iter().map(|note| {
        let (path, shot, id) = note.parts();
        (path.clone(), shot_of(shot), id)
    }).collect();
    Job { steps, resize: saved.resize, names: saved.names, before, ..Job::new(saved.kind, saved.sources, saved.dest) }
}

pub fn record_of(transfer: &Transfer) -> Record {
    Record {
        id: transfer.id,
        title: transfer.title.clone(),
        kind: transfer.kind,
        state: transfer.state,
        queued_at: transfer.queued_at,
        started_at: transfer.started_at,
        finished_at: transfer.finished_at,
        took_ms: transfer.took.map(|took| took.as_millis() as u64),
        bytes: transfer.bytes,
        sources: transfer.sources.iter().take(MOST_SHOWN_SOURCES).cloned().collect(),
        source_count: transfer.source_count,
        dest: transfer.dest.clone(),
        message: transfer.message.clone(),
        errors: transfer.errors,
        failures: transfer.failures.iter().take(MOST_SAVED_FAILURES).cloned().collect(),
        checked: transfer.checked.clone(),
        leftovers_in: transfer.leftovers_in.clone(),
        job: transfer.job.as_ref().and_then(saved_job),
        retry: transfer.retry.as_ref().and_then(saved_job),
        undo: transfer.undo.as_ref().filter(|undo| undo.shots.len() <= MOST_SAVED_ITEMS).map(|undo| SavedUndo { step: undo.step.clone(), shots: undo.shots.iter().map(|shot| shot.as_ref().map(saved_shot)).collect() }),
        undone: transfer.undone,
    }
}

pub fn transfer_of(record: Record) -> Transfer {
    let mut transfer = Transfer::new(record.id, record.title, record.kind);
    transfer.state = record.state;
    transfer.queued_at = record.queued_at;
    transfer.started_at = record.started_at;
    transfer.finished_at = record.finished_at;
    transfer.took = record.took_ms.map(Duration::from_millis);
    transfer.bytes = record.bytes;
    transfer.sources = record.sources;
    transfer.source_count = record.source_count;
    transfer.dest = record.dest;
    transfer.message = record.message;
    transfer.errors = record.errors;
    transfer.failures = record.failures;
    transfer.checked = record.checked;
    transfer.leftovers_in = record.leftovers_in;
    transfer.job = record.job.map(job_of);
    transfer.retry = record.retry.map(job_of);
    transfer.undo = record.undo.map(|undo| UndoRecord { step: undo.step, shots: undo.shots.iter().map(|shot| shot.as_ref().map(shot_of)).collect() });
    transfer.undone = record.undone;
    transfer
}

#[derive(Serialize)]
struct FileOut<'a> {
    version: u32,
    entries: &'a [Record],
}

#[derive(Deserialize)]
struct FileIn {
    version: u32,
    #[serde(default)]
    entries: Vec<Record>,
}

#[derive(Deserialize)]
struct Header {
    version: u32,
}

/// Saves to a new file beside the old one, then swaps it in, so a save cut off part way never
/// leaves a broken history. The old one stays until the new one is complete.
pub fn write(file: &Path, records: &[Record]) -> io::Result<()> {
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let body = serde_json::to_vec(&FileOut { version: VERSION, entries: records }).map_err(io::Error::other)?;
    let mut encoder = flate2::write::GzEncoder::new(Vec::with_capacity(body.len() / 4 + 64), flate2::Compression::default());
    encoder.write_all(&body)?;
    let packed = encoder.finish()?;
    let temporary = file.with_extension(format!("new-{}", std::process::id()));
    let written = (|| {
        let mut out = fs::File::create(&temporary)?;
        out.write_all(&packed)?;
        out.sync_all()
    })();
    if let Err(error) = written {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    // This is Waypoint's own file, so replacing it is the point; the swap itself is all or nothing.
    fs::rename(&temporary, file).inspect_err(|_| {
        let _ = fs::remove_file(&temporary);
    })
}

/// Reads the history back. No file yet is an empty history; anything that doesn't read cleanly,
/// or was saved by a newer Waypoint, is an error rather than a guess.
pub fn read(file: &Path) -> Result<Vec<Record>, String> {
    let bytes = match fs::read(file) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(fsops::describe_error(&error)),
    };
    let mut body = Vec::new();
    flate2::read::GzDecoder::new(&bytes[..]).take(LARGEST_BODY + 1).read_to_end(&mut body).map_err(|_| "it's damaged".to_owned())?;
    if body.len() as u64 > LARGEST_BODY {
        return Err("it's far too big".into());
    }
    let header: Header = serde_json::from_slice(&body).map_err(|_| "it's damaged".to_owned())?;
    if header.version > VERSION {
        return Err(format!("it was saved by a newer Waypoint (layout {})", header.version));
    }
    let file: FileIn = serde_json::from_slice(&body).map_err(|error| format!("it's damaged: {error}"))?;
    debug_assert!(file.version <= VERSION);
    Ok(file.entries)
}

/// Moves a history that can't be read out of the way, under a name that says so, never over anything.
fn set_aside(file: &Path) -> Option<PathBuf> {
    let dir = file.parent()?;
    let name = file.file_name()?.to_string_lossy();
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let aside = fsops::unique_path(dir, OsStr::new(&format!("{name}.unreadable-{stamp}")));
    crate::fsguard::place_new(file, &aside).ok()?;
    Some(aside)
}

/// Reads the history, putting a file that can't be read aside so a new one can start. Says what
/// happened when that was needed. Fails only if a bad file couldn't be moved out of the way, as
/// it mustn't then be overwritten.
pub fn load(file: &Path) -> Result<(Vec<Record>, Option<String>), String> {
    match read(file) {
        Ok(records) => Ok((records, None)),
        Err(why) => match set_aside(file) {
            Some(aside) => Ok((Vec::new(), Some(format!("The saved history couldn't be read ({why}), so a new one was started. The old file was kept as {}.", aside.display())))),
            None => Err(format!("The saved history couldn't be read ({why}) or moved aside, so this run's jobs aren't kept.")),
        },
    }
}

// ------------------------------------------------------------------------------------------------
// Saving in the background

enum Saving {
    Records(Vec<Record>),
    Flush(Sender<()>),
}

/// Keeps the history file up to date from its own thread, so saving never holds anything up.
/// Only one Waypoint keeps the history at a time; it holds a lock on a file beside it.
pub struct Journal {
    tx: Mutex<Sender<Saving>>,
    problem: Arc<Mutex<Option<String>>>,
    _lock: fs::File,
}

impl Journal {
    /// Takes charge of the history in `file`, giving back what was in it and anything to say
    /// about it. Refused, with the reason, if another Waypoint has it or it can't be used.
    pub fn open(file: PathBuf) -> Result<(Journal, Vec<Record>, Option<String>), String> {
        if let Some(dir) = file.parent() {
            fs::create_dir_all(dir).map_err(|error| format!("The history can't be kept: {}", fsops::describe_error(&error)))?;
        }
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(file.with_extension("lock"))
            .map_err(|error| format!("The history can't be kept: {}", fsops::describe_error(&error)))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => return Err("Another Waypoint window is keeping the history, so this window's jobs are listed only until it closes.".into()),
            // A disk that can't lock files: carry on, as one window is by far the usual case.
            Err(fs::TryLockError::Error(_)) => {}
        }
        let (records, note) = load(&file)?;
        let (tx, rx) = std::sync::mpsc::channel();
        let problem: Arc<Mutex<Option<String>>> = Arc::default();
        let told = problem.clone();
        std::thread::spawn(move || keep_saving(&file, &rx, &told));
        Ok((Journal { tx: Mutex::new(tx), problem, _lock: lock }, records, note))
    }

    /// Asks for the list to be saved as it is now. Saves asked for in quick succession are
    /// written once.
    pub fn save(&self, list: &[Transfer]) {
        let records = list.iter().map(record_of).collect();
        let _ = self.tx.lock().unwrap().send(Saving::Records(records));
    }

    /// Waits, briefly, until everything asked for has been written.
    pub fn flush(&self) {
        let (tx, rx) = std::sync::mpsc::channel();
        if self.tx.lock().unwrap().send(Saving::Flush(tx)).is_ok() {
            let _ = rx.recv_timeout(Duration::from_secs(5));
        }
    }

    /// Why the last save failed, until one works again.
    pub fn problem(&self) -> Option<String> {
        self.problem.lock().unwrap().clone()
    }
}

fn keep_saving(file: &Path, rx: &Receiver<Saving>, problem: &Mutex<Option<String>>) {
    while let Ok(first) = rx.recv() {
        let mut latest = None;
        let mut waiting = Vec::new();
        for message in std::iter::once(first).chain(std::iter::from_fn(|| rx.try_recv().ok())) {
            match message {
                Saving::Records(records) => latest = Some(records),
                Saving::Flush(reply) => waiting.push(reply),
            }
        }
        if let Some(records) = latest {
            let outcome = write(file, &records);
            *problem.lock().unwrap() = outcome.err().map(|error| format!("The history couldn't be saved: {}", fsops::describe_error(&error)));
        }
        for reply in waiting {
            let _ = reply.send(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh folder for one test, removed when the test ends.
    struct Sandbox(PathBuf);

    impl Sandbox {
        fn new(name: &str) -> Sandbox {
            let dir = std::env::temp_dir().join(format!("waypoint-history-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Sandbox(dir)
        }

        fn file(&self, relative: &str, text: &str) -> PathBuf {
            let path = self.0.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
            path
        }
    }

    impl Drop for Sandbox {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn finished(id: u64, kind: JobKind, at: i64) -> Transfer {
        let mut transfer = Transfer::new(id, format!("Job {id}"), kind);
        transfer.state = TransferState::Done;
        transfer.queued_at = at;
        transfer.finished_at = Some(at);
        transfer
    }

    #[test]
    fn the_history_reads_back_as_it_was_saved() {
        let sandbox = Sandbox::new("round-trip");
        let made = sandbox.file("dest/report.txt", "words");
        let file = sandbox.0.join("data/history.json.gz");

        let mut copy = finished(7, JobKind::Copy, now_ms());
        copy.sources = vec![sandbox.0.join("report.txt")];
        copy.source_count = 1;
        copy.dest = Some(sandbox.0.join("dest"));
        copy.message = "Copied 1 item".into();
        copy.took = Some(Duration::from_millis(1500));
        copy.bytes = 6;
        copy.undo = Some(UndoRecord::taken(UndoStep::Created(vec![made.clone()])));
        copy.failures = (0..80).map(|n| format!("problem {n}")).collect();
        let mut sync = finished(8, JobKind::Sync, now_ms());
        sync.state = TransferState::Failed;
        let shot = fsops::snapshot(&made).unwrap();
        let steps = vec![SyncStep::Copy { from: made.clone(), to: sandbox.0.join("other.txt"), from_was: shot, to_was: None }, SyncStep::Trash { path: made.clone(), was: shot }];
        sync.retry = Some(Job::sync(steps.clone()));

        write(&file, &[record_of(&copy), record_of(&sync)]).unwrap();
        let back: Vec<Transfer> = read(&file).unwrap().into_iter().map(revive).collect();
        assert_eq!(back.len(), 2);
        assert_eq!((back[0].id, back[0].kind, back[0].state), (7, JobKind::Copy, TransferState::Done));
        assert_eq!(back[0].dest, copy.dest);
        assert_eq!(back[0].took, copy.took);
        assert_eq!(back[0].undo, copy.undo, "fingerprints come back exactly, times included");
        assert_eq!(back[0].failures.len(), MOST_SAVED_FAILURES, "problems are capped");
        assert!(back[0].earlier);
        assert_eq!(back[1].retry.as_ref().unwrap().steps, steps, "a sync's steps keep how things looked");
        assert!(check_undo(back[0].undo.as_ref().unwrap()).is_ok());
        let raw = String::from_utf8_lossy(&fs::read(&file).unwrap()).into_owned();
        assert!(!raw.contains("words"), "no file contents are ever saved");
    }

    #[test]
    fn times_before_1970_survive() {
        for time in [UNIX_EPOCH - Duration::from_nanos(5), UNIX_EPOCH - Duration::new(86_400, 7), UNIX_EPOCH + Duration::new(1_700_000_000, 123)] {
            let shot = Snapshot { modified: Some(time), ..Snapshot::default() };
            assert_eq!(shot_of(&saved_shot(&shot)).modified, Some(time));
        }
    }

    #[test]
    fn a_damaged_history_is_put_aside_and_a_new_one_started() {
        let sandbox = Sandbox::new("damaged");
        let file = sandbox.0.join("history.json.gz");
        fs::write(&file, b"this is not a history").unwrap();
        let (journal, records, note) = Journal::open(file.clone()).unwrap();
        assert!(records.is_empty());
        assert!(note.unwrap().contains("couldn't be read"));
        let aside: Vec<PathBuf> = fs::read_dir(&sandbox.0).unwrap().flatten().map(|item| item.path()).filter(|path| path.to_string_lossy().contains(".unreadable-")).collect();
        assert_eq!(aside.len(), 1);
        assert_eq!(fs::read(&aside[0]).unwrap(), b"this is not a history", "the bad file is kept as it was");
        journal.save(&[finished(1, JobKind::Copy, now_ms())]);
        journal.flush();
        assert_eq!(read(&file).unwrap().len(), 1, "and the new history saves normally");

        // Good compression around bad JSON, and a history from a newer Waypoint, are kept too.
        drop(journal);
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(br#"{"version": 1, "entries": [{"id": "#).unwrap();
        fs::write(&file, encoder.finish().unwrap()).unwrap();
        assert!(read(&file).is_err());
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(br#"{"version": 99, "entries": []}"#).unwrap();
        fs::write(&file, encoder.finish().unwrap()).unwrap();
        assert!(read(&file).unwrap_err().contains("newer"));
    }

    #[test]
    fn only_one_waypoint_keeps_the_history() {
        let sandbox = Sandbox::new("lock");
        let file = sandbox.0.join("history.json.gz");
        let first = Journal::open(file.clone()).unwrap();
        assert!(Journal::open(file.clone()).is_err(), "a second window doesn't write over the first one's history");
        drop(first);
        assert!(Journal::open(file).is_ok());
    }

    #[test]
    fn old_and_extra_entries_are_forgotten() {
        let now = now_ms();
        let mut list = vec![finished(1, JobKind::Copy, now - (KEPT_DAYS + 1) * DAY_MS)];
        list.extend((2..=MOST_ENTRIES as u64 + 11).map(|id| finished(id, JobKind::Move, now - 1000 + id as i64)));
        let mut waiting = Transfer::new(9999, "Waiting".into(), JobKind::Copy);
        waiting.queued_at = now - 400 * DAY_MS;
        list.insert(0, waiting);
        prune(&mut list, now);
        assert_eq!(list.iter().filter(|t| !t.state.is_active()).count(), MOST_ENTRIES);
        assert!(!list.iter().any(|t| t.id == 1), "older than the limit");
        assert!(!list.iter().any(|t| (2..=11).contains(&t.id)), "the oldest beyond the count go first");
        assert!(list.iter().any(|t| t.id == 9999), "waiting jobs are never dropped");
    }

    #[test]
    fn a_job_cut_off_by_a_crash_is_found_at_the_next_start() {
        let sandbox = Sandbox::new("crash");
        let done = sandbox.file("src/done.txt", "a");
        let left = sandbox.file("src/left.txt", "b");
        let dest = sandbox.0.join("dest");
        fs::create_dir_all(&dest).unwrap();
        fs::write(dest.join("done.txt"), "a").unwrap();
        let file = sandbox.0.join("history.json.gz");

        let mut running = Transfer::new(3, "Copying 2 items to dest".into(), JobKind::Copy);
        running.state = TransferState::Running;
        running.job = Some(Job::new(JobKind::Copy, vec![done.clone(), left.clone()], Some(dest.clone())));
        let mut waiting = Transfer::new(4, "Deleting 1 item".into(), JobKind::Delete);
        waiting.job = Some(Job::new(JobKind::Delete, vec![left.clone()], None));
        write(&file, &[record_of(&running), record_of(&waiting)]).unwrap();

        let back: Vec<Transfer> = read(&file).unwrap().into_iter().map(revive).collect();
        assert_eq!(back[0].state, TransferState::Interrupted);
        assert_eq!(back[0].checked, [(done, true), (left.clone(), false)], "checked against what's in the destination");
        assert!(back[0].message.contains("1 of 2"), "{}", back[0].message);
        assert_eq!(back[0].retry.as_ref().unwrap().sources, std::slice::from_ref(&left), "only what's left is offered again");
        assert_eq!(back[0].leftovers_in.as_deref(), Some(dest.as_path()), "and unfinished copies can be looked for there");
        assert_eq!(back[1].state, TransferState::Interrupted);
        assert!(back[1].message.contains("before this started"));
        assert!(left.exists(), "nothing is run again by itself, least of all a delete");
    }

    /// A folder copy cut off part way has its folder already made; it isn't taken for done. Nor is
    /// something else that had the name before the copy began.
    #[test]
    fn a_half_copied_folder_isnt_taken_for_done() {
        let sandbox = Sandbox::new("crash-folder");
        sandbox.file("src/album/one.jpg", "1111");
        sandbox.file("src/album/two.jpg", "2222");
        let other = sandbox.file("src/other.txt", "mine");
        sandbox.file("dest/album/one.jpg", "1111");
        sandbox.file("dest/album/.two.jpg.waypoint-partial", "22");
        sandbox.file("dest/other.txt", "not the same file");
        let job = Job::new(JobKind::Copy, vec![sandbox.0.join("src/album"), other.clone()], Some(sandbox.0.join("dest")));
        let (checked, left) = what_was_done(&job).unwrap();
        assert_eq!(checked.iter().filter(|(_, done)| *done).count(), 0, "{checked:?}");
        assert_eq!(left.sources.len(), 2);
        // Finished, it counts.
        fs::remove_file(sandbox.0.join("dest/album/.two.jpg.waypoint-partial")).unwrap();
        fs::write(sandbox.0.join("dest/album/two.jpg"), "2222").unwrap();
        assert!(what_was_done(&job).unwrap().0[0].1);
    }

    #[test]
    fn a_retry_needs_what_it_works_on_to_still_be_there() {
        let sandbox = Sandbox::new("retry");
        let here = sandbox.file("here.txt", "x");
        let gone = sandbox.0.join("gone.txt");
        let dest = sandbox.0.join("dest");
        fs::create_dir_all(&dest).unwrap();
        let job = Job::new(JobKind::Copy, vec![here.clone(), gone.clone()], Some(dest.clone()));
        assert_eq!(usable_retry(&job).unwrap().0.sources, std::slice::from_ref(&here), "what's gone is left out");
        assert!(usable_retry(&Job::new(JobKind::Copy, vec![gone], Some(dest.clone()))).is_err(), "nothing left, nothing to retry");
        assert!(usable_retry(&Job::new(JobKind::Copy, vec![here.clone()], Some(sandbox.0.join("no such folder")))).err().unwrap().contains("isn't there"));
        assert!(usable_retry(&Job::new(JobKind::Rename, vec![here], None)).is_err());
    }

    /// Retrying a delete never deletes something that isn't what was going to be deleted: an item
    /// edited since, or one whose look wasn't noted, is left alone, and that's said. The notes
    /// survive a restart.
    #[test]
    fn retrying_a_delete_leaves_changed_items_alone() {
        let sandbox = Sandbox::new("retry-delete");
        let same = sandbox.file("same.txt", "x");
        let edited = sandbox.file("edited.txt", "x");
        let unnoted = sandbox.file("unnoted.txt", "x");
        let mut job = Job::new(JobKind::Delete, vec![same.clone(), edited.clone(), unnoted.clone()], None);
        job.note_how_they_look();
        assert_eq!(job.before.len(), 3);
        job.before.retain(|(path, _, _)| *path != unnoted);
        fs::write(&edited, "something new and longer").unwrap();

        let (usable, left_alone) = usable_retry(&job).unwrap();
        assert_eq!(usable.sources, std::slice::from_ref(&same));
        assert_eq!(left_alone.len(), 2);
        assert!(left_alone.iter().any(|why| why.contains("edited.txt") && why.contains("changed since")));
        assert!(left_alone.iter().any(|why| why.contains("unnoted.txt") && why.contains("wasn't noted")));

        let only_changed = Job { sources: vec![edited.clone()], ..job.clone() };
        assert!(usable_retry(&only_changed).err().unwrap().contains("nothing is deleted"));

        // Saved and read back, the notes still guard the retry.
        let mut entry = finished(3, JobKind::Delete, now_ms());
        entry.state = TransferState::Failed;
        entry.retry = Some(job);
        let file = sandbox.0.join("history.json.gz");
        write(&file, &[record_of(&entry)]).unwrap();
        let back: Vec<Transfer> = read(&file).unwrap().into_iter().map(revive).collect();
        let (usable, left_alone) = usable_retry(back[0].retry.as_ref().unwrap()).unwrap();
        assert_eq!(usable.sources, [same]);
        assert_eq!(left_alone.len(), 2);
    }

    /// Another file put where one was, with the same size and even the same time (as a backup
    /// tool restores it), is still told apart, and a later note never replaces an earlier one.
    #[test]
    fn a_look_alike_put_in_an_items_place_isnt_deleted() {
        let sandbox = Sandbox::new("retry-lookalike");
        let path = sandbox.file("photo.jpg", "abc");
        let mut job = Job::new(JobKind::Delete, vec![path.clone()], None);
        job.note_how_they_look();
        let when = fs::metadata(&path).unwrap().modified().unwrap();
        // Linux stamps times from a clock that moves every few milliseconds; a real replacement
        // comes long after the note, and so does this one.
        std::thread::sleep(std::time::Duration::from_millis(30));
        fs::remove_file(&path).unwrap();
        fs::write(&path, "xyz").unwrap();
        fs::File::options().write(true).open(&path).unwrap().set_modified(when).unwrap();
        assert_eq!(fsops::snapshot_with(&path, false), Some(job.before[0].1), "it looks the same by size and time");
        if job.before[0].2.is_some() {
            assert!(usable_retry(&job).err().unwrap().contains("nothing is deleted"));
        }
        // Noting again keeps what was noted first.
        let first = job.before[0].2;
        fs::write(&path, "longer than before").unwrap();
        job.note_how_they_look();
        assert_eq!((job.before.len(), job.before[0].2), (1, first));
        assert!(usable_retry(&job).is_err());
    }

    /// A history that lost where a copy was going never guesses.
    #[test]
    fn a_retry_without_its_destination_is_refused() {
        let sandbox = Sandbox::new("retry-no-dest");
        let here = sandbox.file("here.txt", "x");
        for kind in [JobKind::Copy, JobKind::Move, JobKind::Link] {
            assert!(usable_retry(&Job::new(kind, vec![here.clone()], None)).err().unwrap().contains("isn't known where"), "{kind:?}");
        }
    }

    /// Delete notes saved before they kept what the disk calls the file are still read.
    #[test]
    fn early_delete_notes_still_load() {
        let early = r#"{"kind":"Delete","sources":["/a"],"before":[["/a",{"dir":false,"size":3,"items":0}]]}"#;
        let job = job_of(serde_json::from_str::<SavedJob>(early).unwrap());
        assert_eq!(job.before.len(), 1);
        assert_eq!((job.before[0].1.size, job.before[0].2), (3, None));
        let now = saved_job(&Job { before: vec![(PathBuf::from("/b"), Snapshot { size: 4, ..Snapshot::default() }, Some((7, 9)))], ..Job::new(JobKind::Delete, vec![PathBuf::from("/b")], None) }).unwrap();
        let back = job_of(serde_json::from_str(&serde_json::to_string(&now).unwrap()).unwrap());
        assert_eq!(back.before[0].2, Some((7, 9)));
    }

    #[test]
    fn clashing_or_huge_numbers_are_given_again() {
        let mut fine = vec![finished(4, JobKind::Copy, 1), finished(9, JobKind::Copy, 2)];
        renumber_if_needed(&mut fine);
        assert_eq!(fine.iter().map(|transfer| transfer.id).collect::<Vec<_>>(), [4, 9], "nothing wrong, nothing changed");
        let mut clashing = vec![finished(4, JobKind::Copy, 1), finished(4, JobKind::Move, 2), finished(u64::MAX, JobKind::Copy, 3)];
        renumber_if_needed(&mut clashing);
        assert_eq!(clashing.iter().map(|transfer| transfer.id).collect::<Vec<_>>(), [1, 2, 3]);
        assert_eq!(clashing[1].kind, JobKind::Move, "the order is kept");
    }

    #[test]
    fn undoing_a_copy_is_refused_once_the_copy_is_edited() {
        let sandbox = Sandbox::new("undo-edited");
        let made = sandbox.file("copy.txt", "original");
        let record = UndoRecord::taken(UndoStep::Created(vec![made.clone()]));
        assert!(check_undo(&record).is_ok());
        // The same size and, as far as the clock can tell, the same time: only the bytes differ.
        let modified = fs::metadata(&made).unwrap().modified().unwrap();
        fs::write(&made, "ORIGINAL").unwrap();
        fs::File::options().write(true).open(&made).unwrap().set_modified(modified).unwrap();
        assert!(check_undo(&record).unwrap_err().contains("has changed"));
        fs::remove_file(&made).unwrap();
        assert!(check_undo(&record).unwrap_err().contains("isn't there"));
    }

    #[test]
    fn undoing_a_move_is_refused_when_its_old_place_is_taken() {
        let sandbox = Sandbox::new("undo-taken");
        let moved = sandbox.file("dest/a.txt", "x");
        let record = UndoRecord::taken(UndoStep::Moved(vec![(moved.clone(), sandbox.0.clone())]));
        assert!(check_undo(&record).is_ok());
        sandbox.file("a.txt", "something new");
        assert!(check_undo(&record).unwrap_err().contains("never replaced"));
    }

    #[test]
    fn a_move_that_renamed_keeps_its_names_and_goes_back_exactly() {
        let sandbox = Sandbox::new("placed");
        let now = sandbox.file("Sorted/2026 trip.jpg", "x");
        let was = sandbox.0.join("trip.jpg");
        let record = UndoRecord::taken(UndoStep::Placed(vec![(now.clone(), was.clone())]));
        assert!(check_undo(&record).is_ok());
        sandbox.file("trip.jpg", "something new");
        assert!(check_undo(&record).unwrap_err().contains("never replaced"));

        // The names survive being saved, so an interrupted organize run checks the right files
        // (a copy counts as done only if it matches the original).
        fs::write(&was, "x").unwrap();
        let dest = sandbox.0.join("Sorted");
        let mut running = Transfer::new(5, "Moving 1 item to Sorted".into(), JobKind::Copy);
        running.state = TransferState::Running;
        running.job = Some(Job { names: vec![(was.clone(), "2026 trip.jpg".into())], ..Job::new(JobKind::Copy, vec![was.clone()], Some(dest)) });
        let file = sandbox.0.join("history.json.gz");
        write(&file, &[record_of(&running)]).unwrap();
        let back: Vec<Transfer> = read(&file).unwrap().into_iter().map(revive).collect();
        assert_eq!(back[0].checked, [(was, true)], "found under the name it was given");
    }

    #[test]
    fn renames_can_swap_back_but_never_over_something_new() {
        let sandbox = Sandbox::new("undo-rename");
        let a = sandbox.file("a.txt", "a");
        let b = sandbox.file("b.txt", "b");
        let swapped = UndoStep::Renamed(vec![(a.clone(), "b.txt".into()), (b.clone(), "a.txt".into())]);
        assert!(check_undo(&UndoRecord::taken(swapped)).is_ok(), "each other's old names are fine");
        let renamed = UndoRecord::taken(UndoStep::Renamed(vec![(a, "c.txt".into())]));
        assert!(check_undo(&renamed).is_ok());
        sandbox.file("c.txt", "new");
        assert!(check_undo(&renamed).is_err());
    }
}
