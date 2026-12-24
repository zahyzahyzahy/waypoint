//! How the old version learns that the new one is running, so it only closes once it is. The old
//! one makes a folder; the new one puts a file in it as it starts. If the old one gives up it takes
//! the folder away, which works only while it's empty, so the two can never both think they won.

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

const SIGN: &str = "started";

/// Makes the folder ready for the new version's sign.
pub fn open(folder: &Path) -> Result<(), String> {
    super::place::remove(folder);
    fs::create_dir_all(folder).map_err(|error| crate::fsops::describe_error(&error))
}

/// Said by the new version. False if the old one has given up on it, or never asked.
pub fn say_started(folder: &Path) -> bool {
    fs::write(folder.join(SIGN), "").is_ok()
}

/// Waits until the new version says it has started. `gone` tells whether it has ended, and
/// after `limit` it's given up on.
pub fn wait(folder: &Path, limit: Duration, gone: &mut dyn FnMut() -> bool) -> Result<(), String> {
    let since = Instant::now();
    loop {
        if folder.join(SIGN).exists() {
            return Ok(());
        }
        let ended = gone();
        if ended || since.elapsed() >= limit {
            // Fails if the sign has been put there after all.
            if fs::remove_dir(folder).is_err() && folder.join(SIGN).exists() {
                return Ok(());
            }
            return Err(if ended { "It closed straight away.".to_owned() } else { "It didn't answer.".to_owned() });
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const SHORT: Duration = Duration::from_millis(150);

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("waypoint-update-handover-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_version_that_says_it_started_is_waited_for() {
        let dir = folder("started");
        open(&dir).unwrap();
        let mut looks = 0;
        let waited = wait(&dir, Duration::from_secs(10), &mut || {
            looks += 1;
            if looks == 3 {
                assert!(say_started(&dir));
            }
            false
        });
        assert_eq!(waited, Ok(()));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_version_that_ends_first_is_given_up_on() {
        let dir = folder("ended");
        open(&dir).unwrap();
        assert!(wait(&dir, Duration::from_secs(10), &mut || true).is_err_and(|why| why.contains("closed")));
        // Were it to start after all, it's told nobody waits for it.
        assert!(!say_started(&dir));
    }

    #[test]
    fn a_silent_version_is_given_up_on_and_told_so_if_it_starts_late() {
        let dir = folder("silent");
        open(&dir).unwrap();
        assert!(wait(&dir, SHORT, &mut || false).is_err());
        assert!(!say_started(&dir));
    }

    #[test]
    fn a_sign_given_at_the_last_moment_still_counts() {
        let dir = folder("last");
        open(&dir).unwrap();
        let waited = wait(&dir, SHORT, &mut || say_started(&dir));
        assert_eq!(waited, Ok(()));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_earlier_try_leaves_no_sign_behind() {
        let dir = folder("again");
        open(&dir).unwrap();
        assert!(say_started(&dir));
        open(&dir).unwrap();
        assert!(wait(&dir, SHORT, &mut || false).is_err());
    }
}
