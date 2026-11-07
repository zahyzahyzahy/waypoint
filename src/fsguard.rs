//! Guards used when walking and writing: telling one file from another, so hard links and folder
//! loops are never counted twice, and putting a finished file in place without ever replacing
//! something that's there.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::Path;

/// Deeper than this, a walk stops going down. Nothing real is this deep, so only a loop the other
/// checks can't see (such as a folder mounted inside itself) gets here.
pub const MOST_DEPTH: usize = 256;

/// What makes a file or folder itself: its drive and its number on that drive. Two paths with the
/// same identity are the same thing, reached twice (a hard link, or a folder seen through a loop).
pub fn identity(path: &Path, meta: &fs::Metadata) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let _ = path;
        Some((meta.dev(), meta.ino()))
    }
    #[cfg(windows)]
    {
        let _ = meta;
        windows_identity(path, false)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (path, meta);
        None
    }
}

/// The identity of the item at `path` itself: for a link or junction, the link's own, never what
/// it leads to, so nothing is opened through it (a link to a share that's gone can't hold this up).
/// (Mac and Linux read the same from `symlink_metadata`; see `fsops::identity_of`.)
#[cfg(windows)]
pub fn own_identity(path: &Path) -> Option<(u64, u64)> {
    windows_identity(path, true)
}

#[cfg(windows)]
fn windows_identity(path: &Path, link_itself: bool) -> Option<(u64, u64)> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT};
    let flags = FILE_FLAG_BACKUP_SEMANTICS.0 | if link_itself { FILE_FLAG_OPEN_REPARSE_POINT.0 } else { 0 };
    // Asking for no access at all is enough to read the numbers, and works for folders too.
    let file = fs::OpenOptions::new().access_mode(0).custom_flags(flags).open(path).ok()?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }.ok()?;
    Some((u64::from(info.dwVolumeSerialNumber), (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow)))
}

/// The real places of watched folders reached through a link, so what the folder watcher reports
/// can be given back in the form the folder was asked for. A Mac reports changes in `/var/...` or
/// `/tmp/...` (links to `/private/...`), and in any folder reached through a link of your own, under
/// the real path, which matched nothing Waypoint knew. Windows reports in the form it was given,
/// so there it's empty.
#[derive(Default, Clone, Debug)]
pub struct LinkAliases(Vec<(std::path::PathBuf, std::path::PathBuf)>);

impl LinkAliases {
    /// Looks up the real place of each folder. Done when the watched folders change, not per event.
    pub fn for_paths(paths: &[std::path::PathBuf]) -> LinkAliases {
        let mut aliases = Vec::new();
        if cfg!(not(windows)) {
            for path in paths {
                if let Ok(real) = fs::canonicalize(path) {
                    if real != *path {
                        aliases.push((real, path.clone()));
                    }
                }
            }
            // The longest real path first, so a folder inside another is matched to itself.
            aliases.sort_by_key(|(real, _)| std::cmp::Reverse(real.components().count()));
        }
        LinkAliases(aliases)
    }

    /// A reported path in the form the watched folder was asked for, or as it is.
    pub fn shown(&self, path: std::path::PathBuf) -> std::path::PathBuf {
        for (real, shown) in &self.0 {
            if let Ok(rest) = path.strip_prefix(real) {
                return if rest.as_os_str().is_empty() { shown.clone() } else { shown.join(rest) };
            }
        }
        path
    }
}

/// Whether a file may have other names. Only known for certain on Mac and Linux, where it's free
/// to ask; on Windows it would cost opening every file, so it's assumed not.
pub fn may_have_other_names(meta: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        meta.nlink() > 1
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        false
    }
}

/// Remembers what's been counted, so something reached twice counts once.
#[derive(Default)]
pub struct Seen(HashSet<(u64, u64)>);

impl Seen {
    /// True the first time this file or folder is seen. Something whose identity can't be read
    /// always counts.
    pub fn first_time(&mut self, path: &Path, meta: &fs::Metadata) -> bool {
        identity(path, meta).is_none_or(|id| self.0.insert(id))
    }

    /// For folders: on Mac and Linux, where it's free, a folder already walked isn't walked again.
    /// Elsewhere links aren't followed, which already keeps loops out, and the depth limit is the
    /// last guard.
    pub fn first_folder(&mut self, path: &Path, meta: &fs::Metadata) -> bool {
        if cfg!(unix) {
            self.first_time(path, meta)
        } else {
            true
        }
    }
}

/// Moves `from` to `to`, but never over something that's there now: if `to` exists, this fails
/// with `AlreadyExists` and nothing changes. (A plain rename replaces files on every system.)
pub fn place_new(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use windows::core::HSTRING;
        use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVE_FILE_FLAGS};
        // Without MOVEFILE_REPLACE_EXISTING, Windows itself refuses if the name is taken.
        unsafe { MoveFileExW(&HSTRING::from(long_form(from)), &HSTRING::from(long_form(to)), MOVE_FILE_FLAGS(0)) }
            .map_err(|error| io::Error::from_raw_os_error(error.code().0 & 0xFFFF))
    }
    #[cfg(not(windows))]
    {
        // Linux and Mac can refuse a taken name as part of the rename itself, which leaves no
        // moment between looking and renaming. Disks that can't (some network ones) say so, and
        // the careful way below is used instead.
        match rename_no_replace(from, to) {
            Some(Ok(())) => return Ok(()),
            Some(Err(error)) if !matches!(error.raw_os_error(), Some(libc::EINVAL | libc::ENOSYS | libc::ENOTSUP)) => return Err(error),
            _ => {}
        }
        if fs::symlink_metadata(to).is_ok() {
            return Err(io::Error::from(io::ErrorKind::AlreadyExists));
        }
        let meta = fs::symlink_metadata(from)?;
        if meta.is_file() {
            // A hard link can't be made over something, so this is safe even if `to` appears now.
            match fs::hard_link(from, to) {
                Ok(()) => return fs::remove_file(from),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Err(error),
                // Some drives (FAT, many network ones) can't hard link; fall back below.
                Err(_) => {}
            }
        }
        if fs::symlink_metadata(to).is_ok() {
            return Err(io::Error::from(io::ErrorKind::AlreadyExists));
        }
        fs::rename(from, to)
    }
}

/// A path Windows accepts past its old 260-character limit: absolute ones get the `\\?\` form,
/// as Rust's own file calls do for themselves. Anything else is given as it is.
#[cfg(windows)]
pub fn long_form(path: &Path) -> std::ffi::OsString {
    let text = path.as_os_str().to_string_lossy();
    if text.len() < 240 || text.starts_with(r"\\?\") || !path.is_absolute() {
        return path.as_os_str().to_owned();
    }
    // The long form takes no shortcuts, so "." and ".." are worked out first, and slashes turned.
    let mut clean = std::path::PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::ParentDir => {
                clean.pop();
            }
            std::path::Component::CurDir => {}
            other => clean.push(other.as_os_str()),
        }
    }
    let clean = clean.as_os_str().to_string_lossy().replace('/', "\\");
    match clean.strip_prefix(r"\\") {
        Some(share) => format!(r"\\?\UNC\{share}").into(),
        None => format!(r"\\?\{clean}").into(),
    }
}

/// A rename the system itself refuses if `to` is taken. None where there's no such call.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn rename_no_replace(from: &Path, to: &Path) -> Option<io::Result<()>> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let (Ok(from), Ok(to)) = (CString::new(from.as_os_str().as_bytes()), CString::new(to.as_os_str().as_bytes())) else {
        return Some(Err(io::Error::from(io::ErrorKind::InvalidInput)));
    };
    #[cfg(target_os = "linux")]
    let result = unsafe { libc::renameat2(libc::AT_FDCWD, from.as_ptr(), libc::AT_FDCWD, to.as_ptr(), libc::RENAME_NOREPLACE) };
    #[cfg(target_os = "macos")]
    let result = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
    Some(if result == 0 { Ok(()) } else { Err(io::Error::last_os_error()) })
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
fn rename_no_replace(_from: &Path, _to: &Path) -> Option<io::Result<()>> {
    None
}

/// Makes a link from `link` to the folder `target`, for tests of loops: a symbolic link where
/// that's allowed, or on Windows a junction, which needs no special rights.
#[cfg(test)]
pub fn link_folder(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
    #[cfg(windows)]
    {
        if std::os::windows::fs::symlink_dir(target, link).is_ok() {
            return true;
        }
        use std::os::windows::process::CommandExt;
        // cmd reads its own command line, so it's given exactly.
        let line = format!("/C mklink /J \"{}\" \"{}\"", link.display(), target.display());
        std::process::Command::new("cmd").raw_arg(line).output().is_ok_and(|out| out.status.success())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sandbox(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("waypoint-guard-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn placing_never_replaces_anything() {
        let dir = sandbox("place");
        fs::write(dir.join("new"), "new").unwrap();
        fs::write(dir.join("there"), "keep").unwrap();
        let refused = place_new(&dir.join("new"), &dir.join("there")).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(dir.join("there")).unwrap(), "keep");
        assert_eq!(fs::read_to_string(dir.join("new")).unwrap(), "new");
        fs::create_dir(dir.join("folder")).unwrap();
        fs::create_dir(dir.join("taken")).unwrap();
        assert!(place_new(&dir.join("folder"), &dir.join("taken")).is_err());
        place_new(&dir.join("new"), &dir.join("fresh")).unwrap();
        assert_eq!(fs::read_to_string(dir.join("fresh")).unwrap(), "new");
        assert!(!dir.join("new").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    /// Every walk in Waypoint, through a folder that contains a link back to itself.
    #[test]
    fn walks_survive_a_folder_that_contains_itself() {
        use std::sync::atomic::AtomicBool;
        let dir = sandbox("loop");
        fs::create_dir_all(dir.join("a/b")).unwrap();
        fs::write(dir.join("a/b/file.txt"), "hello").unwrap();
        fs::write(dir.join("a/twin.txt"), "hello").unwrap();
        if !link_folder(&dir.join("a"), &dir.join("a/b/back")) {
            eprintln!("Couldn't make a folder link here, so the loop test was skipped.");
            return;
        }
        let stop = AtomicBool::new(false);

        let stats = crate::fsextra::scan_dir_stats(&dir.join("a"), &stop);
        assert_eq!((stats.size, stats.folders), (10, 1), "{stats:?}");

        let usage = crate::diskuse::measure(&dir.join("a"), &stop, &crate::diskuse::Counter::default()).unwrap();
        assert_eq!(usage.total, 10);

        let groups = crate::hashing::find_duplicates(&[dir.join("a")], &stop, &crate::hashing::Counter::default()).unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].files.len(), 2, "each file is listed once");

        fs::create_dir_all(dir.join("plain/b")).unwrap();
        fs::write(dir.join("plain/b/file.txt"), "hello").unwrap();
        fs::write(dir.join("plain/twin.txt"), "hello").unwrap();
        let differences = crate::sync::compare(&dir.join("a"), &dir.join("plain"), &stop, &crate::sync::Counter::default()).unwrap();
        assert_eq!(differences.len(), 1, "only the link differs: {differences:?}");

        let (rx, _guard) = crate::fsops::spawn_deep_search(vec![dir.join("a")], None, "file".into(), eframe::egui::Context::default());
        let mut found = 0;
        while let crate::fsops::ListMsg::Batch(batch) = rx.recv().unwrap() {
            found += batch.len();
        }
        assert_eq!(found, 1, "the file is found once, not once per trip round the loop");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn two_names_for_one_file_are_not_duplicates() {
        use std::sync::atomic::AtomicBool;
        let dir = sandbox("hardlink");
        fs::write(dir.join("a.bin"), "the same bytes").unwrap();
        fs::hard_link(dir.join("a.bin"), dir.join("b.bin")).unwrap();
        let groups = crate::hashing::find_duplicates(std::slice::from_ref(&dir), &AtomicBool::new(false), &crate::hashing::Counter::default()).unwrap();
        assert!(groups.is_empty(), "{groups:?}");
        if cfg!(unix) {
            let usage = crate::diskuse::measure(&dir, &AtomicBool::new(false), &crate::diskuse::Counter::default()).unwrap();
            assert_eq!(usage.total, 14, "the space is counted once");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    /// What the watcher reports under a folder's real place is given back under the link it was
    /// opened through, as a Mac's /tmp and /var need; anything else is left as it is.
    #[cfg(unix)]
    #[test]
    fn changes_under_a_folders_real_place_are_given_back_through_its_link() {
        let dir = sandbox("aliases");
        fs::create_dir_all(dir.join("real/inside")).unwrap();
        std::os::unix::fs::symlink(dir.join("real"), dir.join("link")).unwrap();
        let link = dir.join("link");
        let aliases = LinkAliases::for_paths(std::slice::from_ref(&link));
        let real = fs::canonicalize(dir.join("real")).unwrap();
        assert_eq!(aliases.shown(real.join("inside/new.txt")), link.join("inside/new.txt"));
        assert_eq!(aliases.shown(real.clone()), link);
        let elsewhere = std::path::PathBuf::from("/somewhere/else.txt");
        assert_eq!(aliases.shown(elsewhere.clone()), elsewhere);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_hard_link_is_the_same_file_and_a_copy_is_not() {
        let dir = sandbox("identity");
        fs::write(dir.join("a"), "same").unwrap();
        fs::write(dir.join("copy"), "same").unwrap();
        fs::hard_link(dir.join("a"), dir.join("b")).unwrap();
        let id = |name: &str| identity(&dir.join(name), &fs::metadata(dir.join(name)).unwrap()).unwrap();
        assert_eq!(id("a"), id("b"));
        assert_ne!(id("a"), id("copy"));
        let _ = fs::remove_dir_all(&dir);
    }
}
