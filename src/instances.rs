//! Several Waypoints running at once, each telling the others where it's writing.
//!
//! Every running Waypoint keeps a small file locked for as long as it runs (`<id>.lock`) and,
//! beside it, a list of the folders it's copying into right now (`<id>.folders`). A copy's
//! work in progress found by another Waypoint (a ".waypoint-partial" file, say) is only taken for a
//! leftover if no running Waypoint is writing in that folder. A Waypoint that crashed can't hold its
//! lock, so its list stops counting, and is tidied away by the next one to look.
//!
//! Locking uses the system's own file locks, which a crash always releases.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// Where the lock files live: in Waypoint's data folder, or for the self-checks a folder of
/// their own, so tests never see a real Waypoint.
fn folder() -> Option<PathBuf> {
    if cfg!(test) {
        return Some(std::env::temp_dir().join(format!("waypoint-instances-test-{}", std::process::id())));
    }
    crate::own::data().map(|dir| dir.join("running"))
}

struct Me {
    id: String,
    /// Held open and locked while Waypoint runs.
    _lock: fs::File,
    folders: PathBuf,
}

fn me() -> Option<&'static Me> {
    static ME: OnceLock<Option<Me>> = OnceLock::new();
    ME.get_or_init(|| {
        let dir = folder()?;
        fs::create_dir_all(&dir).ok()?;
        let id = format!("{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() % 1_000_000_000));
        let lock = fs::OpenOptions::new().create(true).truncate(true).write(true).open(dir.join(format!("{id}.lock"))).ok()?;
        lock.try_lock().ok()?;
        Some(Me { _lock: lock, folders: dir.join(format!("{id}.folders")), id })
    })
    .as_ref()
}

/// The folders this Waypoint is writing in, each with how many copies are.
static WRITING: Mutex<Option<HashMap<PathBuf, usize>>> = Mutex::new(None);

fn save(writing: &HashMap<PathBuf, usize>) {
    let Some(me) = me() else { return };
    let text: String = writing.keys().map(|path| format!("{}\n", path.display())).collect();
    // Written whole under another name and put in place, so a reader never sees half a list.
    let next = me.folders.with_extension("next");
    if fs::write(&next, text).is_ok() {
        let _ = fs::rename(&next, &me.folders);
    }
}

/// Says this Waypoint has started writing in `folder`.
pub fn writing_in(folder: &Path) {
    let mut writing = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
    let writing = writing.get_or_insert_with(HashMap::new);
    let count = writing.entry(folder.to_path_buf()).or_insert(0);
    *count += 1;
    if *count == 1 {
        save(writing);
    }
}

/// Says it has stopped (one copy fewer) writing in `folder`.
pub fn done_in(folder: &Path) {
    let mut writing = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(writing) = writing.as_mut() else { return };
    let Some(count) = writing.get_mut(folder) else { return };
    *count -= 1;
    if *count == 0 {
        writing.remove(folder);
        save(writing);
    }
}

/// The folders other running Waypoints are writing in, looked up at most once a second.
fn others_writing() -> Vec<PathBuf> {
    static SEEN: Mutex<Option<(Instant, Vec<PathBuf>)>> = Mutex::new(None);
    let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((at, folders)) = seen.as_ref() {
        if at.elapsed() < Duration::from_secs(1) {
            return folders.clone();
        }
    }
    let folders = read_others();
    *seen = Some((Instant::now(), folders.clone()));
    folders
}

fn read_others() -> Vec<PathBuf> {
    let Some(dir) = folder() else { return Vec::new() };
    let mine = me().map(|me| me.folders.clone());
    let Ok(read) = fs::read_dir(&dir) else { return Vec::new() };
    let mut folders = Vec::new();
    for item in read.flatten() {
        let path = item.path();
        if path.extension().is_none_or(|ending| ending != "lock") {
            continue;
        }
        let list = path.with_extension("folders");
        if Some(&list) == mine.as_ref() {
            continue;
        }
        let Ok(lock) = fs::OpenOptions::new().write(true).open(&path) else { continue };
        if lock.try_lock().is_ok() {
            // Nobody holds it: that Waypoint has gone. Its files are tidied away, unless the lock
            // is only moments old (a Waypoint starting right now, between making it and locking it).
            drop(lock);
            let young = fs::metadata(&path).and_then(|meta| meta.modified()).is_ok_and(|made| made.elapsed().unwrap_or_default() < Duration::from_secs(10));
            if !young {
                let _ = fs::remove_file(&list);
                let _ = fs::remove_file(&path);
            }
            continue;
        }
        if let Ok(text) = fs::read_to_string(&list) {
            folders.extend(text.lines().filter(|line| !line.is_empty()).map(PathBuf::from));
        }
    }
    folders
}

/// Whether another running Waypoint is writing in the folder that holds `path`.
pub fn another_is_writing_beside(path: &Path) -> bool {
    let Some(parent) = path.parent() else { return false };
    // Compared as the disk does (without regard to case on Windows and most Macs).
    others_writing().iter().any(|folder| crate::history::same_place(folder, parent))
}

/// This Waypoint's own id, the name of its lock. Nothing if it couldn't be made.
pub fn id() -> Option<&'static str> {
    me().map(|me| me.id.as_str())
}

/// Whether the Waypoint with this id is still running.
pub fn is_running(id: &str) -> bool {
    let Some(dir) = folder() else { return false };
    let Ok(lock) = fs::OpenOptions::new().write(true).open(dir.join(format!("{id}.lock"))) else { return false };
    lock.try_lock().is_err()
}

/// Whether any other Waypoint is running.
pub fn others_are_running() -> bool {
    let Some(read) = folder().and_then(|dir| fs::read_dir(dir).ok()) else { return false };
    read.flatten().any(|item| {
        let name = item.file_name().to_string_lossy().into_owned();
        name.strip_suffix(".lock").is_some_and(|other| Some(other) != id() && is_running(other))
    })
}

/// Starts this Waypoint's entry, so others know it's running. Called once at start.
pub fn announce() {
    let _ = me();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Another Waypoint is stood in for by a lock file held in this test, and a crashed one by a
    /// lock file nobody holds.
    #[test]
    fn folders_another_running_waypoint_writes_in_are_known_and_a_crashed_ones_are_not() {
        let dir = folder().unwrap();
        fs::create_dir_all(&dir).unwrap();
        let working = std::env::temp_dir().join("waypoint-instances-copying-here");
        let crashed = std::env::temp_dir().join("waypoint-instances-crashed-here");

        let other = fs::OpenOptions::new().create(true).truncate(true).write(true).open(dir.join("other.lock")).unwrap();
        other.try_lock().unwrap();
        fs::write(dir.join("other.folders"), format!("{}\n", working.display())).unwrap();
        fs::write(dir.join("gone.lock"), "").unwrap();
        // Old enough not to be a Waypoint that's only just starting.
        fs::File::options().write(true).open(dir.join("gone.lock")).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(60)).unwrap();
        fs::write(dir.join("gone.folders"), format!("{}\n", crashed.display())).unwrap();

        let found = read_others();
        assert!(found.contains(&working), "{found:?}");
        assert!(!found.contains(&crashed), "a crashed Waypoint's list doesn't count");
        assert!(!dir.join("gone.folders").exists(), "and is tidied away");

        // This Waypoint's own list is kept up to date, and isn't counted as another's.
        writing_in(&crashed);
        assert!(fs::read_to_string(&me().unwrap().folders).unwrap().contains("crashed-here"));
        assert!(!read_others().contains(&crashed));
        done_in(&crashed);
        assert!(!fs::read_to_string(&me().unwrap().folders).unwrap().contains("crashed-here"));

        // Which Waypoints are running is told from the same locks.
        assert!(is_running("other") && others_are_running());
        assert!(is_running(id().unwrap()));
        assert!(!is_running("gone") && !is_running("never-was"));

        drop(other);
        assert!(!is_running("other") && !others_are_running());
        let _ = fs::remove_dir_all(&dir);
    }
}
