//! Putting the new version in the old one's place, and taking that back if anything fails.

use std::io;
use std::path::Path;
use std::time::Duration;

use crate::fsops::describe_error;

/// The three places a swap works with, all in one folder.
pub struct Swap<'a> {
    /// Where Waypoint is run from.
    pub installed: &'a Path,
    /// Where the new version waits.
    pub fresh: &'a Path,
    /// Where the old version goes.
    pub aside: &'a Path,
}

impl Swap<'_> {
    /// Moves the old version aside and the new one in, then runs `start`. If any of it fails the
    /// old version is put back, and the reason given.
    pub fn run(&self, start: &mut dyn FnMut() -> Result<(), String>) -> Result<(), String> {
        rename(self.installed, self.aside).map_err(|error| format!("This version couldn't be moved aside. {}", describe_error(&error)))?;
        if let Err(error) = rename(self.fresh, self.installed) {
            self.put_back()?;
            return Err(format!("The new version couldn't be put in place. {}", describe_error(&error)));
        }
        if let Err(why) = start() {
            rename(self.installed, self.fresh).map_err(|error| self.stranded(&error))?;
            self.put_back()?;
            return Err(format!("The new version didn't start, so this one was put back. {why}"));
        }
        Ok(())
    }

    fn put_back(&self) -> Result<(), String> {
        rename(self.aside, self.installed).map_err(|error| self.stranded(&error))
    }

    /// The one failure that needs a person: it says where the old version is.
    fn stranded(&self, error: &io::Error) -> String {
        format!("The update failed and this version couldn't be put back. It's kept as {}. {}", self.aside.display(), describe_error(error))
    }
}

/// Renames, never over something that's there. Tried a few times, as a virus scanner can hold a
/// file it has just seen for a moment.
fn rename(from: &Path, to: &Path) -> io::Result<()> {
    const TRIES: u32 = 10;
    for _ in 1..TRIES {
        match crate::fsguard::place_new(from, to) {
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied || error.raw_os_error() == Some(32) => std::thread::sleep(Duration::from_millis(200)),
            done => return done,
        }
    }
    crate::fsguard::place_new(from, to)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    /// A folder with stand-ins for the installed version and the new one.
    struct Stage {
        dir: PathBuf,
        installed: PathBuf,
        fresh: PathBuf,
        aside: PathBuf,
    }

    impl Stage {
        fn new(name: &str) -> Stage {
            let dir = std::env::temp_dir().join(format!("waypoint-update-swap-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            let stage = Stage { installed: dir.join("waypoint"), fresh: dir.join("waypoint.new-1-1"), aside: dir.join("waypoint.old-1-1"), dir };
            fs::write(&stage.installed, "old").unwrap();
            fs::write(&stage.fresh, "new").unwrap();
            stage
        }

        fn swap(&self, start: &mut dyn FnMut() -> Result<(), String>) -> Result<(), String> {
            Swap { installed: &self.installed, fresh: &self.fresh, aside: &self.aside }.run(start)
        }

        fn installed(&self) -> String {
            fs::read_to_string(&self.installed).unwrap()
        }
    }

    impl Drop for Stage {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn the_new_version_is_in_place_when_it_is_started_and_the_old_one_aside() {
        let stage = Stage::new("whole");
        let mut seen = String::new();
        stage
            .swap(&mut || {
                seen = stage.installed();
                Ok(())
            })
            .unwrap();
        assert_eq!(seen, "new");
        assert_eq!(stage.installed(), "new");
        assert_eq!(fs::read_to_string(&stage.aside).unwrap(), "old");
        assert!(!stage.fresh.exists());
    }

    #[test]
    fn whole_folders_are_swapped_too() {
        let stage = Stage::new("folders");
        for (path, text) in [(&stage.installed, "old"), (&stage.fresh, "new")] {
            fs::remove_file(path).unwrap();
            fs::create_dir(path).unwrap();
            fs::write(path.join("inside"), text).unwrap();
        }
        stage.swap(&mut || Ok(())).unwrap();
        assert_eq!(fs::read_to_string(stage.installed.join("inside")).unwrap(), "new");
        assert_eq!(fs::read_to_string(stage.aside.join("inside")).unwrap(), "old");
    }

    #[test]
    fn the_old_version_is_put_back_when_the_new_one_does_not_start() {
        let stage = Stage::new("start");
        let failed = stage.swap(&mut || Err("It closed straight away.".to_owned()));
        assert!(failed.is_err_and(|why| why.contains("It closed straight away.")));
        assert_eq!(stage.installed(), "old");
        assert!(!stage.aside.exists());
    }

    #[test]
    fn the_old_version_is_put_back_when_the_new_one_has_gone() {
        let stage = Stage::new("gone");
        fs::remove_file(&stage.fresh).unwrap();
        let failed = stage.swap(&mut || panic!("nothing to start"));
        assert!(failed.is_err());
        assert_eq!(stage.installed(), "old");
        assert!(!stage.aside.exists());
    }

    #[test]
    fn nothing_moves_when_the_old_version_can_not_be_moved_aside() {
        let stage = Stage::new("taken");
        fs::write(&stage.aside, "someone's").unwrap();
        assert!(stage.swap(&mut || panic!("must not start")).is_err());
        assert_eq!(stage.installed(), "old");
        assert_eq!(fs::read_to_string(&stage.aside).unwrap(), "someone's");
        assert!(stage.fresh.exists());
    }
}
