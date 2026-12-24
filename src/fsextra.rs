//! More disk work: folder sizes, drives, the trash, shortcuts and renaming many files at once.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;
#[cfg(not(target_os = "macos"))]
use std::time::{Duration, UNIX_EPOCH};

use eframe::egui;

use crate::fsops::{describe_error, CancelOnDrop, Entry, Kind, ListMsg, Place};

/// Listing these names shows drives and the trash rather than a real folder.
pub const COMPUTER: &str = "computer:";
pub const TRASH: &str = "trash:";

pub fn is_virtual(path: &Path) -> bool {
    path == Path::new(COMPUTER) || path == Path::new(TRASH) || crate::github::is_github(path) || crate::remote::is_remote(path) || crate::archive::inside(path)
}

/// Whether something deleted here can go to the Recycle Bin. On Windows only fixed drives have
/// one: a network share or a USB stick would have it deleted for good, without a word. Macs and
/// Linux keep a trash on each drive (or say they can't), so they're taken at their word.
pub fn has_recycle_bin(path: &Path) -> bool {
    if crate::remote::is_remote(path) {
        return false; // Servers have no trash.
    }
    #[cfg(windows)]
    {
        use windows::core::HSTRING;
        use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetVolumePathNameW};
        let text = path.to_string_lossy();
        // Documents, Desktop and the like keep a Recycle Bin even when they're redirected to a
        // network share, as companies often set them up.
        let lower = text.to_lowercase();
        let known = [dirs::document_dir(), dirs::desktop_dir(), dirs::picture_dir(), dirs::video_dir(), dirs::audio_dir(), dirs::download_dir()];
        if known.iter().flatten().any(|place| {
            let place = place.to_string_lossy().to_lowercase();
            lower == place || lower.starts_with(&format!("{place}\\"))
        }) {
            return true;
        }
        if text.starts_with(r"\\") && !text.starts_with(r"\\?\") {
            return false; // A share named directly.
        }
        let mut root = [0u16; 512];
        if unsafe { GetVolumePathNameW(&HSTRING::from(path.as_os_str()), &mut root) }.is_err() {
            return false;
        }
        const DRIVE_FIXED: u32 = 3;
        unsafe { GetDriveTypeW(windows::core::PCWSTR(root.as_ptr())) == DRIVE_FIXED }
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        true
    }
}

pub fn is_trash(path: &Path) -> bool {
    path == Path::new(TRASH)
}

pub fn is_computer(path: &Path) -> bool {
    path == Path::new(COMPUTER)
}

// ------------------------------------------------------------------------------------------------
// Folder sizes

/// A folder that took this long to add up isn't done again by itself when it changes.
pub const SLOW_SCAN_MS: u64 = 500;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct DirStats {
    pub size: u64,
    pub files: u64,
    pub folders: u64,
    /// Subfolders that couldn't be read, which makes the totals a lower bound.
    pub unreadable: u64,
    /// Of those, the ones the system refused access to, as the original tells them apart
    /// (`0x1401e8720`: error 5 sets a different flag from other errors).
    pub denied: u64,
    /// How long adding it up took.
    pub took_ms: u64,
}

impl DirStats {
    pub fn add(&mut self, other: &DirStats) {
        self.size += other.size;
        self.files += other.files;
        self.folders += other.folders;
        self.unreadable += other.unreadable;
        self.denied += other.denied;
        self.took_ms += other.took_ms;
    }

    pub fn is_slow(&self) -> bool {
        self.took_ms >= SLOW_SCAN_MS
    }

    pub fn time_text(&self) -> String {
        let time = if self.took_ms < 1000 { format!("{} ms", self.took_ms) } else { format!("{:.2} sec", self.took_ms as f64 / 1000.0) };
        if self.is_slow() {
            format!("{time} (won't update by itself)")
        } else {
            time
        }
    }
}

/// Adds up everything below a folder. Links aren't followed, so a loop can't trap it.
/// Folders handed to a thread at a time once a folder turns out to be big, as the original's
/// walker hands them out (`0x1401e8720`, 16 at a time).
pub const STATS_BATCH: usize = 16;

/// Reads one folder into `stats`, putting its subfolders on `pending`. A link, whether to a file
/// or a folder (symbolic link or junction), counts as one item and isn't followed, as in the
/// original (reparse tags `0xA000000C`, `0xA0000003` and `0x8000001B` are counted, not walked).
fn scan_one(dir: &Path, depth: usize, stats: &mut DirStats, seen: &Mutex<crate::fsguard::Seen>, pending: &mut Vec<(PathBuf, usize)>) {
    let read = match fs::read_dir(dir) {
        Ok(read) => read,
        Err(error) => {
            stats.unreadable += 1;
            stats.denied += u64::from(error.kind() == std::io::ErrorKind::PermissionDenied);
            return;
        }
    };
    for item in read.flatten() {
        let Ok(meta) = item.metadata() else { continue };
        if meta.file_type().is_symlink() {
            stats.files += 1;
        } else if meta.is_dir() {
            stats.folders += 1;
            if depth < crate::fsguard::MOST_DEPTH && seen.lock().unwrap().first_folder(&item.path(), &meta) {
                pending.push((item.path(), depth + 1));
            }
        } else if !crate::fsguard::may_have_other_names(&meta) || seen.lock().unwrap().first_time(&item.path(), &meta) {
            stats.files += 1;
            stats.size += meta.len();
        }
    }
}

/// Adds up everything below a folder. Small folders are read on this thread; once there are
/// more than `STATS_BATCH` folders waiting, the rest is shared between several threads.
pub fn scan_dir_stats(root: &Path, stop: &AtomicBool) -> DirStats {
    let started = std::time::Instant::now();
    let mut stats = DirStats::default();
    let seen = Mutex::new(crate::fsguard::Seen::default());
    let mut pending = vec![(root.to_path_buf(), 0)];
    while pending.len() <= STATS_BATCH {
        let Some((dir, depth)) = pending.pop() else { break };
        if stop.load(Ordering::Relaxed) {
            break;
        }
        scan_one(&dir, depth, &mut stats, &seen, &mut pending);
    }
    if !pending.is_empty() && !stop.load(Ordering::Relaxed) {
        let queue = Mutex::new((pending, 0usize));
        let more = std::sync::Condvar::new();
        let total = Mutex::new(DirStats::default());
        let workers = std::thread::available_parallelism().map_or(4, |count| count.get()).clamp(2, 8);
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| loop {
                    let batch: Vec<(PathBuf, usize)> = {
                        let mut state = queue.lock().unwrap();
                        loop {
                            if stop.load(Ordering::Relaxed) {
                                return;
                            }
                            if !state.0.is_empty() {
                                let take = state.0.len().min(STATS_BATCH);
                                let at = state.0.len() - take;
                                state.1 += 1;
                                break state.0.split_off(at);
                            }
                            if state.1 == 0 {
                                more.notify_all();
                                return;
                            }
                            state = more.wait_timeout(state, std::time::Duration::from_millis(50)).unwrap().0;
                        }
                    };
                    let (mut local, mut found) = (DirStats::default(), Vec::new());
                    for (dir, depth) in batch {
                        scan_one(&dir, depth, &mut local, &seen, &mut found);
                    }
                    total.lock().unwrap().add(&local);
                    let mut state = queue.lock().unwrap();
                    state.0.extend(found);
                    state.1 -= 1;
                    more.notify_all();
                });
            }
        });
        stats.add(&total.into_inner().unwrap());
    }
    stats.took_ms = started.elapsed().as_millis() as u64;
    stats
}

const MOST_CACHED_STATS: usize = 20_000;

fn stats_cache() -> &'static Mutex<HashMap<PathBuf, DirStats>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, DirStats>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

pub fn cached_stats(path: &Path) -> Option<DirStats> {
    stats_cache().lock().unwrap().get(path).copied()
}

pub fn forget_stats(paths: &[PathBuf]) {
    let mut cache = stats_cache().lock().unwrap();
    for path in paths {
        cache.remove(path);
    }
}

/// Works through the folders one at a time; dropping the guard stops it.
pub fn spawn_stats(dirs: Vec<PathBuf>, ctx: egui::Context) -> (Receiver<(PathBuf, DirStats)>, CancelOnDrop) {
    let (tx, rx) = std::sync::mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let stop = cancel.clone();
    std::thread::spawn(move || {
        for dir in dirs {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            let stats = scan_dir_stats(&dir, &stop);
            if stop.load(Ordering::Relaxed) {
                return;
            }
            let mut cache = stats_cache().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            // Sizes of folders looked at long ago are worked out again if wanted, rather than kept
            // for the whole session.
            if cache.len() >= MOST_CACHED_STATS {
                cache.clear();
            }
            cache.insert(dir.clone(), stats);
            drop(cache);
            if tx.send((dir, stats)).is_err() {
                return;
            }
            ctx.request_repaint();
        }
    });
    (rx, CancelOnDrop(cancel))
}

// ------------------------------------------------------------------------------------------------
// Drives

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriveInfo {
    pub file_system: String,
    pub total: u64,
    pub free: u64,
    pub removable: bool,
    /// Worth offering Eject for, which covers more than the system's idea of removable.
    pub ejectable: bool,
}

impl DriveInfo {
    pub fn percent_full(&self) -> u64 {
        (self.total.saturating_sub(self.free) * 100).checked_div(self.total).unwrap_or(0)
    }
}

/// How much room there is wherever `path` is kept, for places the list of drives leaves out, such
/// as a shared folder. `None` if it can't be read. A share that has gone away can take seconds to
/// say so, so call this on a background thread.
#[cfg(unix)]
pub fn space_of(path: &Path) -> Option<DriveInfo> {
    use std::os::unix::ffi::OsStrExt;
    let name = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stats: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statfs(name.as_ptr(), &mut stats) } != 0 {
        return None;
    }
    let block = stats.f_bsize as u64;
    let (total, free) = (stats.f_blocks as u64 * block, stats.f_bavail as u64 * block);
    #[cfg(target_os = "macos")]
    let file_system = unsafe { std::ffi::CStr::from_ptr(stats.f_fstypename.as_ptr()) }.to_string_lossy().to_uppercase();
    #[cfg(not(target_os = "macos"))]
    let file_system = String::new();
    // The Mac calls every kind of Windows share this.
    let file_system = if file_system == "SMBFS" { "SMB".to_owned() } else { file_system };
    (total > 0).then_some(DriveInfo { file_system, total, free: free.min(total), removable: false, ejectable: false })
}

#[cfg(windows)]
pub fn space_of(path: &Path) -> Option<DriveInfo> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetVolumeInformationW};
    // Both calls want the folder to end with a backslash.
    let mut name: Vec<u16> = path.as_os_str().encode_wide().collect();
    if name.last() != Some(&(b'\\' as u16)) {
        name.push(b'\\' as u16);
    }
    name.push(0);
    let (mut free, mut total) = (0u64, 0u64);
    unsafe { GetDiskFreeSpaceExW(PCWSTR(name.as_ptr()), Some(&mut free), Some(&mut total), None) }.ok()?;
    let mut kind = [0u16; 64];
    let named = unsafe { GetVolumeInformationW(PCWSTR(name.as_ptr()), None, None, None, None, Some(&mut kind)) }.is_ok();
    let length = kind.iter().position(|unit| *unit == 0).unwrap_or(0);
    let file_system = if named { String::from_utf16_lossy(&kind[..length]).to_uppercase() } else { String::new() };
    (total > 0).then_some(DriveInfo { file_system, total, free: free.min(total), removable: false, ejectable: false })
}

#[derive(Clone)]
pub struct Volume {
    pub place: Place,
    pub info: DriveInfo,
}

impl Volume {
    /// An SSD inside the computer, as far as the system says. These are searched unless others are chosen.
    pub fn is_ssd(&self) -> bool {
        !self.info.removable && !self.info.ejectable && disk_class(&self.place.path) == DiskClass::Other
    }

    pub fn kind_label(&self) -> &'static str {
        if self.info.removable || self.info.ejectable {
            return "removable";
        }
        match disk_class(&self.place.path) {
            DiskClass::Network => "network",
            DiskClass::HardDisk => "hard disk",
            DiskClass::Other => "SSD",
        }
    }
}

fn is_user_volume(mount: &Path) -> bool {
    if cfg!(target_os = "macos") {
        // A Mac mounts many system helpers; people only think of the main disk and /Volumes.
        return mount == Path::new("/") || mount.starts_with("/Volumes");
    }
    if cfg!(windows) {
        return true;
    }
    let text = mount.to_string_lossy();
    !["/proc", "/sys", "/dev", "/run", "/snap", "/boot"].iter().any(|skip| text.starts_with(skip))
}

fn is_network_system(system: &str) -> bool {
    ["nfs", "smb", "cifs", "afp", "webdav", "9p"].iter().any(|name| system.contains(name))
}

/// Finder offers Eject for anything in /Volumes, and external USB disks don't count as removable
/// on Windows, so the system's flag alone would miss them.
fn can_eject(mount: &Path, file_system: &str, removable: bool) -> bool {
    if is_network_system(&file_system.to_lowercase()) {
        return false;
    }
    if cfg!(debug_assertions) && std::env::var_os("WAYPOINT_FAKE_EJECT").is_some() {
        return true;
    }
    if cfg!(target_os = "macos") {
        return mount != Path::new("/") && mount.starts_with("/Volumes");
    }
    removable || crate::system::is_usb_drive(mount)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DiskClass {
    HardDisk,
    Network,
    Other,
}

/// What kind of disk a folder is on. The list of disks is read once and kept.
pub fn disk_class(path: &Path) -> DiskClass {
    static DISKS: std::sync::OnceLock<Vec<(PathBuf, DiskClass)>> = std::sync::OnceLock::new();
    let disks = DISKS.get_or_init(|| {
        let Ok(disks) = sysinfo::Disks::new_with_refreshed_list() else { return Vec::new() };
        disks.iter().map(|disk| {
            let system = disk.file_system().to_string_lossy().to_lowercase();
            let class = if is_network_system(&system) {
                DiskClass::Network
            } else if disk.kind() == sysinfo::DiskKind::HDD {
                DiskClass::HardDisk
            } else {
                DiskClass::Other
            };
            (disk.mount_point().to_path_buf(), class)
        }).collect()
    });
    if path.to_string_lossy().starts_with(r"\\") {
        return DiskClass::Network;
    }
    disks.iter().filter(|(mount, _)| path.starts_with(mount)).max_by_key(|(mount, _)| mount.as_os_str().len()).map_or(DiskClass::Other, |(_, class)| *class)
}

/// Whether a saved place can be opened, as the original sorts its Go-to entries
/// (`0x140002170`: 2 missing, 3 on a disconnected drive, 4 on a different drive with that letter).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PlaceState {
    Here,
    /// Its drive is there, but it isn't.
    Missing,
    /// Its drive (or network share) isn't connected.
    Offline,
}

/// The drive or share a path lives on: `C:\`, `\\server\share`, `/Volumes/USB`, or `/`.
pub fn root_of(path: &Path) -> PathBuf {
    let mut root = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::Prefix(_) | std::path::Component::RootDir => root.push(part),
            std::path::Component::Normal(name) if cfg!(target_os = "macos") && root == Path::new("/") && name == "Volumes" => root.push(name),
            std::path::Component::Normal(name) if cfg!(target_os = "macos") && root == Path::new("/Volumes") => {
                root.push(name);
                break;
            }
            _ => break,
        }
    }
    root
}

/// Asks the disk, so it can take seconds for a network share: call it off the UI thread.
pub fn place_state(path: &Path) -> PlaceState {
    if is_virtual(path) || fs::symlink_metadata(path).is_ok() {
        PlaceState::Here
    } else if fs::metadata(root_of(path)).is_ok() {
        PlaceState::Missing
    } else {
        PlaceState::Offline
    }
}

/// Room left on the drive holding `path`, if the system says.
pub fn free_space(path: &Path) -> Option<u64> {
    let disks = sysinfo::Disks::new_with_refreshed_list().ok()?;
    let full = std::path::absolute(path).ok()?;
    disks.iter().filter(|disk| full.starts_with(disk.mount_point())).max_by_key(|disk| disk.mount_point().as_os_str().len()).map(|disk| disk.available_space())
}

/// A cheap fingerprint of what's mounted, which changes when a drive comes or goes. It only lists
/// names (it never looks inside a drive), so a disconnected network share can't make it hang.
fn mount_signature() -> Vec<u8> {
    #[cfg(target_os = "macos")]
    {
        // Every drive a Mac mounts for people, USB sticks and SD cards included, shows up here.
        let mut names: Vec<std::ffi::OsString> = fs::read_dir("/Volumes").map(|dir| dir.flatten().map(|entry| entry.file_name()).collect()).unwrap_or_default();
        names.sort();
        names.iter().flat_map(|name| name.as_encoded_bytes().iter().copied().chain([0])).collect()
    }
    #[cfg(windows)]
    {
        // One bit per drive letter in use.
        unsafe { windows::Win32::Storage::FileSystem::GetLogicalDrives() }.to_le_bytes().to_vec()
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        fs::read("/proc/self/mounts").unwrap_or_default()
    }
}

/// Watches for drives being connected or removed, on a thread of its own, and sets `changed`
/// (waking the window) when they are. Checking takes microseconds, so it can look often.
pub fn watch_mounts(ctx: egui::Context, changed: Arc<AtomicBool>) {
    const EVERY: std::time::Duration = std::time::Duration::from_millis(1500);
    let spawned = std::thread::Builder::new().name("mount watch".into()).spawn(move || {
        let mut last = mount_signature();
        loop {
            std::thread::sleep(EVERY);
            let now = mount_signature();
            if now != last {
                last = now;
                changed.store(true, Ordering::Relaxed);
                ctx.request_repaint();
            }
        }
    });
    drop(spawned);
}

/// A disconnected network drive can hang for seconds, so call this on a background thread.
pub fn find_volumes() -> Vec<Volume> {
    let Ok(disks) = sysinfo::Disks::new_with_refreshed_list() else { return Vec::new() };
    let mut volumes: Vec<Volume> = Vec::new();
    for disk in disks.iter() {
        let mount = disk.mount_point().to_path_buf();
        if !is_user_volume(&mount) || volumes.iter().any(|v| v.place.path == mount) {
            continue;
        }
        let name = disk.name().to_string_lossy().into_owned();
        let label = if cfg!(windows) {
            let letter = mount.to_string_lossy().trim_end_matches('\\').to_owned();
            let shown = if name.is_empty() { "Local disk".to_owned() } else { name };
            format!("{shown} ({letter})")
        } else if mount == Path::new("/") {
            if cfg!(target_os = "macos") { "Macintosh HD".to_owned() } else { "Computer".to_owned() }
        } else if name.is_empty() {
            mount.file_name().map_or_else(|| mount.to_string_lossy().into_owned(), |n| n.to_string_lossy().into_owned())
        } else {
            name
        };
        let file_system = disk.file_system().to_string_lossy().to_uppercase();
        let ejectable = can_eject(&mount, &file_system, disk.is_removable());
        let info = DriveInfo { file_system, total: disk.total_space(), free: disk.available_space(), removable: disk.is_removable(), ejectable };
        volumes.push(Volume { place: Place { label, path: mount }, info });
    }
    volumes.sort_by(|a, b| a.place.path.cmp(&b.place.path));
    volumes
}

/// Handles the locations that aren't real folders. Returns false for ordinary folders.
pub(crate) fn list_virtual(dir: &Path, tx: &Sender<ListMsg>) -> bool {
    if crate::archive::list_place(dir, tx) {
        return true;
    }
    if crate::github::is_github(dir) {
        crate::github::list(dir, tx);
        return true;
    }
    if crate::remote::is_remote(dir) {
        crate::remote::list(dir, tx);
        return true;
    }
    if is_computer(dir) {
        let drives = find_volumes().into_iter().map(|volume| {
            let mut entry = Entry::virtual_item(volume.place.label, volume.place.path, true, Kind::Folder);
            entry.size = volume.info.total;
            entry.drive = Some(volume.info);
            entry
        });
        let _ = tx.send(ListMsg::Batch(drives.collect()));
        let _ = tx.send(ListMsg::Done(None));
        return true;
    }
    if is_trash(dir) {
        match list_trash() {
            Ok(entries) => {
                let _ = tx.send(ListMsg::Batch(entries));
                let _ = tx.send(ListMsg::Done(None));
            }
            Err(message) => {
                let _ = tx.send(ListMsg::Done(Some(message)));
            }
        }
        return true;
    }
    false
}

// ------------------------------------------------------------------------------------------------
// The trash

/// What's needed to restore or remove something in the trash.
#[cfg(not(target_os = "macos"))]
pub type TrashRef = trash::TrashItem;

/// A Mac offers no way to list the trash with original locations, so this is the file in ~/.Trash,
/// and where it came from is read from Finder's own notes (see `dsstore`).
#[cfg(target_os = "macos")]
pub type TrashRef = PathBuf;

#[cfg(not(target_os = "macos"))]
fn list_trash() -> Result<Vec<Entry>, String> {
    use trash::os_limited;
    let items = os_limited::list().map_err(|e| e.to_string())?;
    let mut entries = Vec::with_capacity(items.len());
    for item in items {
        let name = item.name.to_string_lossy().into_owned();
        let path = item.original_parent.join(&item.name);
        let lower = name.to_lowercase();
        let meta = os_limited::metadata(&item).ok();
        let is_dir = matches!(meta.as_ref().map(|m| &m.size), Some(trash::TrashItemSize::Entries(_)));
        let mut entry = Entry::virtual_item(name, path, false, crate::fsops::kind_of(&lower, is_dir));
        entry.is_dir = is_dir;
        entry.is_file = false; // It isn't at its old location, so nothing may try to open it there.
        if let Some(trash::TrashItemSize::Bytes(bytes)) = meta.map(|m| m.size) {
            entry.size = bytes;
        }
        entry.deleted = Some(UNIX_EPOCH + Duration::from_secs(item.time_deleted.max(0) as u64));
        entry.original = Some(item.original_parent.to_string_lossy().into_owned());
        entry.trash = Some(item);
        entries.push(entry);
    }
    Ok(entries)
}

/// Finder's Put Back notes for the home Trash: each item's folder from the top of the drive, and
/// its name there.
#[cfg(target_os = "macos")]
fn put_back_records() -> HashMap<String, (String, String)> {
    let Some(home) = dirs::home_dir() else { return HashMap::new() };
    fs::read(home.join(".Trash/.DS_Store")).ok().and_then(|data| crate::dsstore::put_back_records(&data).ok()).unwrap_or_default()
}

#[cfg(target_os = "macos")]
fn list_trash() -> Result<Vec<Entry>, String> {
    let records = put_back_records();
    let dir = dirs::home_dir().ok_or("Can't find your home folder.")?.join(".Trash");
    let read = fs::read_dir(&dir).map_err(|e| {
        format!("{} A Mac asks you to allow Full Disk Access for this.", describe_error(&e))
    })?;
    let mut entries = Vec::new();
    for item in read.flatten() {
        let Ok(meta) = item.metadata() else { continue };
        let name = item.file_name().to_string_lossy().into_owned();
        if name == ".DS_Store" {
            continue;
        }
        let original = records.get(&name).map(|(folder, _)| crate::dsstore::original_path(folder, "").to_string_lossy().trim_end_matches('/').to_owned());
        let mut entry = Entry::build(name, item.path(), &meta);
        entry.trash = Some(item.path());
        entry.original = original;
        entries.push(entry);
    }
    Ok(entries)
}

#[cfg(not(target_os = "macos"))]
pub fn restore_items(items: Vec<TrashRef>) -> Result<(), String> {
    trash::os_limited::restore_all(items).map_err(|e| e.to_string())
}

/// Puts items back where Finder noted they came from. Nothing is ever put over something that's
/// there now, and items Finder has no note for are left in the Trash.
#[cfg(target_os = "macos")]
pub fn restore_items(items: Vec<TrashRef>) -> Result<(), String> {
    let records = put_back_records();
    let mut problems = Vec::new();
    let total = items.len();
    for path in items {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let Some((folder, original)) = records.get(&name) else {
            problems.push(format!("{name}: Finder didn't note where it came from, so use Show in Finder, then Put Back"));
            continue;
        };
        let target = crate::dsstore::original_path(folder, original);
        if fs::symlink_metadata(&target).is_ok() {
            problems.push(format!("{name}: something is already at {}", target.display()));
            continue;
        }
        let moved = target.parent().map_or(Ok(()), fs::create_dir_all).and_then(|()| fs::rename(&path, &target));
        if let Err(error) = moved {
            problems.push(format!("{name}: {}", describe_error(&error)));
        }
    }
    match problems.len() {
        0 => Ok(()),
        count if count == total => Err(problems.join(". ")),
        _ => Err(format!("The others were put back. {}", problems.join(". "))),
    }
}

#[cfg(not(target_os = "macos"))]
pub fn purge_items(items: Vec<TrashRef>) -> Result<(), String> {
    trash::os_limited::purge_all(items).map_err(|e| e.to_string())
}

#[cfg(target_os = "macos")]
pub fn purge_items(items: Vec<TrashRef>) -> Result<(), String> {
    for path in items {
        let result = if path.is_dir() { fs::remove_dir_all(&path) } else { fs::remove_file(&path) };
        result.map_err(|e| describe_error(&e))?;
    }
    Ok(())
}

/// Everything in the trash, for emptying or restoring it all.
pub fn all_trash_items() -> Result<Vec<TrashRef>, String> {
    Ok(list_trash()?.into_iter().filter_map(|entry| entry.trash).collect())
}

// ------------------------------------------------------------------------------------------------
// Shortcuts and new files

#[cfg(unix)]
pub fn make_link(source: &Path, target: &Path) -> Result<(), String> {
    std::os::unix::fs::symlink(source, target).map_err(|e| describe_error(&e))
}

#[cfg(windows)]
pub fn make_link(source: &Path, target: &Path) -> Result<(), String> {
    let result = if source.is_dir() {
        std::os::windows::fs::symlink_dir(source, target)
    } else {
        std::os::windows::fs::symlink_file(source, target)
    };
    result.map_err(|e| {
        if e.raw_os_error() == Some(1314) {
            "Windows only allows this with Developer Mode on or as an administrator.".to_owned()
        } else {
            describe_error(&e)
        }
    })
}

pub fn new_file_path(dir: &Path) -> PathBuf {
    let first = dir.join("New file.txt");
    if fs::symlink_metadata(&first).is_err() {
        return first;
    }
    (2u32..)
        .map(|n| dir.join(format!("New file {n}.txt")))
        .find(|p| fs::symlink_metadata(p).is_err())
        .expect("a free name always exists")
}

/// Fails rather than replacing anything already there.
pub fn create_empty_file(path: &Path) -> Result<(), String> {
    fs::OpenOptions::new().write(true).create_new(true).open(path).map(|_| ()).map_err(|e| describe_error(&e))
}

/// Puts quotes around a path only if it needs them to be used as one word.
pub fn quote_if_needed(path: &str) -> String {
    if path.contains(char::is_whitespace) {
        format!("\"{path}\"")
    } else {
        path.to_owned()
    }
}

/// The ways a path can be copied as text.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PathFormat {
    Plain,
    Quoted,
    /// A `file://` address, with anything unusual written as %XX.
    Url,
    /// `[name](file:///...)`.
    Markdown,
    /// With / between folders, even on Windows.
    ForwardSlashes,
}

/// A path written out in one of the forms people paste elsewhere.
pub fn path_as(path: &Path, format: PathFormat) -> String {
    let text = path.to_string_lossy();
    let text = text.strip_prefix(r"\\?\UNC\").map(|rest| format!(r"\\{rest}")).unwrap_or_else(|| text.trim_start_matches(r"\\?\").to_owned());
    match format {
        PathFormat::Plain => text,
        PathFormat::Quoted => format!("\"{text}\""),
        PathFormat::ForwardSlashes => text.replace('\\', "/"),
        PathFormat::Url => file_url(&text),
        PathFormat::Markdown => {
            let name = path.file_name().map_or_else(|| text.clone(), |name| name.to_string_lossy().into_owned());
            let name = name.replace('\\', "\\\\").replace('[', "\\[").replace(']', "\\]");
            format!("[{name}]({})", file_url(&text))
        }
    }
}

/// `C:\My files\a.txt` becomes `file:///C:/My%20files/a.txt`; `\\server\share` becomes `file://server/share`.
fn file_url(text: &str) -> String {
    let slashed = text.replace('\\', "/");
    let (prefix, rest) = if let Some(share) = slashed.strip_prefix("//") {
        ("file://", share.to_owned())
    } else if slashed.starts_with('/') {
        ("file://", slashed)
    } else {
        ("file:///", slashed)
    };
    let mut out = String::from(prefix);
    for byte in rest.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/:".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

// ------------------------------------------------------------------------------------------------
// Renaming many files at once

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LetterCase {
    Keep,
    Upper,
    Lower,
}

pub struct RenameSource {
    pub path: PathBuf,
    pub created: Option<SystemTime>,
    pub modified: Option<SystemTime>,
}

fn date_text(time: Option<SystemTime>) -> String {
    let Some(time) = time else { return String::new() };
    let date: chrono::DateTime<chrono::Local> = time.into();
    date.format("%Y-%m-%d").to_string()
}

/// Fills in a pattern such as `Holiday {n}{ext}` for one file. `{n}` counts up from `start` and is
/// padded to `width` digits, `{n:3}` pads it to three digits, and `{name}`, `{ext}`, `{date}`, `{created}` and `{modified}`
/// stand for the old name, its extension and three dates.
pub fn apply_pattern(pattern: &str, source: &RenameSource, number: u64, width: usize, case: LetterCase) -> String {
    let stem = source.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = source.path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let mut out = String::new();
    let mut rest = pattern;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            out.push_str(&rest[open..]);
            rest = "";
            break;
        };
        let token = &after[..close];
        match token {
            "name" => out.push_str(&stem),
            "ext" => out.push_str(&ext),
            "n" => out.push_str(&format!("{number:0width$}")),
            "date" => out.push_str(&date_text(Some(SystemTime::now()))),
            "created" => out.push_str(&date_text(source.created)),
            "modified" => out.push_str(&date_text(source.modified)),
            other => match other.strip_prefix("n:").and_then(|w| w.parse::<usize>().ok()) {
                Some(width) => out.push_str(&format!("{number:0width$}")),
                None => out.push_str(&rest[open..=open + 1 + close]),
            },
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    match case {
        LetterCase::Keep => out,
        LetterCase::Upper => out.to_uppercase(),
        LetterCase::Lower => out.to_lowercase(),
    }
}

/// Works out every new name, and why the plan can't go ahead if it can't.
pub fn plan_batch(sources: &[RenameSource], pattern: &str, start: u64, case: LetterCase) -> Result<Vec<(PathBuf, String)>, String> {
    // Numbers are as wide as the count of files, so they sort properly: 01 to 12.
    let width = sources.len().to_string().len();
    let plan: Vec<(PathBuf, String)> = sources
        .iter()
        .enumerate()
        .map(|(index, source)| (source.path.clone(), apply_pattern(pattern, source, start + index as u64, width, case)))
        .collect();
    check_plan(&plan)?;
    Ok(plan)
}

/// Why these renames can't go ahead, if they can't.
pub fn check_plan(plan: &[(PathBuf, String)]) -> Result<(), String> {
    let moving: HashSet<PathBuf> = plan.iter().map(|(path, _)| comparable(path)).collect();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    for (path, name) in plan {
        if let Some(reason) = crate::fsops::invalid_name_reason(name) {
            return Err(reason.to_owned());
        }
        // Renaming a folder would lose track of anything inside it.
        if path.ancestors().skip(1).any(|parent| moving.contains(&comparable(parent))) {
            return Err("A folder and something inside it can't be renamed together.".to_owned());
        }
        let parent = path.parent().ok_or("This can't be renamed.")?;
        let target = parent.join(name);
        let key = comparable(&target);
        if !seen.insert(key.clone()) {
            return Err(format!("Two files would both be called \"{name}\". Try adding a number."));
        }
        if !moving.contains(&key) && fs::symlink_metadata(&target).is_ok() {
            return Err(format!("\"{name}\" already exists."));
        }
    }
    Ok(())
}

/// Case-insensitive disks treat `A.txt` and `a.txt` as the same file.
fn comparable(path: &Path) -> PathBuf {
    if cfg!(any(windows, target_os = "macos")) {
        PathBuf::from(path.to_string_lossy().to_lowercase())
    } else {
        path.to_path_buf()
    }
}

/// Renames in two steps through temporary names, so that swapping `a` and `b` works. Each step is
/// a move that the disk itself refuses if the name is taken, so nothing is ever replaced, even on a
/// disk that ignores case where the plan's own check couldn't tell (a USB stick on Linux, say).
/// If a step fails, everything already renamed goes back. The temporary names keep the original
/// name and are Waypoint's own leftover names, so a rename cut off by a crash can be found and put
/// back with "Clean up unfinished copies".
pub fn run_batch(plan: &[(PathBuf, String)]) -> Result<usize, String> {
    use crate::fsguard::place_new;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64 % 1_000_000_000_000) ^ u64::from(std::process::id());
    let mut staged: Vec<(PathBuf, PathBuf)> = Vec::with_capacity(plan.len());
    // Puts things back; says which couldn't be, so nothing is lost without a word.
    let put_back = |moves: &[(PathBuf, PathBuf)], why: String| -> String {
        let stuck: Vec<String> = moves.iter().rev().filter(|(back, now)| place_new(now, back).is_err()).map(|(_, now)| now.display().to_string()).collect();
        if stuck.is_empty() {
            why
        } else {
            format!("{why} Some couldn't be given their old names back and are still called: {}", stuck.join(", "))
        }
    };
    for (index, (from, _)) in plan.iter().enumerate() {
        let parent = from.parent().ok_or("This can't be renamed.")?;
        let name = from.file_name().unwrap_or_default().to_string_lossy();
        // A long name is shortened in the temporary one, which mustn't go past the disk's limit.
        let mut cut = name.len().min(100);
        while !name.is_char_boundary(cut) {
            cut -= 1;
        }
        let temporary = parent.join(format!(".{}.{}.waypoint-renaming", &name[..cut], stamp.wrapping_add(index as u64)));
        if let Err(error) = place_new(from, &temporary) {
            return Err(put_back(&staged, describe_error(&error)));
        }
        staged.push((from.clone(), temporary));
    }
    let mut placed: Vec<(PathBuf, PathBuf)> = Vec::with_capacity(plan.len());
    for ((from, name), (_, temporary)) in plan.iter().zip(&staged) {
        let target = from.parent().unwrap_or(Path::new("")).join(name);
        if let Err(error) = place_new(temporary, &target) {
            let why = if error.kind() == std::io::ErrorKind::AlreadyExists { format!("\"{name}\" already exists.") } else { describe_error(&error) };
            let why = put_back(&placed, why);
            return Err(put_back(&staged, why));
        }
        placed.push((temporary.clone(), target));
    }
    Ok(plan.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Connecting a drive changes what the mount watcher sees, and the new drive is then listed
    /// (it used to need a restart). A disk image mounts in /Volumes just as a USB stick does.
    /// Mounts something, so it only runs when asked: `cargo test -- --ignored drive_plugged_in`.
    /// Some Macs won't let a test make a disk image; make one first and name it in
    /// WAYPOINT_TEST_IMAGE (`hdiutil create -size 4m -fs ExFAT -volname WaypointTestStick stick.dmg`).
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn drive_plugged_in_is_noticed() {
        use std::process::Command;
        let dir = PathBuf::from(format!("/private/tmp/waypoint-mount-test-{}", std::process::id()));
        let image = match std::env::var_os("WAYPOINT_TEST_IMAGE") {
            Some(image) => PathBuf::from(image),
            None => {
                let _ = fs::create_dir_all(&dir);
                let image = dir.join("stick.dmg");
                let made = Command::new("hdiutil").args(["create", "-size", "4m", "-fs", "ExFAT", "-volname", "WaypointTestStick", "-ov"]).arg(&image).output().unwrap();
                assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
                image
            }
        };
        let before = mount_signature();
        let attached = Command::new("hdiutil").args(["attach", "-nobrowse"]).arg(&image).output().unwrap();
        assert!(attached.status.success(), "{}", String::from_utf8_lossy(&attached.stderr));
        let after = mount_signature();
        let listed = find_volumes().iter().any(|v| v.place.path == Path::new("/Volumes/WaypointTestStick"));
        let _ = Command::new("hdiutil").args(["detach", "/Volumes/WaypointTestStick"]).output();
        let _ = fs::remove_dir_all(&dir);
        assert_ne!(before, after, "the watcher didn't see the drive arrive");
        assert!(listed, "the new drive wasn't listed");
        assert_eq!(mount_signature(), before, "the watcher didn't see the drive leave");
    }

    /// The system drive has a Recycle Bin; a share named directly doesn't (Windows would delete
    /// there for good).
    #[test]
    fn only_fixed_drives_have_a_recycle_bin() {
        assert!(has_recycle_bin(&std::env::temp_dir()));
        if cfg!(windows) {
            assert!(!has_recycle_bin(Path::new(r"\\some-server\share\file.txt")));
        }
    }

    #[test]
    fn paths_copy_in_every_form() {
        let path = if cfg!(windows) { PathBuf::from(r"C:\My files\a (1).txt") } else { PathBuf::from("/My files/a (1).txt") };
        let start = if cfg!(windows) { "C:\\My files\\a (1).txt" } else { "/My files/a (1).txt" };
        assert_eq!(path_as(&path, PathFormat::Plain), start);
        assert_eq!(path_as(&path, PathFormat::Quoted), format!("\"{start}\""));
        let url = if cfg!(windows) { "file:///C:/My%20files/a%20%281%29.txt" } else { "file:///My%20files/a%20%281%29.txt" };
        assert_eq!(path_as(&path, PathFormat::Url), url);
        assert_eq!(path_as(&path, PathFormat::Markdown), format!("[a (1).txt]({url})"));
        assert_eq!(path_as(&path, PathFormat::ForwardSlashes), start.replace('\\', "/"));
        assert_eq!(file_url(r"\\server\share\b.txt"), "file://server/share/b.txt");
        assert_eq!(path_as(Path::new(r"\\?\C:\x"), PathFormat::Plain), r"C:\x");
        assert_eq!(file_url("C:/caf\u{e9}"), "file:///C:/caf%C3%A9");
        assert_eq!(path_as(Path::new("/a/[b].md"), PathFormat::Markdown), "[\\[b\\].md](file:///a/%5Bb%5D.md)");
    }

    #[test]
    fn time_taken_reads_as_the_original_writes_it() {
        let took = |took_ms| DirStats { took_ms, ..DirStats::default() };
        assert_eq!(took(499).time_text(), "499 ms");
        assert!(!took(499).is_slow());
        assert_eq!(took(500).time_text(), "500 ms (won't update by itself)");
        assert!(took(500).is_slow());
        assert_eq!(took(1500).time_text(), "1.50 sec (won't update by itself)");
    }

    fn sandbox(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("waypoint-extra-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn source(path: PathBuf) -> RenameSource {
        RenameSource { path, created: None, modified: None }
    }

    #[test]
    fn folder_stats_add_up_everything_below() {
        let dir = sandbox("stats");
        fs::create_dir_all(dir.join("a/b")).unwrap();
        fs::write(dir.join("one.txt"), "12345").unwrap();
        fs::write(dir.join("a/b/two.txt"), "123").unwrap();
        let stats = scan_dir_stats(&dir, &AtomicBool::new(false));
        assert_eq!(stats, DirStats { size: 8, files: 2, folders: 2, unreadable: 0, denied: 0, took_ms: stats.took_ms });
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn saved_places_are_told_apart_as_missing_or_offline() {
        let dir = sandbox("places");
        assert_eq!(place_state(&dir), PlaceState::Here);
        assert_eq!(place_state(&dir.join("gone")), PlaceState::Missing);
        if cfg!(windows) {
            let free_letter = (b'D'..=b'Z').map(|letter| format!("{}:\\", letter as char)).find(|root| fs::metadata(root).is_err());
            if let Some(root) = free_letter {
                assert_eq!(place_state(&Path::new(&root).join("Photos")), PlaceState::Offline);
            }
            assert_eq!(root_of(Path::new(r"\\server\share\docs\a.txt")), Path::new(r"\\server\share\"));
        }
        if cfg!(target_os = "macos") {
            assert_eq!(root_of(Path::new("/Volumes/USB/Photos")), Path::new("/Volumes/USB"));
            assert_eq!(place_state(Path::new("/Volumes/No Such Drive Here/x")), PlaceState::Offline);
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_big_folder_shared_between_threads_adds_up_the_same() {
        let root = std::env::temp_dir().join(format!("waypoint-wide-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        // More folders than one batch, some nested, so the shared walk is used.
        for outer in 0..40 {
            for inner in 0..3 {
                let dir = root.join(format!("f{outer}")).join(format!("g{inner}"));
                fs::create_dir_all(&dir).unwrap();
                fs::write(dir.join("a.bin"), vec![1u8; outer + inner]).unwrap();
            }
        }
        let stats = scan_dir_stats(&root, &AtomicBool::new(false));
        let size: u64 = (0..40).flat_map(|outer| (0..3).map(move |inner| (outer + inner) as u64)).sum();
        assert_eq!((stats.files, stats.folders, stats.size, stats.unreadable), (120, 160, size, 0));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_stopped_scan_ends_straight_away() {
        let dir = sandbox("stats-stop");
        fs::write(dir.join("one.txt"), "12345").unwrap();
        let stats = scan_dir_stats(&dir, &AtomicBool::new(true));
        assert_eq!(stats.files, 0);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn patterns_fill_in_names_numbers_and_case() {
        let file = source(PathBuf::from("/x/Photo One.JPG"));
        assert_eq!(apply_pattern("{name}{ext}", &file, 1, 1, LetterCase::Keep), "Photo One.JPG");
        assert_eq!(apply_pattern("Trip {n:3}{ext}", &file, 7, 1, LetterCase::Keep), "Trip 007.JPG");
        assert_eq!(apply_pattern("{n}-{name}", &file, 12, 1, LetterCase::Lower), "12-photo one");
        assert_eq!(apply_pattern("{n}", &file, 7, 3, LetterCase::Keep), "007");
        assert_eq!(apply_pattern("{name}", &file, 1, 1, LetterCase::Upper), "PHOTO ONE");
        assert_eq!(apply_pattern("keep {unknown} {open", &file, 1, 1, LetterCase::Keep), "keep {unknown} {open");
    }

    #[test]
    fn a_batch_plan_refuses_clashes() {
        let dir = sandbox("plan");
        let a = dir.join("a.txt");
        let b = dir.join("b.txt");
        fs::write(&a, "a").unwrap();
        fs::write(&b, "b").unwrap();
        fs::write(dir.join("taken.txt"), "keep").unwrap();
        let sources = vec![source(a), source(b)];

        assert!(plan_batch(&sources, "same.txt", 1, LetterCase::Keep).is_err());
        assert!(plan_batch(&sources, "bad/{n}", 1, LetterCase::Keep).is_err());
        assert!(plan_batch(&sources[..1], "taken.txt", 1, LetterCase::Keep).is_err());
        assert_eq!(plan_batch(&sources, "new {n}{ext}", 5, LetterCase::Keep).unwrap()[1].1, "new 6.txt");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_batch_can_swap_two_names() {
        let dir = sandbox("swap");
        let a = dir.join("a.txt");
        let b = dir.join("b.txt");
        fs::write(&a, "was a").unwrap();
        fs::write(&b, "was b").unwrap();
        let plan = vec![(a.clone(), "b.txt".to_owned()), (b.clone(), "a.txt".to_owned())];
        assert_eq!(run_batch(&plan).unwrap(), 2);
        assert_eq!(fs::read_to_string(&a).unwrap(), "was b");
        assert_eq!(fs::read_to_string(&b).unwrap(), "was a");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_failed_batch_puts_everything_back() {
        let dir = sandbox("undo");
        let a = dir.join("a.txt");
        fs::write(&a, "a").unwrap();
        let missing = dir.join("missing.txt");
        let plan = vec![(a.clone(), "c.txt".to_owned()), (missing, "d.txt".to_owned())];
        assert!(run_batch(&plan).is_err());
        assert_eq!(fs::read_to_string(&a).unwrap(), "a");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A file that appears under one of the new names after the plan was checked is never
    /// replaced: the batch stops and everything goes back.
    #[test]
    fn a_batch_never_replaces_what_appeared_meanwhile() {
        let dir = sandbox("appeared");
        let a = dir.join("a.txt");
        let b = dir.join("b.txt");
        fs::write(&a, "a").unwrap();
        fs::write(&b, "b").unwrap();
        fs::write(dir.join("y.txt"), "someone else's").unwrap();
        let plan = vec![(a.clone(), "x.txt".to_owned()), (b.clone(), "y.txt".to_owned())];
        let why = run_batch(&plan).unwrap_err();
        assert!(why.contains("y.txt"), "{why}");
        assert_eq!(fs::read_to_string(dir.join("y.txt")).unwrap(), "someone else's");
        assert_eq!((fs::read_to_string(&a).unwrap(), fs::read_to_string(&b).unwrap()), ("a".into(), "b".into()));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 3, "no temporary names are left");
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A name near the disk's length limit still renames: the temporary name doesn't grow past it.
    #[test]
    fn long_names_rename_too() {
        let dir = sandbox("long");
        let long = format!("{}.txt", "a".repeat(240));
        fs::write(dir.join(&long), "x").unwrap();
        let plan = vec![(dir.join(&long), format!("{}.txt", "b".repeat(240)))];
        assert_eq!(run_batch(&plan).unwrap(), 1);
        assert!(dir.join(&plan[0].1).exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    /// The temporary names of a rename cut off by a crash are found by the leftover clean-up and
    /// give back the original name.
    #[test]
    fn a_cut_off_rename_leaves_findable_names() {
        let name = ".report.pdf.123456789.waypoint-renaming";
        assert!(crate::fsops::is_leftover_name(name));
        assert_eq!(crate::fsops::leftover_original_name(name), "report.pdf");
    }

    #[test]
    fn new_files_never_replace_anything() {
        let dir = sandbox("newfile");
        let first = new_file_path(&dir);
        create_empty_file(&first).unwrap();
        assert!(create_empty_file(&first).is_err());
        let second = new_file_path(&dir);
        assert_ne!(first, second);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn paths_are_quoted_only_when_needed() {
        assert_eq!(quote_if_needed("C:\\a\\b"), "C:\\a\\b");
        assert_eq!(quote_if_needed("/a b/c"), "\"/a b/c\"");
    }

    #[test]
    fn room_is_read_for_a_real_folder_and_not_for_one_that_is_not_there() {
        let here = space_of(&std::env::temp_dir()).expect("the temporary folder is on a drive");
        assert!(here.total > 0 && here.free <= here.total);
        assert!(here.percent_full() <= 100);
        assert!(space_of(Path::new("/no/such/place/at/all")).is_none());
    }

    #[test]
    fn drive_fullness_handles_an_empty_total() {
        let drive = |total, free| DriveInfo { file_system: String::new(), total, free, removable: false, ejectable: false };
        assert_eq!(drive(0, 0).percent_full(), 0);
        assert_eq!(drive(200, 50).percent_full(), 75);
    }
}
