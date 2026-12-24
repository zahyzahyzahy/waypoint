//! Thumbnails kept on disk between runs, under a size limit. All of it is for background threads,
//! apart from reading [`Store::usage`].
//!
//! Each thumbnail is a file of its own, named by a hash of the picture's path, size and modified
//! time, so a picture that changes is looked for under another name and never shown as it was. An
//! index beside them says which picture each belongs to and when it was last used. A thumbnail it
//! doesn't know is still found by its name when its picture is shown, and joins it. But when the
//! folder is read in, those it doesn't know that are over ten minutes old are deleted as leftovers.
//! So losing the index loses nearly all that was kept, and it's made again as it's needed.
//!
//! Several Waypoints may share the folder. Every file is written whole under a name of its own
//! and then renamed into place, and saving the index takes in what the others have added.
//! When thumbnails are switched off in one, a marker file left in the folder stops the others.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::{self, Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use image::{DynamicImage, ImageFormat, RgbaImage};

/// A file's size and modified time, which tell when it has changed.
pub type Stamp = (u64, Option<SystemTime>);

const INDEX: &str = "index.json";
const INDEX_VERSION: u32 = 1;
/// An empty file left in the folder while thumbnails are switched off. It tells every other open
/// Waypoint to stop keeping them, and is removed when one is told to keep them again.
pub(crate) const OFF: &str = "switched-off";
/// How often the folder is looked at for [`OFF`] while thumbnails are being kept.
const LOOK_EVERY: Duration = Duration::from_secs(3);
/// What a thumbnail's file starts with. A sum of the rest follows, then a JPEG or a PNG.
const MAGIC: &[u8; 4] = b"WPT1";
const ENDING: &str = ".thumb";
const QUALITY: u8 = 88;
/// How often the index is saved while it changes.
const SAVE_EVERY: Duration = Duration::from_secs(60);
/// Files the index doesn't know may be another Waypoint's, not in its index yet. After this long
/// they're leftovers.
const LEFTOVER_AFTER: Duration = Duration::from_secs(10 * 60);

/// Where thumbnails are kept: the system's folder for things that can be made again.
pub fn folder() -> Option<PathBuf> {
    Some(dirs::cache_dir()?.join("Waypoint").join("thumbnails"))
}

/// Whether a picture's thumbnail may be kept: only for real files, not what's inside an archive,
/// on GitHub or a remote connection, nor the system's icons.
pub fn storable(path: &Path) -> bool {
    !crate::fsextra::is_virtual(path) && !path.to_str().is_some_and(|text| text.starts_with(crate::preview::SYSTEM_ICON))
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Usage {
    pub bytes: u64,
    pub count: u64,
}

/// How the picture a thumbnail was made from is now.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Presence {
    Same,
    Changed,
    Gone,
    /// Its drive isn't connected, or it can't be asked about.
    Unreachable,
}

/// Looks at a picture on disk. It can take seconds for a network share.
///
/// Gone is only said when the folder it was in is there without it. A missing folder is how a
/// drive that isn't connected looks, and drives can be mounted anywhere.
pub fn presence(path: &Path, stamp: Stamp) -> Presence {
    match fs::metadata(path) {
        Ok(meta) if (meta.len(), meta.modified().ok()) == stamp => Presence::Same,
        Ok(_) => Presence::Changed,
        Err(error) if error.kind() == io::ErrorKind::NotFound && path.parent().is_some_and(Path::is_dir) => Presence::Gone,
        Err(_) => Presence::Unreachable,
    }
}

/// A thumbnail in the index.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Entry {
    path: String,
    /// The picture's size, and its modified time in nanoseconds after 1970 (or before).
    size: u64,
    modified: Option<i64>,
    /// How much room the thumbnail takes.
    bytes: u64,
    /// Seconds after 1970.
    used: u64,
    /// Tells apart thumbnails last used in the same second. Only for this run.
    #[serde(skip)]
    turn: u64,
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct IndexFile {
    version: u32,
    thumbnails: HashMap<String, Entry>,
}

#[derive(Default)]
struct Kept {
    entries: HashMap<String, Entry>,
    /// The names again, by when they were last used.
    by_age: BTreeMap<(u64, u64), String>,
    bytes: u64,
    turn: u64,
    changed: bool,
}

impl Kept {
    /// Puts in an entry, in place of any of that name.
    fn insert(&mut self, name: String, mut entry: Entry) {
        self.forget(&name);
        self.turn += 1;
        entry.turn = self.turn;
        self.bytes = self.bytes.saturating_add(entry.bytes);
        self.by_age.insert((entry.used, entry.turn), name.clone());
        self.entries.insert(name, entry);
        self.changed = true;
    }

    fn forget(&mut self, name: &str) -> Option<Entry> {
        let entry = self.entries.remove(name)?;
        self.by_age.remove(&(entry.used, entry.turn));
        self.bytes = self.bytes.saturating_sub(entry.bytes);
        self.changed = true;
        Some(entry)
    }

    /// The time to note for something used now. Never before the newest, even if the clock was
    /// put back, or what's just been used would be the first to go.
    fn now(&self) -> u64 {
        self.by_age.last_key_value().map_or(0, |((used, _), _)| *used).max(seconds_now())
    }
}

pub struct Store {
    root: PathBuf,
    limit: AtomicU64,
    /// Read from disk the first time it's needed, so opening costs nothing.
    kept: OnceLock<Mutex<Kept>>,
    /// The figures again, so the window can show them without waiting for a thread that's busy.
    bytes: AtomicU64,
    count: AtomicU64,
    /// Held while the index is written or removed. Always taken before `kept`.
    saving: Mutex<()>,
    /// Turned off: nothing more is read or kept.
    closed: AtomicBool,
    /// When the folder was last looked at for [`OFF`].
    looked: Mutex<Option<Instant>>,
    look_every: Duration,
}

impl Store {
    pub fn open(root: PathBuf, limit_bytes: u64) -> Store {
        Store { root, limit: AtomicU64::new(limit_bytes), kept: OnceLock::new(), bytes: AtomicU64::new(0), count: AtomicU64::new(0), saving: Mutex::new(()), closed: AtomicBool::new(false), looked: Mutex::new(None), look_every: LOOK_EVERY }
    }

    /// Reads the index in now, and from then on saves it once a minute while it changes, on a
    /// thread that ends when the store is no longer used.
    pub fn tend(store: &Arc<Store>) {
        let store = Arc::downgrade(store);
        std::thread::spawn(move || {
            if let Some(store) = store.upgrade() {
                drop(store.kept());
            }
            loop {
                std::thread::sleep(SAVE_EVERY);
                let Some(store) = store.upgrade() else { return };
                store.flush();
            }
        });
    }

    fn kept(&self) -> MutexGuard<'_, Kept> {
        let kept = self.kept.get_or_init(|| {
            // This store is here to keep thumbnails, so they've been switched on again. One that's
            // closed before it was used is only here to empty the folder.
            if !self.closed.load(Ordering::SeqCst) {
                let _ = fs::remove_file(self.root.join(OFF));
            }
            let mut kept = load(&self.root);
            self.make_room(&mut kept);
            self.note_usage(&kept);
            Mutex::new(kept)
        });
        kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn note_usage(&self, kept: &Kept) {
        self.bytes.store(kept.bytes, Ordering::Relaxed);
        self.count.store(kept.entries.len() as u64, Ordering::Relaxed);
    }

    /// Deletes a thumbnail. One that can't be deleted stays in the index, as it still takes room.
    fn remove(&self, kept: &mut Kept, name: &str) -> Usage {
        if !is_gone(fs::remove_file(self.root.join(name))) {
            return Usage::default();
        }
        kept.forget(name).map_or(Usage::default(), |entry| Usage { bytes: entry.bytes, count: 1 })
    }

    /// Removes what was used longest ago until the rest is within the limit. Each is tried once.
    fn make_room(&self, kept: &mut Kept) {
        let limit = self.limit.load(Ordering::Relaxed);
        let mut after = None;
        while kept.bytes > limit {
            let next = match after {
                None => kept.by_age.first_key_value(),
                Some(after) => kept.by_age.range((std::ops::Bound::Excluded(after), std::ops::Bound::Unbounded)).next(),
            };
            let Some((age, name)) = next.map(|(age, name)| (*age, name.clone())) else { return };
            self.remove(kept, &name);
            after = Some(age);
        }
    }

    /// The thumbnail kept for a picture that looks like this. It counts as used now.
    pub fn get(&self, path: &Path, stamp: Stamp) -> Option<RgbaImage> {
        if self.closed.load(Ordering::SeqCst) {
            return None;
        }
        let text = path.to_str()?;
        let name = name_of(text, stamp);
        let file = self.root.join(&name);
        let read = fs::read(&file);
        let missing = read.as_ref().is_err_and(|error| matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory));
        let image = read.ok().and_then(|bytes| unpack(&bytes));
        let mut kept = self.kept();
        if image.is_none() {
            if missing {
                kept.forget(&name);
            } else {
                self.remove(&mut kept, &name);
            }
        } else {
            // One the index doesn't know was made by another Waypoint, or before a crash.
            let known = kept.entries.get(&name).cloned();
            // It may also have been removed since it was read, and then there's nothing to note.
            if let Some(entry) = known.or_else(|| fs::metadata(&file).ok().map(|meta| entry_for(text, stamp, meta.len()))) {
                let used = kept.now();
                kept.insert(name, Entry { used, ..entry });
                self.make_room(&mut kept);
            }
        }
        self.note_usage(&kept);
        image
    }

    /// Keeps a thumbnail, and makes room for it. Returns whether it was kept.
    pub fn put(&self, path: &Path, stamp: Stamp, thumbnail: &RgbaImage) -> bool {
        // The index is text, so a name that isn't can't go in it.
        let Some(text) = path.to_str() else { return false };
        if self.limit.load(Ordering::Relaxed) == 0 || self.closed.load(Ordering::SeqCst) {
            return false;
        }
        let Some(packed) = pack(thumbnail) else { return false };
        let bytes = packed.len() as u64;
        if bytes > self.limit.load(Ordering::Relaxed) {
            return false;
        }
        let name = name_of(text, stamp);
        // Before anything is written, so what's read in never holds this one half made.
        drop(self.kept());
        if self.switched_off(self.look_every) {
            return false;
        }
        let Ok(temporary) = self.write_beside(&name, &packed, false) else { return false };
        // Put in place and noted in one go, or it could be removed for room in between.
        let mut kept = self.kept();
        // Asked while `kept` is held, so this can't slip in after [`Store::close`] has cleared.
        if self.closed.load(Ordering::SeqCst) || fs::rename(&temporary, self.root.join(&name)).is_err() {
            let _ = fs::remove_file(&temporary);
            return false;
        }
        let used = kept.now();
        kept.insert(name, Entry { used, ..entry_for(text, stamp, bytes) });
        self.make_room(&mut kept);
        self.note_usage(&kept);
        true
    }

    /// Writes a file whole under a name no other thread or Waypoint uses, ready to be renamed.
    fn write_beside(&self, name: &str, bytes: &[u8], surely: bool) -> io::Result<PathBuf> {
        static WRITTEN: AtomicU64 = AtomicU64::new(0);
        let temporary = self.root.join(format!("{name}.{}-{}.new", std::process::id(), WRITTEN.fetch_add(1, Ordering::Relaxed)));
        let mut file = match fs::File::create(&temporary) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                make_folder(&self.root)?;
                fs::File::create(&temporary)?
            }
            other => other?,
        };
        file.write_all(bytes).and_then(|()| if surely { file.sync_all() } else { Ok(()) }).inspect_err(|_| {
            let _ = fs::remove_file(&temporary);
        })?;
        Ok(temporary)
    }

    /// How much is kept. Never waits for anything: nothing until the index has been read in.
    pub fn usage(&self) -> Usage {
        Usage { bytes: self.bytes.load(Ordering::Relaxed), count: self.count.load(Ordering::Relaxed) }
    }

    /// Whether the index has been read in, and so [`Store::usage`] means something.
    pub fn loaded(&self) -> bool {
        self.kept.get().is_some()
    }

    /// Changes how much may be kept, and removes what no longer fits.
    pub fn set_limit(&self, limit_bytes: u64) {
        self.limit.store(limit_bytes, Ordering::Relaxed);
        let mut kept = self.kept();
        self.make_room(&mut kept);
        self.note_usage(&kept);
    }

    /// Removes the thumbnails of pictures that have changed or gone, and returns what that freed.
    pub fn trim(&self, look: &dyn Fn(&Path, Stamp) -> Presence) -> Usage {
        let all: Vec<(String, String, Stamp)> = self.kept().entries.iter().map(|(name, entry)| (name.clone(), entry.path.clone(), (entry.size, entry.modified.map(time_from)))).collect();
        let mut freed = Usage::default();
        for (name, path, stamp) in all {
            // Looking can be slow, so nothing else waits for it.
            if matches!(look(Path::new(&path), stamp), Presence::Changed | Presence::Gone) {
                let mut kept = self.kept();
                let gone = self.remove(&mut kept, &name);
                self.note_usage(&kept);
                freed = Usage { bytes: freed.bytes + gone.bytes, count: freed.count + gone.count };
            }
        }
        freed
    }

    /// Removes every thumbnail and the index, and returns what that freed. Anything else someone
    /// put in the folder stays.
    pub fn clear(&self) -> Usage {
        let _saving = self.saving.lock().unwrap_or_else(PoisonError::into_inner);
        let mut kept = self.kept();
        let mut freed = Usage::default();
        let mut stuck = HashSet::new();
        for file in fs::read_dir(&self.root).into_iter().flatten().flatten() {
            let Ok(name) = file.file_name().into_string() else { continue };
            let is_thumbnail = is_thumbnail_name(&name);
            if !is_thumbnail && !is_temporary_name(&name) && name != INDEX {
                continue;
            }
            let bytes = file.metadata().map_or(0, |meta| meta.len());
            if !is_gone(fs::remove_file(file.path())) {
                stuck.insert(name);
            } else if is_thumbnail {
                freed = Usage { bytes: freed.bytes + bytes, count: freed.count + 1 };
            }
        }
        let gone: Vec<String> = kept.entries.keys().filter(|name| !stuck.contains(*name)).cloned().collect();
        for name in gone {
            kept.forget(&name);
        }
        kept.changed = !kept.entries.is_empty();
        self.note_usage(&kept);
        freed
    }

    /// Removes every thumbnail for good, as when they're turned off: whatever is still under way
    /// on other threads puts nothing back, and other Waypoints stop once they see [`OFF`].
    pub fn close(&self) -> Usage {
        self.closed.store(true, Ordering::SeqCst);
        // Read in first, as another thread may be part way through that and about to remove the
        // marker. It also makes the folder.
        drop(self.kept());
        let _ = fs::write(self.root.join(OFF), b"");
        self.clear()
    }

    /// Whether thumbnails have been switched off, here or in another Waypoint. The folder is looked
    /// at only if it hasn't been for `every`. Once it's found to be so this store is closed for
    /// good, even if they're switched on again elsewhere, and what it kept since is removed.
    ///
    /// Only asked after the index has been read in, and with neither lock held.
    fn switched_off(&self, every: Duration) -> bool {
        if self.closed.load(Ordering::SeqCst) {
            return true;
        }
        {
            let mut looked = self.looked.lock().unwrap_or_else(PoisonError::into_inner);
            if looked.is_some_and(|at| at.elapsed() < every) {
                return false;
            }
            *looked = Some(Instant::now());
        }
        if !self.root.join(OFF).exists() {
            return false;
        }
        self.closed.store(true, Ordering::SeqCst);
        self.clear();
        true
    }

    /// Saves the index if it has changed.
    pub fn flush(&self) {
        // Nothing has been read in, so nothing has changed.
        if self.kept.get().is_none() {
            return;
        }
        // Once a minute at most, so the folder is always looked at.
        if self.switched_off(Duration::ZERO) {
            return;
        }
        let _saving = self.saving.lock().unwrap_or_else(PoisonError::into_inner);
        if self.closed.load(Ordering::SeqCst) {
            return;
        }
        let body = {
            let mut kept = self.kept();
            if !kept.changed {
                return;
            }
            self.take_in_others(&mut kept);
            self.make_room(&mut kept);
            self.note_usage(&kept);
            kept.changed = false;
            serde_json::to_vec(&IndexFile { version: INDEX_VERSION, thumbnails: kept.entries.clone() })
        };
        let written = body.map_err(io::Error::other).and_then(|body| self.write_beside(INDEX, &body, true)).and_then(|temporary| {
            fs::rename(&temporary, self.root.join(INDEX)).inspect_err(|_| {
                let _ = fs::remove_file(&temporary);
            })
        });
        if written.is_err() {
            self.kept().changed = true;
        }
    }

    /// Brings in what other Waypoints have saved since, and forgets what they've removed.
    fn take_in_others(&self, kept: &mut Kept) {
        let saved = read_index(&self.root).unwrap_or_default().thumbnails;
        let there = |name: &str| self.root.join(name).is_file();
        let removed: Vec<String> = kept.entries.keys().filter(|name| !saved.contains_key(*name) && !there(name)).cloned().collect();
        for name in removed {
            kept.forget(&name);
        }
        for (name, entry) in saved {
            let newer = kept.entries.get(&name).map_or_else(|| is_thumbnail_name(&name) && there(&name), |mine| mine.used < entry.used);
            if newer {
                kept.insert(name, entry);
            }
        }
    }
}

/// What's in the folder, going by the index. Leftovers are deleted on the way.
fn load(root: &Path) -> Kept {
    let mut kept = Kept::default();
    if make_folder(root).is_err() {
        return kept;
    }
    let mut saved = read_index(root).unwrap_or_default().thumbnails;
    let now = seconds_now();
    let mut found = Vec::new();
    let mut leftovers = false;
    for file in fs::read_dir(root).into_iter().flatten().flatten() {
        let Ok(name) = file.file_name().into_string() else { continue };
        if !is_thumbnail_name(&name) && !is_temporary_name(&name) {
            continue;
        }
        if let Some(entry) = saved.remove(&name) {
            // A clock that was wrong once mustn't keep a thumbnail for ever.
            found.push((name, Entry { used: entry.used.min(now), ..entry }));
        } else if file.metadata().and_then(|meta| meta.modified()).is_ok_and(|at| at.elapsed().is_ok_and(|age| age > LEFTOVER_AFTER)) {
            let _ = fs::remove_file(file.path());
            leftovers = true;
        }
    }
    found.sort_by_key(|(_, entry)| entry.used);
    for (name, entry) in found {
        kept.insert(name, entry);
    }
    kept.changed = leftovers || !saved.is_empty();
    kept
}

/// The index, unless there's none, it's damaged or another version wrote it.
fn read_index(root: &Path) -> Option<IndexFile> {
    let index: IndexFile = serde_json::from_slice(&fs::read(root.join(INDEX)).ok()?).ok()?;
    (index.version == INDEX_VERSION).then_some(index)
}

/// Makes the folder for this person only, as thumbnails show what's in their pictures.
fn make_folder(root: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(root)
}

fn is_gone(removed: io::Result<()>) -> bool {
    removed.map_or_else(|error| error.kind() == io::ErrorKind::NotFound, |()| true)
}

fn is_thumbnail_name(name: &str) -> bool {
    name.strip_suffix(ENDING).is_some_and(|hash| hash.len() == 32 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

fn is_temporary_name(name: &str) -> bool {
    let Some((name, _)) = name.strip_suffix(".new").and_then(|rest| rest.rsplit_once('.')) else { return false };
    name == INDEX || is_thumbnail_name(name)
}

/// The name of a thumbnail's file. SHA-256 gives the same in every run and build, and no two
/// pictures the same.
fn name_of(path: &str, (size, modified): Stamp) -> String {
    let mut hash = crate::hashing::Sha256::default();
    hash.update(&size.to_le_bytes());
    // A time that isn't known mustn't be taken for one that is.
    hash.update(&[u8::from(modified.is_some())]);
    hash.update(&modified.map_or(0, nanoseconds).to_le_bytes());
    hash.update(path.as_bytes());
    format!("{}{ENDING}", crate::hashing::hex(&hash.finish()[..16]))
}

fn entry_for(path: &str, (size, modified): Stamp, bytes: u64) -> Entry {
    Entry { path: path.to_owned(), size, modified: modified.map(nanoseconds), bytes, used: 0, turn: 0 }
}

/// Nanoseconds after 1970, or before it if negative. Enough for the years 1678 to 2262.
fn nanoseconds(time: SystemTime) -> i64 {
    let whole = |length: Duration| i64::try_from(length.as_nanos()).unwrap_or(i64::MAX);
    time.duration_since(UNIX_EPOCH).map_or_else(|before| -whole(before.duration()), whole)
}

fn time_from(nanoseconds: i64) -> SystemTime {
    let length = Duration::from_nanos(nanoseconds.unsigned_abs());
    let time = if nanoseconds < 0 { UNIX_EPOCH.checked_sub(length) } else { UNIX_EPOCH.checked_add(length) };
    time.unwrap_or(UNIX_EPOCH)
}

fn seconds_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

/// A thumbnail as it goes on disk: a JPEG, which is several times smaller, or a PNG if any of it
/// is see-through.
fn pack(thumbnail: &RgbaImage) -> Option<Vec<u8>> {
    let mut body = Cursor::new(Vec::new());
    if thumbnail.pixels().all(|pixel| pixel[3] == 255) {
        let solid = DynamicImage::ImageRgba8(thumbnail.clone()).into_rgb8();
        solid.write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(&mut body, QUALITY)).ok()?;
    } else {
        thumbnail.write_to(&mut body, ImageFormat::Png).ok()?;
    }
    let body = body.into_inner();
    Some([MAGIC.as_slice(), &crc32fast::hash(&body).to_le_bytes(), &body].concat())
}

/// Nothing unless every byte is as it was written: a JPEG that's cut off would otherwise be read
/// with the rest of it grey.
fn unpack(bytes: &[u8]) -> Option<RgbaImage> {
    let (sum, body) = bytes.strip_prefix(MAGIC)?.split_first_chunk::<4>()?;
    if crc32fast::hash(body) != u32::from_le_bytes(*sum) {
        return None;
    }
    Some(image::load_from_memory(body).ok()?.into_rgba8())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::tests::sandbox;
    use std::time::Duration;

    fn thumb(shade: u8) -> image::RgbaImage {
        image::RgbaImage::from_pixel(192, 128, image::Rgba([shade, 0, 0, 255]))
    }

    fn stamp(size: u64) -> Stamp {
        (size, Some(std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000)))
    }

    #[test]
    fn what_is_put_comes_back_and_survives_reopening() {
        let root = sandbox("store-roundtrip");
        let store = Store::open(root.to_path_buf(), 10 << 20);
        assert!(store.put(Path::new("/photos/a.jpg"), stamp(10), &thumb(200)));
        store.flush();
        let again = Store::open(root.to_path_buf(), 10 << 20);
        let back = again.get(Path::new("/photos/a.jpg"), stamp(10)).unwrap();
        assert_eq!((back.width(), back.height()), (192, 128));
        assert!(back.get_pixel(5, 5)[0] > 150);
        assert_eq!(again.usage().count, 1);
    }

    #[test]
    fn a_changed_file_never_gets_the_old_thumbnail() {
        let root = sandbox("store-changed");
        let store = Store::open(root.to_path_buf(), 10 << 20);
        store.put(Path::new("/photos/a.jpg"), stamp(10), &thumb(200));
        assert!(store.get(Path::new("/photos/a.jpg"), stamp(11)).is_none());
        let later = stamp(10).1.map(|at| at + Duration::from_nanos(100));
        assert!(store.get(Path::new("/photos/a.jpg"), (10, later)).is_none());
        let freed = store.trim(&|_, at| if at == stamp(10) { Presence::Changed } else { Presence::Same });
        assert_eq!(freed.count, 1);
        assert_eq!(store.usage().count, 0);
    }

    #[test]
    fn the_limit_removes_what_was_used_longest_ago() {
        let root = sandbox("store-limit");
        let store = Store::open(root.to_path_buf(), u64::MAX);
        for n in 0..10u64 {
            store.put(Path::new(&format!("/p/{n}.jpg")), stamp(n), &thumb(n as u8));
        }
        let each = store.usage().bytes / 10;
        assert!(store.get(Path::new("/p/0.jpg"), stamp(0)).is_some()); // now the newest used
        store.set_limit(each * 3 + each / 2);
        assert!(store.usage().bytes <= each * 3 + each / 2);
        assert!(store.get(Path::new("/p/0.jpg"), stamp(0)).is_some());
        assert!(store.get(Path::new("/p/1.jpg"), stamp(1)).is_none());
    }

    /// The limit holds while thumbnails are added too, and what it says is kept is what's there.
    #[test]
    fn adding_past_the_limit_makes_room() {
        let root = sandbox("store-room");
        let store = Store::open(root.to_path_buf(), u64::MAX);
        store.put(Path::new("/p/0.jpg"), stamp(0), &thumb(0));
        let limit = store.usage().bytes * 5 / 2;
        store.set_limit(limit);
        for n in 1..8u64 {
            assert!(store.put(Path::new(&format!("/p/{n}.jpg")), stamp(n), &thumb(0)));
            assert!(store.usage().bytes <= limit);
        }
        assert!(store.get(Path::new("/p/7.jpg"), stamp(7)).is_some());
        assert!(store.get(Path::new("/p/1.jpg"), stamp(1)).is_none());
        let on_disk: Vec<u64> = std::fs::read_dir(&*root).unwrap().flatten().map(|entry| entry.metadata().unwrap().len()).collect();
        assert_eq!((on_disk.iter().sum::<u64>(), on_disk.len() as u64), (store.usage().bytes, store.usage().count));
    }

    #[test]
    fn a_limit_too_small_stores_nothing_and_does_not_loop() {
        let root = sandbox("store-tiny");
        for limit in [0, 40] {
            let store = Store::open(root.to_path_buf(), limit);
            assert!(!store.put(Path::new("/p/a.jpg"), stamp(1), &thumb(9)));
            assert_eq!(store.usage().count, 0);
            assert_eq!(std::fs::read_dir(&*root).unwrap().count(), 0);
        }
    }

    #[test]
    fn damage_is_survived() {
        let root = sandbox("store-damage");
        let store = Store::open(root.to_path_buf(), 10 << 20);
        store.put(Path::new("/p/a.jpg"), stamp(1), &thumb(9));
        store.flush();
        for entry in std::fs::read_dir(&*root).unwrap().flatten() {
            std::fs::write(entry.path(), b"rubbish").unwrap();
        }
        let again = Store::open(root.to_path_buf(), 10 << 20);
        assert!(again.get(Path::new("/p/a.jpg"), stamp(1)).is_none());
        assert!(again.put(Path::new("/p/a.jpg"), stamp(1), &thumb(9)));
        // A folder that can't be made: a file stands where it should be.
        let blocked = root.join("blocked");
        std::fs::write(&blocked, b"x").unwrap();
        let none = Store::open(blocked, 10 << 20);
        assert!(!none.put(Path::new("/p/a.jpg"), stamp(1), &thumb(9)));
        assert!(none.get(Path::new("/p/a.jpg"), stamp(1)).is_none());
        none.flush();
        assert_eq!((none.clear().count, none.usage().count), (0, 0));
    }

    /// Cut off or changed anywhere, a thumbnail is thrown away rather than shown half grey.
    #[test]
    fn a_damaged_thumbnail_is_deleted_and_made_again() {
        let root = sandbox("store-bitrot");
        let store = Store::open(root.to_path_buf(), 10 << 20);
        let path = Path::new("/p/a.jpg");
        let file = root.join(name_of("/p/a.jpg", stamp(1)));
        assert!(store.put(path, stamp(1), &thumb(200)));
        let whole = std::fs::read(&file).unwrap();
        let mut changed = whole.clone();
        changed[whole.len() - 30] ^= 0x10;
        for bytes in [Vec::new(), whole[..6].to_vec(), whole[..whole.len() - 20].to_vec(), changed] {
            std::fs::write(&file, bytes).unwrap();
            assert!(store.get(path, stamp(1)).is_none());
            assert!(!file.exists());
            assert_eq!(store.usage(), Usage { bytes: 0, count: 0 });
            assert!(store.put(path, stamp(1), &thumb(200)));
            assert!(store.get(path, stamp(1)).is_some());
        }
    }

    #[test]
    fn trimming_leaves_drives_that_are_not_connected_and_clearing_takes_everything() {
        let root = sandbox("store-trim");
        let store = Store::open(root.to_path_buf(), 10 << 20);
        store.put(Path::new("/gone/a.jpg"), stamp(1), &thumb(1));
        store.put(Path::new("/unplugged/b.jpg"), stamp(2), &thumb(2));
        store.put(Path::new("/here/c.jpg"), stamp(3), &thumb(3));
        let freed = store.trim(&|path, _| match path.to_str().unwrap() {
            p if p.starts_with("/gone") => Presence::Gone,
            p if p.starts_with("/unplugged") => Presence::Unreachable,
            _ => Presence::Same,
        });
        assert_eq!((freed.count, store.usage().count), (1, 2));
        store.flush();
        assert_eq!(store.clear().count, 2);
        assert_eq!(std::fs::read_dir(&*root).map(|d| d.count()).unwrap_or(0), 0);
        // Nothing is left to write, so the folder stays empty.
        store.flush();
        assert_eq!(std::fs::read_dir(&*root).map(|d| d.count()).unwrap_or(0), 0);
    }

    #[test]
    fn some_things_are_never_stored() {
        assert!(!storable(Path::new(&format!("{}folder", crate::preview::SYSTEM_ICON))));
        assert!(!storable(Path::new("/photos/holiday.zip/a.jpg")));
        assert!(!storable(Path::new("github:someone/project/a.jpg")));
        assert!(storable(Path::new("/photos/a.jpg")));
    }

    #[test]
    fn a_file_is_told_as_the_same_changed_gone_or_out_of_reach() {
        let dir = sandbox("store-presence");
        let folder = dir.join("album");
        std::fs::create_dir(&folder).unwrap();
        let path = folder.join("a.jpg");
        std::fs::write(&path, b"one").unwrap();
        let meta = std::fs::metadata(&path).unwrap();
        let at = (meta.len(), meta.modified().ok());
        assert_eq!(presence(&path, at), Presence::Same);
        std::fs::write(&path, b"longer than before").unwrap();
        assert_eq!(presence(&path, at), Presence::Changed);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(presence(&path, at), Presence::Gone);
        // The folder it was in is gone as well. That looks the same as a drive that isn't connected,
        // wherever it was mounted, so it's left alone.
        std::fs::remove_dir(&folder).unwrap();
        assert_eq!(presence(&path, at), Presence::Unreachable);
        assert_eq!(presence(&dir.join("never-mounted/photos/a.jpg"), at), Presence::Unreachable);
        // A file stands where its folder should be.
        std::fs::write(&folder, b"x").unwrap();
        assert_eq!(presence(&path, at), Presence::Unreachable);
    }

    /// The window shows the figures, so asking for them never reads the index in.
    #[test]
    fn asking_how_much_is_kept_never_waits_for_the_index() {
        let root = sandbox("store-usage");
        let store = Store::open(root.to_path_buf(), 10 << 20);
        assert!(store.put(Path::new("/p/a.jpg"), stamp(1), &thumb(1)));
        store.flush();
        let again = Store::open(root.to_path_buf(), 10 << 20);
        assert_eq!(again.usage(), Usage::default());
        assert!(again.kept.get().is_none());
        assert!(again.get(Path::new("/p/a.jpg"), stamp(1)).is_some());
        assert_eq!(again.usage().count, 1);
    }

    /// Turned off while a picture is still being read: nothing it does afterwards may put anything
    /// back in the folder.
    #[test]
    fn a_closed_store_stays_empty() {
        let root = sandbox("store-closed");
        let store = Store::open(root.to_path_buf(), 10 << 20);
        assert!(store.put(Path::new("/p/a.jpg"), stamp(1), &thumb(1)));
        assert_eq!(store.close().count, 1);
        assert!(!store.put(Path::new("/p/b.jpg"), stamp(2), &thumb(2)));
        assert!(store.get(Path::new("/p/a.jpg"), stamp(1)).is_none());
        store.flush();
        assert_eq!(names(&root), [OFF]);
    }

    fn names(root: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(root).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }

    /// Two windows are two Waypoints with one folder. Switched off in the first, the second stops
    /// too, whether it's a new thumbnail or saving the index that would have written next.
    #[test]
    fn switching_off_in_one_window_stops_the_others() {
        for saves_first in [false, true] {
            let root = sandbox(if saves_first { "store-off-save" } else { "store-off-put" });
            let (one, mut two) = (Store::open(root.to_path_buf(), 10 << 20), Store::open(root.to_path_buf(), 10 << 20));
            two.look_every = Duration::ZERO;
            assert!(one.put(Path::new("/p/1.jpg"), stamp(1), &thumb(1)));
            assert!(two.put(Path::new("/p/2.jpg"), stamp(2), &thumb(2)));
            two.flush();
            assert!(two.put(Path::new("/p/3.jpg"), stamp(3), &thumb(3)));
            assert_eq!(one.close().count, 3);
            assert_eq!(names(&root), [OFF]);
            if saves_first {
                two.flush();
            }
            assert!(!two.put(Path::new("/p/4.jpg"), stamp(4), &thumb(4)));
            two.flush();
            assert_eq!(names(&root), [OFF]);
            assert_eq!(two.usage(), Usage::default());
            // Emptying it again, here or as another starts switched off, leaves the word there.
            two.clear();
            Store::open(root.to_path_buf(), 0).close();
            assert_eq!(names(&root), [OFF]);
        }
    }

    /// The folder isn't looked at for every picture, so a few more may be kept before the other
    /// window notices. It takes those away again when it does.
    #[test]
    fn what_slips_in_before_a_window_notices_is_removed() {
        let root = sandbox("store-off-late");
        let (one, mut two) = (Store::open(root.to_path_buf(), 10 << 20), Store::open(root.to_path_buf(), 10 << 20));
        two.look_every = Duration::from_secs(3600);
        assert!(two.put(Path::new("/p/1.jpg"), stamp(1), &thumb(1)));
        one.close();
        assert!(two.put(Path::new("/p/2.jpg"), stamp(2), &thumb(2)), "it hasn't looked again yet");
        two.look_every = Duration::ZERO;
        assert!(!two.put(Path::new("/p/3.jpg"), stamp(3), &thumb(3)));
        assert_eq!(names(&root), [OFF]);
    }

    /// Saving the index is rare, so it always looks first.
    #[test]
    fn the_index_is_not_saved_once_switched_off_elsewhere() {
        let root = sandbox("store-off-index");
        let (one, mut two) = (Store::open(root.to_path_buf(), 10 << 20), Store::open(root.to_path_buf(), 10 << 20));
        two.look_every = Duration::from_secs(3600);
        assert!(two.put(Path::new("/p/1.jpg"), stamp(1), &thumb(1)));
        one.close();
        two.flush();
        assert_eq!(names(&root), [OFF]);
    }

    #[test]
    fn switching_on_again_keeps_thumbnails_again() {
        let root = sandbox("store-off-on");
        let (one, mut two) = (Store::open(root.to_path_buf(), 10 << 20), Store::open(root.to_path_buf(), 10 << 20));
        two.look_every = Duration::ZERO;
        assert!(two.put(Path::new("/p/1.jpg"), stamp(1), &thumb(1)));
        one.close();
        assert!(!two.put(Path::new("/p/2.jpg"), stamp(2), &thumb(2)));
        let mut again = Store::open(root.to_path_buf(), 10 << 20);
        again.look_every = Duration::ZERO;
        drop(again.kept());
        assert!(names(&root).is_empty());
        assert_eq!(again.usage(), Usage::default());
        assert!(again.put(Path::new("/p/3.jpg"), stamp(3), &thumb(3)));
        again.flush();
        assert_eq!(again.usage().count, 1);
        // The window that stopped stays stopped, and leaves alone what's kept now.
        assert!(!two.put(Path::new("/p/4.jpg"), stamp(4), &thumb(4)));
        two.flush();
        assert!(again.get(Path::new("/p/3.jpg"), stamp(3)).is_some());
        assert_eq!(names(&root).len(), 2);
    }

    /// The name must be the same in every run and every build, or nothing kept would be found.
    #[test]
    fn names_never_change() {
        assert_eq!(name_of("/photos/a.jpg", stamp(10)), "9951e2dc34f51ae4740c689941cea127.thumb");
        assert_ne!(name_of("/photos/a.jpg", stamp(10)), name_of("/photos/a.jpg", (10, None)));
        assert_ne!(name_of("/photos/a.jpg", stamp(10)), name_of("/photos/b.jpg", stamp(10)));
    }

    #[test]
    fn see_through_parts_are_kept() {
        let root = sandbox("store-alpha");
        let store = Store::open(root.to_path_buf(), 10 << 20);
        let glass = image::RgbaImage::from_fn(192, 192, |x, _| if x < 96 { image::Rgba([200, 100, 40, 128]) } else { image::Rgba([0, 0, 0, 0]) });
        assert!(store.put(Path::new("/p/glass.png"), stamp(1), &glass));
        assert_eq!(store.get(Path::new("/p/glass.png"), stamp(1)), Some(glass));
    }

    /// Two Waypoints with the same folder: neither forgets what the other added.
    #[test]
    fn two_stores_share_a_folder() {
        let root = sandbox("store-shared");
        let (one, two) = (Store::open(root.to_path_buf(), 10 << 20), Store::open(root.to_path_buf(), 10 << 20));
        // Both read the folder in while it's empty.
        drop((one.kept(), two.kept()));
        one.put(Path::new("/p/1.jpg"), stamp(1), &thumb(1));
        two.put(Path::new("/p/2.jpg"), stamp(2), &thumb(2));
        // Found though it was the other one that made it.
        assert!(two.get(Path::new("/p/1.jpg"), stamp(1)).is_some());
        assert_eq!(two.usage().count, 2);
        one.flush();
        two.flush();
        let third = Store::open(root.to_path_buf(), 10 << 20);
        drop(third.kept());
        assert_eq!(third.usage(), two.usage());
        // What one removes, the other stops counting when it next saves.
        assert_eq!(third.clear().count, 2);
        two.put(Path::new("/p/3.jpg"), stamp(3), &thumb(3));
        two.flush();
        assert_eq!(two.usage().count, 1);
    }

    #[test]
    fn many_threads_at_once_keep_the_figures_right() {
        let root = sandbox("store-threads");
        let store = Store::open(root.to_path_buf(), u64::MAX);
        store.put(Path::new("/p/first.jpg"), stamp(0), &thumb(0));
        let limit = store.usage().bytes * 20;
        store.set_limit(limit);
        std::thread::scope(|scope| {
            for thread in 0..6u64 {
                let store = &store;
                scope.spawn(move || {
                    for n in 0..60u64 {
                        let path = format!("/p/{}.jpg", (n + thread * 7) % 80);
                        if store.get(Path::new(&path), stamp(1)).is_none() {
                            store.put(Path::new(&path), stamp(1), &thumb(0));
                        }
                        if n % 20 == 0 {
                            store.flush();
                        }
                    }
                });
            }
        });
        assert!(store.usage().bytes <= limit);
        store.flush();
        let kept = std::fs::read_dir(&*root).unwrap().flatten().filter(|entry| entry.file_name() != "index.json");
        let sizes: Vec<u64> = kept.map(|entry| entry.metadata().unwrap().len()).collect();
        assert_eq!((sizes.iter().sum::<u64>(), sizes.len() as u64), (store.usage().bytes, store.usage().count));
    }

    /// Thumbnails no index knows of, as after a crash, don't pile up uncounted.
    #[test]
    fn leftovers_are_tidied_away_once_they_are_old() {
        let root = sandbox("store-leftovers");
        let store = Store::open(root.to_path_buf(), 10 << 20);
        store.put(Path::new("/p/old.jpg"), stamp(1), &thumb(1));
        store.put(Path::new("/p/new.jpg"), stamp(2), &thumb(2));
        drop(store); // never flushed
        let old = root.join(name_of("/p/old.jpg", stamp(1)));
        let half_written = root.join(format!("{}.1-1.new", name_of("/p/half.jpg", stamp(3))));
        std::fs::write(&half_written, b"half").unwrap();
        let someone_elses = root.join("notes.txt");
        std::fs::write(&someone_elses, b"keep me").unwrap();
        for path in [&old, &half_written, &someone_elses] {
            let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(3600)).unwrap();
        }
        let again = Store::open(root.to_path_buf(), 10 << 20);
        drop(again.kept());
        assert_eq!(again.usage().count, 0);
        assert!(!old.exists() && !half_written.exists() && someone_elses.exists());
        assert!(again.get(Path::new("/p/new.jpg"), stamp(2)).is_some());
        assert_eq!(again.usage().count, 1);
        assert_eq!(again.clear().count, 1);
        assert!(someone_elses.exists());
    }
}
