//! Everything that touches the disk. No UI code lives here.

use std::cmp::Ordering;
use std::collections::VecDeque;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering as AtomicOrdering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use eframe::egui;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Folder,
    Image,
    Video,
    Audio,
    Archive,
    Document,
    Code,
    App,
    Other,
}

pub struct Entry {
    pub name: String,
    pub lower: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_file: bool,
    pub is_link: bool,
    pub hidden: bool,
    pub system: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub created: Option<SystemTime>,
    pub accessed: Option<SystemTime>,
    pub kind: Kind,
    /// Folder relative to the search root; only set for deep search results.
    pub location: Option<String>,
    pub selected: bool,
    /// How far below the listed folder this item sits in the tree view.
    pub depth: u16,
    /// Recently opened; can be highlighted and sorted to the top.
    pub recent: bool,
    pub stats: Option<crate::fsextra::DirStats>,
    pub drive: Option<crate::fsextra::DriveInfo>,
    pub trash: Option<crate::fsextra::TrashRef>,
    pub deleted: Option<SystemTime>,
    pub original: Option<String>,
}

impl Entry {
    /// An item that isn't a plain file on disk, such as a drive or something in the trash.
    pub fn virtual_item(name: String, path: PathBuf, is_dir: bool, kind: Kind) -> Entry {
        Entry {
            lower: name.to_lowercase(),
            name,
            path,
            is_dir,
            is_file: !is_dir,
            is_link: false,
            hidden: false,
            system: false,
            size: 0,
            modified: None,
            created: None,
            accessed: None,
            kind,
            location: None,
            selected: false,
            depth: 0,
            recent: false,
            stats: None,
            drive: None,
            trash: None,
            deleted: None,
            original: None,
        }
    }

    /// A folder's size is the total of what's inside it, once that's known.
    pub fn effective_size(&self) -> u64 {
        match (&self.stats, &self.drive) {
            (_, Some(drive)) => drive.total,
            (Some(stats), _) => stats.size,
            _ => self.size,
        }
    }

    pub fn item_count(&self) -> u64 {
        self.stats.as_ref().map_or(0, |s| s.files + s.folders)
    }

    pub fn is_pdf(&self) -> bool {
        self.extension() == "pdf"
    }

    pub fn extension(&self) -> &str {
        if self.is_dir {
            ""
        } else {
            extension_of(&self.lower).unwrap_or("")
        }
    }

    /// The name to show, without its extension if the person has hidden extensions.
    pub fn shown_name(&self, show_extension: bool) -> &str {
        if show_extension || self.is_dir {
            return &self.name;
        }
        match self.name.rsplit_once('.') {
            Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => stem,
            _ => &self.name,
        }
    }

    pub(crate) fn build(name: String, path: PathBuf, link_meta: &fs::Metadata) -> Entry {
        let is_link = link_meta.file_type().is_symlink();
        // A link takes on the type of what it points to, so links to folders open as folders.
        let target = if is_link { fs::metadata(&path).ok() } else { None };
        let meta = target.as_ref().unwrap_or(link_meta);
        let is_dir = meta.is_dir();
        let lower = name.to_lowercase();
        let kind = kind_of(&lower, is_dir);
        Entry {
            hidden: is_hidden(&name, link_meta),
            system: is_system(link_meta),
            size: if is_dir { 0 } else { meta.len() },
            modified: meta.modified().ok(),
            created: meta.created().ok(),
            accessed: meta.accessed().ok(),
            is_file: meta.is_file(),
            is_dir,
            is_link,
            kind,
            lower,
            name,
            path,
            location: None,
            selected: false,
            depth: 0,
            recent: false,
            stats: None,
            drive: None,
            trash: None,
            deleted: None,
            original: None,
        }
    }

    pub fn kind_label(&self) -> String {
        match self.kind {
            Kind::Folder => {
                if is_package(&self.path) {
                    "Application".into()
                } else {
                    "Folder".into()
                }
            }
            _ => match extension_of(&self.name) {
                Some(ext) => format!("{} file", ext.to_uppercase()),
                None => "File".into(),
            },
        }
    }
}

/// The text after the last dot, as long as the dot isn't the first character and only ASCII
/// letters and digits follow it.
pub(crate) fn extension_of(name: &str) -> Option<&str> {
    let (stem, ext) = name.rsplit_once('.')?;
    (!stem.is_empty() && !ext.is_empty() && ext.bytes().all(|b| b.is_ascii_alphanumeric())).then_some(ext)
}

pub(crate) fn kind_of(lower: &str, is_dir: bool) -> Kind {
    if is_dir {
        return Kind::Folder;
    }
    let Some(ext) = extension_of(lower) else {
        return Kind::Other;
    };
    match ext {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "tif" | "tiff" | "heic" | "heif" | "avif" | "ico" => Kind::Image,
        // What cameras save before making a JPEG of it.
        "dng" | "cr2" | "cr3" | "nef" | "arw" | "raf" | "orf" | "rw2" | "pef" | "srw" => Kind::Image,
        "mp4" | "mov" | "mkv" | "avi" | "webm" | "m4v" | "wmv" => Kind::Video,
        "mp3" | "wav" | "flac" | "aac" | "ogg" | "m4a" | "wma" | "aiff" => Kind::Audio,
        "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" | "dmg" | "iso" => Kind::Archive,
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "md" | "rtf" | "odt" | "csv" | "pages"
        | "numbers" | "key" => Kind::Document,
        "rs" | "c" | "h" | "cpp" | "hpp" | "cs" | "js" | "ts" | "jsx" | "tsx" | "py" | "go" | "java" | "rb" | "php"
        | "swift" | "kt" | "sh" | "ps1" | "html" | "css" | "json" | "toml" | "yaml" | "yml" | "xml" | "sql" | "lua" => {
            Kind::Code
        }
        "exe" | "msi" | "app" | "pkg" | "bat" | "cmd" | "deb" | "rpm" | "appimage" => Kind::App,
        _ => Kind::Other,
    }
}

/// True for Mac bundles such as `Safari.app`, which are folders on disk but open as one thing.
pub fn is_package(path: &Path) -> bool {
    cfg!(target_os = "macos")
        && path
            .extension()
            .and_then(OsStr::to_str)
            .is_some_and(|e| e.eq_ignore_ascii_case("app"))
}

#[cfg(windows)]
pub(crate) fn is_hidden(_name: &str, meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    meta.file_attributes() & 0x2 != 0
}

#[cfg(target_os = "macos")]
pub(crate) fn is_hidden(name: &str, meta: &fs::Metadata) -> bool {
    use std::os::macos::fs::MetadataExt;
    const UF_HIDDEN: u32 = 0x8000;
    name.starts_with('.') || meta.st_flags() & UF_HIDDEN != 0
}

#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) fn is_hidden(name: &str, _meta: &fs::Metadata) -> bool {
    name.starts_with('.')
}

#[cfg(windows)]
pub(crate) fn is_system(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    meta.file_attributes() & 0x4 != 0
}

#[cfg(not(windows))]
pub(crate) fn is_system(_meta: &fs::Metadata) -> bool {
    false
}

// ------------------------------------------------------------------------------------------------
// Listing

pub enum ListMsg {
    Batch(Vec<Entry>),
    /// Something to say about the results that isn't a problem, such as how many there were.
    Note(String),
    Done(Option<String>),
}

/// The next message from a listing, if one is waiting. A reader that went away without saying
/// it was done (it failed on something it couldn't handle) is reported as done with a problem,
/// so the folder never shows "loading" for ever.
pub fn next_message(rx: &Receiver<ListMsg>) -> Option<ListMsg> {
    match rx.try_recv() {
        Ok(message) => Some(message),
        Err(std::sync::mpsc::TryRecvError::Empty) => None,
        Err(std::sync::mpsc::TryRecvError::Disconnected) => Some(ListMsg::Done(Some("Reading this stopped unexpectedly. Try opening it again.".into()))),
    }
}

/// Reads a folder on its own thread, sending results in small batches so the first
/// rows appear immediately. The thread stops once the receiver is dropped.
pub fn spawn_list(dir: PathBuf, ctx: egui::Context) -> Receiver<ListMsg> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        if crate::fsextra::list_virtual(&dir, &tx) {
            ctx.request_repaint();
            return;
        }
        let read = match fs::read_dir(&dir) {
            Ok(read) => read,
            Err(err) => {
                let _ = tx.send(ListMsg::Done(Some(describe_error(&err))));
                ctx.request_repaint();
                return;
            }
        };
        let mut batch = Vec::with_capacity(512);
        let mut last_send = Instant::now();
        for item in read.flatten() {
            let Ok(meta) = item.metadata() else { continue };
            let name = item.file_name().to_string_lossy().into_owned();
            batch.push(Entry::build(name, item.path(), &meta));
            if batch.len() >= 512 && last_send.elapsed() >= Duration::from_millis(16) {
                if tx.send(ListMsg::Batch(std::mem::take(&mut batch))).is_err() {
                    return;
                }
                ctx.request_repaint();
                last_send = Instant::now();
            }
        }
        let _ = tx.send(ListMsg::Batch(batch));
        let _ = tx.send(ListMsg::Done(None));
        ctx.request_repaint();
    });
    rx
}

pub const DEEP_SEARCH_LIMIT: usize = 100_000;

/// Sets its flag when dropped, so abandoning a search also stops its thread.
pub struct CancelOnDrop(pub Arc<AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, AtomicOrdering::Relaxed);
    }
}

/// Walks below each root for names that match, on several threads at once. Links aren't followed,
/// which keeps a looping link from trapping the search. Given `relative_to`, where a match is shown
/// from there and the matching is the filter's own. Without it, as when searching whole drives,
/// where's shown in full and every word typed has to be in the name, or loose matches would bury
/// the rest.
pub fn spawn_deep_search(roots: Vec<PathBuf>, relative_to: Option<PathBuf>, query: String, ctx: egui::Context) -> (Receiver<ListMsg>, CancelOnDrop) {
    let (tx, rx) = std::sync::mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let stop = cancel.clone();
    std::thread::spawn(move || {
        let query = query.to_lowercase();
        let words = search_words(&query);
        // On whole drives, the home folder is looked through first, since that's where people's
        // own files are. It's then skipped when the walk reaches it.
        let home = dirs::home_dir().filter(|home| relative_to.is_none() && roots.iter().any(|root| home.starts_with(root) && home != root));
        let queue: VecDeque<(PathBuf, usize)> = home.iter().cloned().chain(roots).map(|root| (root, 0)).collect();
        let walk = Walk {
            queue: Mutex::new((queue, 0)),
            more: Condvar::new(),
            found: AtomicUsize::new(0),
            full: AtomicBool::new(false),
            seen: Mutex::default(),
            stop,
            query,
            words,
            relative_to,
            home,
        };
        let workers = std::thread::available_parallelism().map_or(4, |count| count.get()).clamp(2, 8);
        std::thread::scope(|scope| {
            for _ in 0..workers {
                let (tx, ctx, walk) = (tx.clone(), ctx.clone(), &walk);
                scope.spawn(move || walk.work(&tx, &ctx));
            }
        });
        if !walk.stop.load(AtomicOrdering::Relaxed) {
            let _ = tx.send(ListMsg::Done(None));
            ctx.request_repaint();
        }
    });
    (rx, CancelOnDrop(cancel))
}

/// One search shared by its threads.
struct Walk {
    /// Folders still to read with their depth, and how many are being read right now.
    queue: Mutex<(VecDeque<(PathBuf, usize)>, usize)>,
    /// Folders already walked, so a folder mounted inside itself isn't walked forever.
    seen: Mutex<crate::fsguard::Seen>,
    more: Condvar,
    found: AtomicUsize,
    full: AtomicBool,
    stop: Arc<AtomicBool>,
    query: String,
    words: Vec<String>,
    relative_to: Option<PathBuf>,
    home: Option<PathBuf>,
}

impl Walk {
    fn halted(&self) -> bool {
        self.stop.load(AtomicOrdering::Relaxed) || self.full.load(AtomicOrdering::Relaxed)
    }

    /// The next folder to read, or None once nothing's left and no other thread can add more.
    fn next(&self) -> Option<(PathBuf, usize)> {
        let mut state = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if self.halted() {
                return None;
            }
            if let Some(dir) = state.0.pop_front() {
                state.1 += 1;
                return Some(dir);
            }
            if state.1 == 0 {
                self.more.notify_all();
                return None;
            }
            state = self.more.wait_timeout(state, Duration::from_millis(50)).unwrap().0;
        }
    }

    fn finished(&self, folders: Vec<(PathBuf, usize)>) {
        let mut state = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        state.0.extend(folders);
        state.1 -= 1;
        self.more.notify_all();
    }

    fn work(&self, tx: &Sender<ListMsg>, ctx: &egui::Context) {
        let mut batch = Vec::new();
        let mut last_send = Instant::now();
        while let Some((dir, depth)) = self.next() {
            let mut folders = Vec::new();
            if let Ok(read) = fs::read_dir(&dir) {
                for item in read.flatten() {
                    if self.halted() {
                        break;
                    }
                    let Ok(meta) = item.metadata() else { continue };
                    let path = item.path();
                    let walk_into = meta.is_dir() && depth < crate::fsguard::MOST_DEPTH && !left_out_of_search(&path) && self.home.as_deref() != Some(path.as_path());
                    if walk_into && self.seen.lock().unwrap_or_else(PoisonError::into_inner).first_folder(&path, &meta) {
                        folders.push((path.clone(), depth + 1));
                    }
                    let name = item.file_name().to_string_lossy().into_owned();
                    let matched = match self.relative_to {
                        Some(_) => fuzzy_score(&self.query, &name.to_lowercase()).is_some(),
                        None => has_all_words(&self.words, &name),
                    };
                    if !matched {
                        continue;
                    }
                    if self.found.fetch_add(1, AtomicOrdering::Relaxed) >= DEEP_SEARCH_LIMIT {
                        self.full.store(true, AtomicOrdering::Relaxed);
                        break;
                    }
                    let mut entry = Entry::build(name, path, &meta);
                    let parent = self.relative_to.as_deref().map_or(dir.as_path(), |root| dir.strip_prefix(root).unwrap_or(&dir));
                    entry.location = Some(parent.to_string_lossy().into_owned());
                    batch.push(entry);
                }
            }
            self.finished(folders);
            if !batch.is_empty() && last_send.elapsed() >= Duration::from_millis(50) {
                if tx.send(ListMsg::Batch(std::mem::take(&mut batch))).is_err() {
                    self.stop.store(true, AtomicOrdering::Relaxed);
                    return;
                }
                ctx.request_repaint();
                last_send = Instant::now();
            }
        }
        if !batch.is_empty() {
            let _ = tx.send(ListMsg::Batch(batch));
            ctx.request_repaint();
        }
    }
}

fn search_words(query: &str) -> Vec<String> {
    query.split_whitespace().map(|word| word.chars().map(fold_char).collect()).collect()
}

fn has_all_words(words: &[String], name: &str) -> bool {
    let name: String = name.chars().map(fold_char).collect();
    !words.is_empty() && words.iter().all(|word| name.contains(word.as_str()))
}

/// What a search skips: the system's own stores, and on a Mac the other drives and the system's
/// second view of the main one, which would list everything twice.
pub(crate) fn left_out_of_search(path: &Path) -> bool {
    let name = path.file_name().map(|name| name.to_string_lossy()).unwrap_or_default();
    if cfg!(windows) {
        return ["$Recycle.Bin", "System Volume Information", "WinSxS"].iter().any(|skip| name.eq_ignore_ascii_case(skip));
    }
    ["/Volumes", "/System/Volumes", "/System/Library", "/dev", "/proc", "/sys", "/private/var/vm"].iter().any(|skip| path == Path::new(skip))
}

/// Problems that will stop every later item too, so a job ends at the first one instead of trying
/// the rest; what's left can be retried once the cause is dealt with.
pub const DISK_FULL: &str = "The disk is full";
pub const DRIVE_GONE: &str = "The drive or network location went away";

fn problem_for_everything(err: &io::Error) -> Option<String> {
    let full = || Some(format!("{DISK_FULL}. Make some room there, then retry what's left."));
    let gone = || Some(format!("{DRIVE_GONE}. It may have been disconnected or gone to sleep; reconnect it, then retry what's left."));
    if matches!(err.kind(), io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded) {
        return full();
    }
    match (cfg!(windows), err.raw_os_error()) {
        // ERROR_HANDLE_DISK_FULL, ERROR_DISK_FULL.
        (true, Some(39 | 112)) => full(),
        // Not ready, network path gone, device gone, network name deleted, device not connected.
        (true, Some(21 | 53 | 55 | 64 | 67 | 1167)) => gone(),
        // ENOSPC; a full quota is caught by its kind above.
        (false, Some(28)) => full(),
        // EIO, ENXIO, ENODEV.
        (false, Some(5 | 6 | 19)) => gone(),
        _ => None,
    }
}

/// Whether a problem means the whole job should stop here.
pub fn ends_the_job(message: &str) -> bool {
    message.contains(DISK_FULL) || message.contains(DRIVE_GONE)
}

const NO_PERMISSION_MAC: &str = "The Mac is keeping Waypoint out of here. Allow it under System Settings, Privacy & Security, Files and Folders or Full Disk Access.";
const NO_PERMISSION: &str = "You don't have permission to open this.";

/// Whether a message from `describe_error` means the system said no, rather than something
/// broke: the list shows those under a lock, as the original does (`0x140121a80`).
pub fn is_permission_problem(message: &str) -> bool {
    message == NO_PERMISSION || message == NO_PERMISSION_MAC
}

pub fn describe_error(err: &io::Error) -> String {
    if let Some(problem) = problem_for_everything(err) {
        return problem;
    }
    match err.kind() {
        io::ErrorKind::PermissionDenied if cfg!(target_os = "macos") => NO_PERMISSION_MAC.into(),
        io::ErrorKind::PermissionDenied => NO_PERMISSION.into(),
        io::ErrorKind::NotFound => "This no longer exists.".into(),
        io::ErrorKind::AlreadyExists => "Something with that name already exists.".into(),
        _ => err.to_string(),
    }
}

// ------------------------------------------------------------------------------------------------
// Sorting and matching

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum SortKey {
    Name,
    Modified,
    Created,
    Accessed,
    Kind,
    Size,
    Items,
    Deleted,
    Original,
    FreeSpace,
    FileSystem,
    PercentFull,
    /// The ending after the last dot, then the name. Folders and files without one come first.
    Extension,
}

/// Where folders go relative to files in a listing.
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum FolderOrder {
    First,
    Last,
    Mixed,
}

/// Folds case for comparing, across Latin, Greek's neighbours and Cyrillic.
pub fn fold_char(c: char) -> char {
    let code = c as u32;
    let even = code & 1 == 0;
    let folded = if (0x41..=0x5A).contains(&code) || (0xC0..=0xD6).contains(&code) || (0xD8..=0xDE).contains(&code) || (0x410..=0x42F).contains(&code) {
        code + 0x20
    } else if (0x400..=0x40F).contains(&code) {
        code + 0x50
    } else if even
        && ((0x100..0x180).contains(&code)
            || (0x460..0x500).contains(&code)
            || (0x500..0x530).contains(&code)
            || (0xA640..0xA66E).contains(&code)
            || (0xA680..0xA69C).contains(&code))
    {
        code + 1
    } else {
        code
    };
    char::from_u32(folded).unwrap_or(c)
}

/// Compares names the way people read them: "file2" comes before "file10". Runs of digits compare
/// as numbers, letters compare with their case folded, and the shorter name comes first.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (bytes_a, bytes_b) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j) = (0, 0);
    while i < bytes_a.len() && j < bytes_b.len() {
        if bytes_a[i].is_ascii_digit() && bytes_b[j].is_ascii_digit() {
            let (start_a, start_b) = (i, j);
            while i < bytes_a.len() && bytes_a[i].is_ascii_digit() {
                i += 1;
            }
            while j < bytes_b.len() && bytes_b[j].is_ascii_digit() {
                j += 1;
            }
            let num_a = trim_zeros(&bytes_a[start_a..i]);
            let num_b = trim_zeros(&bytes_b[start_b..j]);
            let order = num_a.len().cmp(&num_b.len()).then_with(|| num_a.cmp(num_b));
            if order != Ordering::Equal {
                return order;
            }
        } else if bytes_a[i].is_ascii() && bytes_b[j].is_ascii() {
            // Most names are plain ASCII, which needs none of the work below.
            let order = bytes_a[i].to_ascii_lowercase().cmp(&bytes_b[j].to_ascii_lowercase());
            if order != Ordering::Equal {
                return order;
            }
            i += 1;
            j += 1;
        } else {
            let (Some(char_a), Some(char_b)) = (a[i..].chars().next(), b[j..].chars().next()) else { break };
            let order = fold_char(char_a).cmp(&fold_char(char_b));
            if order != Ordering::Equal {
                return order;
            }
            i += char_a.len_utf8();
            j += char_b.len_utf8();
        }
    }
    (bytes_a.len() - i).cmp(&(bytes_b.len() - j))
}

/// A key whose plain byte order is `natural_cmp`'s order, made once per name so that sorting many
/// compares bytes rather than working through both names each time (about five times quicker).
/// Letters are folded and written as UTF-8, which keeps their order. A run of digits is written
/// as '0' (every digit sorts the same against anything else), then the length of the number
/// without its leading zeros, then those digits, so longer numbers come after shorter ones.
pub fn natural_key(name: &str) -> Vec<u8> {
    let bytes = name.as_bytes();
    let mut key = Vec::with_capacity(bytes.len() + 4);
    let mut i = 0;
    while i < bytes.len() {
        let byte = bytes[i];
        if byte.is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            let digits = trim_zeros(&bytes[start..i]);
            let len = digits.len().min(u16::MAX as usize);
            key.push(b'0');
            key.extend_from_slice(&(len as u16).to_be_bytes());
            key.extend_from_slice(&digits[..len]);
        } else if byte.is_ascii() {
            key.push(byte.to_ascii_lowercase());
            i += 1;
        } else {
            let Some(c) = name[i..].chars().next() else { break };
            let mut buffer = [0u8; 4];
            key.extend_from_slice(fold_char(c).encode_utf8(&mut buffer).as_bytes());
            i += c.len_utf8();
        }
    }
    key
}

/// Compares text with its case folded and numbers left as plain characters.
fn folded_cmp(a: &str, b: &str) -> Ordering {
    a.chars().map(fold_char).cmp(b.chars().map(fold_char))
}

fn trim_zeros(digits: &[u8]) -> &[u8] {
    let zeros = digits.iter().take_while(|d| **d == b'0').count();
    &digits[zeros..]
}

#[cfg(test)]
pub fn compare(a: &Entry, b: &Entry, key: SortKey, ascending: bool, order: FolderOrder) -> Ordering {
    compare_with_names(a, b, key, ascending, order, || natural_cmp(&a.name, &b.name))
}

/// The same, with the names' order worked out by the caller (from `natural_key`s, say, which is
/// much quicker when many are sorted).
pub fn compare_with_names(a: &Entry, b: &Entry, key: SortKey, ascending: bool, order: FolderOrder, names: impl FnOnce() -> Ordering) -> Ordering {
    // A size or count that isn't known yet sorts below every known one.
    let size = |e: &Entry| (!(e.is_dir && e.stats.is_none() && e.drive.is_none())).then(|| e.effective_size());
    let items = |e: &Entry| e.stats.as_ref().map(|s| s.files + s.folders);
    let optional_text = |a: Option<&str>, b: Option<&str>| match (a, b) {
        (Some(a), Some(b)) => folded_cmp(a, b),
        (a, b) => a.is_some().cmp(&b.is_some()),
    };
    let free = |e: &Entry| e.drive.as_ref().map(|d| d.free);
    let full = |e: &Entry| e.drive.as_ref().map(|d| d.percent_full());
    let by_key = match key {
        SortKey::Name => Ordering::Equal,
        SortKey::Modified => a.modified.cmp(&b.modified),
        SortKey::Created => a.created.cmp(&b.created),
        SortKey::Accessed => a.accessed.cmp(&b.accessed),
        SortKey::Size => size(a).cmp(&size(b)),
        SortKey::Kind => optional_text(extension_of(&a.lower), extension_of(&b.lower)),
        SortKey::Items => items(a).cmp(&items(b)),
        SortKey::Deleted => a.deleted.cmp(&b.deleted),
        SortKey::Original => optional_text(a.original.as_deref(), b.original.as_deref()),
        SortKey::FreeSpace => free(a).cmp(&free(b)),
        SortKey::FileSystem => optional_text(a.drive.as_ref().map(|d| d.file_system.as_str()), b.drive.as_ref().map(|d| d.file_system.as_str())),
        SortKey::PercentFull => full(a).cmp(&full(b)),
        SortKey::Extension => a.extension().cmp(b.extension()),
    };
    let by_key = by_key.then_with(names);
    let by_key = if ascending { by_key } else { by_key.reverse() };
    match order {
        FolderOrder::First => b.is_dir.cmp(&a.is_dir).then(by_key),
        FolderOrder::Last => a.is_dir.cmp(&b.is_dir).then(by_key),
        FolderOrder::Mixed => by_key,
    }
}

/// How many tries one word gets at finding its best match, which keeps filtering fast.
const FUZZY_TRIES: u32 = 10;
/// Only this much of a name is looked at.
const FUZZY_TEXT_BYTES: usize = 1024;

/// Scores letters found at these places in a text. Close-together letters and letters that start a
/// word do well; long gaps and long texts do badly.
fn fuzzy_points(text: &[char], places: &[usize]) -> i32 {
    let mut score = 100 + (places.len() as i32 - text.len() as i32) * 3 - places.first().map_or(0, |at| *at as i32);
    for (index, &at) in places.iter().enumerate() {
        if index > 0 {
            let gap = (at - places[index - 1]) as i32;
            if gap > 5 {
                score += (5 - gap) * 50;
            }
            if gap == 1 {
                score += 200;
            }
        }
        if at == 0 {
            score += 50;
        } else {
            let (before, here) = (text[at - 1], text[at]);
            if before.is_lowercase() && here.is_uppercase() {
                score += 30;
            }
            if before == '_' || before == ' ' {
                score += 25;
            }
        }
    }
    score
}

/// Working space for matching, kept between names because filtering looks at very many of them.
#[derive(Default)]
struct FuzzySearch {
    text: Vec<char>,
    folded: Vec<char>,
    places: Vec<usize>,
    best_places: Vec<usize>,
    best: Option<i32>,
    tries: u32,
}

impl FuzzySearch {
    /// Takes each letter at its first chance, while also trying what happens if it waits for a later
    /// one, and keeps whichever scores best.
    fn search(&mut self, wanted: &[char], from: usize) {
        self.tries += 1;
        if self.tries >= FUZZY_TRIES || wanted.is_empty() || from >= self.text.len() {
            return;
        }
        let start = self.places.len();
        let mut next = 0;
        for at in from..self.text.len() {
            if next == wanted.len() {
                break;
            }
            if self.folded[at] == wanted[next] {
                self.search(&wanted[next..], at + 1);
                self.places.push(at);
                next += 1;
            }
        }
        if next == wanted.len() {
            let score = fuzzy_points(&self.text, &self.places);
            // This placement was tried after the ones that waited, and wins a tie with them.
            if self.best.is_none_or(|best| score >= best) {
                self.best = Some(score);
                self.best_places.clone_from(&self.places);
            }
        }
        self.places.truncate(start);
    }
}

thread_local! {
    static FUZZY: std::cell::RefCell<FuzzySearch> = std::cell::RefCell::default();
}

/// Runs of the search text separated by spaces each count as a word to look for.
fn fuzzy_words(needle: &str) -> Vec<Vec<char>> {
    needle.split_whitespace().map(|word| word.chars().map(fold_char).collect()).collect()
}

fn fuzzy_word(word: &[char], hay: &str, places: Option<&mut Vec<usize>>) -> Option<i32> {
    // Most names don't match at all, so they're ruled out before anything is set up for them.
    let mut letters = word.iter();
    let mut wanted = letters.next();
    for c in hay.chars() {
        let Some(letter) = wanted else { break };
        if fold_char(c) == *letter {
            wanted = letters.next();
        }
    }
    if wanted.is_some() {
        return None;
    }
    FUZZY.with_borrow_mut(|search| {
        let mut used = 0;
        search.text.clear();
        search.text.extend(hay.chars().take_while(|c| {
            used += c.len_utf8();
            used <= FUZZY_TEXT_BYTES
        }));
        search.folded.clear();
        search.folded.extend(search.text.iter().copied().map(fold_char));
        search.places.clear();
        search.best = None;
        search.tries = 0;
        search.search(word, 0);
        if let Some(places) = places {
            if search.best.is_some() {
                places.extend_from_slice(&search.best_places);
            }
        }
        search.best
    })
}

/// Scores a name against the search text. A name matches if any word in the search matches, and the
/// words' scores add up. An empty search matches everything.
pub fn fuzzy_score(needle: &str, hay: &str) -> Option<i32> {
    FuzzyNeedle::new(needle).score(hay)
}

/// A filter's words, taken apart once for scoring many names.
pub struct FuzzyNeedle(Vec<Vec<char>>);

impl FuzzyNeedle {
    pub fn new(needle: &str) -> FuzzyNeedle {
        FuzzyNeedle(fuzzy_words(needle))
    }

    pub fn score(&self, hay: &str) -> Option<i32> {
        score_words(&self.0, hay)
    }
}

fn score_words(words: &[Vec<char>], hay: &str) -> Option<i32> {
    if words.is_empty() {
        return Some(0);
    }
    let mut total = None;
    for word in words {
        if let Some(score) = fuzzy_word(word, hay, None) {
            total = Some(total.unwrap_or(0) + score);
        }
    }
    total
}

/// The character positions of the letters that matched, for highlighting.
pub fn fuzzy_positions(needle: &str, hay: &str) -> Vec<usize> {
    let mut hits = Vec::new();
    for word in fuzzy_words(needle) {
        fuzzy_word(&word, hay, Some(&mut hits));
    }
    hits.sort_unstable();
    hits.dedup();
    hits
}

// ------------------------------------------------------------------------------------------------
// Text formatting

/// One decimal, always rounded down, and left off when it would be zero. TB is the largest unit.
pub fn format_size(bytes: u64) -> String {
    let (shift, unit) = match bytes {
        0..1024 => return format!("{bytes} B"),
        1024..=0xFFFFF => (10, "KB"),
        0x100000..=0x3FFFFFFF => (20, "MB"),
        0x40000000..=0xFFFFFFFFFF => (30, "GB"),
        _ => (40, "TB"),
    };
    let whole = bytes >> shift;
    let tenth = ((bytes - (whole << shift)) / ((1u64 << shift) / 10)).min(9);
    if tenth == 0 {
        format!("{whole} {unit}")
    } else {
        format!("{whole}.{tenth} {unit}")
    }
}

/// A count in a short form: 950, 1K, 13.5K, 3.1M, 2B. Rounded down, with a decimal only if it isn't zero.
pub fn format_count(count: u64) -> String {
    let (unit, suffix) = match count {
        0..1000 => return count.to_string(),
        1000..1000000 => (1000, "K"),
        1000000..1000000000 => (1000000, "M"),
        _ => (1000000000, "B"),
    };
    let tenth = count % unit / (unit / 10);
    if tenth == 0 {
        format!("{}{suffix}", count / unit)
    } else {
        format!("{}.{tenth}{suffix}", count / unit)
    }
}

pub fn format_date(time: Option<SystemTime>) -> String {
    let Some(time) = time else { return String::new() };
    let date: chrono::DateTime<chrono::Local> = time.into();
    date.format("%Y-%m-%d %H:%M").to_string()
}

// ------------------------------------------------------------------------------------------------
// Names

/// Finds a name inside `dir` that isn't taken, so copies never overwrite anything.
pub fn unique_path(dir: &Path, name: &OsStr) -> PathBuf {
    let first = dir.join(name);
    if fs::symlink_metadata(&first).is_err() {
        return first;
    }
    let as_path = Path::new(name);
    let stem = as_path.file_stem().unwrap_or(name).to_string_lossy().into_owned();
    let ext = as_path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    for n in 1u32.. {
        let label = if n == 1 { " copy".to_string() } else { format!(" copy {n}") };
        let candidate = dir.join(format!("{stem}{label}{ext}"));
        if fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
    }
    unreachable!("a free name always exists")
}

/// What a copy is called when its name is taken. On Windows, as the original names duplicates
/// (`0x1401f69b0`, with " - Copy" from `0x140110ae0`): "report - Copy.txt", then
/// "report - Copy (1).txt", "(2)" and on up to 999. On a Mac, as Finder does: "report copy.txt",
/// then "report copy 2.txt". A folder's whole name is kept, dots and all.
pub fn copy_name(stem: &str, extension: &str, attempt: u32) -> String {
    if cfg!(windows) {
        match attempt {
            0 => format!("{stem} - Copy{extension}"),
            n => format!("{stem} - Copy ({n}){extension}"),
        }
    } else {
        match attempt {
            0 => format!("{stem} copy{extension}"),
            n => format!("{stem} copy {}{extension}", n + 1),
        }
    }
}

/// The original stops looking for a free copy name after this many.
pub const MOST_COPY_NAMES: u32 = 999;

/// Where a copy of `name` goes in `dir`: its own name if that's free, or else a copy name.
pub fn copy_path(dir: &Path, name: &OsStr, is_dir: bool) -> PathBuf {
    let first = dir.join(name);
    if fs::symlink_metadata(&first).is_err() {
        return first;
    }
    let as_path = Path::new(name);
    let (stem, extension) = match (is_dir, as_path.file_stem(), as_path.extension()) {
        (false, Some(stem), Some(extension)) => (stem.to_string_lossy().into_owned(), format!(".{}", extension.to_string_lossy())),
        _ => (name.to_string_lossy().into_owned(), String::new()),
    };
    for attempt in 0..=MOST_COPY_NAMES {
        let candidate = dir.join(copy_name(&stem, &extension, attempt));
        if fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
    }
    // All of those are taken: carry on counting rather than give up.
    unique_path(dir, name)
}

/// Where a Windows shortcut to `source` goes in `dir`, named as the original names them
/// (`0x140110ae0`): "report.pdf - Shortcut.lnk", then "report.pdf - Shortcut (1).lnk" up to (9).
/// A shortcut to a shortcut is named after it, without " - Shortcut". None once all are taken.
pub fn shortcut_path(dir: &Path, source: &Path) -> Option<PathBuf> {
    let name = source.file_name()?.to_string_lossy().into_owned();
    let base = match name.rsplit_once('.') {
        Some((stem, extension)) if extension.eq_ignore_ascii_case("lnk") => stem.to_owned(),
        _ => format!("{name} - Shortcut"),
    };
    std::iter::once(format!("{base}.lnk"))
        .chain((1..=9).map(|n| format!("{base} ({n}).lnk")))
        .map(|candidate| dir.join(candidate))
        .find(|candidate| fs::symlink_metadata(candidate).is_err())
}

pub fn new_folder_path(dir: &Path) -> PathBuf {
    let first = dir.join("New folder");
    if fs::symlink_metadata(&first).is_err() {
        return first;
    }
    (2u32..)
        .map(|n| dir.join(format!("New folder {n}")))
        .find(|p| fs::symlink_metadata(p).is_err())
        .expect("a free name always exists")
}

/// Returns why a name can't be used, or `None` if it's fine.
pub fn invalid_name_reason(name: &str) -> Option<&'static str> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Some("A name can't be empty.");
    }
    if trimmed == "." || trimmed == ".." {
        return Some("That name is reserved.");
    }
    if name.contains('/') || name.contains('\0') {
        return Some("A name can't contain a slash.");
    }
    if cfg!(windows) && name.contains(['\\', ':', '*', '?', '"', '<', '>', '|']) {
        return Some("A name can't contain \\ : * ? \" < > |");
    }
    None
}

/// Renames without ever replacing another file. Plain `fs::rename` would overwrite on Mac and Linux.
pub fn rename_safely(from: &Path, new_name: &str) -> Result<PathBuf, String> {
    if let Some(reason) = invalid_name_reason(new_name) {
        return Err(reason.into());
    }
    let parent = from.parent().ok_or("This can't be renamed.")?;
    let to = parent.join(new_name);
    if to == from {
        return Ok(to);
    }
    // Never over something else, checked by the disk itself as it renames. A change of letter case
    // alone is allowed only where the disk says both names are this one item, so on a disk that
    // tells case apart, "a.txt" to "A.txt" never replaces another "A.txt".
    match place_or_recase(from, &to) {
        Ok(()) => Ok(to),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Err("Something with that name already exists.".into()),
        Err(error) => Err(describe_error(&error)),
    }
}

// ------------------------------------------------------------------------------------------------
// Copy, move and delete jobs

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum JobKind {
    Copy,
    Move,
    Trash,
    Delete,
    /// A copy next to each original.
    Duplicate,
    /// A shortcut in the destination that points at each source.
    Link,
    Restore,
    Purge,
    /// A resized copy next to each picture.
    Resize,
    /// Copies and trashing worked out by comparing two folders.
    Sync,
    /// Everything in each archive, into a folder beside it.
    Extract,
    /// New names, given straight away rather than queued. Only ever recorded in the history.
    Rename,
    /// Taking back an earlier job, once it's been checked that nothing has changed since.
    Undo,
}

/// What something looked like when two folders were compared, so a sync can tell whether it has
/// changed since. For a folder, everything inside it counts.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Snapshot {
    pub is_dir: bool,
    pub size: u64,
    /// The newest modified time, of the item or anything inside it.
    pub modified: Option<SystemTime>,
    pub items: u64,
    /// For a file, a fingerprint of its bytes, so an edit that keeps its size and time is noticed.
    pub digest: [u8; 32],
}

/// Files up to this size are fingerprinted whole; bigger ones by three samples and their size.
const WHOLE_DIGEST_BYTES: u64 = 1 << 20;
const DIGEST_SAMPLE: u64 = 256 << 10;

/// A fingerprint of a file's bytes: all of them up to 1 MB, otherwise the first, middle and last
/// 256 KB with the size. A file that can't be read gets none (all zeros).
pub fn content_digest(path: &Path, len: u64) -> [u8; 32] {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = fs::File::open(path) else { return [0; 32] };
    let mut hasher = crate::hashing::Sha256::default();
    hasher.update(&len.to_le_bytes());
    let spans: Vec<(u64, u64)> = if len <= WHOLE_DIGEST_BYTES {
        vec![(0, len)]
    } else {
        vec![(0, DIGEST_SAMPLE), (len / 2 - DIGEST_SAMPLE / 2, DIGEST_SAMPLE), (len - DIGEST_SAMPLE, DIGEST_SAMPLE)]
    };
    let mut piece = vec![0u8; DIGEST_SAMPLE as usize];
    for (start, size) in spans {
        if file.seek(SeekFrom::Start(start)).is_err() {
            return [0; 32];
        }
        let mut left = size;
        while left > 0 {
            let want = piece.len().min(left as usize);
            match file.read(&mut piece[..want]) {
                Ok(0) => break,
                Ok(read) => {
                    hasher.update(&piece[..read]);
                    left -= read as u64;
                }
                Err(_) => return [0; 32],
            }
        }
    }
    hasher.finish()
}

/// How something looks now, or None if nothing is there. Links aren't followed.
pub fn snapshot(path: &Path) -> Option<Snapshot> {
    snapshot_with(path, true)
}

/// The same, with or without a fingerprint of a file's bytes, which means reading some of it.
pub fn snapshot_with(path: &Path, digest: bool) -> Option<Snapshot> {
    let meta = fs::symlink_metadata(path).ok()?;
    let mut shot = Snapshot { is_dir: meta.is_dir(), size: 0, modified: meta.modified().ok(), items: 1, digest: [0; 32] };
    if !meta.is_dir() {
        shot.size = meta.len();
        if meta.is_file() && digest {
            shot.digest = content_digest(path, meta.len());
        }
        return Some(shot);
    }
    let mut pending = vec![(path.to_path_buf(), 0)];
    while let Some((dir, depth)) = pending.pop() {
        let Ok(read) = fs::read_dir(&dir) else { continue };
        for item in read.flatten() {
            let Ok(meta) = item.metadata() else { continue };
            shot.items += 1;
            shot.modified = shot.modified.max(meta.modified().ok());
            if meta.is_dir() && depth < crate::fsguard::MOST_DEPTH {
                pending.push((item.path(), depth + 1));
            } else if !meta.is_dir() {
                shot.size += meta.len();
            }
        }
    }
    Some(shot)
}

/// One thing a sync does, with how what it touches looked when the folders were compared.
#[derive(Clone, PartialEq, Debug)]
pub enum SyncStep {
    /// If something was at `to` (`to_was`), it goes to the trash once the new copy is complete.
    Copy { from: PathBuf, to: PathBuf, from_was: Snapshot, to_was: Option<Snapshot> },
    Trash { path: PathBuf, was: Snapshot },
}

#[derive(Clone)]
pub struct Job {
    pub kind: JobKind,
    pub sources: Vec<PathBuf>,
    pub dest: Option<PathBuf>,
    /// Items in the trash, for restoring or removing them for good.
    pub items: Vec<crate::fsextra::TrashRef>,
    pub resize: Option<crate::resize::ResizeSpec>,
    pub steps: Vec<SyncStep>,
    /// For an undo: which job it takes back, and how that job's results looked when it ended.
    pub undo: Option<Box<crate::history::UndoJob>>,
    /// For a copy or move: the name some sources get where they land, instead of their own. A
    /// taken name still gets a copy name, so nothing is ever replaced. Empty keeps every name.
    pub names: Vec<(PathBuf, String)>,
    /// For a delete: how each item looked before it was deleted, or when the job ended for what's
    /// left, so retrying never deletes something new that has taken an item's place.
    /// Each with what the disk calls that file or folder, where it says, so one put in its place
    /// with the same size and time is still told apart.
    pub before: Vec<(PathBuf, Snapshot, Option<FileId>)>,
    /// Set when this runs again what's left of another job, by that job's id. What it works on is
    /// checked again when it starts, on the worker's thread. Not saved.
    pub retry_of: Option<u64>,
    /// For a delete: how each item looked when it was asked for (quickly: what the disk calls it, its
    /// time and size), so one queued behind a long job never deletes something changed or put in its
    /// place meanwhile. Not saved.
    pub asked: Vec<(PathBuf, Option<FileId>, Option<SystemTime>, u64)>,
}

/// Beyond this many items, a delete isn't looked at item by item when it's asked for.
const MOST_FIRST_LOOKS: usize = 5000;

fn first_look(path: &Path) -> Option<(Option<FileId>, Option<SystemTime>, u64)> {
    let meta = fs::symlink_metadata(path).ok()?;
    Some((identity_of(path), meta.modified().ok(), if meta.is_dir() { 0 } else { meta.len() }))
}

impl Job {
    pub fn new(kind: JobKind, sources: Vec<PathBuf>, dest: Option<PathBuf>) -> Job {
        Job { kind, sources, dest, items: Vec::new(), resize: None, steps: Vec::new(), undo: None, names: Vec::new(), before: Vec::new(), retry_of: None, asked: Vec::new() }
    }

    /// For a delete, notes how each item looks as it's asked for; see `asked`.
    pub fn note_first_look(&mut self) {
        if self.kind != JobKind::Delete || self.sources.len() > MOST_FIRST_LOOKS {
            return;
        }
        self.asked = self.sources.iter().filter_map(|path| first_look(path).map(|(id, time, size)| (path.clone(), id, time, size))).collect();
    }

    /// Takes out of a delete whatever no longer looks as it did when it was asked for, and says which.
    pub fn leave_out_changed_since_asked(&mut self) -> Vec<String> {
        let mut changed = Vec::new();
        let asked: std::collections::HashMap<&PathBuf, (Option<FileId>, Option<SystemTime>, u64)> = self.asked.iter().map(|(path, id, time, size)| (path, (*id, *time, *size))).collect();
        if asked.is_empty() {
            return changed;
        }
        self.sources.retain(|path| {
            let Some(then) = asked.get(path) else { return true };
            if first_look(path).as_ref() == Some(then) {
                return true;
            }
            let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
            changed.push(format!("\"{name}\" changed or was replaced after you asked to delete it, so it was left alone"));
            false
        });
        changed
    }

    /// Kinds that put what they make in a destination folder, and can't run without one.
    pub fn needs_dest(&self) -> bool {
        matches!(self.kind, JobKind::Copy | JobKind::Move | JobKind::Link)
    }

    /// Notes how each item of a delete looks now, for any not noted yet, and forgets notes of
    /// items it no longer works on. Reads the disk.
    pub fn note_how_they_look(&mut self) {
        let sources: std::collections::HashSet<&PathBuf> = self.sources.iter().collect();
        self.before.retain(|(path, _, _)| sources.contains(path));
        let known: std::collections::HashSet<PathBuf> = self.before.iter().map(|(path, _, _)| path.clone()).collect();
        for source in &self.sources {
            if !known.contains(source) {
                if let Some(shot) = snapshot_with(source, false) {
                    self.before.push((source.clone(), shot, identity_of(source)));
                }
            }
        }
    }

    /// The name a source is to get where it lands, if it isn't its own.
    pub fn wanted_name(&self, source: &Path) -> Option<&str> {
        self.names.iter().find(|(path, _)| path == source).map(|(_, name)| name.as_str())
    }

    /// Every new name by source, for a job with many, where looking each one up in turn would
    /// take as long as the job. The first name given for a source counts, as with `wanted_name`.
    pub fn wanted_names(&self) -> std::collections::HashMap<&Path, &str> {
        let mut names = std::collections::HashMap::with_capacity(self.names.len());
        for (path, name) in &self.names {
            names.entry(path.as_path()).or_insert(name.as_str());
        }
        names
    }

    /// A move whose every item stays in its own folder under a new name.
    pub fn renames_in_place(&self) -> bool {
        self.kind == JobKind::Move && !self.names.is_empty() && self.dest.as_deref().is_some_and(|dest| self.sources.iter().all(|source| source.parent() == Some(dest)))
    }

    /// Restoring from the trash, or removing from it.
    pub fn for_trash_items(kind: JobKind, items: Vec<crate::fsextra::TrashRef>) -> Job {
        Job { items, ..Job::new(kind, Vec::new(), None) }
    }

    pub fn sync(steps: Vec<SyncStep>) -> Job {
        Job { steps, ..Job::new(JobKind::Sync, Vec::new(), None) }
    }

    /// Everything the job works on, for showing and searching: its sources, or a sync's items.
    pub fn paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.sources.iter().chain(self.steps.iter().map(|step| match step {
            SyncStep::Copy { from, .. } => from,
            SyncStep::Trash { path, .. } => path,
        }))
    }

    pub fn item_count(&self) -> usize {
        self.sources.len().max(self.items.len()).max(self.steps.len())
    }
}

/// What happens when a copy or move meets a name that's already taken where it's going.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, serde::Serialize, serde::Deserialize)]
pub enum Conflict {
    /// Both are kept: the new one gets a copy name. Nothing is ever lost.
    #[default]
    KeepBoth,
    /// The one there stays, and this one isn't copied.
    Skip,
    /// A file there that's older is replaced, and goes to the trash (never deleted); a newer or
    /// equally old one stays. Folders are kept both, as merging them isn't done.
    ReplaceOlder,
}

impl Conflict {
    pub fn label(self) -> &'static str {
        match self {
            Conflict::KeepBoth => "Keep both (the new one gets a copy name)",
            Conflict::Skip => "Skip it (keep what's there)",
            Conflict::ReplaceOlder => "Replace it if it's older (it goes to the trash)",
        }
    }
}

/// How copies are made, from the settings.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct TransferOptions {
    /// Each copied file is read back and compared with its original before it takes its name.
    pub verify: bool,
    pub conflict: Conflict,
    /// Bytes a second, 0 for as fast as possible.
    pub limit: u64,
}

#[derive(Default)]
pub struct Progress {
    pub label: String,
    pub done: u64,
    pub total: u64,
    pub running: bool,
    /// Files finished, and how many there are in all (0 when not counted).
    pub files_done: u64,
    pub files_total: u64,
    /// The file being copied now: its bytes so far and its size.
    pub file_done: u64,
    pub file_total: u64,
    /// Items left as they were because their name was taken (see `Conflict::Skip`).
    pub skipped: u64,
    /// Problems so far in the running job.
    pub errors: u64,
    /// What's being done now, such as "Checking" while a copy is compared with its original.
    pub doing: String,
    /// Every job that's ended since this was last looked at, oldest first.
    pub finished: Vec<JobResult>,
}

pub struct JobResult {
    /// The job's place in the transfer list.
    pub id: u64,
    pub message: String,
    pub errors: usize,
    pub undo: Option<UndoStep>,
    pub stopped: bool,
    /// What failed or wasn't reached, so it can be tried again.
    pub left: Vec<PathBuf>,
    /// Those of `left` it got to and failed with, or was stopped part way through, which may
    /// have been partly done. The rest of `left` it never touched.
    pub tried: Vec<PathBuf>,
    pub left_steps: Vec<SyncStep>,
    /// Every problem, each with what it happened to, up to `MOST_FAILURES`.
    pub failures: Vec<String>,
}

/// The most problems kept for one job; the count of errors still says how many there were.
const MOST_FAILURES: usize = 200;

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum TransferState {
    Queued,
    Running,
    Done,
    Failed,
    Stopped,
    /// Still waiting or running when Waypoint last closed, found at the next start.
    Interrupted,
}

impl TransferState {
    pub fn is_active(self) -> bool {
        matches!(self, TransferState::Queued | TransferState::Running)
    }
}

/// One job as the transfer list shows it, and as the history keeps it.
pub struct Transfer {
    pub id: u64,
    pub title: String,
    pub kind: JobKind,
    pub started: Option<Instant>,
    pub state: TransferState,
    pub message: String,
    /// What's left after a failure or a stop, ready to run again.
    pub retry: Option<Job>,
    pub took: Option<Duration>,
    pub failures: Vec<String>,
    pub errors: usize,
    pub bytes: u64,
    pub(crate) stop_before_start: bool,
    /// When it was asked for, started and ended, in milliseconds since 1970.
    pub queued_at: i64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    /// The first of what it works on, for showing and searching, and how many there are in all.
    pub sources: Vec<PathBuf>,
    pub source_count: usize,
    pub dest: Option<PathBuf>,
    /// How to take it back, with how its results looked when it ended.
    pub undo: Option<crate::history::UndoRecord>,
    pub undone: bool,
    /// The whole job while it waits or runs, so a crash part way through can be looked into.
    pub job: Option<Job>,
    /// Kept from an earlier run of Waypoint.
    pub earlier: bool,
    /// For an interrupted job: each item, and whether it looked done at the next start.
    pub checked: Vec<(PathBuf, bool)>,
    /// For an interrupted copy: where unfinished copies may have been left.
    pub leftovers_in: Option<PathBuf>,
    /// Why the last Retry or Undo was refused. Not saved.
    pub note: Option<String>,
}

impl Transfer {
    pub fn new(id: u64, title: String, kind: JobKind) -> Transfer {
        Transfer {
            id,
            title,
            kind,
            started: None,
            state: TransferState::Queued,
            message: String::new(),
            retry: None,
            took: None,
            failures: Vec::new(),
            errors: 0,
            bytes: 0,
            stop_before_start: false,
            queued_at: crate::history::now_ms(),
            started_at: None,
            finished_at: None,
            sources: Vec::new(),
            source_count: 0,
            dest: None,
            undo: None,
            undone: false,
            job: None,
            earlier: false,
            checked: Vec::new(),
            leftovers_in: None,
            note: None,
        }
    }

    /// Can be undone from the list now.
    pub fn can_undo(&self) -> bool {
        self.undo.is_some() && !self.undone && !self.state.is_active()
    }
}

pub fn job_title(job: &Job) -> String {
    let count = job.item_count();
    let what = match &job.sources[..] {
        [one] => format!("\"{}\"", one.file_name().unwrap_or(one.as_os_str()).to_string_lossy()),
        _ => format!("{count} {}", plural(count)),
    };
    let to = job.dest.as_deref().and_then(Path::file_name).map(|name| format!(" to {}", name.to_string_lossy())).unwrap_or_default();
    match job.kind {
        JobKind::Copy => format!("Copying {what}{to}"),
        JobKind::Move if job.renames_in_place() => format!("Renaming {what}"),
        JobKind::Move => format!("Moving {what}{to}"),
        JobKind::Trash => format!("Moving {what} to the {}", if cfg!(windows) { "Recycle Bin" } else { "Trash" }),
        JobKind::Delete => format!("Deleting {what}"),
        JobKind::Duplicate => format!("Duplicating {what}"),
        JobKind::Link => format!("Making shortcuts to {what}{to}"),
        JobKind::Restore => format!("Restoring {what}"),
        JobKind::Purge => format!("Removing {what} for good"),
        JobKind::Resize => format!("Resizing {what}"),
        JobKind::Sync => format!("Syncing {what}"),
        JobKind::Extract => format!("Extracting {what}"),
        JobKind::Rename => format!("Renaming {what}"),
        JobKind::Undo => match &job.undo {
            Some(undo) => format!("Undo: {}", undo.title),
            None => "Undo".to_owned(),
        },
    }
}

/// How to take back something that was done to files.
#[derive(Clone, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub enum UndoStep {
    /// Where things are now, and the name to give them back.
    Renamed(Vec<(PathBuf, String)>),
    /// Where things are now, and the folder they came from.
    Moved(Vec<(PathBuf, PathBuf)>),
    /// New things that can go to the trash.
    Created(Vec<PathBuf>),
    /// Where things are now, and exactly where each was before, name and all: a move that also
    /// gave new names.
    Placed(Vec<(PathBuf, PathBuf)>),
}

impl UndoStep {
    /// From a list of old paths and their new names.
    pub fn renames(plan: &[(PathBuf, String)]) -> UndoStep {
        UndoStep::Renamed(
            plan.iter()
                .filter_map(|(old, new)| {
                    let parent = old.parent()?;
                    Some((parent.join(new), old.file_name()?.to_string_lossy().into_owned()))
                })
                .collect(),
        )
    }

    /// Where each thing the job made, moved or renamed is now.
    pub fn results(&self) -> Vec<&Path> {
        match self {
            UndoStep::Renamed(list) => list.iter().map(|(now, _)| now.as_path()).collect(),
            UndoStep::Moved(list) => list.iter().map(|(now, _)| now.as_path()).collect(),
            UndoStep::Created(list) => list.iter().map(PathBuf::as_path).collect(),
            UndoStep::Placed(list) => list.iter().map(|(now, _)| now.as_path()).collect(),
        }
    }
}

type Journal = Option<Arc<crate::history::Journal>>;

/// Hands the list to the history to be saved, if it's being kept.
fn keep(journal: &Journal, list: &[Transfer]) {
    if let Some(journal) = journal {
        journal.save(list);
    }
}

/// Jobs waiting their turn, and a signal for when one is added.
type Waiting = (Mutex<VecDeque<(u64, Job)>>, Condvar);

/// Runs jobs one after another on its own thread, keeping a list of them for the transfer window.
pub struct Worker {
    /// Jobs waiting their turn, in the order they'll run; the order can be changed while they wait.
    waiting: Arc<Waiting>,
    /// How copies are made: checked against their originals, what happens to a taken name, how fast.
    pub options: Arc<Mutex<TransferOptions>>,
    pub progress: Arc<Mutex<Progress>>,
    /// Stops the job that's running.
    pub cancel: Arc<AtomicBool>,
    /// Holds the job that's running where it is, until cleared.
    pub paused: Arc<AtomicBool>,
    pub transfers: Arc<Mutex<Vec<Transfer>>>,
    /// The job that's running, or 0.
    pub running_id: Arc<AtomicU64>,
    next_id: AtomicU64,
    journal: Journal,
    /// Something to say once about the saved history, such as a damaged file having been put aside.
    pub history_note: Option<String>,
}

impl Worker {
    /// A worker whose list lasts only as long as it does.
    pub fn new(ctx: egui::Context) -> Worker {
        Worker::start(ctx, None, Vec::new())
    }

    /// A worker whose list is kept in `file` between runs, starting with what was there. Anything
    /// that was still waiting or running then is marked as interrupted, and never run again by
    /// itself. If the file can't be used, the list is kept for this run only, and `history_note`
    /// says why.
    pub fn with_history(ctx: egui::Context, file: Option<PathBuf>) -> Worker {
        let Some(file) = file else { return Worker::new(ctx) };
        match crate::history::Journal::open(file) {
            Ok((journal, records, note)) => {
                let mut list: Vec<Transfer> = records.into_iter().map(crate::history::revive).collect();
                crate::history::prune(&mut list, crate::history::now_ms());
                crate::history::renumber_if_needed(&mut list);
                let journal = Some(Arc::new(journal));
                keep(&journal, &list);
                let mut worker = Worker::start(ctx, journal, list);
                worker.history_note = note;
                worker
            }
            Err(note) => {
                let mut worker = Worker::new(ctx);
                worker.history_note = Some(note);
                worker
            }
        }
    }

    fn start(ctx: egui::Context, journal: Journal, list: Vec<Transfer>) -> Worker {
        let waiting: Arc<Waiting> = Arc::default();
        let options: Arc<Mutex<TransferOptions>> = Arc::default();
        let (queue, chosen) = (waiting.clone(), options.clone());
        let progress = Arc::new(Mutex::new(Progress::default()));
        let cancel = Arc::new(AtomicBool::new(false));
        let paused = Arc::new(AtomicBool::new(false));
        let next_id = list.iter().map(|transfer| transfer.id).max().unwrap_or(0).saturating_add(1);
        let transfers: Arc<Mutex<Vec<Transfer>>> = Arc::new(Mutex::new(list));
        let running_id = Arc::new(AtomicU64::new(0));
        let (shared, stop, hold, list, running, saved) = (progress.clone(), cancel.clone(), paused.clone(), transfers.clone(), running_id.clone(), journal.clone());
        // Once nothing is waiting or running, the progress bar goes.
        let settle = |shared: &Mutex<Progress>, list: &Mutex<Vec<Transfer>>| {
            let idle = !list.lock().unwrap_or_else(PoisonError::into_inner).iter().any(|transfer| transfer.state.is_active());
            if idle {
                shared.lock().unwrap_or_else(PoisonError::into_inner).running = false;
            }
        };
        std::thread::spawn(move || {
            loop {
                let (id, mut job) = {
                    let (lock, ready) = &*queue;
                    let mut waiting = lock.lock().unwrap_or_else(PoisonError::into_inner);
                    loop {
                        if let Some(next) = waiting.pop_front() {
                            break next;
                        }
                        waiting = ready.wait(waiting).unwrap_or_else(PoisonError::into_inner);
                    }
                };
                // A retry is checked here rather than when it's asked for, as looking at what it
                // works on can take a long while on a drive or share that has gone.
                let mut left_alone = Vec::new();
                if let Some(of) = job.retry_of.take() {
                    match crate::history::usable_retry(&job) {
                        Ok((usable, skipped)) => {
                            job = usable;
                            left_alone = skipped;
                        }
                        Err(why) => {
                            // Refused: the entry it came from keeps what's left, with the reason. If
                            // that entry has been cleared from the history meanwhile, this one
                            // stays instead, as a failure, so what's left isn't lost unseen.
                            {
                                let mut list = list.lock().unwrap_or_else(PoisonError::into_inner);
                                let original = list.iter().any(|transfer| transfer.id == of);
                                if original {
                                    list.retain(|transfer| transfer.id != id);
                                }
                                let target = if original { of } else { id };
                                if let Some(entry) = list.iter_mut().find(|transfer| transfer.id == target) {
                                    if !original {
                                        entry.state = TransferState::Failed;
                                        entry.message = format!("Nothing was tried again. {why}");
                                        entry.finished_at = Some(crate::history::now_ms());
                                    }
                                    entry.retry = Some(job);
                                    entry.note = Some(why);
                                }
                                keep(&saved, &list);
                            }
                            settle(&shared, &list);
                            ctx.request_repaint();
                            continue;
                        }
                    }
                }
                // How each item of a delete looks before any is deleted, so if it's cut off, a
                // retry later never deletes something new that has taken an item's place.
                if job.kind == JobKind::Delete {
                    left_alone.extend(job.leave_out_changed_since_asked());
                    job.note_how_they_look();
                }
                let skip = {
                    let mut list = list.lock().unwrap_or_else(PoisonError::into_inner);
                    let skip = match list.iter_mut().find(|transfer| transfer.id == id) {
                        Some(transfer) if transfer.stop_before_start => {
                            transfer.state = TransferState::Stopped;
                            transfer.message = "Stopped before it started".into();
                            transfer.retry = Some(job.clone());
                            transfer.job = None;
                            transfer.finished_at = Some(crate::history::now_ms());
                            true
                        }
                        Some(transfer) => {
                            transfer.state = TransferState::Running;
                            transfer.started = Some(Instant::now());
                            transfer.started_at = Some(crate::history::now_ms());
                            transfer.sources = job.paths().take(crate::history::MOST_SHOWN_SOURCES).cloned().collect();
                            transfer.source_count = job.item_count();
                            transfer.job = Some(job.clone());
                            false
                        }
                        None => false,
                    };
                    // Written down before anything is touched, so a crash part way is noticed.
                    keep(&saved, &list);
                    skip
                };
                if skip {
                    settle(&shared, &list);
                    ctx.request_repaint();
                    continue;
                }
                // Wait until "running" is on the disk, so a crash from here on is never taken
                // for a job that hadn't started.
                if let Some(journal) = &saved {
                    journal.flush();
                }
                stop.store(false, AtomicOrdering::Relaxed);
                hold.store(false, AtomicOrdering::Relaxed);
                running.store(id, AtomicOrdering::Relaxed);
                let started = Instant::now();
                // A job that fails on something it can't handle (a bug) is reported as failed, and the
                // list goes on: later jobs never wait behind it for ever. It isn't offered again, since
                // what it got to is unknown.
                let options = *chosen.lock().unwrap_or_else(PoisonError::into_inner);
                let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_job(&job, &shared, &stop, &hold, &ctx, options)));
                let mut result = ran.unwrap_or_else(|_| JobResult {
                    id,
                    message: "Something went wrong part way through, so it was stopped. Check what it had got to before trying again.".into(),
                    errors: 1,
                    undo: None,
                    stopped: false,
                    left: Vec::new(),
                    tried: Vec::new(),
                    left_steps: Vec::new(),
                    failures: Vec::new(),
                });
                result.id = id;
                running.store(0, AtomicOrdering::Relaxed);
                if !left_alone.is_empty() {
                    let they = if left_alone.len() == 1 { "it had" } else { "they had" };
                    result.message = format!("{}. {} left alone, as {they} changed since or couldn't be checked", result.message, left_alone.len());
                    left_alone.append(&mut result.failures);
                    left_alone.truncate(MOST_FAILURES);
                    result.failures = left_alone;
                }
                // How the results look now, so an undo later can tell whether they've changed.
                let record = result.undo.clone().map(crate::history::UndoRecord::taken);
                let anything_left = !result.left.is_empty() || !result.left_steps.is_empty();
                let retry = anything_left.then(|| {
                    let mut left = Job { sources: result.left.clone(), steps: result.left_steps.clone(), ..job.clone() };
                    // What's left of a delete keeps the look noted before it began, so anything
                    // changed by someone else meanwhile is still refused. Only what this job
                    // got to, and may have partly deleted, is noted again as it is now.
                    if left.kind == JobKind::Delete {
                        let tried: std::collections::HashSet<&PathBuf> = result.tried.iter().collect();
                        left.before.retain(|(path, _, _)| !tried.contains(path));
                        left.note_how_they_look();
                    }
                    left
                });
                {
                    let bytes = shared.lock().unwrap_or_else(PoisonError::into_inner).total;
                    let mut list = list.lock().unwrap_or_else(PoisonError::into_inner);
                    if let Some(transfer) = list.iter_mut().find(|transfer| transfer.id == id) {
                        transfer.state = if result.stopped {
                            TransferState::Stopped
                        } else if result.errors > 0 {
                            TransferState::Failed
                        } else {
                            TransferState::Done
                        };
                        transfer.message = result.message.clone();
                        transfer.retry = retry;
                        transfer.took = Some(started.elapsed());
                        transfer.failures = result.failures.clone();
                        transfer.errors = result.errors;
                        transfer.bytes = bytes;
                        transfer.undo = record;
                        transfer.job = None;
                        transfer.finished_at = Some(crate::history::now_ms());
                    }
                    if let Some(undo) = job.undo.as_ref().filter(|_| result.errors == 0 && !result.stopped) {
                        if let Some(original) = list.iter_mut().find(|transfer| transfer.id == undo.of) {
                            original.undone = true;
                        }
                    }
                    crate::history::prune(&mut list, crate::history::now_ms());
                    keep(&saved, &list);
                }
                let mut state = shared.lock().unwrap_or_else(PoisonError::into_inner);
                state.running = false;
                state.finished.push(result);
                drop(state);
                ctx.request_repaint();
            }
        });
        Worker { waiting, options, progress, cancel, paused, transfers, running_id, next_id: AtomicU64::new(next_id), journal, history_note: None }
    }

    pub fn submit(&self, job: Job) {
        self.queue(job);
    }

    /// Queues a job; returns its id in the transfer list.
    pub fn queue(&self, mut job: Job) -> u64 {
        job.note_first_look();
        let id = self.next_id.fetch_add(1, AtomicOrdering::Relaxed);
        let mut transfer = Transfer::new(id, job_title(&job), job.kind);
        transfer.sources = job.paths().take(crate::history::MOST_SHOWN_SOURCES).cloned().collect();
        transfer.source_count = job.item_count();
        transfer.dest = job.dest.clone();
        transfer.job = Some(job.clone());
        {
            let mut list = self.transfers.lock().unwrap_or_else(PoisonError::into_inner);
            list.push(transfer);
            keep(&self.journal, &list);
        }
        self.progress.lock().unwrap_or_else(PoisonError::into_inner).running = true;
        let (lock, ready) = &*self.waiting;
        lock.lock().unwrap_or_else(PoisonError::into_inner).push_back((id, job));
        ready.notify_one();
        id
    }

    /// Writes down renames done straight away, which don't go through the queue. Gives back the
    /// entry's id when they can be undone.
    pub fn record_renames(&self, plan: &[(PathBuf, String)], outcome: &Result<usize, String>) -> Option<u64> {
        let id = self.next_id.fetch_add(1, AtomicOrdering::Relaxed);
        let title = match plan {
            [(old, new)] => format!("Renaming \"{}\" to \"{new}\"", old.file_name().unwrap_or(old.as_os_str()).to_string_lossy()),
            _ => format!("Renaming {} {}", plan.len(), plural(plan.len())),
        };
        let mut transfer = Transfer::new(id, title, JobKind::Rename);
        transfer.sources = plan.iter().take(crate::history::MOST_SHOWN_SOURCES).map(|(old, _)| old.clone()).collect();
        transfer.source_count = plan.len();
        transfer.started_at = Some(transfer.queued_at);
        transfer.finished_at = Some(transfer.queued_at);
        match outcome {
            Ok(count) => {
                transfer.state = TransferState::Done;
                transfer.message = format!("Renamed {count} {}", plural(*count));
                transfer.undo = Some(crate::history::UndoRecord::taken(UndoStep::renames(plan)));
            }
            Err(message) => {
                transfer.state = TransferState::Failed;
                transfer.message = format!("Nothing was renamed. {message}");
                transfer.errors = 1;
                transfer.failures = vec![message.clone()];
            }
        }
        let undoable = transfer.undo.is_some();
        let mut list = self.transfers.lock().unwrap_or_else(PoisonError::into_inner);
        list.push(transfer);
        crate::history::prune(&mut list, crate::history::now_ms());
        keep(&self.journal, &list);
        undoable.then_some(id)
    }

    /// Stops a job, whether it's running or still waiting its turn.
    pub fn stop(&self, id: u64) {
        if self.running_id.load(AtomicOrdering::Relaxed) == id {
            self.cancel.store(true, AtomicOrdering::Relaxed);
        } else if let Some(transfer) = self.transfers.lock().unwrap_or_else(PoisonError::into_inner).iter_mut().find(|transfer| transfer.id == id && transfer.state == TransferState::Queued) {
            transfer.stop_before_start = true;
        }
    }

    /// Moves a waiting job one place earlier or later in the queue (or to the front, with `to_front`).
    /// The transfer list follows, so it shows the order they'll run in. Gives back whether it moved.
    pub fn move_waiting(&self, id: u64, earlier: bool, to_front: bool) -> bool {
        let (lock, _) = &*self.waiting;
        let mut waiting = lock.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(at) = waiting.iter().position(|(waiting_id, _)| *waiting_id == id) else { return false };
        let to = match (earlier, to_front) {
            (_, true) => 0,
            (true, false) if at > 0 => at - 1,
            (false, false) if at + 1 < waiting.len() => at + 1,
            _ => return false,
        };
        if to == at {
            return false;
        }
        let job = waiting.remove(at).expect("found above");
        waiting.insert(to, job);
        let order: Vec<u64> = waiting.iter().map(|(id, _)| *id).collect();
        drop(waiting);
        // The list's waiting entries take the same order, in the places waiting entries had.
        let mut list = self.transfers.lock().unwrap_or_else(PoisonError::into_inner);
        let slots: Vec<usize> = list.iter().enumerate().filter(|(_, transfer)| order.contains(&transfer.id)).map(|(at, _)| at).collect();
        let mut queued: Vec<Transfer> = Vec::with_capacity(slots.len());
        for &slot in slots.iter().rev() {
            queued.push(list.remove(slot));
        }
        queued.sort_by_key(|transfer| order.iter().position(|id| *id == transfer.id).unwrap_or(usize::MAX));
        for (slot, transfer) in slots.into_iter().zip(queued) {
            list.insert(slot, transfer);
        }
        // Saved, so the history shows the order they were left in.
        keep(&self.journal, &list);
        true
    }

    /// Runs again what a failed, stopped or interrupted job didn't finish, leaving out anything
    /// that's no longer there or, for a delete, has changed since. That's checked when the retry
    /// starts, on the worker's thread, never here: a share that has gone can take a long while to
    /// answer. If nothing is left to do then, the retry is dropped from the list and the entry it
    /// came from keeps what's left, with the reason.
    pub fn retry(&self, id: u64) -> Result<u64, String> {
        let job = {
            let mut list = self.transfers.lock().unwrap_or_else(PoisonError::into_inner);
            let transfer = list.iter_mut().find(|transfer| transfer.id == id).ok_or("That's no longer in the history.")?;
            let mut job = transfer.retry.take().ok_or("Nothing is left to try again.")?;
            transfer.note = None;
            job.retry_of = Some(id);
            job
        };
        Ok(self.queue(job))
    }

    /// Takes back a finished job. The checks that nothing has changed since happen when the undo
    /// runs, and if any fail nothing at all is undone.
    pub fn undo(&self, id: u64) -> Result<u64, String> {
        let job = {
            let mut list = self.transfers.lock().unwrap_or_else(PoisonError::into_inner);
            let underway = list.iter().any(|other| other.state.is_active() && other.job.as_ref().and_then(|job| job.undo.as_ref()).is_some_and(|undo| undo.of == id));
            let transfer = list.iter_mut().find(|transfer| transfer.id == id).ok_or("That's no longer in the history.")?;
            let problem = if transfer.undone {
                Some("That's already been undone.")
            } else if transfer.state.is_active() {
                Some("That can be undone once it's finished.")
            } else if underway {
                Some("That's already being undone.")
            } else if transfer.undo.is_none() {
                Some("That can't be undone.")
            } else {
                None
            };
            if let Some(problem) = problem {
                transfer.note = Some(problem.to_owned());
                return Err(problem.to_owned());
            }
            transfer.note = None;
            let record = transfer.undo.clone().expect("checked above");
            Job { undo: Some(Box::new(crate::history::UndoJob { of: id, title: transfer.title.clone(), record })), ..Job::new(JobKind::Undo, Vec::new(), None) }
        };
        Ok(self.queue(job))
    }

    /// Forgets every finished job. Nothing on the disk is touched.
    pub fn clear_finished(&self) {
        let mut list = self.transfers.lock().unwrap_or_else(PoisonError::into_inner);
        list.retain(|transfer| transfer.state.is_active());
        keep(&self.journal, &list);
    }

    /// Waits a moment for the history to be written, as when Waypoint closes.
    pub fn flush_history(&self) {
        if let Some(journal) = &self.journal {
            journal.flush();
        }
    }

    /// Why the history couldn't be saved last time, if it couldn't.
    pub fn history_problem(&self) -> Option<String> {
        self.journal.as_ref().and_then(|journal| journal.problem())
    }

    /// The history is kept between runs.
    pub fn keeps_history(&self) -> bool {
        self.journal.is_some()
    }

    /// Whether a job is running, held or waiting.
    pub fn is_busy(&self) -> bool {
        let running = self.progress.lock().unwrap_or_else(PoisonError::into_inner).running;
        running || self.transfers.lock().unwrap_or_else(PoisonError::into_inner).iter().any(|transfer| transfer.state.is_active())
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(AtomicOrdering::Relaxed)
    }

    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, AtomicOrdering::Relaxed);
    }
}

pub(crate) const STOPPED: &str = "Stopped.";

struct Run<'a> {
    shared: &'a Mutex<Progress>,
    stop: &'a AtomicBool,
    paused: &'a AtomicBool,
    ctx: &'a egui::Context,
    last_update: Instant,
    done: u64,
    /// Each copied file is flushed to the disk before it counts, as a move removes the original after.
    durable: bool,
    options: TransferOptions,
    files_done: u64,
    file_done: u64,
    file_total: u64,
    skipped: u64,
    errors: u64,
    /// Older files replaced (now in the trash), which keeps the job from being undone.
    replaced: u64,
    doing: &'static str,
    /// Since when bytes have been counted against the speed limit, and how many.
    limit_from: Instant,
    limited: u64,
}

impl<'a> Run<'a> {
    fn new(shared: &'a Mutex<Progress>, stop: &'a AtomicBool, paused: &'a AtomicBool, ctx: &'a egui::Context, durable: bool, options: TransferOptions) -> Run<'a> {
        Run { shared, stop, paused, ctx, last_update: Instant::now(), done: 0, durable, options, files_done: 0, file_done: 0, file_total: 0, skipped: 0, errors: 0, replaced: 0, doing: "", limit_from: Instant::now(), limited: 0 }
    }

    /// A file starts: its progress begins at nothing.
    fn begin_file(&mut self, size: u64) {
        self.file_done = 0;
        self.file_total = size;
    }

    /// A file is finished.
    fn end_file(&mut self) {
        self.files_done += 1;
        self.file_done = self.file_total;
    }

    /// Waits as long as the speed limit asks, in short steps so Stop is heard.
    fn keep_to_limit(&mut self, amount: u64) {
        let limit = self.options.limit;
        if limit == 0 {
            return;
        }
        self.limited += amount;
        loop {
            let due = Duration::from_secs_f64(self.limited as f64 / limit as f64);
            let elapsed = self.limit_from.elapsed();
            if elapsed >= due || self.stopped() {
                break;
            }
            std::thread::sleep((due - elapsed).min(Duration::from_millis(100)));
        }
        // Counted afresh now and then, so a pause doesn't turn into a burst afterwards.
        if self.limit_from.elapsed() > Duration::from_secs(10) {
            self.limit_from = Instant::now();
            self.limited = 0;
        }
    }

    /// Also where a paused job waits.
    fn stopped(&self) -> bool {
        while self.paused.load(AtomicOrdering::Relaxed) && !self.stop.load(AtomicOrdering::Relaxed) {
            std::thread::sleep(Duration::from_millis(50));
        }
        self.stop.load(AtomicOrdering::Relaxed)
    }

    /// Bytes really copied: counted, and held to the speed limit. (Renames, skips and the like
    /// only `advance`, as they move nothing.)
    fn copied(&mut self, amount: u64, label: &OsStr) {
        self.keep_to_limit(amount);
        self.advance(amount, label);
    }

    fn advance(&mut self, amount: u64, label: &OsStr) {
        self.done += amount;
        self.file_done += amount;
        if self.last_update.elapsed() >= Duration::from_millis(50) {
            let mut state = self.shared.lock().unwrap_or_else(PoisonError::into_inner);
            state.done = self.done;
            state.label = label.to_string_lossy().into_owned();
            state.files_done = self.files_done;
            state.file_done = self.file_done;
            state.file_total = self.file_total;
            state.skipped = self.skipped;
            state.errors = self.errors;
            state.doing = self.doing.to_owned();
            drop(state);
            self.ctx.request_repaint();
            self.last_update = Instant::now();
        }
    }
}

fn run_job(job: &Job, shared: &Mutex<Progress>, stop: &AtomicBool, paused: &AtomicBool, ctx: &egui::Context, options: TransferOptions) -> JobResult {
    {
        let mut state = shared.lock().unwrap_or_else(PoisonError::into_inner);
        state.running = true;
        let finished = std::mem::take(&mut state.finished);
        *state = Progress { running: true, label: "Getting ready…".into(), finished, ..Progress::default() };
    }
    ctx.request_repaint();
    // Timed for the Show timings overlay, and only while it's showing.
    let resize_started = (job.kind == JobKind::Resize && crate::timings::on()).then(Instant::now);
    let total = match job.kind {
        JobKind::Copy | JobKind::Move | JobKind::Duplicate => job.sources.iter().map(|s| measure(s, stop)).sum(),
        JobKind::Trash | JobKind::Delete | JobKind::Link | JobKind::Resize => job.sources.len() as u64,
        JobKind::Extract => job.sources.iter().map(|source| fs::metadata(source).map_or(0, |meta| meta.len())).sum(),
        JobKind::Restore | JobKind::Purge => job.items.len() as u64,
        JobKind::Rename => 0,
        JobKind::Undo => job.undo.as_ref().map_or(0, |undo| undo.record.step.results().len() as u64),
        JobKind::Sync => job
            .steps
            .iter()
            .map(|step| match step {
                SyncStep::Copy { from, .. } => measure(from, stop),
                SyncStep::Trash { .. } => 1,
            })
            .sum(),
    };
    let files_total = if matches!(job.kind, JobKind::Copy | JobKind::Move | JobKind::Duplicate) { job.sources.iter().map(|source| count_files(source, stop)).sum() } else { 0 };
    {
        let mut state = shared.lock().unwrap_or_else(PoisonError::into_inner);
        state.total = total;
        state.files_total = files_total;
    }
    // The taken-name choice is for plain copies and moves; jobs that name their results (organizing)
    // and duplicates always keep both.
    let options = if job.names.is_empty() && matches!(job.kind, JobKind::Copy | JobKind::Move) { options } else { TransferOptions { conflict: Conflict::KeepBoth, ..options } };
    let mut run = Run::new(shared, stop, paused, ctx, matches!(job.kind, JobKind::Move | JobKind::Undo | JobKind::Sync), options);
    let mut left = Vec::new();
    let mut tried = Vec::new();
    let mut left_steps = Vec::new();

    let mut errors = 0;
    let mut first_error = None;
    let mut failures: Vec<String> = Vec::new();
    let mut finished = 0;
    let mut moved = Vec::new();
    let mut placed = Vec::new();
    let mut created = Vec::new();
    let mut already_small = 0;
    if matches!(job.kind, JobKind::Restore | JobKind::Purge) {
        let outcome = if job.kind == JobKind::Restore {
            crate::fsextra::restore_items(job.items.clone())
        } else {
            crate::fsextra::purge_items(job.items.clone())
        };
        match outcome {
            Ok(()) => finished = job.items.len(),
            Err(message) => {
                errors = 1;
                failures.push(message.clone());
                first_error = Some(message);
            }
        }
    }
    let mut undid = None;
    if let Some(undo) = &job.undo {
        let outcome = undo_now(&undo.record, &mut run, &|path: &Path| trash::delete(path).map_err(|e| e.to_string()));
        undid = Some(match &outcome {
            Ok(count) => format!("Undone: {}", undone_words(&undo.record.step, *count)),
            Err((0, message)) => format!("Not undone. {message}"),
            Err((count, message)) => format!("Only partly undone: {}. Then: {message}", undone_words(&undo.record.step, *count)),
        });
        finished = *outcome.as_ref().unwrap_or_else(|(count, _)| count);
        if let Err((_, message)) = outcome {
            errors = 1;
            failures.push(message);
        }
    }
    for (at, step) in job.steps.iter().enumerate() {
        if run.stopped() {
            left_steps.extend(job.steps[at..].iter().cloned());
            break;
        }
        match apply_step(step, &mut run, &|path: &Path| trash::delete(path).map_err(|e| e.to_string())) {
            Ok(()) => finished += 1,
            Err(_) if run.stopped() => left_steps.push(step.clone()),
            Err(message) => {
                errors += 1;
                left_steps.push(step.clone());
                let path = match step {
                    SyncStep::Copy { from, .. } => from,
                    SyncStep::Trash { path, .. } => path,
                };
                let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
                let line = format!("{name}: {message}");
                if failures.len() < MOST_FAILURES {
                    failures.push(line.clone());
                }
                first_error.get_or_insert(line);
                if ends_the_job(&message) {
                    left_steps.extend(job.steps[at + 1..].iter().cloned());
                    break;
                }
            }
        }
    }
    // Pictures are resized several at once, so they have a loop of their own.
    let in_turn: &[PathBuf] = if job.kind == JobKind::Resize { &[] } else { &job.sources };
    if job.kind == JobKind::Resize {
        let halted = AtomicBool::new(false);
        // Also where a paused job waits, before it starts another picture.
        let stopped = || {
            while paused.load(AtomicOrdering::Relaxed) && !stop.load(AtomicOrdering::Relaxed) {
                std::thread::sleep(Duration::from_millis(50));
            }
            stop.load(AtomicOrdering::Relaxed) || halted.load(AtomicOrdering::Relaxed)
        };
        let refusal = |source: &Path| {
            if crate::remote::is_remote(source) {
                Some("That can't be done on a server. Copy it here first.")
            } else {
                crate::archive::inside(source).then_some("Archives are read only here. Copy things out of them first.")
            }
        };
        let mut at = 0;
        let mut settle = |source: &Path, made: crate::resize::Made| match made {
            Ok(made) => {
                run.advance(1, source.file_name().unwrap_or_default());
                match made {
                    Some(target) => created.push(target),
                    None => already_small += 1,
                }
                finished += 1;
            }
            // Stopped part way: not a failure, but still to do.
            Err(_) if stop.load(AtomicOrdering::Relaxed) => {
                left.push(source.to_path_buf());
                tried.push(source.to_path_buf());
            }
            Err(message) => {
                errors += 1;
                run.errors += 1;
                left.push(source.to_path_buf());
                tried.push(source.to_path_buf());
                let name = source.file_name().unwrap_or(source.as_os_str()).to_string_lossy().into_owned();
                let line = format!("{name}: {message}");
                if failures.len() < MOST_FAILURES {
                    failures.push(line.clone());
                }
                first_error.get_or_insert(line);
                if ends_the_job(&message) {
                    halted.store(true, AtomicOrdering::Relaxed);
                }
            }
        };
        while at < job.sources.len() && !stopped() {
            if let Some(why) = refusal(&job.sources[at]) {
                settle(&job.sources[at], Err(why.to_owned()));
                at += 1;
                continue;
            }
            let together = job.sources[at..].iter().take_while(|source| refusal(source).is_none()).count();
            let pictures = &job.sources[at..at + together];
            match &job.resize {
                Some(spec) => crate::resize::resize_many(pictures, spec, crate::resize::workers(), &stopped, &mut |source, made| {
                    settle(source, made);
                    at += 1;
                }),
                None => at += together,
            }
        }
        left.extend(job.sources[at..].iter().cloned());
    }
    let wanted = job.wanted_names();
    for (at, source) in in_turn.iter().enumerate() {
        if !left_steps.is_empty() && ends_the_job(first_error.as_deref().unwrap_or_default()) {
            left.extend(job.sources[at..].iter().cloned());
            break;
        }
        if run.stopped() {
            left.extend(job.sources[at..].iter().cloned());
            break;
        }
        let label = source.file_name().unwrap_or_default().to_owned();
        let outcome = match (job.kind, job.dest.as_deref()) {
            // A damaged history can lose where a job was going; it's never guessed.
            (JobKind::Copy | JobKind::Move | JobKind::Link, None) => Err("It isn't known where this was going.".to_owned()),
            // To, from or between servers: the same queue, progress, Stop and retry, through the
            // remote layer, which keeps the same promises (no replacing, nothing half-made left).
            (JobKind::Copy | JobKind::Move, Some(dest)) if crate::remote::is_remote(source) || crate::remote::is_remote(dest) => {
                // Within one server: renamed there, not copied down and back.
                if job.kind == JobKind::Move {
                    if let Some(moved) = crate::remote::transfer::move_within(source, dest, wanted.get(source.as_path()).copied()) {
                        run.advance(1, &label);
                        match moved {
                            Ok(_) => {
                                finished += 1;
                                continue;
                            }
                            Err(why) => {
                                errors += 1;
                                run.errors += 1;
                                left.push(source.clone());
                                tried.push(source.clone());
                                let name = source.file_name().unwrap_or(source.as_os_str()).to_string_lossy().into_owned();
                                if failures.len() < MOST_FAILURES {
                                    failures.push(format!("{name}: {why}"));
                                }
                                first_error.get_or_insert(why);
                                continue;
                            }
                        }
                    }
                }
                let before = if crate::remote::is_remote(source) { None } else { snapshot(source) };
                let size_before = crate::remote::is_remote(source).then(|| crate::remote::transfer::measure(source));
                let copied = crate::remote::transfer::copy(source, dest, wanted.get(source.as_path()).copied(), run.durable, &mut |bytes, name| {
                    run.copied(bytes, OsStr::new(name));
                    !run.stopped()
                });
                match (job.kind, copied) {
                    // A remote original changed while it was copied keeps both, as local ones do.
                    (JobKind::Move, Ok(_)) if size_before.is_some_and(|size| crate::remote::transfer::measure(source) != size) => Err("It changed on the server while it was being copied, so both are kept.".to_owned()),
                    (JobKind::Move, Ok(target)) => crate::remote::transfer::remove_original(source, before.as_ref(), &target),
                    (_, copied) => copied.map(|_| ()),
                }
            }
            (JobKind::Delete, _) if crate::remote::is_remote(source) => crate::remote::transfer::delete(source).map(|()| run.advance(1, &label)),
            (JobKind::Duplicate, _) if crate::remote::is_remote(source) => match crate::remote::parent(source) {
                Some(parent) => crate::remote::transfer::copy(source, &parent, None, false, &mut |bytes, name| {
                    run.copied(bytes, OsStr::new(name));
                    !run.stopped()
                })
                .map(|_| ()),
                None => Err("This can't be duplicated.".to_owned()),
            },
            (JobKind::Trash, _) if crate::remote::is_remote(source) => Err("Servers have no trash. Use Delete permanently.".to_owned()),
            (JobKind::Link | JobKind::Extract, _) if crate::remote::is_remote(source) => Err("That can't be done on a server. Copy it here first.".to_owned()),
            // Out of an archive: what's copied is extracted.
            (JobKind::Copy, Some(dest)) if crate::archive::inside(source) => match crate::archive::split(source) {
                Some((archive, inner)) => crate::archive::extract(&archive, &inner, dest, run.stop, &mut |bytes| { run.advance(bytes, &label); !run.stopped() }).map(|target| created.push(target)),
                None => Ok(()),
            },
            _ if crate::archive::inside(source) => Err("Archives are read only here. Copy things out of them first.".to_owned()),
            (JobKind::Extract, _) => {
                let dest = source.parent().unwrap_or(Path::new("."));
                crate::archive::extract(source, "", dest, run.stop, &mut |bytes| { run.advance(bytes, &label); !run.stopped() }).map(|target| created.push(target))
            }
            (JobKind::Copy, Some(dest)) => copy_into(source, dest, wanted.get(source.as_path()).copied(), &mut run).map(|target| created.extend(target)),
            (JobKind::Move, Some(dest)) => move_into(source, dest, wanted.get(source.as_path()).copied(), &mut run).map(|target| match (target, source.parent()) {
                // Kept its name: it goes back into the folder it came from.
                (Some(target), Some(parent)) if job.names.is_empty() && target.file_name() == source.file_name() => moved.push((target, parent.to_path_buf())),
                // Given a new name, or another one because its own was taken where it went: it
                // goes back to exactly where it was, under its old name.
                (Some(target), _) => placed.push((target, source.clone())),
                _ => {}
            }),
            (JobKind::Trash, _) => trash_one(source, &mut run),
            (JobKind::Delete, _) => delete_one(source, &mut run),
            (JobKind::Duplicate, _) => match source.parent() {
                Some(parent) => copy_into(source, parent, None, &mut run).map(|target| created.extend(target)),
                None => Err("This can't be duplicated.".to_owned()),
            },
            (JobKind::Link, Some(dest)) => {
                if cfg!(windows) {
                    // A real Windows shortcut, as the original makes, which needs no special rights.
                    match shortcut_path(dest, source) {
                        Some(target) => crate::system::create_shortcut(source, &target).map(|()| created.push(target)),
                        None => Err("There are already ten shortcuts to this here.".to_owned()),
                    }
                } else {
                    let name = source.file_name().unwrap_or(source.as_os_str());
                    let target = unique_path(dest, name);
                    crate::fsextra::make_link(source, &target).map(|()| created.push(target))
                }
            }
            (JobKind::Restore | JobKind::Purge | JobKind::Sync | JobKind::Rename | JobKind::Undo | JobKind::Resize, _) => Ok(()),
        };
        match outcome {
            Ok(()) => finished += 1,
            // Stopped part way: not a failure, but still to do.
            Err(_) if run.stopped() => {
                left.push(source.clone());
                tried.push(source.clone());
            }
            Err(message) => {
                errors += 1;
                run.errors += 1;
                left.push(source.clone());
                tried.push(source.clone());
                let name = source.file_name().unwrap_or(source.as_os_str()).to_string_lossy().into_owned();
                let line = format!("{name}: {message}");
                if failures.len() < MOST_FAILURES {
                    failures.push(line.clone());
                }
                first_error.get_or_insert(line);
                if ends_the_job(&message) {
                    left.extend(job.sources[at + 1..].iter().cloned());
                    break;
                }
            }
        }
    }

    let verb = match job.kind {
        JobKind::Copy => "Copied",
        JobKind::Move => "Moved",
        JobKind::Trash => {
            if cfg!(windows) {
                "Moved to the Recycle Bin:"
            } else {
                "Moved to the Trash:"
            }
        }
        JobKind::Delete => "Deleted",
        JobKind::Duplicate => "Duplicated",
        JobKind::Link => "Made shortcuts for",
        JobKind::Restore => "Restored",
        JobKind::Purge => "Removed for good",
        JobKind::Resize => "Made resized copies of",
        JobKind::Sync => "Synced",
        JobKind::Extract => "Extracted",
        JobKind::Rename => "Renamed",
        JobKind::Undo => "Undid",
    };
    let cancelled = run.stopped();
    finished -= already_small;
    if let Some(started) = resize_started {
        crate::timings::note_resize(started.elapsed(), created.len() as u32);
    }
    let mut message = format!("{verb} {finished} {}", plural(finished));
    if already_small > 0 {
        message = format!("{message}. {already_small} already small enough");
    }
    if cancelled {
        message = format!("Stopped. {message}");
    }
    if let Some(error) = first_error {
        message = format!("{message}. {errors} failed. {error}");
    }
    if let Some(undid) = undid {
        message = undid;
    }
    // Some kept their names and some didn't: all are written down by exactly where they were.
    if !moved.is_empty() && !placed.is_empty() {
        placed.extend(moved.drain(..).map(|(now, from)| {
            let was = from.join(now.file_name().unwrap_or_default());
            (now, was)
        }));
    }
    // A job that replaced older files can't be undone by putting things back: the older ones are
    // in the trash, to be restored from there, which is said.
    let undo = if run.replaced > 0 {
        None
    } else if !moved.is_empty() {
        Some(UndoStep::Moved(moved))
    } else if !placed.is_empty() {
        Some(UndoStep::Placed(placed))
    } else if !created.is_empty() {
        Some(UndoStep::Created(created))
    } else {
        None
    };
    JobResult { id: 0, message, errors, undo, stopped: cancelled, left, tried, left_steps, failures }
}

/// "2 items moved back", and so on.
fn undone_words(step: &UndoStep, count: usize) -> String {
    let what = match step {
        UndoStep::Renamed(_) => "renamed back",
        UndoStep::Moved(_) | UndoStep::Placed(_) => "moved back",
        UndoStep::Created(_) if cfg!(windows) => "moved to the Recycle Bin",
        UndoStep::Created(_) => "moved to the Trash",
    };
    format!("{count} {} {what}", plural(count))
}

/// Takes back a finished job. Everything is checked first (see `history::check_undo`), and if
/// anything has changed since the job ended, or something new is where an item would go back to,
/// nothing at all is done. Nothing is ever replaced: moves go back with the never-replace
/// placement, and what was made is only discarded once it's known to be unchanged. Gives the
/// number of items undone, or how many were before something went wrong, with what did.
fn undo_now(record: &crate::history::UndoRecord, run: &mut Run, discard: &dyn Fn(&Path) -> Result<(), String>) -> Result<usize, (usize, String)> {
    crate::history::check_undo(record).map_err(|why| (0, why))?;
    let named = |path: &Path| path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
    let mut done = 0;
    match &record.step {
        UndoStep::Created(paths) => {
            for path in paths {
                if run.stopped() {
                    return Err((done, STOPPED.to_owned()));
                }
                discard(path).map_err(|why| (done, format!("{}: {why}", named(path))))?;
                done += 1;
                run.advance(1, path.file_name().unwrap_or_default());
            }
        }
        UndoStep::Moved(list) => {
            for (now, from) in list {
                if run.stopped() {
                    return Err((done, STOPPED.to_owned()));
                }
                let back = from.join(now.file_name().unwrap_or_default());
                move_back(now, &back, run).map_err(|why| (done, format!("{}: {why}", named(now))))?;
                done += 1;
                run.advance(1, now.file_name().unwrap_or_default());
            }
        }
        UndoStep::Placed(list) => {
            for (now, was) in list {
                if run.stopped() {
                    return Err((done, STOPPED.to_owned()));
                }
                move_back(now, was, run).map_err(|why| (done, format!("{}: {why}", named(now))))?;
                done += 1;
                run.advance(1, now.file_name().unwrap_or_default());
            }
        }
        UndoStep::Renamed(list) => done = crate::fsextra::run_batch(list).map_err(|why| (0, why))?,
    }
    Ok(done)
}

/// Moves something back to where it was, never over anything. Across disks it's copied under a
/// temporary name first, put in place only once whole, and only then removed from where it is.
fn move_back(now: &Path, back: &Path, run: &mut Run) -> Result<(), String> {
    match place_or_recase(now, back) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {
            let before = snapshot(now);
            let staged = partial_path(back);
            let _active = Active::new(&staged);
            copy_tree(now, &staged, run)?;
            if let Err(error) = crate::fsguard::place_new(&staged, back) {
                remove_unfinished(&staged);
                return Err(describe_error(&error));
            }
            remove_if_unchanged(now, before.as_ref(), back)
        }
        Err(error) => Err(describe_error(&error)),
    }
}

/// Moves `from` to `to` without ever replacing anything, as `fsguard::place_new` does, except
/// that changing only the letter case of a name is allowed where the disk ignores case: there
/// `to` is `from` itself, which is only ever checked by asking the disk whether they're one file.
pub(crate) fn place_or_recase(from: &Path, to: &Path) -> io::Result<()> {
    if from != to && crate::history::same_place(from, to) {
        let one_file = match (fs::symlink_metadata(from), fs::symlink_metadata(to)) {
            (Ok(from_meta), Ok(to_meta)) => {
                let from_id = crate::fsguard::identity(from, &from_meta);
                from_id.is_some() && from_id == crate::fsguard::identity(to, &to_meta)
            }
            _ => false,
        };
        if one_file {
            // The same file under another case: renaming it can't replace anything else.
            return fs::rename(from, to);
        }
    }
    crate::fsguard::place_new(from, to)
}

/// What the disk calls a file: its drive and its number there. Only ever compared for sameness.
pub type FileId = (u64, u64);

/// What the disk calls a file or folder, not following a link, so two with the same size and
/// time are still told apart. Linux hands a freed file number straight to the next new file, so
/// there the number is mixed with when the item was made: a file deleted and made again never
/// matches, while editing it, changing its permissions or tagging it doesn't change it. Where a disk
/// doesn't keep that, the time its details last changed is used instead. (Windows numbers carry
/// their own reuse count.)
pub(crate) fn identity_of(path: &Path) -> Option<FileId> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = fs::symlink_metadata(path).ok()?;
        // A fixed mix (not std's hasher, which may change), since notes are saved between runs.
        let mix = |mut x: u64| {
            x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            x ^ (x >> 31)
        };
        let (secs, nanos) = meta
            .created()
            .ok()
            .and_then(|born| born.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or((meta.ctime() as u64, meta.ctime_nsec() as u64), |since| (since.as_secs(), u64::from(since.subsec_nanos())));
        let made = mix(secs ^ mix(nanos));
        Some((meta.dev(), mix(meta.ino() ^ made)))
    }
    #[cfg(not(unix))]
    {
        crate::fsguard::own_identity(path)
    }
}

/// Removes what has just been copied elsewhere, but only if it still looks as it did before the
/// copy began. Anything edited meanwhile is kept, so the edit isn't lost, and both are left.
pub(crate) fn remove_if_unchanged(path: &Path, before: Option<&Snapshot>, copy: &Path) -> Result<(), String> {
    if before.is_none() || snapshot(path).as_ref() != before {
        let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
        return Err(format!("\"{name}\" changed while it was being copied, so both are kept: the copy at {}, and the changed one where it was.", copy.display()));
    }
    remove_path(path).map_err(|e| describe_error(&e))
}

/// Refuses if `path` doesn't look as it did when the folders were compared.
fn unchanged(path: &Path, was: Option<&Snapshot>) -> Result<(), String> {
    let now = snapshot(path);
    if now.as_ref() == was {
        return Ok(());
    }
    let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
    Err(match (was, now) {
        (None, Some(_)) => format!("Something called \"{name}\" has appeared there since the comparison. Compare again."),
        (Some(_), None) => format!("\"{name}\" has gone since the comparison. Compare again."),
        _ => format!("\"{name}\" has changed since the comparison. Compare again."),
    })
}

/// Carries out one step of a sync. Both sides are checked against the comparison first, and again
/// just before anything is replaced, so nothing changed since is ever overwritten or trashed. A
/// replaced item is only discarded once its new copy is whole, and the new copy only takes the
/// name after that, never over something new, so a failure at any point loses nothing.
fn apply_step(step: &SyncStep, run: &mut Run, discard: &dyn Fn(&Path) -> Result<(), String>) -> Result<(), String> {
    match step {
        SyncStep::Trash { path, was } => {
            unchanged(path, Some(was))?;
            discard(path)?;
            run.advance(1, path.file_name().unwrap_or_default());
            Ok(())
        }
        SyncStep::Copy { from, to, from_was, to_was } => {
            unchanged(from, Some(from_was))?;
            unchanged(to, to_was.as_ref())?;
            let parent = to.parent().ok_or("This can't be copied there.")?;
            let name = to.file_name().ok_or("This can't be copied there.")?;
            fs::create_dir_all(parent).map_err(|e| describe_error(&e))?;
            if to_was.is_none() {
                // Copying makes the folder or places the file only if nothing is there.
                copy_tree(from, to, run)?;
                // Made here just now, so it's this copy's own to take away again.
                if let Err(error) = unchanged(from, Some(from_was)) {
                    remove_unfinished(to);
                    return Err(error);
                }
                return Ok(());
            }
            let staged = unique_path(parent, OsStr::new(&format!(".{}.waypoint-sync", name.to_string_lossy())));
            let _active = Active::new(&staged);
            let ready = copy_tree(from, &staged, run).and_then(|()| unchanged(from, Some(from_was))).and_then(|()| unchanged(to, to_was.as_ref())).and_then(|()| discard(to));
            if let Err(error) = ready {
                remove_unfinished(&staged);
                return Err(error);
            }
            crate::fsguard::place_new(&staged, to).map_err(|e| format!("{} The new copy is kept as {}.", describe_error(&e), staged.display()))
        }
    }
}

fn plural(count: usize) -> &'static str {
    if count == 1 {
        "item"
    } else {
        "items"
    }
}

/// How many files (not folders) are below a path, for "3 of 120 files". Stops counting at a million.
fn count_files(path: &Path, stop: &AtomicBool) -> u64 {
    if crate::remote::is_remote(path) {
        return 0;
    }
    let Ok(meta) = fs::symlink_metadata(path) else { return 0 };
    if !meta.is_dir() {
        return 1;
    }
    let mut count = 0;
    let mut waiting = vec![path.to_path_buf()];
    while let Some(dir) = waiting.pop() {
        let Ok(read) = fs::read_dir(&dir) else { continue };
        for item in read.flatten() {
            if stop.load(AtomicOrdering::Relaxed) || count > 1_000_000 {
                return count;
            }
            match item.file_type() {
                Ok(kind) if kind.is_dir() => waiting.push(item.path()),
                _ => count += 1,
            }
        }
    }
    count
}

/// Total bytes below a path, plus one per item so that empty files still move the progress bar.
fn measure(path: &Path, stop: &AtomicBool) -> u64 {
    if crate::remote::is_remote(path) {
        return crate::remote::transfer::measure(path);
    }
    let Ok(meta) = fs::symlink_metadata(path) else { return 0 };
    if !meta.is_dir() {
        return meta.len() + 1;
    }
    let mut total = 1;
    if let Ok(read) = fs::read_dir(path) {
        for item in read.flatten() {
            if stop.load(AtomicOrdering::Relaxed) {
                return total;
            }
            total += measure(&item.path(), stop);
        }
    }
    total
}

fn resolved(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// A folder can't be placed inside itself.
fn check_not_inside_itself(source: &Path, dest_dir: &Path) -> Result<(), String> {
    let is_real_dir = fs::symlink_metadata(source).map(|m| m.is_dir()).unwrap_or(false);
    if is_real_dir && resolved(dest_dir).starts_with(resolved(source)) {
        return Err("A folder can't be placed inside itself.".into());
    }
    Ok(())
}

/// A name asked for by a job, as one part of a path that names nothing else.
pub(crate) fn checked_name(wanted: &str) -> Result<&OsStr, String> {
    match invalid_name_reason(wanted) {
        Some(reason) => Err(reason.to_owned()),
        None if wanted.contains(['/', '\\']) || Path::new(wanted).components().count() != 1 => Err("A name can't contain a slash.".to_owned()),
        None => Ok(OsStr::new(wanted)),
    }
}

/// Where an item goes in `dest_dir` under `name`, by the conflict choice: its own name or a copy
/// name, or nowhere (skipped), or over an older file of the same name.
enum Landing {
    At(PathBuf),
    Skip,
    ReplaceOlder(PathBuf),
}

fn landing(source: &Path, dest_dir: &Path, name: &OsStr, is_dir: bool, run: &Run) -> Landing {
    let plain = dest_dir.join(name);
    let Ok(there) = fs::symlink_metadata(&plain) else { return Landing::At(plain) };
    // Into its own folder (a duplicate, or a paste where it already is): what's there is itself,
    // so a copy is always kept beside it.
    if source.parent().is_some_and(|parent| resolved(parent) == resolved(dest_dir)) {
        return Landing::At(copy_path(dest_dir, name, is_dir));
    }
    match run.options.conflict {
        Conflict::KeepBoth => Landing::At(copy_path(dest_dir, name, is_dir)),
        Conflict::Skip => Landing::Skip,
        // Only a file over an older file; folders aren't merged, so they're kept both.
        Conflict::ReplaceOlder if !is_dir && there.is_file() => {
            let newer = fs::metadata(source).and_then(|meta| meta.modified()).ok().zip(there.modified().ok()).is_some_and(|(mine, theirs)| mine > theirs);
            if newer {
                Landing::ReplaceOlder(plain)
            } else {
                Landing::Skip
            }
        }
        Conflict::ReplaceOlder => Landing::At(copy_path(dest_dir, name, is_dir)),
    }
}

/// Sends something to the trash. The self-checks use a folder of their own instead, so they never
/// put anything in the real Recycle Bin.
fn to_trash(path: &Path) -> Result<(), String> {
    #[cfg(not(test))]
    {
        trash::delete(path).map_err(|e| e.to_string())
    }
    #[cfg(test)]
    {
        let bin = std::env::temp_dir().join(format!("waypoint-test-bin-{}", std::process::id()));
        fs::create_dir_all(&bin).map_err(|e| describe_error(&e))?;
        let name = path.file_name().unwrap_or_default();
        crate::fsguard::place_new(path, &unique_path(&bin, name)).map_err(|e| describe_error(&e))
    }
}

/// Puts `staged` (a finished copy) in the place of `older`, which goes to the trash first. Never
/// deletes: where there's no trash, nothing is replaced and the copy is taken away again.
fn replace_with(staged: &Path, older: &Path) -> Result<(), String> {
    if !crate::fsextra::has_recycle_bin(older) {
        remove_unfinished(staged);
        return Err("There's no Recycle Bin on that drive, so the older one wasn't replaced (it would have been deleted for good).".into());
    }
    if let Err(error) = to_trash(older) {
        remove_unfinished(staged);
        return Err(format!("The older one couldn't be moved to the trash, so it was left as it was: {error}"));
    }
    crate::fsguard::place_new(staged, older).or_else(|error| keep_visibly(staged, older, &error))
}

/// The new one couldn't take the older one's name (something took it meanwhile): it's given a
/// plain copy name beside it, never left under a hidden working name, and that's said.
fn keep_visibly(staged: &Path, older: &Path, error: &io::Error) -> Result<(), String> {
    let dir = older.parent().unwrap_or(Path::new("."));
    let is_dir = fs::symlink_metadata(staged).is_ok_and(|meta| meta.is_dir());
    let visible = copy_path(dir, older.file_name().unwrap_or_default(), is_dir);
    match crate::fsguard::place_new(staged, &visible) {
        Ok(()) => Err(format!("{} The older one is in the trash, and the new one is kept as {}.", describe_error(error), visible.display())),
        Err(_) => Err(format!("{} The older one is in the trash, and the new one is kept as {}.", describe_error(error), staged.display())),
    }
}

fn skip(source: &Path, name: &OsStr, run: &mut Run) {
    run.skipped += 1;
    let size = measure(source, run.stop);
    run.advance(size, name);
}

/// Copies an item into `dest_dir`. Gives back where it went, or nothing if it was skipped or
/// replaced an older one (a replacement isn't undone by removing it: the old one is in the trash).
fn copy_into(source: &Path, dest_dir: &Path, wanted: Option<&str>, run: &mut Run) -> Result<Option<PathBuf>, String> {
    check_not_inside_itself(source, dest_dir)?;
    let name = match wanted {
        Some(wanted) => checked_name(wanted)?,
        None => source.file_name().ok_or("This can't be copied.")?,
    };
    let is_dir = fs::symlink_metadata(source).is_ok_and(|meta| meta.is_dir());
    match landing(source, dest_dir, name, is_dir, run) {
        Landing::At(target) => {
            copy_tree(source, &target, run)?;
            Ok(Some(target))
        }
        Landing::Skip => {
            skip(source, name, run);
            Ok(None)
        }
        Landing::ReplaceOlder(older) => {
            let staged = unique_path(dest_dir, OsStr::new(&format!(".{}.waypoint-sync", name.to_string_lossy())));
            let _active = Active::new(&staged);
            copy_tree(source, &staged, run)?;
            replace_with(&staged, &older)?;
            run.replaced += 1;
            Ok(None)
        }
    }
}

/// after a copy fails or is stopped, nothing half-copied is left behind. The original is untouched,
/// so the whole item can simply be tried again. Only ever called on a path the copy itself created
/// (see `copy_tree`), never on one it merely meant to use.
pub(crate) fn remove_unfinished(target: &Path) {
    if fs::symlink_metadata(target).is_ok() {
        let _ = remove_path(target);
    }
}

/// Files this big or more are copied in pieces, so progress moves and Stop and Pause act within them.
const PIECEWISE_COPY_BYTES: u64 = 8 << 20;
const COPY_PIECE: usize = 1 << 20;

static ACTIVE: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Marks a temporary file or folder as belonging to a copy that's running, for as long as this
/// lives, so a clean-up never touches it.
pub struct Active(PathBuf);

impl Active {
    pub fn new(path: &Path) -> Active {
        ACTIVE.lock().unwrap_or_else(PoisonError::into_inner).push(path.to_path_buf());
        // Other running Waypoints learn which folder this is in, so they don't take it for a leftover.
        if let Some(folder) = path.parent() {
            crate::instances::writing_in(folder);
        }
        Active(path.to_path_buf())
    }
}

impl Drop for Active {
    fn drop(&mut self) {
        let mut active = ACTIVE.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(at) = active.iter().position(|path| *path == self.0) {
            active.swap_remove(at);
        }
        drop(active);
        if let Some(folder) = self.0.parent() {
            crate::instances::done_in(folder);
        }
    }
}

/// Work in progress left behind by a copy that was cut off, as opposed to one still running, here
/// or in another Waypoint that's writing in the same folder.
pub fn is_abandoned(path: &Path) -> bool {
    path.file_name().is_some_and(|name| is_leftover_name(&name.to_string_lossy()))
        && !ACTIVE.lock().unwrap_or_else(PoisonError::into_inner).iter().any(|active| active == path)
        && !crate::instances::another_is_writing_beside(path)
}

/// The name a leftover was going to have: ".report.pdf.waypoint-partial" was "report.pdf".
pub fn leftover_original_name(name: &str) -> String {
    let inner = name.strip_suffix(".waypoint-partial").or_else(|| name.strip_suffix(".waypoint-sync")).or_else(|| name.strip_suffix(".waypoint-renaming")).unwrap_or(name);
    let inner = inner.strip_prefix('.').unwrap_or(inner);
    // A numbered one, made when an older leftover was in the way: ".report.pdf.2".
    match inner.rsplit_once('.') {
        Some((rest, number)) if !rest.is_empty() && number.chars().all(|c| c.is_ascii_digit()) && !number.is_empty() => rest.to_owned(),
        _ => inner.to_owned(),
    }
}

/// Names Waypoint gives work in progress: a file being copied, or a sync's new copy waiting to
/// replace the old one. Found later, they're left over from a copy that was cut off.
pub fn is_leftover_name(name: &str) -> bool {
    name.ends_with(".waypoint-partial") || name.ends_with(".waypoint-sync") || name.ends_with(".waypoint-renaming")
}

/// How deep, and through how many items, a look for leftovers goes below the folder it starts in.
const LEFTOVER_DEPTH: usize = 8;
const LEFTOVER_ITEMS: usize = 20_000;

/// Leftovers of cut-off copies in `dir` and the folders inside it, as a folder copy leaves them
/// deep inside, but only those no running copy is using. Links aren't followed, a leftover folder
/// isn't looked inside, and the look stops after `LEFTOVER_ITEMS` items `LEFTOVER_DEPTH` deep.
/// Only Waypoint's own names are ever matched.
pub fn find_leftovers(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![(dir.to_path_buf(), 0)];
    let mut looked = 0;
    'look: while let Some((folder, depth)) = pending.pop() {
        let Ok(read) = fs::read_dir(&folder) else { continue };
        for item in read.flatten() {
            looked += 1;
            if looked > LEFTOVER_ITEMS {
                break 'look;
            }
            let path = item.path();
            if is_abandoned(&path) {
                found.push(path);
            } else if depth < LEFTOVER_DEPTH && item.file_type().is_ok_and(|kind| kind.is_dir()) {
                pending.push((path, depth + 1));
            }
        }
    }
    found.sort();
    found
}

/// Where a file is written until it's complete. If one left over from an earlier copy is in the
/// way, the next free number is used, so it's never overwritten.
pub fn partial_path(target: &Path) -> PathBuf {
    let name = target.file_name().unwrap_or_default().to_string_lossy();
    let first = target.with_file_name(format!(".{name}.waypoint-partial"));
    if fs::symlink_metadata(&first).is_err() {
        return first;
    }
    (1u32..)
        .map(|n| target.with_file_name(format!(".{name}.{n}.waypoint-partial")))
        .find(|path| fs::symlink_metadata(path).is_err())
        .unwrap_or(first)
}

/// Copies one file under a temporary name and gives it its real name only once it's whole, so a
/// stop, a crash or a full disk never leaves a half-written file that looks finished.
fn copy_file(source: &Path, target: &Path, len: u64, run: &mut Run) -> Result<(), String> {
    let partial = partial_path(target);
    let _active = Active::new(&partial);
    let label = source.file_name().unwrap_or_default();
    run.begin_file(len);
    let piecewise = len >= PIECEWISE_COPY_BYTES;
    let written = if piecewise {
        copy_in_pieces(source, &partial, run, label)
    } else {
        fs::copy(source, &partial).map(|_| ()).map_err(|e| describe_error(&e))
    };
    let outcome = written
        .and_then(|()| if run.durable { flush_to_disk(&partial) } else { Ok(()) })
        .and_then(|()| if run.options.verify { verify_copy(source, &partial, run) } else { Ok(()) })
        .and_then(|()| if run.stopped() { Err(STOPPED.to_owned()) } else { Ok(()) })
        .and_then(|()| crate::fsguard::place_new(&partial, target).map_err(|e| describe_error(&e)));
    if outcome.is_err() {
        let _ = remove_file_anyway(&partial);
    }
    outcome?;
    if piecewise {
        run.advance(1, label);
    } else {
        run.copied(len + 1, label);
    }
    run.end_file();
    Ok(())
}

/// Reads the copy back and compares it with its original, byte for byte, before it takes its
/// name. A difference means it's taken away and the file counts as failed.
fn verify_copy(source: &Path, copy: &Path, run: &mut Run) -> Result<(), String> {
    use std::io::Read;
    run.doing = "Checking";
    let result = (|| -> Result<bool, String> {
        let open = |path: &Path| fs::File::open(path).map(io::BufReader::new).map_err(|e| describe_error(&e));
        let (mut a, mut b) = (open(source)?, open(copy)?);
        let (mut piece_a, mut piece_b) = (vec![0u8; COPY_PIECE], vec![0u8; COPY_PIECE]);
        loop {
            if run.stopped() {
                return Err(STOPPED.to_owned());
            }
            let read = a.read(&mut piece_a).map_err(|e| describe_error(&e))?;
            if read == 0 {
                return Ok(b.read(&mut piece_b[..1]).map_err(|e| describe_error(&e))? == 0);
            }
            b.read_exact(&mut piece_b[..read]).map_err(|_| "The copy is shorter than the original.".to_owned())?;
            if piece_a[..read] != piece_b[..read] {
                return Ok(false);
            }
        }
    })();
    run.doing = "";
    match result {
        Ok(true) => Ok(()),
        Ok(false) => Err("The copy didn't match the original when it was checked, so it was taken away. Try again; if it keeps happening, the disk may be failing.".into()),
        Err(why) => Err(why),
    }
}

fn copy_in_pieces(source: &Path, partial: &Path, run: &mut Run, label: &OsStr) -> Result<(), String> {
    use std::io::{Read, Write};
    let mut from = fs::File::open(source).map_err(|e| describe_error(&e))?;
    let meta = from.metadata().map_err(|e| describe_error(&e))?;
    let mut to = fs::OpenOptions::new().write(true).create_new(true).open(partial).map_err(|e| describe_error(&e))?;
    let mut piece = vec![0u8; COPY_PIECE];
    loop {
        if run.stopped() {
            return Err(STOPPED.to_owned());
        }
        let read = match from.read(&mut piece) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(describe_error(&error)),
        };
        to.write_all(&piece[..read]).map_err(|e| describe_error(&e))?;
        run.copied(read as u64, label);
    }
    to.flush().map_err(|e| describe_error(&e))?;
    if let Ok(modified) = meta.modified() {
        let _ = to.set_modified(modified);
    }
    drop(to);
    let _ = fs::set_permissions(partial, meta.permissions());
    Ok(())
}

/// Makes sure a finished copy is on the disk, not only in memory, before its original is removed.
/// Mac and Linux flush through a read-only handle, so permissions are never touched there. On
/// Windows flushing needs write access, and a copy of a read-only file is read-only too, so that's
/// lifted for a moment and put back.
pub(crate) fn flush_to_disk(path: &Path) -> Result<(), String> {
    #[cfg(not(windows))]
    let result = fs::File::open(path).and_then(|file| file.sync_all());
    #[cfg(windows)]
    let result = {
        let flush = || fs::OpenOptions::new().write(true).open(path).and_then(|file| file.sync_all());
        match flush() {
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => match fs::metadata(path) {
                Ok(meta) if meta.permissions().readonly() => {
                    let mut writable = meta.permissions();
                    #[allow(clippy::permissions_set_readonly_false)]
                    writable.set_readonly(false);
                    fs::set_permissions(path, writable).and_then(|()| flush()).and(fs::set_permissions(path, meta.permissions()))
                }
                _ => Err(error),
            },
            other => other,
        }
    };
    result.map_err(|e| describe_error(&e))
}

/// Removes a file, even a read-only one, which Windows otherwise refuses to remove. (Mac and Linux
/// remove read-only files as they are; a refusal there is about the folder, and changing the
/// file's permissions would only leave it open to others.)
fn remove_file_anyway(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        #[cfg(windows)]
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            let mut writable = fs::symlink_metadata(path)?.permissions();
            if !writable.readonly() {
                return Err(error);
            }
            #[allow(clippy::permissions_set_readonly_false)]
            writable.set_readonly(false);
            fs::set_permissions(path, writable)?;
            fs::remove_file(path)
        }
        other => other,
    }
}

/// Copies a file, link or whole folder to `target`, which must not exist yet: nothing is ever copied
/// over something that's there. If it fails or is stopped, whatever it made itself is taken away
/// again, and only that: something that took the name meanwhile (another program saving there, say)
/// is never touched.
fn copy_tree(source: &Path, target: &Path, run: &mut Run) -> Result<(), String> {
    let mut made = false;
    let result = copy_inside(source, target, run, &mut made);
    if result.is_err() && made {
        remove_unfinished(target);
    }
    result
}

fn copy_inside(source: &Path, target: &Path, run: &mut Run, made: &mut bool) -> Result<(), String> {
    if run.stopped() {
        return Err(STOPPED.into());
    }
    let meta = fs::symlink_metadata(source).map_err(|e| describe_error(&e))?;
    let label = source.file_name().unwrap_or(source.as_os_str());
    if meta.file_type().is_symlink() {
        copy_link(source, target).map_err(|e| describe_error(&e))?;
        *made = true;
        run.advance(meta.len() + 1, label);
    } else if meta.is_dir() {
        fs::create_dir(target).map_err(|e| describe_error(&e))?;
        *made = true;
        run.advance(1, label);
        let read = fs::read_dir(source).map_err(|e| describe_error(&e))?;
        let mut first_error = None;
        for item in read {
            let result = item
                .map_err(|e| describe_error(&e))
                .and_then(|item| copy_inside(&item.path(), &target.join(item.file_name()), run, &mut false));
            if let Err(error) = result {
                first_error.get_or_insert(error);
            }
        }
        if let Some(error) = first_error {
            return Err(error);
        }
    } else if !meta.is_file() {
        // A pipe, socket or device: reading one can wait for ever, and its contents aren't a file's.
        return Err(format!("\"{}\" is a special system file (a pipe or device), which can't be copied.", label.to_string_lossy()));
    } else {
        copy_file(source, target, meta.len(), run)?;
        *made = true;
    }
    Ok(())
}

#[cfg(unix)]
fn copy_link(source: &Path, target: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(fs::read_link(source)?, target)
}

#[cfg(windows)]
fn copy_link(source: &Path, target: &Path) -> io::Result<()> {
    let points_to = fs::read_link(source)?;
    if fs::metadata(source).map(|m| m.is_dir()).unwrap_or(false) {
        std::os::windows::fs::symlink_dir(points_to, target)
    } else {
        std::os::windows::fs::symlink_file(points_to, target)
    }
}

fn move_into(source: &Path, dest_dir: &Path, wanted: Option<&str>, run: &mut Run) -> Result<Option<PathBuf>, String> {
    check_not_inside_itself(source, dest_dir)?;
    let own = source.file_name().ok_or("This can't be moved.")?;
    let name = match wanted {
        Some(wanted) => checked_name(wanted)?,
        None => own,
    };
    if name == own && source.parent().is_some_and(|parent| resolved(parent) == resolved(dest_dir)) {
        return Ok(None); // Already there.
    }
    let is_dir = fs::symlink_metadata(source).is_ok_and(|meta| meta.is_dir());
    let target = match landing(source, dest_dir, name, is_dir, run) {
        Landing::At(target) => target,
        Landing::Skip => {
            skip(source, name, run);
            return Ok(None);
        }
        Landing::ReplaceOlder(older) => {
            // Moved (or copied, across drives) beside it first, so the older one only goes once
            // this one is whole.
            let staged = unique_path(dest_dir, OsStr::new(&format!(".{}.waypoint-sync", name.to_string_lossy())));
            let _active = Active::new(&staged);
            let before = snapshot(source);
            match crate::fsguard::place_new(source, &staged) {
                Ok(()) => {
                    replace_with_or_put_back(&staged, &older, source)?;
                    // Renamed, not copied: its size is what it counts for.
                    run.advance(measure(&older, run.stop), name);
                }
                Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {
                    copy_tree(source, &staged, run)?;
                    replace_with(&staged, &older)?;
                    remove_if_unchanged(source, before.as_ref(), &older)?;
                }
                Err(error) => return Err(describe_error(&error)),
            }
            run.replaced += 1;
            return Ok(None);
        }
    };
    match crate::fsguard::place_new(source, &target) {
        Ok(()) => {
            run.advance(measure(&target, run.stop), name);
            Ok(Some(target))
        }
        Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {
            // Different disks: copy first, and remove the original only once the copy is complete
            // and on the disk. A copy that fails or is stopped is taken away again. An original
            // edited while it was being copied is kept as well as the copy.
            let before = snapshot(source);
            copy_tree(source, &target, run)?;
            remove_if_unchanged(source, before.as_ref(), &target)?;
            Ok(Some(target))
        }
        Err(error) => Err(describe_error(&error)),
    }
}

/// As `replace_with`, for a move on one drive: if the older one can't go to the trash, the moved
/// item goes back where it came from.
fn replace_with_or_put_back(staged: &Path, older: &Path, original: &Path) -> Result<(), String> {
    let trashed = if crate::fsextra::has_recycle_bin(older) { to_trash(older) } else { Err("there's no Recycle Bin on that drive".to_owned()) };
    if let Err(why) = trashed {
        return match crate::fsguard::place_new(staged, original) {
            Ok(()) => Err(format!("The older one couldn't be moved to the trash ({why}), so nothing was replaced.")),
            // It couldn't go back either: it stays beside the older one under a plain copy name.
            Err(error) => keep_visibly(staged, older, &error),
        };
    }
    crate::fsguard::place_new(staged, older).or_else(|error| keep_visibly(staged, older, &error))
}

fn trash_one(source: &Path, run: &mut Run) -> Result<(), String> {
    // Windows would delete it for good without a word; a permanent delete is asked for separately.
    if !crate::fsextra::has_recycle_bin(source) {
        return Err("This drive has no Recycle Bin, so nothing was deleted. Use Delete permanently if that's what you want.".into());
    }
    trash::delete(source).map_err(|e| e.to_string())?;
    run.advance(1, source.file_name().unwrap_or_default());
    Ok(())
}

fn delete_one(source: &Path, run: &mut Run) -> Result<(), String> {
    if source.parent().is_none() {
        return Err("A whole drive can't be deleted.".into());
    }
    remove_path(source).map_err(|e| describe_error(&e))?;
    run.advance(1, source.file_name().unwrap_or_default());
    Ok(())
}

/// Removes a file, a folder and its contents, or a link (never what a link points to).
pub(crate) fn remove_path(path: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        // Windows treats links to folders as folders, the others as files.
        return fs::remove_file(path).or_else(|_| fs::remove_dir(path));
    }
    if meta.is_dir() {
        fs::remove_dir_all(path)
    } else {
        remove_file_anyway(path)
    }
}

// ------------------------------------------------------------------------------------------------
// Places shown in the sidebar

#[derive(Clone)]
pub struct Place {
    pub label: String,
    pub path: PathBuf,
}

/// Standard folders. These are quick lookups, so they run on the UI thread at startup.
pub fn standard_places() -> Vec<Place> {
    let mut places = Vec::new();
    let mut add = |label: &str, path: Option<PathBuf>| {
        if let Some(path) = path.filter(|p| p.is_dir()) {
            places.push(Place { label: label.into(), path });
        }
    };
    add("Home", dirs::home_dir());
    add("Desktop", dirs::desktop_dir());
    add("Documents", dirs::document_dir());
    add("Downloads", dirs::download_dir());
    add("Pictures", dirs::picture_dir());
    add("Music", dirs::audio_dir());
    add(if cfg!(target_os = "macos") { "Movies" } else { "Videos" }, dirs::video_dir());
    if cfg!(target_os = "macos") {
        add("Applications", Some(PathBuf::from("/Applications")));
        add("iCloud Drive", dirs::home_dir().map(|home| home.join("Library/Mobile Documents/com~apple~CloudDocs")));
    }
    places
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh folder for one test, removed when the test ends.
    struct Sandbox(PathBuf);

    impl Sandbox {
        fn new(name: &str) -> Sandbox {
            let dir = std::env::temp_dir().join(format!("waypoint-test-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Sandbox(dir)
        }

        fn file(&self, relative: &str, text: &str) -> PathBuf {
            let path = self.0.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
            path
        }
    }

    impl Drop for Sandbox {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn run_and_wait(kind: JobKind, sources: Vec<PathBuf>, dest: Option<PathBuf>) -> JobResult {
        let shared = Mutex::new(Progress::default());
        let stop = AtomicBool::new(false);
        run_job(&Job::new(kind, sources, dest), &shared, &stop, &AtomicBool::new(false), &egui::Context::default(), TransferOptions::default())
    }

    fn wait_until(worker: &Worker, id: u64, wanted: &[TransferState]) -> TransferState {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let state = worker.transfers.lock().unwrap_or_else(PoisonError::into_inner).iter().find(|t| t.id == id).map(|t| t.state).unwrap();
            if wanted.contains(&state) || Instant::now() > deadline {
                return state;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn the_queue_pauses_resumes_and_stops_waiting_jobs() {
        let sandbox = Sandbox::new("worker-control");
        let big = big_file(&sandbox, "big.bin", 64);
        let small = sandbox.file("small.txt", "small");
        let dest = sandbox.0.join("dest");
        fs::create_dir_all(&dest).unwrap();
        let worker = Worker::new(egui::Context::default());
        let first = worker.queue(Job::new(JobKind::Copy, vec![big.clone()], Some(dest.clone())));
        let second = worker.queue(Job::new(JobKind::Copy, vec![small], Some(dest.clone())));
        let partial = partial_path(&dest.join("big.bin"));
        wait_for(&partial);
        worker.set_paused(true);
        worker.stop(second);
        std::thread::sleep(Duration::from_millis(100));
        let held = fs::metadata(&partial).unwrap().len();
        std::thread::sleep(Duration::from_millis(250));
        assert_eq!(fs::metadata(&partial).unwrap().len(), held, "paused through the queue");
        assert_eq!(wait_until(&worker, first, &[TransferState::Running]), TransferState::Running);
        worker.set_paused(false);
        assert_eq!(wait_until(&worker, first, &[TransferState::Done]), TransferState::Done);
        assert_eq!(fs::read(dest.join("big.bin")).unwrap().len(), fs::read(&big).unwrap().len());
        assert_eq!(wait_until(&worker, second, &[TransferState::Stopped]), TransferState::Stopped);
        assert!(!dest.join("small.txt").exists(), "a job stopped while waiting never runs");
        assert!(worker.transfers.lock().unwrap_or_else(PoisonError::into_inner).iter().any(|t| t.id == second && t.retry.is_some()), "and can still be run later");
    }

    fn resize_job(sources: Vec<PathBuf>) -> Job {
        let preset = crate::resize::ResizePreset { name: "Small".to_owned(), width: 100, height: 100 };
        let resize = Some(crate::resize::ResizeSpec { preset, fit: crate::resize::ResizeFit::Fit, shrink_only: true, jpeg_quality: 85 });
        Job { resize, ..Job::new(JobKind::Resize, sources, None) }
    }

    fn photo(sandbox: &Sandbox, name: &str, width: u32, height: u32) -> PathBuf {
        let path = sandbox.0.join(name);
        image::DynamicImage::new_rgb8(width, height).save(&path).unwrap();
        path
    }

    #[test]
    fn a_resize_job_counts_reports_and_can_be_undone_as_before() {
        let sandbox = Sandbox::new("resize-job");
        let first = photo(&sandbox, "one.png", 400, 300);
        let bad = sandbox.file("bad.png", "rubbish");
        let small = photo(&sandbox, "small.png", 50, 50);
        let inside = sandbox.file("pack.zip", "").join("in.png");
        let last = photo(&sandbox, "two.png", 400, 300);
        let shared = Mutex::new(Progress::default());
        let job = resize_job(vec![first, bad.clone(), small, inside.clone(), last]);
        let result = run_job(&job, &shared, &AtomicBool::new(false), &AtomicBool::new(false), &egui::Context::default(), TransferOptions::default());
        assert!(result.message.starts_with("Made resized copies of 2 items. 1 already small enough. 2 failed. bad.png: "), "{}", result.message);
        assert_eq!(result.errors, 2);
        assert!(result.failures[0].starts_with("bad.png:") && result.failures[1].starts_with("in.png:"), "{:?}", result.failures);
        assert_eq!(result.left, [bad.clone(), inside.clone()]);
        assert_eq!(result.tried, [bad, inside]);
        assert!(!result.stopped);
        let copies = vec![sandbox.0.join("one (Small).png"), sandbox.0.join("two (Small).png")];
        assert!(copies.iter().all(|copy| copy.exists()));
        assert!(matches!(&result.undo, Some(UndoStep::Created(made)) if *made == copies));
    }

    #[test]
    fn a_panic_during_a_resize_job_leaves_the_other_copies_listed_and_undoable() {
        let sandbox = Sandbox::new("resize-panic");
        let names = ["one.png", "panic-reading.png", "two.png", "panic-writing.png", "three.png"];
        let sources: Vec<PathBuf> = names.iter().map(|name| photo(&sandbox, name, 400, 300)).collect();
        let shared = Mutex::new(Progress::default());
        let result = run_job(&resize_job(sources.clone()), &shared, &AtomicBool::new(false), &AtomicBool::new(false), &egui::Context::default(), TransferOptions::default());
        assert_eq!(result.message, "Made resized copies of 3 items. 2 failed. panic-reading.png: This picture couldn't be read.");
        assert_eq!(result.left, [sources[1].clone(), sources[3].clone()]);
        let copies: Vec<PathBuf> = ["one", "two", "three"].iter().map(|name| sandbox.0.join(format!("{name} (Small).png"))).collect();
        assert!(matches!(&result.undo, Some(UndoStep::Created(made)) if *made == copies));
        assert_eq!(fs::read_dir(&sandbox.0).unwrap().count(), 8);
    }

    #[test]
    fn a_resize_job_stopped_part_way_leaves_only_whole_copies() {
        let sandbox = Sandbox::new("resize-stop");
        let sources: Vec<PathBuf> = (0..40).map(|n| photo(&sandbox, &format!("p{n:02}.png"), 800, 600)).collect();
        let (shared, stop, paused) = (Mutex::new(Progress::default()), AtomicBool::new(false), AtomicBool::new(false));
        let job = resize_job(sources.clone());
        let first = sandbox.0.join("p00 (Small).png");
        let result = std::thread::scope(|scope| {
            scope.spawn(|| {
                wait_for(&first);
                stop.store(true, AtomicOrdering::Relaxed);
            });
            run_job(&job, &shared, &stop, &paused, &egui::Context::default(), TransferOptions::default())
        });
        assert!(result.stopped && result.message.starts_with("Stopped. Made resized copies of "), "{}", result.message);
        assert_eq!(result.errors, 0);
        let Some(UndoStep::Created(made)) = &result.undo else { panic!("nothing to undo") };
        // The pictures not copied are exactly the ones still to do, in order.
        assert_eq!(result.left, sources[made.len()..]);
        assert!(!result.left.is_empty());
        assert_eq!(fs::read_dir(&sandbox.0).unwrap().count(), 40 + made.len());
        assert!(made.iter().all(|copy| image::open(copy).is_ok()));
    }

    #[test]
    fn a_file_that_cant_be_read_fails_alone_and_cleanly() {
        let sandbox = Sandbox::new("unreadable");
        let locked = sandbox.file("src/locked.txt", "secret");
        sandbox.file("src/ok.txt", "fine");
        let fine = sandbox.file("fine.txt", "fine");
        let dest = sandbox.0.join("dest");
        fs::create_dir_all(&dest).unwrap();
        #[cfg(windows)]
        let _hold = {
            use std::os::windows::fs::OpenOptionsExt;
            // Held open with no sharing, as another program holding a file does.
            fs::OpenOptions::new().read(true).share_mode(0).open(&locked).unwrap()
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
            if fs::read(&locked).is_ok() {
                eprintln!("Running with rights that read anything, so the unreadable-file test was skipped.");
                return;
            }
        }
        let result = run_and_wait(JobKind::Copy, vec![sandbox.0.join("src"), fine], Some(dest.clone()));
        assert_eq!(result.errors, 1, "{}", result.message);
        assert_eq!(result.failures.len(), 1);
        assert!(result.failures[0].starts_with("src:"), "{:?}", result.failures);
        assert!(!dest.join("src").exists(), "the folder that couldn't be copied whole isn't left half done");
        assert_eq!(fs::read_to_string(dest.join("fine.txt")).unwrap(), "fine", "the rest is copied");
        assert_eq!(result.left, [sandbox.0.join("src")], "and what failed can be retried");
    }

    #[test]
    fn copying_somewhere_that_isnt_a_folder_changes_nothing() {
        let sandbox = Sandbox::new("bad-destination");
        let source = sandbox.file("report.txt", "words");
        let not_a_folder = sandbox.file("not a folder", "keep");
        let result = run_and_wait(JobKind::Copy, vec![source], Some(not_a_folder.clone()));
        assert_eq!(result.errors, 1);
        assert_eq!(fs::read_to_string(&not_a_folder).unwrap(), "keep");
        assert_eq!(fs::read_dir(&sandbox.0).unwrap().count(), 2, "nothing else appeared");
    }

    #[test]
    fn a_copy_can_be_undone_by_removing_what_it_made() {
        let sandbox = Sandbox::new("undo-copy");
        let source = sandbox.0.join("a.txt");
        fs::write(&source, "x").unwrap();
        let dest = sandbox.0.join("into");
        fs::create_dir(&dest).unwrap();
        let result = run_and_wait(JobKind::Copy, vec![source], Some(dest.clone()));
        assert_eq!(result.undo, Some(UndoStep::Created(vec![dest.join("a.txt")])));
    }

    #[test]
    fn a_move_can_be_undone_by_moving_it_back() {
        let sandbox = Sandbox::new("undo-move");
        let source = sandbox.0.join("a.txt");
        fs::write(&source, "x").unwrap();
        let dest = sandbox.0.join("into");
        fs::create_dir(&dest).unwrap();
        let result = run_and_wait(JobKind::Move, vec![source], Some(dest.clone()));
        assert_eq!(result.undo, Some(UndoStep::Moved(vec![(dest.join("a.txt"), sandbox.0.clone())])));
        let back = run_and_wait(JobKind::Move, vec![dest.join("a.txt")], Some(sandbox.0.clone()));
        assert_eq!(back.errors, 0);
        assert!(sandbox.0.join("a.txt").exists());
    }

    fn with_run<T>(work: impl FnOnce(&mut Run) -> T) -> T {
        let (shared, stop, paused, ctx) = (Mutex::new(Progress::default()), AtomicBool::new(false), AtomicBool::new(false), egui::Context::default());
        let mut run = Run::new(&shared, &stop, &paused, &ctx, false, TransferOptions::default());
        work(&mut run)
    }

    /// A name taken by someone else after the copy picked it (another program saving there) is
    /// never removed when the copy then fails: only what the copy itself made is taken away.
    #[test]
    fn a_failed_copy_never_removes_what_took_its_name() {
        let sandbox = Sandbox::new("name-taken");
        let file = sandbox.file("report.txt", "mine");
        sandbox.file("source/inside.txt", "mine");
        let theirs = sandbox.file("dest/report.txt", "theirs");
        sandbox.file("dest/source/their.txt", "theirs");
        with_run(|run| {
            assert!(copy_tree(&file, &theirs, run).is_err());
            assert!(copy_tree(&sandbox.0.join("source"), &sandbox.0.join("dest/source"), run).is_err());
        });
        assert_eq!(fs::read_to_string(&theirs).unwrap(), "theirs");
        assert_eq!(fs::read_to_string(sandbox.0.join("dest/source/their.txt")).unwrap(), "theirs");
        // (A folder the copy made itself is still taken away: see the stopped-copy test.)
    }

    fn with_options<T>(options: TransferOptions, work: impl FnOnce(&mut Run) -> T) -> T {
        let (shared, stop, paused, ctx) = (Mutex::new(Progress::default()), AtomicBool::new(false), AtomicBool::new(false), egui::Context::default());
        let mut run = Run::new(&shared, &stop, &paused, &ctx, false, options);
        work(&mut run)
    }

    fn age(path: &Path, seconds: u64) {
        fs::File::options().write(true).open(path).unwrap().set_modified(SystemTime::now() - Duration::from_secs(seconds)).unwrap();
    }

    /// A taken name: kept both by default, left alone when skipping, and replaced only when the
    /// one there is older, which then goes to the trash (never deleted).
    #[test]
    fn taken_names_follow_the_conflict_choice() {
        let sandbox = Sandbox::new("conflict");
        let source = sandbox.file("from/report.txt", "new version");
        let dest = sandbox.0.join("to");
        let there = sandbox.file("to/report.txt", "old version");

        let kept = with_options(TransferOptions::default(), |run| copy_into(&source, &dest, None, run)).unwrap().unwrap();
        assert_ne!(kept, there, "kept both");
        fs::remove_file(&kept).unwrap();

        let skipped = with_options(TransferOptions { conflict: Conflict::Skip, ..TransferOptions::default() }, |run| {
            let landed = copy_into(&source, &dest, None, run).unwrap();
            (landed, run.skipped)
        });
        assert_eq!(skipped, (None, 1));
        assert_eq!(fs::read_to_string(&there).unwrap(), "old version");

        // Not older than what's being copied: left alone.
        age(&source, 7200);
        let replace = TransferOptions { conflict: Conflict::ReplaceOlder, ..TransferOptions::default() };
        with_options(replace, |run| copy_into(&source, &dest, None, run)).unwrap();
        assert_eq!(fs::read_to_string(&there).unwrap(), "old version", "a newer one is never replaced");
        // Older: replaced, and the old one is in the (test) trash, not gone.
        age(&there, 86_400);
        with_options(replace, |run| copy_into(&source, &dest, None, run)).unwrap();
        assert_eq!(fs::read_to_string(&there).unwrap(), "new version");
        let bin = std::env::temp_dir().join(format!("waypoint-test-bin-{}", std::process::id()));
        assert!(fs::read_dir(&bin).unwrap().flatten().any(|item| fs::read_to_string(item.path()).is_ok_and(|text| text == "old version")));
        let _ = fs::remove_dir_all(&bin);
        assert_eq!(fs::read_dir(&dest).unwrap().count(), 1, "nothing temporary left");

        // A move that replaces leaves nothing where it came from.
        let moving = sandbox.file("from/notes.txt", "moved in");
        let older = sandbox.file("to/notes.txt", "older notes");
        age(&older, 86_400);
        with_options(replace, |run| move_into(&moving, &dest, None, run)).unwrap();
        assert_eq!(fs::read_to_string(&older).unwrap(), "moved in");
        assert!(!moving.exists());
    }

    /// A copy into the folder it's already in (a duplicate, a paste where it is) always keeps
    /// both, whatever the taken-name choice; and work that moves no bytes isn't slowed by the
    /// speed limit.
    #[test]
    fn copies_into_their_own_folder_keep_both_and_renames_are_never_slowed() {
        let sandbox = Sandbox::new("own-folder");
        let source = sandbox.file("report.txt", "x");
        for conflict in [Conflict::Skip, Conflict::ReplaceOlder] {
            let landed = with_options(TransferOptions { conflict, ..TransferOptions::default() }, |run| copy_into(&source, &sandbox.0, None, run)).unwrap();
            assert!(landed.is_some_and(|copy| copy != source && copy.exists()), "{conflict:?}");
        }
        let started = Instant::now();
        with_options(TransferOptions { limit: 1024, ..TransferOptions::default() }, |run| run.advance(50 << 20, OsStr::new("renamed")));
        assert!(started.elapsed() < Duration::from_millis(500));
    }

    /// Checking a copy against its original: a match passes, a difference is refused.
    #[test]
    fn copies_are_checked_against_their_originals_when_asked() {
        let sandbox = Sandbox::new("verify");
        let source = sandbox.file("a.bin", "the same bytes");
        let good = sandbox.file("good.bin", "the same bytes");
        let bad = sandbox.file("bad.bin", "the same bytez");
        let short = sandbox.file("short.bin", "the same");
        with_run(|run| {
            assert!(verify_copy(&source, &good, run).is_ok());
            assert!(verify_copy(&source, &bad, run).unwrap_err().contains("didn't match"));
            assert!(verify_copy(&source, &short, run).is_err());
        });
        let dest = sandbox.0.join("dest");
        fs::create_dir(&dest).unwrap();
        let copied = with_options(TransferOptions { verify: true, ..TransferOptions::default() }, |run| copy_into(&source, &dest, None, run)).unwrap().unwrap();
        assert_eq!(fs::read_to_string(copied).unwrap(), "the same bytes");
    }

    /// The speed limit holds copies back to about what's asked.
    #[test]
    fn the_speed_limit_holds_copies_back() {
        let started = Instant::now();
        with_options(TransferOptions { limit: 1 << 20, ..TransferOptions::default() }, |run| {
            run.copied(300 << 10, OsStr::new("x"));
        });
        assert!(started.elapsed() >= Duration::from_millis(250), "{:?}", started.elapsed());
    }

    /// Waiting jobs can be put in another order, and the list follows.
    #[test]
    fn waiting_jobs_can_be_reordered() {
        let sandbox = Sandbox::new("reorder");
        let big = big_file(&sandbox, "big.bin", 8);
        let dest = sandbox.0.join("dest");
        fs::create_dir(&dest).unwrap();
        let worker = Worker::new(egui::Context::default());
        // The first job crawls, so the others wait behind it.
        *worker.options.lock().unwrap() = TransferOptions { limit: 64 << 10, ..TransferOptions::default() };
        let first = worker.queue(Job::new(JobKind::Copy, vec![big.clone()], Some(dest.clone())));
        let (a, b, c) = (sandbox.file("a.txt", "a"), sandbox.file("b.txt", "b"), sandbox.file("c.txt", "c"));
        let ids: Vec<u64> = [a, b, c].into_iter().map(|path| worker.queue(Job::new(JobKind::Copy, vec![path], Some(dest.clone())))).collect();
        let waiting = |worker: &Worker| -> Vec<u64> { worker.waiting.0.lock().unwrap().iter().map(|(id, _)| *id).collect() };
        let deadline = Instant::now() + Duration::from_secs(5);
        while waiting(&worker).len() > 3 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(worker.move_waiting(ids[2], true, true));
        assert_eq!(waiting(&worker), [ids[2], ids[0], ids[1]]);
        assert!(worker.move_waiting(ids[0], false, false));
        assert_eq!(waiting(&worker), [ids[2], ids[1], ids[0]]);
        let listed: Vec<u64> = worker.transfers.lock().unwrap().iter().filter(|transfer| transfer.state == TransferState::Queued).map(|transfer| transfer.id).collect();
        assert_eq!(listed, [ids[2], ids[1], ids[0]], "the list shows the new order");
        for id in ids.iter().chain([&first]) {
            worker.stop(*id);
        }
    }

    /// A delete queued behind a long job leaves alone anything changed or replaced after it was
    /// asked for.
    #[test]
    fn a_queued_delete_leaves_alone_what_changed_after_it_was_asked() {
        let sandbox = Sandbox::new("asked");
        let same = sandbox.file("same.txt", "keep as is");
        let edited = sandbox.file("edited.txt", "first");
        let replaced = sandbox.file("replaced.txt", "first");
        let mut job = Job::new(JobKind::Delete, vec![same.clone(), edited.clone(), replaced.clone()], None);
        job.note_first_look();
        std::thread::sleep(Duration::from_millis(30));
        fs::write(&edited, "edited, and longer").unwrap();
        fs::remove_file(&replaced).unwrap();
        fs::write(&replaced, "first").unwrap();
        let left = job.leave_out_changed_since_asked();
        assert_eq!(job.sources, [same]);
        assert_eq!(left.len(), 2, "{left:?}");
        assert!(left.iter().all(|why| why.contains("after you asked")));
    }

    /// A pipe inside a folder would make the copy wait for ever; it's refused instead.
    #[cfg(unix)]
    #[test]
    fn a_pipe_is_refused_rather_than_waited_on() {
        use std::os::unix::ffi::OsStrExt;
        let sandbox = Sandbox::new("pipe");
        sandbox.file("folder/plain.txt", "x");
        let pipe = std::ffi::CString::new(sandbox.0.join("folder/pipe").as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
        let why = with_run(|run| copy_tree(&sandbox.0.join("folder"), &sandbox.0.join("copy"), run)).unwrap_err();
        assert!(why.contains("special system file"), "{why}");
        assert!(!sandbox.0.join("copy").exists());
    }

    /// A read-only file can still be made sure of on the disk (as a move between drives does),
    /// stays read-only, and can be removed.
    #[test]
    fn read_only_files_can_be_flushed_and_removed() {
        let sandbox = Sandbox::new("read-only");
        let file = sandbox.file("locked.txt", "x");
        let mut perms = fs::metadata(&file).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&file, perms).unwrap();
        flush_to_disk(&file).unwrap();
        assert!(fs::metadata(&file).unwrap().permissions().readonly());
        remove_path(&file).unwrap();
        assert!(!file.exists());
    }

    /// Stands in for the trash: what's discarded goes into the sandbox's own bin, and is listed.
    fn sandbox_bin(sandbox: &Sandbox) -> (PathBuf, std::cell::RefCell<Vec<PathBuf>>) {
        let bin = sandbox.0.join("bin");
        fs::create_dir_all(&bin).unwrap();
        (bin, std::cell::RefCell::new(Vec::new()))
    }

    #[test]
    fn undoing_a_copy_waits_until_the_copy_is_unchanged() {
        let sandbox = Sandbox::new("undo-copy-safely");
        let source = sandbox.file("report.txt", "first draft");
        let dest = sandbox.0.join("into");
        fs::create_dir(&dest).unwrap();
        let (bin, discarded) = sandbox_bin(&sandbox);
        let discard = |path: &Path| {
            discarded.borrow_mut().push(path.to_path_buf());
            crate::fsguard::place_new(path, &bin.join(path.file_name().unwrap())).map_err(|e| describe_error(&e))
        };

        let made = run_and_wait(JobKind::Copy, vec![source.clone()], Some(dest.clone())).undo.unwrap();
        let record = crate::history::UndoRecord::taken(made);
        fs::write(dest.join("report.txt"), "edited since").unwrap();
        let refused = with_run(|run| undo_now(&record, run, &discard));
        assert!(matches!(&refused, Err((0, why)) if why.contains("has changed")), "{refused:?}");
        assert!(discarded.borrow().is_empty(), "nothing edited since is ever discarded");
        assert_eq!(fs::read_to_string(dest.join("report.txt")).unwrap(), "edited since");

        fs::remove_file(dest.join("report.txt")).unwrap();
        let made = run_and_wait(JobKind::Copy, vec![source.clone()], Some(dest.clone())).undo.unwrap();
        let record = crate::history::UndoRecord::taken(made);
        assert_eq!(with_run(|run| undo_now(&record, run, &discard)), Ok(1));
        assert_eq!(*discarded.borrow(), [dest.join("report.txt")]);
        assert!(!dest.join("report.txt").exists());
        assert_eq!(fs::read_to_string(&source).unwrap(), "first draft", "the original is untouched");
    }

    #[test]
    fn undoing_a_move_never_lands_on_something_new() {
        let sandbox = Sandbox::new("undo-move-safely");
        let source = sandbox.file("notes.txt", "mine");
        let dest = sandbox.0.join("into");
        fs::create_dir(&dest).unwrap();
        let (_, discarded) = sandbox_bin(&sandbox);
        let discard = |path: &Path| {
            discarded.borrow_mut().push(path.to_path_buf());
            Ok(())
        };
        let moved = run_and_wait(JobKind::Move, vec![source.clone()], Some(dest.clone())).undo.unwrap();
        let record = crate::history::UndoRecord::taken(moved);
        fs::write(&source, "a new file with the old name").unwrap();
        let refused = with_run(|run| undo_now(&record, run, &discard));
        assert!(matches!(&refused, Err((0, why)) if why.contains("never replaced")), "{refused:?}");
        assert_eq!(fs::read_to_string(&source).unwrap(), "a new file with the old name");
        assert_eq!(fs::read_to_string(dest.join("notes.txt")).unwrap(), "mine");

        fs::remove_file(&source).unwrap();
        assert_eq!(with_run(|run| undo_now(&record, run, &discard)), Ok(1));
        assert_eq!(fs::read_to_string(&source).unwrap(), "mine", "moved back");
        assert!(!dest.join("notes.txt").exists());
        assert!(discarded.borrow().is_empty(), "moving back discards nothing");
    }

    #[test]
    fn a_rename_is_undone_through_the_queue_once_only() {
        let sandbox = Sandbox::new("undo-rename-queue");
        let old = sandbox.file("draft.txt", "x");
        let plan = vec![(old.clone(), "final.txt".to_owned())];
        let worker = Worker::new(egui::Context::default());
        let outcome = crate::fsextra::run_batch(&plan);
        let id = worker.record_renames(&plan, &outcome).expect("a rename that worked can be undone");
        assert!(sandbox.0.join("final.txt").exists());
        let undo = worker.undo(id).unwrap();
        assert_eq!(wait_until(&worker, undo, &[TransferState::Done, TransferState::Failed]), TransferState::Done);
        assert!(old.exists() && !sandbox.0.join("final.txt").exists());
        assert!(worker.transfers.lock().unwrap_or_else(PoisonError::into_inner).iter().any(|t| t.id == id && t.undone));
        assert!(worker.undo(id).is_err(), "it can't be undone twice");
        assert_eq!(worker.transfers.lock().unwrap_or_else(PoisonError::into_inner).iter().find(|t| t.id == undo).unwrap().kind, JobKind::Undo);
    }

    #[test]
    fn the_worker_keeps_its_history_and_finds_what_a_crash_cut_off() {
        let sandbox = Sandbox::new("worker-history");
        let file = sandbox.0.join("data/history.json.gz");
        let source = sandbox.file("a.txt", "a");
        let dest = sandbox.0.join("dest");
        fs::create_dir_all(&dest).unwrap();
        // As a crash leaves it: a copy written down as running.
        let mut running = Transfer::new(41, "Copying \"a.txt\" to dest".into(), JobKind::Copy);
        running.state = TransferState::Running;
        running.job = Some(Job::new(JobKind::Copy, vec![source.clone()], Some(dest.clone())));
        crate::history::write(&file, &[crate::history::record_of(&running)]).unwrap();

        let worker = Worker::with_history(egui::Context::default(), Some(file.clone()));
        assert!(worker.keeps_history() && worker.history_note.is_none());
        let state = worker.transfers.lock().unwrap_or_else(PoisonError::into_inner).iter().find(|t| t.id == 41).map(|t| t.state);
        assert_eq!(state, Some(TransferState::Interrupted));
        assert!(!dest.join("a.txt").exists(), "an interrupted job isn't run again by itself");
        let retried = worker.retry(41).unwrap();
        assert!(retried > 41, "new jobs follow on from the saved ones");
        assert_eq!(wait_until(&worker, retried, &[TransferState::Done, TransferState::Failed]), TransferState::Done);
        assert!(dest.join("a.txt").exists());
        worker.flush_history();
        let saved = crate::history::read(&file).unwrap();
        let entry = saved.iter().find(|r| r.id == retried).unwrap();
        assert_eq!(entry.state, TransferState::Done);
        assert!(entry.finished_at.is_some());
        assert_eq!(saved.iter().find(|r| r.id == 41).unwrap().state, TransferState::Interrupted);
    }

    /// A retry with nothing left to do is refused on the worker's thread: it leaves the list, and
    /// the entry it came from keeps what's left and says why.
    #[test]
    fn a_refused_retry_goes_back_to_its_entry() {
        let sandbox = Sandbox::new("worker-refused");
        let source = sandbox.file("a.txt", "a");
        let dest = sandbox.0.join("dest");
        fs::create_dir_all(&dest).unwrap();
        let file = sandbox.0.join("data/history.json.gz");
        let mut running = Transfer::new(41, "Copying \"a.txt\" to dest".into(), JobKind::Copy);
        running.state = TransferState::Running;
        running.job = Some(Job::new(JobKind::Copy, vec![source.clone()], Some(dest.clone())));
        crate::history::write(&file, &[crate::history::record_of(&running)]).unwrap();
        let worker = Worker::with_history(egui::Context::default(), Some(file));
        fs::remove_file(&source).unwrap();
        let retried = worker.retry(41).unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        while worker.transfers.lock().unwrap_or_else(PoisonError::into_inner).iter().any(|t| t.id == retried) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        let list = worker.transfers.lock().unwrap_or_else(PoisonError::into_inner);
        assert!(!list.iter().any(|t| t.id == retried), "the refused retry leaves the list");
        let original = list.iter().find(|t| t.id == 41).unwrap();
        assert!(original.retry.is_some(), "what's left is kept to try again later");
        assert!(original.note.as_deref().unwrap_or_default().contains("isn't there"), "{:?}", original.note);
    }

    #[test]
    fn moving_nothing_anywhere_leaves_nothing_to_undo() {
        let sandbox = Sandbox::new("undo-none");
        let source = sandbox.0.join("a.txt");
        fs::write(&source, "x").unwrap();
        let result = run_and_wait(JobKind::Move, vec![source], Some(sandbox.0.clone()));
        assert_eq!(result.undo, None);
    }

    #[test]
    fn a_rename_can_be_undone() {
        let sandbox = Sandbox::new("undo-rename");
        let old = sandbox.0.join("old.txt");
        fs::write(&old, "x").unwrap();
        let plan = vec![(old.clone(), "new.txt".to_owned())];
        crate::fsextra::run_batch(&plan).unwrap();
        let UndoStep::Renamed(back) = UndoStep::renames(&plan) else { panic!("should be a rename") };
        crate::fsextra::run_batch(&back).unwrap();
        assert!(old.exists());
    }

    #[test]
    fn natural_order_reads_numbers_as_numbers() {
        let mut names = vec!["file10", "file2", "file1", "file02b", "a"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(names, ["a", "file1", "file2", "file02b", "file10"]);
    }

    #[test]
    fn natural_order_folds_ascii_and_puts_shorter_names_first() {
        assert_eq!(natural_cmp("File", "file"), Ordering::Equal);
        assert_eq!(natural_cmp("a", "a b"), Ordering::Less);
        assert_eq!(natural_cmp("a01", "a1"), Ordering::Equal);
        assert_eq!(natural_cmp("\u{c4}", "\u{e4}"), Ordering::Equal);
        assert_eq!(natural_cmp("\u{e4}", "z"), Ordering::Greater);
        assert_eq!(natural_cmp("\u{416}a", "\u{436}b"), Ordering::Less);
    }

    /// The quick sort keys give exactly the order of comparing names, for every pair of a varied
    /// set: digits, zeros, case, punctuation, accents, other scripts, emoji.
    #[test]
    fn natural_keys_sort_exactly_like_comparing_names() {
        let names = [
            "", "a", "A", "a b", "a-b", "a.b", "a_b", "a0", "a00", "a01", "a1", "a1b", "a10", "a2", "a 2", "file2.txt", "file10.txt", "File02.txt", "0", "00", "007",
            "9", "10", "99", "100", "\u{c4}", "\u{e4}", "z", "Z", "\u{416}a", "\u{436}b", "\u{1F600}", "x\u{1F600}1", "x1\u{1F600}", "report (1)", "report (12)", "report(2)",
            "~tmp", "[a]", "a:b", "\u{ff}", "\u{100}", "\u{101}", "12345678901234567890", "12345678901234567891", "123456789012345678901",
        ];
        for a in names {
            for b in names {
                assert_eq!(natural_key(a).cmp(&natural_key(b)), natural_cmp(a, b), "{a:?} against {b:?}");
            }
        }
    }

    #[test]
    fn counts_shorten_and_round_down() {
        assert_eq!(format_count(999), "999");
        assert_eq!(format_count(1000), "1K");
        assert_eq!(format_count(1099), "1K");
        assert_eq!(format_count(13_590), "13.5K");
        assert_eq!(format_count(3_100_000), "3.1M");
        assert_eq!(format_count(1_000_000_000), "1B");
        assert_eq!(format_count(1_900_000_000), "1.9B");
    }

    #[test]
    fn folding_covers_more_than_english() {
        assert_eq!(fold_char('A'), 'a');
        assert_eq!(fold_char('\u{c9}'), '\u{e9}');
        assert_eq!(fold_char('\u{d7}'), '\u{d7}');
        assert_eq!(fold_char('\u{100}'), '\u{101}');
        assert_eq!(fold_char('\u{401}'), '\u{451}');
        assert_eq!(fold_char('\u{416}'), '\u{436}');
        assert_eq!(fold_char('z'), 'z');
    }

    #[test]
    fn filter_scores_follow_the_rules() {
        // Every letter matched, side by side, from the start.
        assert_eq!(fuzzy_score("ab", "ab"), Some(100 + 200 + 50));
        // One letter unmatched and one skipped at the start.
        assert_eq!(fuzzy_score("b", "ab"), Some(100 - 3 - 1));
        // A capital after a small letter, and a letter after a separator, do better.
        assert_eq!(fuzzy_score("b", "aB"), Some(100 - 3 - 1 + 30));
        assert_eq!(fuzzy_score("b", "a_b"), Some(100 - 6 - 2 + 25));
        // A gap of six costs one step past the allowed five.
        assert_eq!(fuzzy_score("ag", "abcdefg"), Some(100 - 15 - 50 + 50));
    }

    #[test]
    fn filter_finds_the_best_place_for_the_letters() {
        assert_eq!(fuzzy_positions("aa", "aXaa"), [2, 3]);
        assert_eq!(fuzzy_score("aa", "aXaa"), Some(100 - 6 - 2 + 200));
    }

    #[test]
    fn filter_ignores_case_and_accepts_any_word() {
        assert!(fuzzy_score("REP", "report").is_some());
        assert!(fuzzy_score("report zzz", "report").is_some());
        assert!(fuzzy_score("yyy zzz", "report").is_none());
        assert_eq!(fuzzy_score("a b", "ab"), Some(fuzzy_score("a", "ab").unwrap() + fuzzy_score("b", "ab").unwrap()));
        assert_eq!(fuzzy_positions("a b", "xab"), [1, 2]);
    }

    #[test]
    fn unknown_sizes_and_counts_sort_below_known_ones() {
        let known = Entry::virtual_item("known".to_owned(), PathBuf::from("known"), false, Kind::Other);
        let unknown = Entry::virtual_item("unknown".to_owned(), PathBuf::from("unknown"), true, Kind::Folder);
        assert_eq!(compare(&unknown, &known, SortKey::Size, true, FolderOrder::Mixed), Ordering::Less);
        assert_eq!(compare(&unknown, &known, SortKey::Size, false, FolderOrder::Mixed), Ordering::Greater);
    }

    #[test]
    fn extensions_are_letters_and_digits_after_the_last_dot() {
        assert_eq!(extension_of("a.tar.gz"), Some("gz"));
        assert_eq!(extension_of(".bashrc"), None);
        assert_eq!(extension_of("notes.old copy"), None);
        assert_eq!(extension_of("v1.2-final"), None);
    }

    #[test]
    fn fuzzy_finds_letters_in_order_only() {
        assert!(fuzzy_score("rprt", "annual report.pdf").is_some());
        assert!(fuzzy_score("tpr", "report").is_none());
        assert!(fuzzy_score("", "anything").is_some());
        assert!(fuzzy_score("rep", "report.pdf") > fuzzy_score("rep", "my prepared.pdf"));
        assert_eq!(fuzzy_positions("ab", "xaxb"), [1, 3]);
    }

    #[test]
    fn sizes_read_naturally() {
        assert_eq!(format_size(0), "0 B");
        assert_eq!(format_size(1023), "1023 B");
        assert_eq!(format_size(1536), "1.5 KB");
        assert_eq!(format_size(5 * 1024 * 1024), "5 MB");
        assert_eq!(format_size(1025), "1 KB");
        assert_eq!(format_size(2047), "1.9 KB");
        assert_eq!(format_size(0xFFFFF), "1023.9 KB");
        assert_eq!(format_size(1 << 30), "1 GB");
        assert_eq!(format_size(1 << 50), "1024 TB");
        assert_eq!(format_size(300 * 1024 * 1024), "300 MB");
    }

    #[test]
    fn extensions_ignore_leading_dots() {
        assert_eq!(extension_of(".gitignore"), None);
        assert_eq!(extension_of("a.tar.gz"), Some("gz"));
        assert_eq!(kind_of("photo.jpg", false), Kind::Image);
        assert_eq!(kind_of("photo.jpg", true), Kind::Folder);
    }

    #[test]
    fn phone_and_camera_pictures_are_pictures() {
        for name in ["a.avif", "a.heif", "a.dng", "a.cr3", "a.arw"] {
            assert_eq!(kind_of(name, false), Kind::Image, "{name}");
        }
    }

    #[test]
    fn copying_never_overwrites() {
        let sandbox = Sandbox::new("no-overwrite");
        let source = sandbox.file("from/report.txt", "new");
        let existing = sandbox.file("to/report.txt", "keep me");
        let to = existing.parent().unwrap().to_path_buf();

        let result = run_and_wait(JobKind::Copy, vec![source.clone()], Some(to.clone()));
        assert_eq!(result.errors, 0, "{}", result.message);
        let second = run_and_wait(JobKind::Copy, vec![source.clone()], Some(to.clone()));
        assert_eq!(second.errors, 0, "{}", second.message);

        assert_eq!(fs::read_to_string(&existing).unwrap(), "keep me");
        assert_eq!(fs::read_to_string(to.join(copy_name("report", ".txt", 0))).unwrap(), "new");
        assert_eq!(fs::read_to_string(to.join(copy_name("report", ".txt", 1))).unwrap(), "new");
        assert_eq!(fs::read_to_string(&source).unwrap(), "new");
    }

    #[test]
    fn copying_a_folder_keeps_its_contents() {
        let sandbox = Sandbox::new("copy-tree");
        sandbox.file("from/project/a.txt", "a");
        sandbox.file("from/project/deep/er/b.txt", "b");
        fs::create_dir_all(sandbox.0.join("from/project/empty")).unwrap();
        let to = sandbox.0.join("to");
        fs::create_dir_all(&to).unwrap();

        let result = run_and_wait(JobKind::Copy, vec![sandbox.0.join("from/project")], Some(to.clone()));
        assert_eq!(result.errors, 0, "{}", result.message);
        assert_eq!(fs::read_to_string(to.join("project/deep/er/b.txt")).unwrap(), "b");
        assert!(to.join("project/empty").is_dir());
    }

    #[test]
    fn a_folder_cannot_go_inside_itself() {
        let sandbox = Sandbox::new("into-self");
        sandbox.file("folder/keep.txt", "safe");
        let folder = sandbox.0.join("folder");
        let inner = folder.join("inner");
        fs::create_dir_all(&inner).unwrap();

        for kind in [JobKind::Copy, JobKind::Move] {
            let result = run_and_wait(kind, vec![folder.clone()], Some(inner.clone()));
            assert_eq!(result.errors, 1, "{kind:?} should have been refused");
        }
        assert_eq!(fs::read_to_string(folder.join("keep.txt")).unwrap(), "safe");
        assert_eq!(fs::read_dir(&inner).unwrap().count(), 0);
    }

    #[test]
    fn moving_relocates_and_keeps_collisions_safe() {
        let sandbox = Sandbox::new("move");
        let source = sandbox.file("from/a.txt", "moved");
        let existing = sandbox.file("to/a.txt", "keep me");
        let to = existing.parent().unwrap().to_path_buf();

        let result = run_and_wait(JobKind::Move, vec![source.clone()], Some(to.clone()));
        assert_eq!(result.errors, 0, "{}", result.message);
        assert!(!source.exists());
        assert_eq!(fs::read_to_string(&existing).unwrap(), "keep me");
        assert_eq!(fs::read_to_string(to.join(copy_name("a", ".txt", 0))).unwrap(), "moved");
    }

    #[test]
    fn copies_are_named_as_the_system_names_them() {
        if cfg!(windows) {
            assert_eq!(copy_name("report", ".txt", 0), "report - Copy.txt");
            assert_eq!(copy_name("report", ".txt", 1), "report - Copy (1).txt");
            assert_eq!(copy_name("photos", "", 2), "photos - Copy (2)");
        } else {
            assert_eq!(copy_name("report", ".txt", 0), "report copy.txt");
            assert_eq!(copy_name("report", ".txt", 1), "report copy 2.txt");
        }
        let sandbox = Sandbox::new("copy-names");
        sandbox.file("v1.2/inside.txt", "x");
        let folder = copy_path(&sandbox.0, OsStr::new("v1.2"), true);
        assert_eq!(folder.file_name().unwrap().to_string_lossy(), copy_name("v1.2", "", 0), "a folder keeps its dots");
    }

    #[test]
    fn shortcuts_are_named_as_the_original_names_them() {
        let sandbox = Sandbox::new("shortcut-names");
        let report = sandbox.file("report.pdf", "x");
        assert_eq!(shortcut_path(&sandbox.0, &report), Some(sandbox.0.join("report.pdf - Shortcut.lnk")));
        sandbox.file("report.pdf - Shortcut.lnk", "");
        assert_eq!(shortcut_path(&sandbox.0, &report), Some(sandbox.0.join("report.pdf - Shortcut (1).lnk")));
        for n in 1..=9 {
            sandbox.file(&format!("report.pdf - Shortcut ({n}).lnk"), "");
        }
        assert_eq!(shortcut_path(&sandbox.0, &report), None);
        let existing = sandbox.file("tool.lnk", "");
        assert_eq!(shortcut_path(&sandbox.0.join("sub"), &existing), Some(sandbox.0.join("sub").join("tool.lnk")));
    }

    #[cfg(windows)]
    #[test]
    fn a_windows_shortcut_is_a_real_lnk_file() {
        let sandbox = Sandbox::new("lnk");
        let target = sandbox.file("notes.txt", "hello");
        let link = shortcut_path(&sandbox.0, &target).unwrap();
        crate::system::create_shortcut(&target, &link).unwrap();
        let bytes = fs::read(&link).unwrap();
        assert_eq!(&bytes[..4], &[0x4c, 0, 0, 0], "a shell link starts with its header size");
    }

    #[test]
    fn moving_within_the_same_folder_changes_nothing() {
        let sandbox = Sandbox::new("move-same");
        let source = sandbox.file("a.txt", "same");
        let result = run_and_wait(JobKind::Move, vec![source.clone()], Some(sandbox.0.clone()));
        assert_eq!(result.errors, 0, "{}", result.message);
        assert_eq!(fs::read_dir(&sandbox.0).unwrap().count(), 1);
        assert_eq!(fs::read_to_string(&source).unwrap(), "same");
    }

    #[test]
    fn renaming_refuses_to_replace_another_file() {
        let sandbox = Sandbox::new("rename");
        let first = sandbox.file("first.txt", "1");
        let second = sandbox.file("second.txt", "2");

        assert!(rename_safely(&first, "second.txt").is_err());
        assert_eq!(fs::read_to_string(&second).unwrap(), "2");
        assert!(rename_safely(&first, "bad/name").is_err());
        assert!(rename_safely(&first, "   ").is_err());

        let renamed = rename_safely(&first, "third.txt").unwrap();
        assert_eq!(fs::read_to_string(renamed).unwrap(), "1");
        assert!(!first.exists());
    }

    #[test]
    fn renaming_can_change_only_the_letter_case() {
        let sandbox = Sandbox::new("rename-case");
        let file = sandbox.file("notes.txt", "n");
        let renamed = rename_safely(&file, "NOTES.txt").unwrap();
        let names: Vec<_> = fs::read_dir(&sandbox.0).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(names, ["NOTES.txt"]);
        assert_eq!(fs::read_to_string(renamed).unwrap(), "n");
    }

    #[test]
    fn deleting_removes_contents_and_refuses_a_whole_drive() {
        let sandbox = Sandbox::new("delete");
        sandbox.file("gone/a/b.txt", "x");
        let keep = sandbox.file("keep.txt", "stay");
        let result = run_and_wait(JobKind::Delete, vec![sandbox.0.join("gone")], None);
        assert_eq!(result.errors, 0, "{}", result.message);
        assert!(!sandbox.0.join("gone").exists());
        assert!(keep.exists());

        let root = if cfg!(windows) { PathBuf::from("Z:\\") } else { PathBuf::from("/") };
        let refused = run_and_wait(JobKind::Delete, vec![root], None);
        assert_eq!(refused.errors, 1);
    }

    #[test]
    fn listing_reports_everything_and_folder_errors() {
        let sandbox = Sandbox::new("list");
        for n in 0..2000 {
            sandbox.file(&format!("f{n}.txt"), "");
        }
        let rx = spawn_list(sandbox.0.clone(), egui::Context::default());
        let mut count = 0;
        loop {
            match rx.recv().unwrap() {
                ListMsg::Batch(batch) => count += batch.len(),
                ListMsg::Note(_) => {}
                ListMsg::Done(error) => {
                    assert!(error.is_none());
                    break;
                }
            }
        }
        assert_eq!(count, 2000);

        let missing = spawn_list(sandbox.0.join("missing"), egui::Context::default());
        assert!(matches!(missing.recv().unwrap(), ListMsg::Done(Some(_))));
    }

    fn big_file(sandbox: &Sandbox, relative: &str, megabytes: usize) -> PathBuf {
        let path = sandbox.0.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let piece: Vec<u8> = (0..1u32 << 20).map(|i| (i % 251) as u8).collect();
        let mut file = fs::File::create(&path).unwrap();
        for _ in 0..megabytes {
            io::Write::write_all(&mut file, &piece).unwrap();
        }
        path
    }

    fn copy_in_thread(source: PathBuf, dest: PathBuf, stop: Arc<AtomicBool>, paused: Arc<AtomicBool>) -> std::thread::JoinHandle<Result<PathBuf, String>> {
        std::thread::spawn(move || {
            let shared = Mutex::new(Progress::default());
            let ctx = egui::Context::default();
            let mut run = Run::new(&shared, &stop, &paused, &ctx, false, TransferOptions::default());
            copy_into(&source, &dest, None, &mut run).map(|target| target.unwrap_or_default())
        })
    }

    fn wait_for(path: &Path) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !path.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(path.exists(), "{} never appeared", path.display());
    }

    #[test]
    fn a_stopped_copy_leaves_nothing_half_done() {
        let sandbox = Sandbox::new("stopped-copy");
        sandbox.file("source/small.txt", "hello");
        big_file(&sandbox, "source/big.bin", 96);
        let dest = sandbox.0.join("dest");
        fs::create_dir_all(&dest).unwrap();
        let (stop, paused) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let copying = copy_in_thread(sandbox.0.join("source"), dest.clone(), stop.clone(), paused);
        wait_for(&partial_path(&dest.join("source").join("big.bin")));
        stop.store(true, AtomicOrdering::Relaxed);
        assert_eq!(copying.join().unwrap(), Err(STOPPED.to_owned()));
        assert_eq!(fs::read_dir(&dest).unwrap().count(), 0, "the half-made copy is taken away");
    }

    #[test]
    fn a_paused_copy_waits_and_then_finishes_whole() {
        let sandbox = Sandbox::new("paused-copy");
        let source = big_file(&sandbox, "big.bin", 64);
        let dest = sandbox.0.join("dest");
        fs::create_dir_all(&dest).unwrap();
        let (stop, paused) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let copying = copy_in_thread(source.clone(), dest.clone(), stop, paused.clone());
        let partial = partial_path(&dest.join("big.bin"));
        wait_for(&partial);
        paused.store(true, AtomicOrdering::Relaxed);
        std::thread::sleep(Duration::from_millis(100));
        let held = fs::metadata(&partial).unwrap().len();
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(fs::metadata(&partial).unwrap().len(), held, "nothing is written while paused");
        assert!(!dest.join("big.bin").exists());
        paused.store(false, AtomicOrdering::Relaxed);
        let target = copying.join().unwrap().unwrap();
        assert_eq!(fs::read(&target).unwrap(), fs::read(&source).unwrap());
        assert!(!partial.exists());
    }

    #[test]
    fn a_sync_replaces_only_once_the_new_copy_is_whole() {
        let sandbox = Sandbox::new("sync-step");
        let from = sandbox.file("left/notes.txt", "new words");
        let to = sandbox.file("right/notes.txt", "old words");
        let shared = Mutex::new(Progress::default());
        let (stop, paused, ctx) = (AtomicBool::new(false), AtomicBool::new(false), egui::Context::default());
        let mut run = Run::new(&shared, &stop, &paused, &ctx, false, TransferOptions::default());
        let kept = Mutex::new(Vec::new());
        let discard = |path: &Path| {
            kept.lock().unwrap_or_else(PoisonError::into_inner).push(fs::read_to_string(path).unwrap());
            fs::remove_file(path).map_err(|e| e.to_string())
        };
        let copy = |from: &Path, to: &Path| SyncStep::Copy { from: from.to_path_buf(), to: to.to_path_buf(), from_was: snapshot(from).unwrap(), to_was: snapshot(to) };
        apply_step(&copy(&from, &to), &mut run, &discard).unwrap();
        assert_eq!(fs::read_to_string(&to).unwrap(), "new words");
        assert_eq!(*kept.lock().unwrap_or_else(PoisonError::into_inner), ["old words"], "the old version was handed over to be kept");
        assert_eq!(fs::read_dir(to.parent().unwrap()).unwrap().count(), 1, "nothing staged is left");

        // A new item never lands on something that appeared since the comparison.
        let fresh = sandbox.file("left/fresh.txt", "a");
        let step = copy(&fresh, &sandbox.0.join("right/fresh.txt"));
        sandbox.file("right/fresh.txt", "b");
        assert!(apply_step(&step, &mut run, &discard).unwrap_err().contains("appeared"));
        assert_eq!(fs::read_to_string(sandbox.0.join("right/fresh.txt")).unwrap(), "b");
    }

    #[test]
    fn a_sync_refuses_anything_changed_since_the_comparison() {
        let sandbox = Sandbox::new("sync-changed");
        let from = sandbox.file("left/a.txt", "left version");
        let to = sandbox.file("right/a.txt", "right version");
        let shared = Mutex::new(Progress::default());
        let (stop, paused, ctx) = (AtomicBool::new(false), AtomicBool::new(false), egui::Context::default());
        let mut run = Run::new(&shared, &stop, &paused, &ctx, false, TransferOptions::default());
        let discarded = Mutex::new(0);
        let discard = |path: &Path| {
            *discarded.lock().unwrap_or_else(PoisonError::into_inner) += 1;
            fs::remove_file(path).map_err(|e| e.to_string())
        };
        let step = SyncStep::Copy { from: from.clone(), to: to.clone(), from_was: snapshot(&from).unwrap(), to_was: snapshot(&to) };

        // The destination was edited after the preview: it's left alone.
        fs::write(&to, "edited on the right since").unwrap();
        assert!(apply_step(&step, &mut run, &discard).unwrap_err().contains("changed"));
        assert_eq!(fs::read_to_string(&to).unwrap(), "edited on the right since");

        // The source was edited: nothing is copied from it.
        let step = SyncStep::Copy { from: from.clone(), to: to.clone(), from_was: snapshot(&from).unwrap(), to_was: snapshot(&to) };
        fs::write(&from, "edited on the left").unwrap();
        assert!(apply_step(&step, &mut run, &discard).is_err());
        assert_eq!(fs::read_to_string(&to).unwrap(), "edited on the right since");

        // Trashing something that changed, or has gone, is refused too.
        let trash = SyncStep::Trash { path: to.clone(), was: snapshot(&to).unwrap() };
        fs::write(&to, "changed again").unwrap();
        assert!(apply_step(&trash, &mut run, &discard).is_err());
        let gone = SyncStep::Trash { path: sandbox.0.join("right/missing.txt"), was: snapshot(&to).unwrap() };
        assert!(apply_step(&gone, &mut run, &discard).unwrap_err().contains("gone"));
        assert_eq!(*discarded.lock().unwrap_or_else(PoisonError::into_inner), 0, "nothing was discarded");
        assert_eq!(fs::read_dir(sandbox.0.join("right")).unwrap().count(), 1, "nothing staged is left");
    }

    #[test]
    fn a_sync_notices_an_edit_that_keeps_size_and_time() {
        let sandbox = Sandbox::new("same-size-edit");
        let file = sandbox.file("notes.txt", "version one");
        let when = fs::metadata(&file).unwrap().modified().unwrap();
        let before = snapshot(&file).unwrap();
        fs::write(&file, "version two").unwrap();
        fs::OpenOptions::new().write(true).open(&file).unwrap().set_modified(when).unwrap();
        let after = snapshot(&file).unwrap();
        assert_eq!((after.size, after.modified), (before.size, before.modified), "same size and time");
        assert_ne!(after, before, "but the content check tells them apart");
        let big = big_file(&sandbox, "big.bin", 3);
        let sample = content_digest(&big, fs::metadata(&big).unwrap().len());
        let mut bytes = fs::read(&big).unwrap();
        let middle = bytes.len() / 2;
        bytes[middle] ^= 1;
        fs::write(&big, &bytes).unwrap();
        assert_ne!(content_digest(&big, bytes.len() as u64), sample, "a change in the middle of a big file is seen");
    }

    #[test]
    fn problems_that_stop_everything_end_the_job() {
        let full = io::Error::from_raw_os_error(if cfg!(windows) { 112 } else { 28 });
        assert!(describe_error(&full).starts_with(DISK_FULL), "{}", describe_error(&full));
        let gone = io::Error::from_raw_os_error(if cfg!(windows) { 55 } else { 5 });
        assert!(describe_error(&gone).starts_with(DRIVE_GONE), "{}", describe_error(&gone));
        assert!(ends_the_job(&format!("report.pdf: {}", describe_error(&full))));
        assert!(!ends_the_job("report.pdf: You don't have permission to open this."));
    }

    #[test]
    fn being_kept_out_is_told_apart_from_other_problems() {
        let denied = io::Error::from(io::ErrorKind::PermissionDenied);
        assert!(is_permission_problem(&describe_error(&denied)));
        assert!(!is_permission_problem(&describe_error(&io::Error::from(io::ErrorKind::NotFound))));
        let full = io::Error::from_raw_os_error(if cfg!(windows) { 112 } else { 28 });
        assert!(!is_permission_problem(&describe_error(&full)));
    }

    #[test]
    fn a_folders_snapshot_notices_changes_deep_inside() {
        let sandbox = Sandbox::new("snapshot");
        sandbox.file("tree/deep/er/a.txt", "a");
        let before = snapshot(&sandbox.0.join("tree")).unwrap();
        fs::write(sandbox.0.join("tree/deep/er/a.txt"), "longer").unwrap();
        assert_ne!(snapshot(&sandbox.0.join("tree")).unwrap(), before);
        assert_eq!(snapshot(&sandbox.0.join("nothing")), None);
    }

    /// Leftovers deep inside a copied folder are found, but nothing else is, and links aren't
    /// followed.
    #[test]
    fn leftovers_are_found_inside_folders() {
        let sandbox = Sandbox::new("leftovers-deep");
        let top = sandbox.file(".a.txt.waypoint-partial", "half");
        let deep = sandbox.file("Photos/2026/.b.jpg.waypoint-partial", "half");
        sandbox.file("Photos/2026/b.jpg", "whole");
        sandbox.file("Photos/notes.waypoint-partial.txt", "not one");
        assert_eq!(find_leftovers(&sandbox.0), {
            let mut both = vec![top, deep];
            both.sort();
            both
        });
    }

    /// Changing only a name's letter case works where the disk ignores case, and still never
    /// replaces a different file.
    #[test]
    fn a_name_can_change_only_its_case() {
        let sandbox = Sandbox::new("recase");
        let lower = sandbox.file("report.txt", "r");
        let upper = sandbox.0.join("Report.txt");
        let ignores_case = fs::symlink_metadata(&upper).is_ok();
        if ignores_case && cfg!(any(windows, target_os = "macos")) {
            place_or_recase(&lower, &upper).unwrap();
            let names: Vec<_> = fs::read_dir(&sandbox.0).unwrap().flatten().map(|item| item.file_name()).collect();
            assert_eq!(names, [std::ffi::OsString::from("Report.txt")]);
        }
        let other = sandbox.file("other.txt", "o");
        let taken = sandbox.file("taken.txt", "t");
        assert!(place_or_recase(&other, &taken).is_err(), "a different file is never replaced");
        assert_eq!(fs::read_to_string(&taken).unwrap(), "t");
    }

    #[test]
    fn leftovers_from_a_cut_off_copy_are_told_from_running_ones() {
        let sandbox = Sandbox::new("leftovers");
        let old = sandbox.file(".report.pdf.waypoint-partial", "half");
        assert!(is_abandoned(&old));
        let running = sandbox.file(".video.mp4.waypoint-partial", "copying");
        let guard = Active::new(&running);
        assert!(!is_abandoned(&running), "a running copy's file is never offered for clean-up");
        drop(guard);
        assert!(is_abandoned(&running));
        assert!(!is_abandoned(&sandbox.file("report.pdf", "whole")));
        assert_eq!(leftover_original_name(".report.pdf.waypoint-partial"), "report.pdf");
        assert_eq!(leftover_original_name(".report.pdf.2.waypoint-partial"), "report.pdf");
        assert_eq!(leftover_original_name(".photos.waypoint-sync"), "photos");
        // A new copy never writes over a leftover.
        let next = partial_path(&sandbox.0.join("report.pdf"));
        assert_ne!(next, old);
        assert_eq!(fs::read_to_string(&old).unwrap(), "half");
    }

    #[test]
    fn what_fails_can_be_tried_again() {
        let sandbox = Sandbox::new("retry");
        let good = sandbox.file("good.txt", "fine");
        let missing = sandbox.0.join("missing.txt");
        let dest = sandbox.0.join("dest");
        fs::create_dir_all(&dest).unwrap();
        let worker = Worker::new(egui::Context::default());
        let id = worker.queue(Job::new(JobKind::Copy, vec![good, missing.clone()], Some(dest.clone())));
        let deadline = Instant::now() + Duration::from_secs(10);
        let state = loop {
            let state = worker.transfers.lock().unwrap_or_else(PoisonError::into_inner).iter().find(|t| t.id == id).map(|t| t.state);
            if !matches!(state, Some(TransferState::Queued | TransferState::Running)) || Instant::now() > deadline {
                break state;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(state, Some(TransferState::Failed));
        assert!(dest.join("good.txt").exists());
        let list = worker.transfers.lock().unwrap_or_else(PoisonError::into_inner);
        let retry = list.iter().find(|t| t.id == id).unwrap().retry.as_ref().unwrap();
        assert_eq!(retry.sources, [missing]);
        assert_eq!(retry.dest.as_deref(), Some(dest.as_path()));
    }

    #[test]
    fn deep_search_finds_nested_matches() {
        let sandbox = Sandbox::new("deep");
        sandbox.file("one/two/budget-2026.xlsx", "");
        sandbox.file("one/other.txt", "");
        let (rx, _guard) = spawn_deep_search(vec![sandbox.0.clone()], Some(sandbox.0.clone()), "budget".into(), egui::Context::default());
        let mut names = Vec::new();
        while let ListMsg::Batch(batch) = rx.recv().unwrap() {
            names.extend(batch.into_iter().map(|e| (e.name, e.location)));
        }
        assert_eq!(names.len(), 1);
        assert_eq!(names[0].0, "budget-2026.xlsx");
        assert!(names[0].1.as_deref().unwrap().ends_with("two"));
    }

    #[test]
    fn a_search_of_whole_drives_covers_each_and_shows_where_in_full() {
        let one = Sandbox::new("drive-one");
        let two = Sandbox::new("drive-two");
        one.file("deep/Report 2026.txt", "");
        two.file("report.md", "");
        two.file("r-e-p-o-r-t.txt", "");
        let (rx, _guard) = spawn_deep_search(vec![one.0.clone(), two.0.clone()], None, "REPORT".into(), egui::Context::default());
        let mut found = Vec::new();
        while let ListMsg::Batch(batch) = rx.recv().unwrap() {
            found.extend(batch.into_iter().map(|e| (e.name, e.location.unwrap_or_default())));
        }
        found.sort();
        let place = |path: PathBuf| path.to_string_lossy().into_owned();
        assert_eq!(found, [("Report 2026.txt".to_owned(), place(one.0.join("deep"))), ("report.md".to_owned(), place(two.0.clone()))]);
    }

    /// How long a search of this computer's main drive takes. Run by hand.
    #[test]
    #[ignore = "walks a whole drive"]
    fn speed_of_a_whole_drive_search() {
        let root = std::env::var_os("WAYPOINT_SEARCH_ROOT").map_or_else(|| PathBuf::from(if cfg!(windows) { r"C:\" } else { "/" }), PathBuf::from);
        let query = std::env::var("WAYPOINT_SEARCH_FOR").unwrap_or_else(|_| "quarterly review".into());
        let started = Instant::now();
        let (rx, _guard) = spawn_deep_search(vec![root], None, query, egui::Context::default());
        let mut first = None;
        let mut found = 0;
        while let ListMsg::Batch(batch) = rx.recv().unwrap() {
            if !batch.is_empty() && first.is_none() {
                first = Some(started.elapsed());
                println!("first: {} in {}", batch[0].name, batch[0].location.as_deref().unwrap_or_default());
            }
            found += batch.len();
        }
        println!("first match after {first:?}, {found} found in {:?}", started.elapsed());
    }

    #[test]
    fn every_word_has_to_be_in_the_name() {
        let words = search_words("tax 2026");
        assert!(has_all_words(&words, "Tax return 2026.pdf"));
        assert!(!has_all_words(&words, "Tax return 2025.pdf"));
        assert!(!has_all_words(&search_words("  "), "anything"));
    }

    #[test]
    fn system_stores_are_left_out() {
        if cfg!(windows) {
            assert!(left_out_of_search(Path::new(r"C:\$Recycle.Bin")));
            assert!(left_out_of_search(Path::new(r"D:\System Volume Information")));
        } else {
            assert!(left_out_of_search(Path::new("/Volumes")));
            assert!(!left_out_of_search(Path::new("/Volumes/Backup")));
        }
        assert!(!left_out_of_search(Path::new("Documents")));
    }
}
