//! Finding installed apps and what they leave behind, for removing them thoroughly.
//!
//! Safety comes first, and it's decided here rather than left to the window:
//! - Something is only ever proposed with a reason, and how sure that reason is (`Certainty`).
//!   Only what's certain (an app's own identifier, its own install folder) is ticked to begin with;
//!   a match by name alone is shown but left unticked, and never ticked by itself.
//! - Places that hold the person's own work (Documents, Desktop, Downloads, Pictures, the home
//!   folder itself) and system folders are never proposed at all.
//! - A folder shared by several apps (a publisher's) is marked shared, and left unticked.
//! - System apps can't be removed here.
//! - Removing goes to the trash through the ordinary transfer list, so it can be put back, and
//!   where the system has its own uninstaller (Windows, Linux packages), that's used for the app.

mod linux;
mod mac;
mod windows;

use std::path::{Path, PathBuf};

/// How an app is taken off, besides moving its leftovers to the trash.
#[derive(Clone, Debug, PartialEq)]
pub enum Removal {
    /// A Mac app bundle, or another self-contained folder: moved to the trash.
    Trash(PathBuf),
    /// The app's own uninstaller (Windows): a program and what it's given.
    Uninstaller { program: String, args: String },
    /// A Flatpak, by its identifier: `flatpak uninstall`.
    Flatpak { id: String, user: bool },
    /// Installed by the system's package manager, which has to remove it; said how.
    PackageManager(String),
    /// Part of the system, or otherwise not removable from here.
    Protected(String),
}

#[derive(Clone, Debug)]
pub struct App {
    pub name: String,
    pub version: String,
    pub publisher: String,
    /// What the system calls it: a Mac bundle identifier, a Flatpak or desktop id, a Windows
    /// uninstall key.
    pub id: String,
    pub location: Option<PathBuf>,
    /// Bytes, when known (Windows gives an estimate; the rest is measured when it's chosen).
    pub size: Option<u64>,
    pub removal: Removal,
}

impl App {
    pub fn is_protected(&self) -> bool {
        matches!(self.removal, Removal::Protected(_))
    }
}

/// How sure Waypoint is that something belongs to an app.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Certainty {
    /// Named by the app's own identifier, or inside its own install folder.
    Certain,
    /// Named exactly like the app, in a place apps keep their files. Probably, but check.
    Likely,
}

#[derive(Clone, Debug)]
pub struct Leftover {
    pub path: PathBuf,
    pub certainty: Certainty,
    /// Why it's thought to belong to the app, said plainly.
    pub why: String,
    /// May hold other apps' things too (a publisher's folder).
    pub shared: bool,
    /// Bytes, worked out when listed.
    pub size: u64,
}

impl Leftover {
    /// Whether it starts ticked: only what's certain and not shared.
    pub fn ticked_at_first(&self) -> bool {
        self.certainty == Certainty::Certain && !self.shared
    }
}

/// Where the person's own work lives, and system folders: never proposed for removal, nor
/// anything inside them.
pub fn is_off_limits(path: &Path) -> bool {
    let Some(home) = dirs::home_dir() else { return true };
    if path == home || !path.is_absolute() || path.parent().is_none() {
        return true;
    }
    let own_work = [dirs::document_dir(), dirs::desktop_dir(), dirs::download_dir(), dirs::picture_dir(), dirs::video_dir(), dirs::audio_dir(), Some(home.join("Library/Mobile Documents"))];
    if own_work.iter().flatten().any(|place| path.starts_with(place)) {
        return true;
    }
    let system: &[&str] = if cfg!(windows) {
        &[r"C:\Windows", r"C:\Program Files\Common Files", r"C:\Program Files (x86)\Common Files", r"C:\ProgramData\Microsoft"]
    } else if cfg!(target_os = "macos") {
        &["/System", "/usr", "/bin", "/sbin", "/Library/Apple", "/private"]
    } else {
        &["/usr", "/bin", "/sbin", "/etc", "/lib", "/boot", "/proc", "/sys"]
    };
    let text = path.to_string_lossy().to_lowercase();
    system.iter().any(|place| text.starts_with(&place.to_lowercase()))
}

/// Proposes `path` if it's there and allowed, with its size.
fn propose(found: &mut Vec<Leftover>, path: PathBuf, certainty: Certainty, why: &str, shared: bool) {
    // Windows and most Macs ignore case: "Viewer" and "viewer" are one folder there.
    if is_off_limits(&path) || found.iter().any(|known| crate::history::same_place(&known.path, &path) || path.starts_with(&known.path)) {
        return;
    }
    let Ok(meta) = std::fs::symlink_metadata(&path) else { return };
    let size = if meta.is_dir() {
        crate::fsextra::scan_dir_stats(&path, &std::sync::atomic::AtomicBool::new(false)).size
    } else {
        meta.len()
    };
    // Something inside a folder already proposed is part of it; a folder holding something
    // already proposed takes its place.
    found.retain(|known| !known.path.starts_with(&path));
    found.push(Leftover { path, certainty, why: why.to_owned(), shared, size });
}

/// Every installed app this system can tell about, sorted by name. Slow: run in the background.
pub fn installed() -> Vec<App> {
    let mut apps = if cfg!(target_os = "macos") {
        mac::installed()
    } else if cfg!(windows) {
        windows::installed()
    } else {
        linux::installed()
    };
    apps.sort_by(|a, b| crate::fsops::natural_cmp(&a.name, &b.name));
    apps.dedup_by(|a, b| a.name == b.name && a.version == b.version && a.location == b.location);
    apps
}

/// What an app keeps outside itself, most certain first. Slow: run in the background.
pub fn leftovers(app: &App) -> Vec<Leftover> {
    let mut found = if cfg!(target_os = "macos") {
        mac::leftovers(app, &dirs::home_dir().unwrap_or_default())
    } else if cfg!(windows) {
        windows::leftovers(app)
    } else {
        linux::leftovers(app, &dirs::home_dir().unwrap_or_default())
    };
    found.sort_by(|a, b| a.certainty.cmp(&b.certainty).then_with(|| a.path.cmp(&b.path)));
    found
}

/// Things in the places apps keep their files that no installed app claims: left by apps removed
/// earlier. Only ever "Likely", never ticked by itself. Macs only, where identifiers make it fair.
pub fn orphans(apps: &[App]) -> Vec<Leftover> {
    if cfg!(target_os = "macos") {
        mac::orphans(apps, &dirs::home_dir().unwrap_or_default())
    } else {
        Vec::new()
    }
}

/// Runs an app's own uninstaller, or the system's, as the system expects. Gives back what to say.
pub fn run_removal(app: &App) -> Result<String, String> {
    match &app.removal {
        Removal::Uninstaller { program, args } => windows::run_uninstaller(program, args).map(|()| format!("{}'s own uninstaller has started. When it's finished, look for what it left.", app.name)),
        Removal::Flatpak { id, user } => linux::uninstall_flatpak(id, *user).map(|()| format!("{} was removed by Flatpak.", app.name)),
        Removal::PackageManager(how) => Err(how.clone()),
        Removal::Protected(why) => Err(why.clone()),
        Removal::Trash(_) => Ok(String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_work_and_system_folders_are_never_proposed() {
        let home = dirs::home_dir().unwrap();
        assert!(is_off_limits(&home));
        if let Some(documents) = dirs::document_dir() {
            assert!(is_off_limits(&documents.join("App Name")));
        }
        assert!(is_off_limits(Path::new("relative/path")));
        if cfg!(windows) {
            assert!(is_off_limits(Path::new(r"C:\Windows\System32\thing")));
        } else {
            assert!(is_off_limits(Path::new("/usr/share/thing")));
        }
        let cache = dirs::cache_dir().unwrap().join("SomeApp");
        assert!(!is_off_limits(&cache));
    }

    #[test]
    fn only_certain_unshared_things_start_ticked() {
        let item = |certainty, shared| Leftover { path: PathBuf::from("/x"), certainty, why: String::new(), shared, size: 0 };
        assert!(item(Certainty::Certain, false).ticked_at_first());
        assert!(!item(Certainty::Certain, true).ticked_at_first());
        assert!(!item(Certainty::Likely, false).ticked_at_first());
    }
}
