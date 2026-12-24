//! Finds out whether a newer Waypoint is out, by asking GitHub for the newest release once each
//! time the app starts. It only tells you: the download is left to you.

mod fetch;
mod place;
mod release;
mod stage;
mod swap;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use eframe::egui;

/// Where releases are published.
const REPO: &str = "zahyzahyzahy/waypoint";
/// The page a newer version is downloaded from. Always this address, never one GitHub sent back.
const DOWNLOADS: &str = "https://github.com/zahyzahyzahy/waypoint/releases/latest";

static ASKED: AtomicBool = AtomicBool::new(false);
static NEWER: Mutex<Option<String>> = Mutex::new(None);

/// A version's numbers, from `v0.2.0` or `0.2.0`. Nothing if it isn't just numbers and dots.
fn numbers(version: &str) -> Option<Vec<u64>> {
    let version = version.trim().trim_start_matches(['v', 'V']);
    let parts: Option<Vec<u64>> = version.split('.').map(|part| part.parse().ok()).collect();
    parts.filter(|parts| !parts.is_empty() && parts.len() <= 4)
}

/// Whether `latest` comes after `current`. Anything that can't be read counts as not newer.
fn is_newer(latest: &str, current: &str) -> bool {
    match (numbers(latest), numbers(current)) {
        (Some(mut latest), Some(mut current)) => {
            let length = latest.len().max(current.len());
            latest.resize(length, 0);
            current.resize(length, 0);
            latest > current
        }
        _ => false,
    }
}

/// Asks once, in the background. Calling it again does nothing.
pub fn check(ctx: &egui::Context) {
    if ASKED.swap(true, Ordering::Relaxed) {
        return;
    }
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let Ok(Some(latest)) = crate::github::latest_release(REPO).map(|found| found.map(|release| release.tag)) else { return };
        if is_newer(&latest, env!("CARGO_PKG_VERSION")) {
            let shown = latest.trim_start_matches(['v', 'V']).to_owned();
            *NEWER.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(shown);
            ctx.request_repaint();
        }
    });
}

/// The newer version found, if any, such as `0.3.0`.
pub fn available() -> Option<String> {
    NEWER.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
}

pub fn open_downloads() {
    let _ = open::that(DOWNLOADS);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn later_versions_are_newer() {
        assert!(is_newer("v0.2.0", "0.1.0"));
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(is_newer("1.0", "0.9.9"));
        assert!(is_newer("0.2.0.1", "0.2.0"));
    }

    #[test]
    fn the_same_or_older_is_not_newer() {
        assert!(!is_newer("v0.2.0", "0.2.0"));
        assert!(!is_newer("0.1.9", "0.2.0"));
        assert!(!is_newer("0.2", "0.2.0"));
    }

    #[test]
    fn versions_that_cant_be_read_are_never_newer() {
        assert!(!is_newer("nightly", "0.2.0"));
        assert!(!is_newer("v0.3.0-beta", "0.2.0"));
        assert!(!is_newer("", "0.2.0"));
        assert!(!is_newer("9.9.9.9.9", "0.2.0"));
    }
}
