//! Where this Waypoint sits, whether it can be replaced there, and the copies an update puts
//! beside it: the new version before the swap (`waypoint.exe.new-<id>`) and the old one after it
//! (`waypoint.exe.old-<id>`). The id is that of the running Waypoint that made them
//! (`instances::id`), so nobody's own file is ever taken for one, nor one still in use.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The program file this Waypoint was started from, noted at the start: once an update has moved
/// it aside, Linux would answer with where it went.
pub fn program() -> Option<&'static Path> {
    static PROGRAM: OnceLock<Option<PathBuf>> = OnceLock::new();
    PROGRAM.get_or_init(|| std::env::current_exe().ok()).as_deref()
}

/// What an update replaces: the program file, or on a Mac the whole `.app` it's in. Nothing if it
/// can't be replaced where it is.
pub fn replaceable(program: &Path, mac: bool, writable: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
    let installed = if mac {
        // Waypoint.app/Contents/MacOS/waypoint. macOS runs an app it doesn't trust yet from a
        // hidden copy, which can't be written and isn't the one to replace.
        let app = program.ancestors().nth(3).filter(|app| app.extension().is_some_and(|ending| ending == "app"))?;
        if !program.starts_with(app.join("Contents")) || program.components().any(|part| part.as_os_str() == "AppTranslocation") {
            return None;
        }
        app
    } else {
        program
    };
    if is_build(program) || fs::symlink_metadata(installed).is_ok_and(|meta| meta.is_symlink()) {
        return None;
    }
    installed.parent().is_some_and(writable).then(|| installed.to_path_buf())
}

/// Whether the program is one cargo has just built: `target/release`, or `target/<system>/release`.
fn is_build(program: &Path) -> bool {
    let mut above = program.ancestors().skip(1).map(|folder| folder.file_name().unwrap_or_default());
    above.next().is_some_and(|name| name == "debug" || name == "release") && above.take(2).any(|name| name == "target")
}

/// Whether files can be made in a folder, found out by making one.
pub fn can_write(folder: &Path) -> bool {
    let trial = folder.join(format!(".waypoint-trial-{}", std::process::id()));
    let made = fs::OpenOptions::new().write(true).create_new(true).open(&trial).is_ok();
    if made {
        let _ = fs::remove_file(&trial);
    }
    made
}

const OLD: &str = ".old-";
const NEW: &str = ".new-";

fn beside(installed: &Path, mark: &str, id: &str) -> PathBuf {
    let mut name = installed.file_name().unwrap_or_default().to_owned();
    name.push(format!("{mark}{id}"));
    installed.with_file_name(name)
}

/// Whether this has the shape of a running Waypoint's id: two numbers.
fn is_id(text: &str) -> bool {
    let number = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    text.split_once('-').is_some_and(|(process, time)| number(process) && number(time))
}

/// The id after `mark` in the name of one of the copies beside the program.
fn id_after(installed: &Path, mark: &str, path: &Path) -> Option<String> {
    if path.parent() != installed.parent() {
        return None;
    }
    let id = path.file_name()?.to_str()?.strip_prefix(installed.file_name()?.to_str()?)?.strip_prefix(mark)?;
    is_id(id).then(|| id.to_owned())
}

/// Where the old version is moved to.
pub fn aside(installed: &Path, id: &str) -> PathBuf {
    beside(installed, OLD, id)
}

/// Where the new version waits.
pub fn fresh(installed: &Path, id: &str) -> PathBuf {
    beside(installed, NEW, id)
}

/// The id in the name of an old version moved aside. Only the name is looked at: the same folder
/// can be written in more than one way, and nothing is removed on the strength of this.
pub fn id_of_aside(path: &Path) -> Option<String> {
    let (_, id) = path.file_name()?.to_str()?.rsplit_once(OLD)?;
    is_id(id).then(|| id.to_owned())
}

/// Removes what earlier updates left beside the program. What belongs to a Waypoint still running
/// stays, and so do old versions while `keep_old`.
pub fn clear(installed: &Path, keep_old: bool, running: &dyn Fn(&str) -> bool) {
    let Some(read) = installed.parent().and_then(|folder| fs::read_dir(folder).ok()) else { return };
    for item in read.flatten() {
        let path = item.path();
        let old = id_after(installed, OLD, &path).filter(|_| !keep_old);
        if old.or_else(|| id_after(installed, NEW, &path)).is_some_and(|id| !running(&id)) {
            remove(&path);
        }
    }
}

/// Removes the folders downloads were kept in by Waypoints no longer running.
pub fn clear_downloads(folder: &Path, running: &dyn Fn(&str) -> bool) {
    let Ok(read) = fs::read_dir(folder) else { return };
    for item in read.flatten() {
        if item.file_name().to_str().is_some_and(|id| is_id(id) && !running(id)) {
            #[cfg(target_os = "macos")]
            super::fetch::close_image(&item.path());
            remove(&item.path());
        }
    }
}

/// Removes a file or a folder with all that's in it, if it's there.
pub fn remove(path: &Path) {
    let _ = match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(_) => return,
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn yes(_: &Path) -> bool {
        true
    }

    #[test]
    fn a_program_in_a_folder_that_can_be_written_is_replaced_itself() {
        let program = Path::new("/opt/Waypoint/waypoint");
        assert_eq!(replaceable(program, false, &yes), Some(program.to_path_buf()));
        // It's the folder that's asked about, not the program.
        assert_eq!(replaceable(program, false, &|folder| folder != Path::new("/opt/Waypoint")), None);
    }

    #[test]
    fn a_mac_app_is_replaced_whole() {
        let program = Path::new("/Applications/Waypoint.app/Contents/MacOS/waypoint");
        assert_eq!(replaceable(program, true, &yes), Some(PathBuf::from("/Applications/Waypoint.app")));
        assert_eq!(replaceable(program, true, &|folder| folder != Path::new("/Applications")), None);
    }

    #[test]
    fn a_mac_program_outside_an_app_or_run_from_a_hidden_copy_is_left_alone() {
        assert_eq!(replaceable(Path::new("/usr/local/bin/waypoint"), true, &yes), None);
        assert_eq!(replaceable(Path::new("/Things.app/waypoint"), true, &yes), None);
        let translocated = "/private/var/folders/ab/AppTranslocation/1234/d/Waypoint.app/Contents/MacOS/waypoint";
        assert_eq!(replaceable(Path::new(translocated), true, &yes), None);
    }

    #[test]
    fn a_build_run_from_target_is_left_alone() {
        for program in ["/src/waypoint/target/release/waypoint", "/src/waypoint/target/x86_64-apple-darwin/debug/waypoint"] {
            assert_eq!(replaceable(Path::new(program), false, &yes), None, "{program}");
        }
        assert!(replaceable(Path::new("/games/target/waypoint"), false, &yes).is_some());
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("waypoint-update-place-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_folder_is_tried_by_writing_and_left_as_it_was() {
        let dir = scratch("write");
        assert!(can_write(&dir));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        assert!(!can_write(&dir.join("missing")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_old_version_is_known_by_its_name() {
        let installed = Path::new("/opt/w.old-1-1/waypoint.exe");
        assert_eq!(id_of_aside(&aside(installed, "12-34")), Some("12-34".to_owned()));
        for other in ["/opt/w.old-1-1/waypoint.exe", "/opt/w/waypoint.exe.old", "/opt/w/waypoint.exe.old-", "/opt/w/waypoint.exe.old-mine", "/opt/w/waypoint.exe.old-12"] {
            assert_eq!(id_of_aside(Path::new(other)), None, "{other}");
        }
        assert_eq!(id_of_aside(&fresh(installed, "12-34")), None);
    }

    #[test]
    fn leftovers_beside_the_program_go_but_nothing_else_does() {
        let dir = scratch("clear");
        let installed = dir.join("Waypoint.app");
        let own = dir.join("Waypoint.app.old-backup");
        fs::write(&installed, "").unwrap();
        fs::write(&own, "").unwrap();
        // An old version can be a whole folder, as on a Mac.
        fs::create_dir_all(aside(&installed, "1-1").join("Contents")).unwrap();
        fs::write(fresh(&installed, "2-2"), "").unwrap();
        fs::write(fresh(&installed, "3-3"), "").unwrap();

        clear(&installed, true, &|id| id == "3-3");
        assert!(aside(&installed, "1-1").exists(), "kept while asked to");
        assert!(!fresh(&installed, "2-2").exists());
        clear(&installed, false, &|id| id == "3-3");
        assert!(!aside(&installed, "1-1").exists());
        assert!(fresh(&installed, "3-3").exists(), "its Waypoint is still running");
        assert!(installed.exists() && own.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn downloads_of_waypoints_that_have_gone_are_removed() {
        let dir = scratch("downloads");
        for name in ["1-1", "2-2", "notes"] {
            fs::create_dir_all(dir.join(name)).unwrap();
            fs::write(dir.join(name).join("file"), "").unwrap();
        }
        clear_downloads(&dir, &|id| id == "2-2");
        assert!(!dir.join("1-1").exists());
        assert!(dir.join("2-2").exists() && dir.join("notes").exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
