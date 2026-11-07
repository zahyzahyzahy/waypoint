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

/// A path as text for comparing: one kind of slash, no trailing one, and folded where the disk
/// ignores case (Windows, most Macs).
fn comparable(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let text = text.strip_prefix("//?/").unwrap_or(&text).trim_end_matches('/').to_owned();
    if cfg!(any(windows, target_os = "macos")) {
        text.to_lowercase()
    } else {
        text
    }
}

/// Whether `inner` is `outer` or inside it, by `comparable` text.
fn within(inner: &str, outer: &str) -> bool {
    inner == outer || inner.starts_with(&format!("{outer}/"))
}

/// The folders apps keep their things in, and the person's own folders: each of these is never
/// proposed itself, and nor is anything that holds one of them (a drive, the Users folder).
fn shared_roots() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = [dirs::home_dir(), dirs::config_dir(), dirs::data_dir(), dirs::data_local_dir(), dirs::cache_dir(), dirs::preference_dir(), dirs::executable_dir()].into_iter().flatten().collect();
    for variable in ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432", "ProgramData", "APPDATA", "LOCALAPPDATA", "PUBLIC", "SystemRoot"] {
        if let Some(value) = std::env::var_os(variable) {
            roots.push(PathBuf::from(value));
        }
    }
    if let Some(local) = dirs::data_local_dir() {
        roots.push(local.join("Programs"));
    }
    if let Some(home) = dirs::home_dir() {
        for inner in [".config", ".cache", ".local", ".local/share", ".local/state", ".var", ".var/app", "Applications", "Library"] {
            roots.push(home.join(inner));
        }
        for folder in ["Application Support", "Caches", "Preferences", "Containers", "Group Containers", "Logs", "HTTPStorages", "WebKit", "Cookies", "Saved Application State", "LaunchAgents", "Application Scripts"] {
            roots.push(home.join("Library").join(folder));
        }
    }
    roots.extend(["/Applications", "/Library", "/opt", "/var", "/home", "/Users"].map(PathBuf::from));
    roots
}

/// Where the person's own work lives, system folders, and the shared folders apps keep their
/// things in: never proposed for removal. Nor is anything inside the person's own work or the
/// system, nor anything that holds any of these.
pub fn is_off_limits(path: &Path) -> bool {
    if !path.is_absolute() || path.parent().is_none() {
        return true;
    }
    // "..", "." and the like could make a path point somewhere other than it reads.
    if path.components().any(|part| matches!(part, std::path::Component::ParentDir | std::path::Component::CurDir)) {
        return true;
    }
    let here = comparable(path);
    let Some(home) = dirs::home_dir() else { return true };
    let own_work = [dirs::document_dir(), dirs::desktop_dir(), dirs::download_dir(), dirs::picture_dir(), dirs::video_dir(), dirs::audio_dir(), dirs::public_dir(), Some(home.join("Library/Mobile Documents")), Some(home.join("OneDrive"))];
    for place in own_work.iter().flatten().map(|place| comparable(place)) {
        // Inside their own work, or holding it.
        if within(&here, &place) || within(&place, &here) {
            return true;
        }
    }
    for root in shared_roots().iter().map(|root| comparable(root)) {
        if within(&root, &here) {
            return true;
        }
    }
    let system: &[&str] = if cfg!(windows) {
        &["c:/windows", "c:/program files/common files", "c:/program files (x86)/common files", "c:/programdata/microsoft", "c:/program files/windowsapps"]
    } else if cfg!(target_os = "macos") {
        &["/system", "/usr", "/bin", "/sbin", "/library/apple", "/private"]
    } else {
        &["/usr", "/bin", "/sbin", "/etc", "/lib", "/boot", "/proc", "/sys", "/var/lib"]
    };
    system.iter().any(|place| within(&here, place))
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
/// `others` are the rest of the installed apps, so a folder they use too is marked shared.
pub fn leftovers(app: &App, others: &[App]) -> Vec<Leftover> {
    let mut found = if cfg!(target_os = "macos") {
        mac::leftovers(app, &dirs::home_dir().unwrap_or_default())
    } else if cfg!(windows) {
        windows::leftovers(app, others)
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
        // The shared folders apps live in, and anything holding home, are never proposed; nor
        // is a path with ".." in it, nor home spelt in other letters where case doesn't count.
        assert!(is_off_limits(&dirs::cache_dir().unwrap()));
        assert!(is_off_limits(&dirs::config_dir().unwrap()));
        assert!(is_off_limits(home.parent().unwrap()));
        assert!(is_off_limits(&cache.join("..").join("..")));
        if cfg!(windows) {
            let program_files = PathBuf::from(std::env::var_os("ProgramFiles").unwrap());
            assert!(is_off_limits(&program_files));
            assert!(!is_off_limits(&program_files.join("Some App")));
            assert!(is_off_limits(Path::new(r"C:\")));
            assert!(is_off_limits(Path::new(&home.to_string_lossy().to_uppercase())));
            assert!(is_off_limits(Path::new(r"C:\Users")));
        }
    }

    /// A Windows program's install folder is only ticked once its uninstaller is gone, and never
    /// when another program uses it too or it's a shared folder.
    #[test]
    fn install_folders_are_ticked_only_when_safe() {
        let root = std::env::temp_dir().join(format!("waypoint-apps-install-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let folder = root.join("Some Program");
        std::fs::create_dir_all(&folder).unwrap();
        let uninstaller = folder.join("uninstall.exe");
        std::fs::write(&uninstaller, "x").unwrap();
        let app = App { name: "Some Program".into(), version: String::new(), publisher: "Someone".into(), id: "a".into(), location: Some(folder.clone()), size: None, removal: Removal::Uninstaller { program: uninstaller.to_string_lossy().into_owned(), args: String::new() } };
        let first = windows::leftovers(&app, &[]);
        let own = first.iter().find(|item| item.path == folder).unwrap();
        assert!(!own.ticked_at_first(), "still installed: not ticked");
        std::fs::remove_file(&uninstaller).unwrap();
        assert!(windows::leftovers(&app, &[]).iter().find(|item| item.path == folder).unwrap().ticked_at_first(), "uninstalled: ticked");
        let neighbour = App { id: "b".into(), location: Some(folder.join("plugin")), ..app.clone() };
        assert!(!windows::leftovers(&app, &[neighbour]).iter().find(|item| item.path == folder).unwrap().ticked_at_first(), "shared with another program");
        if let Some(program_files) = std::env::var_os("ProgramFiles") {
            let careless = App { location: Some(PathBuf::from(program_files)), ..app.clone() };
            assert!(windows::leftovers(&careless, &[]).iter().all(|item| item.path != careless.location.clone().unwrap()), "a whole Program Files is never proposed");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn only_certain_unshared_things_start_ticked() {
        let item = |certainty, shared| Leftover { path: PathBuf::from("/x"), certainty, why: String::new(), shared, size: 0 };
        assert!(item(Certainty::Certain, false).ticked_at_first());
        assert!(!item(Certainty::Certain, true).ticked_at_first());
        assert!(!item(Certainty::Likely, false).ticked_at_first());
    }
}
