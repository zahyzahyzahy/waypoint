//! Waypoint's own folders. Development builds can be given one folder to keep everything in with
//! WAYPOINT_DATA, so trying one out never touches the settings, history or index of the Waypoint
//! in use on the same computer.

use std::path::PathBuf;

fn stand_in() -> Option<PathBuf> {
    #[cfg(debug_assertions)]
    if let Some(folder) = std::env::var_os("WAYPOINT_DATA") {
        return Some(PathBuf::from(folder));
    }
    None
}

/// For what has to be kept: the history, the index and which Waypoints are running.
pub fn data() -> Option<PathBuf> {
    stand_in().map(|folder| folder.join("data")).or_else(|| Some(dirs::data_local_dir()?.join("Waypoint")))
}

/// For what can be made or fetched again.
pub fn cache() -> Option<PathBuf> {
    stand_in().map(|folder| folder.join("cache")).or_else(|| Some(dirs::cache_dir()?.join("Waypoint")))
}

/// The file with the settings and the last session, where it isn't the usual one.
pub fn settings_file() -> Option<PathBuf> {
    stand_in().map(|folder| folder.join("settings.ron"))
}
