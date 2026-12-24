//! Loads thumbnails, image previews and the inspector's previews away from the UI thread: text
//! with its colours worked out, JSON trees, tables, sound and video details, and PDF pages.

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime};

use eframe::egui;
use image::{DynamicImage, ImageReader};

use crate::animation::{self, Clip};
use crate::highlight::{self, Lang, Span};
use crate::media::MediaInfo;
use crate::thumbstore::Store;

pub(crate) const MAX_IMAGE_FILE: u64 = 256 * 1024 * 1024;
pub const MAX_TEXT_PREVIEW: usize = 512 * 1024;
/// JSON bigger than this is shown as text only.
pub const MAX_JSON_TREE: u64 = 16 * 1024 * 1024;
const MOST_FOLDER_CHILDREN: usize = 5000;
const MAX_QUEUE: usize = 256;
const MAX_TEXTURES: usize = 400;
const MAX_PAGES: usize = 16;
/// How much memory pictures and PDF pages may take, on top of the counts: a full-size preview takes
/// as much as a hundred thumbnails, and a sharp PDF page as much again.
const TEXTURE_BYTES: usize = 384 << 20;
const PAGE_BYTES: usize = 192 << 20;

fn texture_bytes(texture: &egui::TextureHandle) -> usize {
    let [width, height] = texture.size();
    width * height * 4
}

/// Drops the least recently shown until what's kept fits `budget`, but never one shown this frame.
fn trim_to<K: Clone + Eq + std::hash::Hash>(cache: &mut HashMap<K, (usize, u64)>, budget: usize, frame: u64) -> Vec<K> {
    let mut total: usize = cache.values().map(|(bytes, _)| bytes).sum();
    if total <= budget {
        return Vec::new();
    }
    let mut by_age: Vec<(u64, usize, K)> = cache.iter().map(|(key, (bytes, used))| (*used, *bytes, key.clone())).collect();
    by_age.sort_unstable_by_key(|(used, _, _)| *used);
    let mut dropped = Vec::new();
    for (used, bytes, key) in by_age {
        if total <= budget * 3 / 4 || used >= frame {
            break;
        }
        total -= bytes;
        cache.remove(&key);
        dropped.push(key);
    }
    dropped
}

pub const THUMBNAIL_SIZE: u32 = 192;
pub const PREVIEW_SIZE: u32 = 1400;

/// The modified time is part of the key, so an edited picture is never shown stale.
type ImageKey = (PathBuf, u32, Option<SystemTime>);
/// A PDF page: the file, the page, its size and the file's modified time.
type PageKey = (PathBuf, usize, u32, Option<SystemTime>);
/// The picture loaded whole: the file, its modified time and the longest side it may have.
type FullKey = (PathBuf, Option<SystemTime>, u32);
/// A file's size and modified time, as the listing knows them, which tell when it has changed.
pub type Stamp = (u64, Option<SystemTime>);

enum Job {
    Image(ImageKey),
    Details(PathBuf, Stamp),
    Page(PageKey),
}

enum Loaded {
    Image(ImageKey, Option<egui::ColorImage>),
    Details(PathBuf, Stamp, Details),
    Page(PageKey, Option<(egui::ColorImage, Option<usize>)>),
    Full(FullKey, Option<egui::ColorImage>),
    Clip(ImageKey, Option<Clip>),
}

/// Text with its colours, one list of spans per line.
pub struct Highlighted {
    pub lang: Lang,
    pub spans: Vec<Vec<Span>>,
}

pub enum JsonPreview {
    Tree(crate::jsontree::Doc),
    Invalid(crate::jsontree::ParseError),
    /// Bigger than [`MAX_JSON_TREE`].
    TooBig,
}

#[derive(Clone, Default)]
pub struct Details {
    pub text: Option<Arc<Vec<String>>>,
    /// Only the start of a long file was read.
    pub text_cut: bool,
    pub highlight: Option<Arc<Highlighted>>,
    pub json: Option<Arc<JsonPreview>>,
    pub table: Option<Arc<Result<crate::table::Table, String>>>,
    pub media: Option<Arc<MediaInfo>>,
    pub folder_items: Option<usize>,
    pub children: Arc<Vec<(String, bool, u64)>>,
    pub dimensions: Option<(u32, u32)>,
    /// Counts up each time details arrive, so anything remembered about the last ones (such as
    /// row numbers in a table) can tell they've been replaced. 0 is never given out.
    pub generation: u64,
}

/// A PDF page as the inspector sees it.
pub enum PageState {
    Loading,
    Ready(egui::TextureHandle, Option<usize>),
    Failed,
}

#[derive(Default)]
struct Queue {
    jobs: Vec<Job>,
}

/// The thumbnails kept between runs, if they are, as the loader's threads share them.
#[derive(Default)]
struct Keeping {
    store: Mutex<Option<Arc<Store>>>,
    /// Whether any has been stored in this run.
    stored: AtomicBool,
}

impl Keeping {
    fn store(&self) -> Option<Arc<Store>> {
        self.store.lock().ok()?.clone()
    }
}

type PageSlot = (Option<Option<(egui::TextureHandle, Option<usize>)>>, u64);

/// The whole picture to read next. There's room for one, so a newer request replaces one that's
/// still waiting.
type FullRequest = (Mutex<Option<FullKey>>, Condvar);

/// The one picture held whole, for the inspector to zoom into. It's apart from the others: it takes
/// none of their room and never pushes them out.
struct FullSlot {
    key: FullKey,
    texture: Option<egui::TextureHandle>,
    /// Whether its load has finished.
    done: bool,
    /// The last frame it was asked for or kept.
    used: u64,
    asked: Instant,
}

/// A clip ready to play: each frame with how long it shows, and how many times it plays.
pub type ClipFrames<'a> = (&'a [(egui::TextureHandle, Duration)], Option<NonZeroU32>);

/// Two clips are held at most: the inspector's and the hovered tile's. Which is which is told by
/// the size asked for.
fn clip_role(size: u32) -> usize {
    usize::from(size == THUMBNAIL_SIZE)
}

/// What the thread that reads clips has been asked for, one of each role.
#[derive(Default)]
struct ClipRequests {
    /// Held or on its way. A load stops once its clip is no longer here.
    wanted: [Option<ImageKey>; 2],
    /// Not started yet.
    waiting: [bool; 2],
}

type ClipQueue = (Mutex<ClipRequests>, Condvar);

/// A moving picture's frames. Like the whole picture, it takes none of the others' room.
struct ClipSlot {
    key: ImageKey,
    /// Empty while it loads, and for a picture that doesn't move.
    frames: Vec<(egui::TextureHandle, Duration)>,
    /// How many times it plays; `None` is for ever.
    plays: Option<NonZeroU32>,
    done: bool,
    /// The last frame it was asked for.
    used: u64,
}

pub struct Loader {
    queue: Arc<(Mutex<Queue>, Condvar)>,
    results: Receiver<Loaded>,
    /// Each picture, when it was last used, and whether its load has finished.
    textures: HashMap<ImageKey, (Option<egui::TextureHandle>, u64, bool)>,
    /// `None` inside while a page loads; `Some(None)` if it couldn't be drawn.
    pages: HashMap<PageKey, PageSlot>,
    full: Option<FullSlot>,
    /// Read by a thread of its own, so only one is ever being read, and neither it nor the rest of
    /// the loading waits for the other.
    next_full: Arc<FullRequest>,
    /// By [`clip_role`].
    clips: [Option<ClipSlot>; 2],
    /// Read by a thread of its own, so pointing at one GIF after another never has more than one
    /// being read, and pictures aren't kept waiting behind them.
    next_clips: Arc<ClipQueue>,
    details: Option<(PathBuf, Details)>,
    /// The item details were last asked for, and how it looked then.
    details_requested: Option<(PathBuf, Stamp)>,
    /// What the inspector wants details of now, so work on anything else can stop early.
    wanted: Arc<Mutex<Option<PathBuf>>>,
    keeping: Arc<Keeping>,
    frame: u64,
    /// The last generation given to details that arrived.
    generation: u64,
}

impl Loader {
    pub fn new(ctx: egui::Context) -> Loader {
        Loader::reading_with(ctx, load_full, read_clip)
    }

    /// As [`Loader::new`], with the way a whole picture is read given, so tests can watch it.
    #[cfg(test)]
    fn reading_whole_with(ctx: egui::Context, read_full: impl Fn(&Path, u32) -> Option<egui::ColorImage> + Send + Sync + 'static) -> Loader {
        Loader::reading_with(ctx, read_full, read_clip)
    }

    /// As [`Loader::new`], with the ways whole pictures and clips are read given.
    fn reading_with(
        ctx: egui::Context,
        read_full: impl Fn(&Path, u32) -> Option<egui::ColorImage> + Send + Sync + 'static,
        read_clip: impl Fn(&Path, u32, &dyn Fn() -> bool) -> Option<Clip> + Send + 'static,
    ) -> Loader {
        let next_clips = Arc::new(ClipQueue::default());
        let queue = Arc::new((Mutex::new(Queue::default()), Condvar::new()));
        let wanted = Arc::new(Mutex::new(None));
        let keeping = Arc::new(Keeping::default());
        let next_full = Arc::new(FullRequest::default());
        let (tx, results) = std::sync::mpsc::channel();
        // Decoding pictures is slow work that spreads well over the processor's cores; one is left
        // for the window.
        let workers = std::thread::available_parallelism().map_or(2, |n| n.get().saturating_sub(1)).clamp(2, 6);
        for _ in 0..workers {
            let queue = queue.clone();
            let tx = tx.clone();
            let ctx = ctx.clone();
            let wanted = wanted.clone();
            let keeping = keeping.clone();
            std::thread::spawn(move || work(&queue, &tx, &ctx, &wanted, &keeping));
        }
        {
            let (next_clips, tx, ctx) = (next_clips.clone(), tx.clone(), ctx.clone());
            std::thread::spawn(move || work_clips(&next_clips, &tx, &ctx, read_clip));
        }
        {
            let (next_full, ctx) = (next_full.clone(), ctx.clone());
            std::thread::spawn(move || work_full(&next_full, &tx, &ctx, read_full));
        }
        Loader {
            queue,
            results,
            textures: HashMap::new(),
            pages: HashMap::new(),
            full: None,
            next_full,
            clips: [None, None],
            next_clips,
            details: None,
            details_requested: None,
            wanted,
            keeping,
            frame: 0,
            generation: 0,
        }
    }

    /// Says where thumbnails are kept between runs. With `None` they aren't.
    pub fn set_store(&mut self, store: Option<Arc<Store>>) {
        if let Ok(mut current) = self.keeping.store.lock() {
            *current = store;
        }
    }

    /// Whether any thumbnail has been stored since Waypoint started.
    pub fn first_stored(&self) -> bool {
        self.keeping.stored.load(Ordering::Relaxed)
    }

    fn push(&mut self, job: Job) {
        let (lock, wake) = &*self.queue;
        let dropped = add_job(&mut lock.lock().unwrap().jobs, job);
        wake.notify_one();
        // What was dropped would otherwise wait for an answer that never comes.
        match dropped {
            Some(Job::Image(key)) => {
                if matches!(self.textures.get(&key), Some((None, _, false))) {
                    self.textures.remove(&key);
                }
            }
            Some(Job::Page(key)) => {
                if matches!(self.pages.get(&key), Some((None, _))) {
                    self.pages.remove(&key);
                }
            }
            Some(Job::Details(path, stamp)) => {
                if self.details_requested.as_ref() == Some(&(path, stamp)) {
                    self.details_requested = None;
                }
            }
            None => {}
        }
    }

    /// How many pictures, pages and details are waiting to be read.
    pub fn waiting(&self) -> usize {
        self.queue.0.lock().map_or(0, |queue| queue.jobs.len())
    }

    /// Whether any picture asked for is still to come, for the development script.
    #[cfg(debug_assertions)]
    pub fn busy(&self) -> bool {
        self.textures.values().any(|(_, _, done)| !done) || self.full.as_ref().is_some_and(|slot| !slot.done) || self.clips.iter().flatten().any(|slot| !slot.done)
    }

    /// Takes in finished work. Called once per frame.
    pub fn poll(&mut self, ctx: &egui::Context) {
        self.frame += 1;
        // Nothing showed it last frame: the inspector has been hidden, or something covers it.
        if self.full.as_ref().is_some_and(|slot| slot.used + 1 < self.frame) {
            self.drop_full();
        }
        for role in 0..self.clips.len() {
            if self.clips[role].as_ref().is_some_and(|slot| slot.used + 1 < self.frame) {
                self.drop_clip(role);
            }
        }
        while let Ok(loaded) = self.results.try_recv() {
            match loaded {
                Loaded::Image(key, image) => {
                    let started = crate::timings::on().then(Instant::now);
                    let texture = image.map(|image| {
                        ctx.load_texture(key.0.to_string_lossy(), image, egui::TextureOptions::LINEAR)
                    });
                    if let (Some(started), true) = (started, texture.is_some()) {
                        crate::timings::note_handover(started.elapsed());
                    }
                    // System icons are asked for as pictures too, and aren't thumbnails.
                    if key.1 == THUMBNAIL_SIZE && texture.is_some() && !key.0.to_str().is_some_and(|name| name.starts_with(SYSTEM_ICON)) {
                        crate::timings::note_thumbnail_shown();
                    }
                    self.textures.insert(key, (texture, self.frame, true));
                }
                // Details that finished after something else was chosen are of no use.
                Loaded::Details(path, stamp, mut details) => {
                    if self.details_requested.as_ref().is_some_and(|(wanted, at)| *wanted == path && *at == stamp) {
                        self.generation += 1;
                        details.generation = self.generation;
                        self.details = Some((path, details));
                    }
                }
                Loaded::Page(key, page) => {
                    let page = page.map(|(image, pages)| {
                        let name = format!("{}#{}", key.0.to_string_lossy(), key.1);
                        (ctx.load_texture(name, image, egui::TextureOptions::LINEAR), pages)
                    });
                    self.pages.insert(key, (Some(page), self.frame));
                }
                Loaded::Full(key, image) => self.take_full(ctx, key, image),
                Loaded::Clip(key, clip) => self.take_clip(ctx, key, clip),
            }
        }
        if self.textures.len() > MAX_TEXTURES {
            let mut ages: Vec<u64> = self.textures.values().map(|(_, used, _)| *used).collect();
            ages.sort_unstable();
            let cutoff = ages[ages.len() - MAX_TEXTURES / 2];
            self.textures.retain(|_, (_, used, _)| *used >= cutoff);
        }
        if self.pages.len() > MAX_PAGES {
            let mut ages: Vec<u64> = self.pages.values().map(|(_, used)| *used).collect();
            ages.sort_unstable();
            let cutoff = ages[ages.len() - MAX_PAGES / 2];
            self.pages.retain(|_, (_, used)| *used >= cutoff);
        }
        let mut sizes: HashMap<ImageKey, (usize, u64)> = self.textures.iter().map(|(key, (texture, used, _))| (key.clone(), (texture.as_ref().map_or(0, texture_bytes), *used))).collect();
        for key in trim_to(&mut sizes, TEXTURE_BYTES, self.frame) {
            self.textures.remove(&key);
        }
        let mut sizes: HashMap<PageKey, (usize, u64)> = self.pages.iter().map(|(key, (page, used))| (key.clone(), (page.as_ref().and_then(|page| page.as_ref()).map_or(0, |(texture, _)| texture_bytes(texture)), *used))).collect();
        for key in trim_to(&mut sizes, PAGE_BYTES, self.frame) {
            self.pages.remove(&key);
        }
    }

    /// Hands a whole picture that has been read to the renderer, if it's still the one wanted.
    fn take_full(&mut self, ctx: &egui::Context, key: FullKey, image: Option<egui::ColorImage>) {
        if let Some(slot) = self.full.as_mut().filter(|slot| !slot.done && slot.key == key) {
            slot.done = true;
            slot.texture = image.map(|image| ctx.load_texture(key.0.to_string_lossy(), image, egui::TextureOptions::LINEAR));
            if slot.texture.is_some() {
                crate::timings::note_sharp(slot.asked.elapsed());
            }
        }
    }

    /// Hands a clip's frames to the renderer, if it's still one of those wanted.
    fn take_clip(&mut self, ctx: &egui::Context, key: ImageKey, clip: Option<Clip>) {
        let Some(slot) = self.clips[clip_role(key.1)].as_mut().filter(|slot| !slot.done && slot.key == key) else { return };
        slot.done = true;
        let Some(clip) = clip else { return };
        slot.plays = clip.plays;
        let name = key.0.to_string_lossy();
        slot.frames = clip
            .frames
            .into_iter()
            .zip(clip.delays)
            .enumerate()
            .map(|(at, (frame, delay))| (ctx.load_texture(format!("{name}@{at}"), frame, egui::TextureOptions::LINEAR), delay))
            .collect();
    }

    /// A moving picture's frames and how long each shows, scaled to fit `size` or smaller, and
    /// how many times it plays (`None` is for ever). `None` while they load or if it doesn't move. Asked for each frame it's shown: one not asked for is let
    /// go. There's one for thumbnails and one for any other size.
    pub fn clip(&mut self, path: &Path, size: u32, modified: Option<SystemTime>) -> Option<ClipFrames<'_>> {
        let role = clip_role(size);
        let key = (path.to_path_buf(), size, modified);
        if self.clips[role].as_ref().is_none_or(|slot| slot.key != key) {
            self.clips[role] = Some(ClipSlot { key: key.clone(), frames: Vec::new(), plays: None, done: false, used: self.frame });
            if let Ok(mut next) = self.next_clips.0.lock() {
                next.wanted[role] = Some(key);
                next.waiting[role] = true;
                self.next_clips.1.notify_one();
            }
        }
        let slot = self.clips[role].as_mut()?;
        slot.used = self.frame;
        (!slot.frames.is_empty()).then_some((slot.frames.as_slice(), slot.plays))
    }

    /// Whether this file's clip is still being read, so it isn't yet known whether it moves.
    pub fn clip_pending(&self, path: &Path, size: u32) -> bool {
        self.clips[clip_role(size)].as_ref().is_some_and(|slot| slot.key.0 == path && !slot.done)
    }

    /// Whether the inspector's clip could be taken for this file without taking it from another.
    pub fn clip_free_for(&self, path: &Path) -> bool {
        self.clips[clip_role(PREVIEW_SIZE)].as_ref().is_none_or(|slot| slot.key.0 == path)
    }

    fn drop_clip(&mut self, role: usize) {
        self.clips[role] = None;
        if let Ok(mut next) = self.next_clips.0.lock() {
            next.wanted[role] = None;
            next.waiting[role] = false;
        }
    }

    /// The image, or `None` while it loads or if it can't be shown.
    pub fn image(&mut self, path: &Path, size: u32, modified: Option<SystemTime>) -> Option<egui::TextureHandle> {
        let key = (path.to_path_buf(), size, modified);
        if let Some((texture, used, _)) = self.textures.get_mut(&key) {
            *used = self.frame;
            return texture.clone();
        }
        // A placeholder stops the same picture being queued again every frame.
        self.textures.insert(key.clone(), (None, self.frame, false));
        self.push(Job::Image(key));
        None
    }

    /// The whole picture, its longest side at most `side`, or `None` while it loads or if it can't
    /// be read. Only one is held: asking for another drops it.
    pub fn full_image(&mut self, path: &Path, modified: Option<SystemTime>, side: u32) -> Option<egui::TextureHandle> {
        let key = (path.to_path_buf(), modified, side);
        if let Some(slot) = self.full.as_mut().filter(|slot| slot.key == key) {
            slot.used = self.frame;
            return slot.texture.clone();
        }
        self.full = Some(FullSlot { key: key.clone(), texture: None, done: false, used: self.frame, asked: Instant::now() });
        if let Ok(mut next) = self.next_full.0.lock() {
            *next = Some(key);
            self.next_full.1.notify_one();
        }
        None
    }

    /// Whether the whole picture held, or on its way, is this file's.
    pub fn holds_full(&self, path: &Path) -> bool {
        self.full.as_ref().is_some_and(|slot| slot.key.0 == path)
    }

    /// Whether the slot could be taken for this file without taking it from another one.
    pub fn full_free_for(&self, path: &Path) -> bool {
        self.full.is_none() || self.holds_full(path)
    }

    /// Says this file's whole picture is still on screen, though not zoomed far enough to need it.
    pub fn keep_full(&mut self, path: &Path) {
        if let Some(slot) = self.full.as_mut().filter(|slot| slot.key.0 == path) {
            slot.used = self.frame;
        }
    }

    pub fn drop_full(&mut self) {
        self.full = None;
        if let Ok(mut next) = self.next_full.0.lock() {
            *next = None;
        }
    }

    /// Whether a picture has been tried and couldn't be made, as opposed to still loading.
    pub fn image_failed(&self, path: &Path, size: u32, modified: Option<SystemTime>) -> bool {
        matches!(self.textures.get(&(path.to_path_buf(), size, modified)), Some((None, _, true)))
    }

    /// A page of a PDF, drawn in the background. `size` is the longer side in pixels.
    pub fn pdf_page(&mut self, path: &Path, page: usize, size: u32, modified: Option<SystemTime>) -> PageState {
        let key = (path.to_path_buf(), page, size, modified);
        if let Some((state, used)) = self.pages.get_mut(&key) {
            *used = self.frame;
            return match state {
                None => PageState::Loading,
                Some(None) => PageState::Failed,
                Some(Some((texture, pages))) => PageState::Ready(texture.clone(), *pages),
            };
        }
        self.pages.insert(key.clone(), (None, self.frame));
        self.push(Job::Page(key));
        PageState::Loading
    }

    /// The details of an item, read again whenever its size or modified time changes. Those come
    /// from the listing, so nothing is asked of the disk here. While they're read again the old
    /// ones are still given, so the preview doesn't flicker.
    pub fn details(&mut self, path: &Path, stamp: Stamp) -> Option<&Details> {
        if self.details_requested.as_ref().is_none_or(|(wanted, at)| wanted != path || *at != stamp) {
            self.details_requested = Some((path.to_path_buf(), stamp));
            if let Ok(mut wanted) = self.wanted.lock() {
                *wanted = Some(path.to_path_buf());
            }
            self.push(Job::Details(path.to_path_buf(), stamp));
        }
        match &self.details {
            Some((loaded, details)) if loaded == path => Some(details),
            _ => None,
        }
    }

    /// Reads the details again even if the item looks unchanged, as when asked to reload. PDF
    /// pages needn't be forgotten: their key holds the modified time, so an edited file is drawn
    /// afresh anyway.
    pub fn forget_details(&mut self) {
        self.details_requested = None;
    }
}

/// Adds a job to the queue, and returns any that had to be dropped to make room. Only the newest
/// details are wanted, so older requests for them go. Past the limit the oldest picture goes, as
/// the newest are what's on screen; details and PDF pages are few, and are kept.
fn add_job(jobs: &mut Vec<Job>, job: Job) -> Option<Job> {
    if matches!(job, Job::Details(..)) {
        jobs.retain(|queued| !matches!(queued, Job::Details(..)));
    }
    jobs.push(job);
    if jobs.len() <= MAX_QUEUE {
        return None;
    }
    let oldest = jobs.iter().position(|queued| matches!(queued, Job::Image(_))).unwrap_or(0);
    Some(jobs.remove(oldest))
}

/// Something inside an archive is previewed from a copy in the temporary folder.
pub(crate) fn readable(path: &Path) -> std::borrow::Cow<'_, Path> {
    if crate::archive::inside(path) {
        if let Ok(copy) = crate::archive::local_copy(path) {
            return std::borrow::Cow::Owned(copy);
        }
    }
    std::borrow::Cow::Borrowed(path)
}

/// Runs one read on a loader's thread. A bug that panics there gives what a failed read does, and
/// the thread carries on with the next.
fn contained<T: Default>(read: impl FnOnce() -> T) -> T {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(read)).unwrap_or_default()
}

/// Loads a picture, or for a thumbnail takes the one kept from before, and says whether it did.
/// A new one is kept.
fn load_or_kept(path: &Path, size: u32, keeping: &Keeping) -> (Option<egui::ColorImage>, bool) {
    #[cfg(test)]
    crate::resize::planted_fault(path, "panic-reading");
    let store = keeping.store().filter(|_| size == THUMBNAIL_SIZE && crate::thumbstore::storable(path));
    let look = || fs::metadata(path).ok().filter(fs::Metadata::is_file).map(|meta| (meta.len(), meta.modified().ok()));
    let Some((store, stamp)) = store.and_then(|store| Some((store, look()?))) else {
        return (load_image(&readable(path), size), false);
    };
    if let Some(kept) = store.get(path, stamp) {
        crate::timings::note_from_store();
        return (Some(rgba_to_color_image(&kept)), true);
    }
    let Some(image) = load_image(path, size) else { return (None, false) };
    // Not if the file changed while it was read, as it may be the new picture under the old
    // stamp, nor if thumbnails stopped being kept meanwhile.
    if look() == Some(stamp) && keeping.store().is_some_and(|now| Arc::ptr_eq(&now, &store)) {
        let bytes = image.pixels.iter().flat_map(egui::Color32::to_srgba_unmultiplied).collect();
        let thumbnail = image::RgbaImage::from_raw(image.width() as u32, image.height() as u32, bytes);
        if thumbnail.is_some_and(|thumbnail| store.put(path, stamp, &thumbnail)) {
            keeping.stored.store(true, Ordering::Relaxed);
        }
    }
    (Some(image), false)
}

/// The whole picture, or as much of it as the renderer can hold.
fn load_full(path: &Path, side: u32) -> Option<egui::ColorImage> {
    let longest = (side < crate::sharp::LARGEST_SIDE).then_some(side);
    // The decoded picture is let go as soon as the renderer's copy of it is made.
    Some(rgba_to_color_image(&crate::decode::decode(&readable(path), longest)?.image))
}

/// Reads whole pictures, one at a time.
fn work_full(next: &FullRequest, tx: &Sender<Loaded>, ctx: &egui::Context, read: impl Fn(&Path, u32) -> Option<egui::ColorImage>) {
    let (lock, wake) = next;
    loop {
        let key = {
            let Ok(mut next) = lock.lock() else { return };
            loop {
                if let Some(key) = next.take() {
                    break key;
                }
                let Ok(woken) = wake.wait(next) else { return };
                next = woken;
            }
        };
        let image = contained(|| read(&key.0, key.2));
        {
            let Ok(mut next) = lock.lock() else { return };
            match next.as_ref() {
                // Another has been asked for since, so this one is of no use.
                Some(newer) if *newer != key => continue,
                // The same one again, which this answers.
                Some(_) => *next = None,
                None => {}
            }
        }
        if tx.send(Loaded::Full(key, image)).is_err() {
            return;
        }
        ctx.request_repaint();
    }
}

fn read_clip(path: &Path, size: u32, wanted: &dyn Fn() -> bool) -> Option<Clip> {
    animation::load_while(&readable(path), size, wanted)
}

/// Reads clips, one at a time, the inspector's first.
fn work_clips(next: &ClipQueue, tx: &Sender<Loaded>, ctx: &egui::Context, read: impl Fn(&Path, u32, &dyn Fn() -> bool) -> Option<Clip>) {
    let (lock, wake) = next;
    loop {
        let (role, key) = {
            let Ok(mut next) = lock.lock() else { return };
            loop {
                if let Some(role) = next.waiting.iter().position(|waiting| *waiting) {
                    next.waiting[role] = false;
                    if let Some(key) = next.wanted[role].clone() {
                        break (role, key);
                    }
                }
                let Ok(woken) = wake.wait(next) else { return };
                next = woken;
            }
        };
        let abandoned = std::cell::Cell::new(false);
        let still_wanted = || {
            let wanted = lock.lock().is_ok_and(|next| next.wanted[role].as_ref() == Some(&key));
            abandoned.set(abandoned.get() || !wanted);
            wanted
        };
        let clip = contained(|| read(&key.0, key.1, &still_wanted));
        {
            let Ok(mut next) = lock.lock() else { return };
            // One given up part way, then asked for again, is still waiting and is read afresh.
            if abandoned.get() || next.wanted[role].as_ref() != Some(&key) {
                continue;
            }
            next.waiting[role] = false;
        }
        if tx.send(Loaded::Clip(key, clip)).is_err() {
            return;
        }
        ctx.request_repaint();
    }
}

fn work(queue: &(Mutex<Queue>, Condvar), tx: &Sender<Loaded>, ctx: &egui::Context, wanted: &Mutex<Option<PathBuf>>, keeping: &Keeping) {
    let (lock, wake) = queue;
    loop {
        let job = {
            let mut queue = lock.lock().unwrap();
            loop {
                if let Some(job) = queue.jobs.pop() {
                    break job;
                }
                queue = wake.wait(queue).unwrap();
            }
        };
        let loaded = match job {
            Job::Image(key) => {
                // Timed only while the timings overlay is showing.
                let started = crate::timings::on().then(Instant::now);
                let (image, was_kept) = contained(|| load_or_kept(&key.0, key.1, keeping));
                // One that was kept is counted on its own, and nothing was decoded for it.
                if let Some(started) = started.filter(|_| !was_kept) {
                    crate::timings::note_decode(started.elapsed());
                }
                Loaded::Image(key, image)
            }
            Job::Details(path, stamp) => {
                let still_wanted = || wanted.lock().map_or(true, |wanted| wanted.as_deref() == Some(path.as_path()));
                if !still_wanted() {
                    continue;
                }
                let details = contained(|| load_details(&readable(&path), &still_wanted));
                Loaded::Details(path, stamp, details)
            }
            Job::Page(key) => {
                let page = contained(|| crate::system::pdf_page(&readable(&key.0), key.1, key.2).map(|page| (to_color_image(&page.image), page.pages)));
                Loaded::Page(key, page)
            }
        };
        if tx.send(loaded).is_err() {
            return;
        }
        ctx.request_repaint();
    }
}

fn to_color_image(image: &DynamicImage) -> egui::ColorImage {
    rgba_to_color_image(&image.to_rgba8())
}

fn rgba_to_color_image(rgba: &image::RgbaImage) -> egui::ColorImage {
    egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw())
}

/// Draws an SVG at the size wanted, so it stays sharp. It goes on white because so many are dark
/// shapes on nothing, which would vanish on a dark background. Files it refers to aren't loaded.
fn load_svg(path: &Path, size: u32) -> Option<egui::ColorImage> {
    use resvg::{tiny_skia, usvg};
    // Finding the system's fonts is slow, and only needs doing once.
    static FONTS: std::sync::OnceLock<std::sync::Arc<usvg::fontdb::Database>> = std::sync::OnceLock::new();
    let fontdb = FONTS.get_or_init(|| {
        let mut fonts = usvg::fontdb::Database::new();
        fonts.load_system_fonts();
        std::sync::Arc::new(fonts)
    });
    let options = usvg::Options { fontdb: fontdb.clone(), ..usvg::Options::default() };
    let tree = usvg::Tree::from_data(&fs::read(path).ok()?, &options).ok()?;
    let shape = tree.size();
    let scale = size as f32 / shape.width().max(shape.height());
    let width = (shape.width() * scale).ceil().clamp(1.0, size as f32) as u32;
    let height = (shape.height() * scale).ceil().clamp(1.0, size as f32) as u32;
    let mut pixmap = tiny_skia::Pixmap::new(width, height)?;
    pixmap.fill(tiny_skia::Color::WHITE);
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    Some(egui::ColorImage::from_rgba_premultiplied([width as usize, height as usize], pixmap.data()))
}

/// Starts the name of an image that's a system icon rather than a file: `type:` then an extension,
/// or `path:` then a path.
pub const SYSTEM_ICON: &str = "system-icon:";

#[cfg(target_os = "macos")]
fn load_system_icon(key: &str, size: u32) -> Option<egui::ColorImage> {
    let picture = match key.split_once(':')? {
        ("path", path) => crate::macfinder::icon_for_path(Path::new(path), size)?,
        ("type", extension) => crate::macfinder::icon_for_extension(extension, size)?,
        _ => return None,
    };
    let rgba = picture.to_rgba8();
    Some(egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw()))
}

#[cfg(not(target_os = "macos"))]
fn load_system_icon(_key: &str, _size: u32) -> Option<egui::ColorImage> {
    None
}

/// Whether a file is a sound (`Some(false)`) or a video (`Some(true)`), by its name.
pub fn media_kind(name: &str) -> Option<bool> {
    let extension = name.rsplit_once('.')?.1.to_ascii_lowercase();
    match extension.as_str() {
        "mp3" | "wav" | "flac" | "ogg" | "oga" | "opus" | "m4a" | "m4b" | "aac" | "wma" | "aiff" | "aif" | "alac" => Some(false),
        "mp4" | "m4v" | "mov" | "mkv" | "webm" | "avi" | "wmv" | "3gp" | "mpg" | "mpeg" | "ts" | "mts" | "m2ts" => Some(true),
        _ => None,
    }
}

/// Like [`media_kind`], but looks inside files whose ending could be either: `.ts` and `.mts` are
/// TypeScript as often as video. It reads the file, so it's for the loader's threads only.
fn media_kind_of(path: &Path, name: &str) -> Option<bool> {
    let kind = media_kind(name)?;
    let extension = name.rsplit_once('.')?.1.to_ascii_lowercase();
    if matches!(extension.as_str(), "ts" | "mts") && !looks_like_transport_stream(path) {
        return None;
    }
    Some(kind)
}

/// An MPEG transport stream is made of 188-byte packets that each start with 0x47; a camera's
/// `.mts` puts a 4-byte time before each, making them 192 bytes.
fn looks_like_transport_stream(path: &Path) -> bool {
    let mut start = Vec::with_capacity(200);
    let Ok(file) = fs::File::open(path) else { return false };
    if file.take(200).read_to_end(&mut start).is_err() {
        return false;
    }
    is_transport_stream(&start)
}

fn is_transport_stream(start: &[u8]) -> bool {
    [(0, 188), (4, 192)].iter().any(|&(first, packet)| match start.get(first) {
        Some(0x47) if start.len() > first + packet => start[first + packet] == 0x47,
        // Too short to see a second packet: only if it isn't text, since "G" is 0x47 too.
        Some(0x47) => first == 0 && text_from_bytes(start).is_none(),
        _ => false,
    })
}

/// Endings that mean JSON with comments or other loosenings the strict reader doesn't take, so a
/// failure to read one isn't an error worth showing.
fn is_loose_json(lower_name: &str) -> bool {
    lower_name.rsplit_once('.').is_some_and(|(_, extension)| matches!(extension, "jsonc" | "json5" | "babelrc" | "eslintrc"))
}

/// Makes a picture from a file's bytes, with limits on how much it may take to decode.
fn decode_limited(bytes: &[u8], size: u32) -> Option<egui::ColorImage> {
    let mut reader = ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(256 * 1024 * 1024);
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    reader.limits(limits);
    let decoded = reader.decode().ok()?;
    let scaled = if decoded.width() > size || decoded.height() > size { decoded.thumbnail(size, size) } else { decoded };
    Some(to_color_image(&scaled))
}

fn load_image(path: &Path, size: u32) -> Option<egui::ColorImage> {
    if let Some(key) = path.to_str().and_then(|text| text.strip_prefix(SYSTEM_ICON)) {
        return load_system_icon(key, size);
    }
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    match media_kind_of(path, &name) {
        // Videos are pictured by the system; sounds by the cover inside them.
        Some(true) => return crate::system::system_thumbnail(path, size).map(|picture| to_color_image(&picture.thumbnail(size, size))),
        Some(false) => return crate::media::artwork(path).and_then(|bytes| decode_limited(&bytes, size)),
        None => {}
    }
    if meta.len() > MAX_IMAGE_FILE {
        return None;
    }
    if path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("pdf")) {
        let page = crate::system::pdf_first_page(path, size)?;
        return Some(to_color_image(&page.thumbnail(size, size)));
    }
    if path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("svg")) {
        return load_svg(path, size);
    }
    Some(rgba_to_color_image(&crate::decode::decode(path, Some(size))?.image))
}

/// Fills what one source doesn't know from another.
fn merge_media(mut info: MediaInfo, other: MediaInfo) -> MediaInfo {
    info.duration = info.duration.or(other.duration);
    info.width = info.width.or(other.width);
    info.height = info.height.or(other.height);
    info.frame_rate = info.frame_rate.or(other.frame_rate);
    info.sample_rate = info.sample_rate.or(other.sample_rate);
    info.channels = info.channels.or(other.channels);
    info.bitrate = info.bitrate.or(other.bitrate);
    info
}

fn load_details(path: &Path, still_wanted: &dyn Fn() -> bool) -> Details {
    let Ok(meta) = fs::metadata(path) else {
        return Details::default();
    };
    if meta.is_dir() {
        let Ok(read) = fs::read_dir(path) else { return Details::default() };
        let mut children = Vec::new();
        let mut count = 0;
        for item in read.flatten() {
            count += 1;
            if children.len() < MOST_FOLDER_CHILDREN {
                let (is_dir, size) = item.metadata().map_or((false, 0), |m| (m.is_dir(), m.len()));
                children.push((item.file_name().to_string_lossy().into_owned(), is_dir, size));
            }
        }
        children.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| crate::fsops::natural_cmp(&a.0.to_lowercase(), &b.0.to_lowercase())));
        return Details { folder_items: Some(count), children: Arc::new(children), ..Details::default() };
    }
    // Only regular files: opening a Unix pipe or device could wait forever.
    if !meta.is_file() {
        return Details::default();
    }
    let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    if let Some(is_video) = media_kind_of(path, &name) {
        let ours = crate::media::read_info(path).unwrap_or_default();
        // The system fills in what Waypoint can't read itself, such as an MKV's length.
        let complete = ours.duration.is_some() && (!is_video || ours.width.is_some());
        let info = if complete { ours } else { merge_media(ours, crate::system::media_properties(path).unwrap_or_default()) };
        return Details { media: Some(Arc::new(info)), ..Details::default() };
    }
    let lower = name.to_ascii_lowercase();
    // Only for what's shown as a picture: the system also finds a size in PDFs and drawings.
    let is_picture = crate::fsops::kind_of(&lower, false) == crate::fsops::Kind::Image && !lower.ends_with(".svg");
    // The upright size comes first, as the picture is drawn upright and in this shape.
    let dimensions = is_picture.then(|| crate::decode::real_size(path)).flatten().or_else(|| {
        let reader = ImageReader::open(path).ok()?.with_guessed_format().ok()?;
        reader.format()?;
        reader.into_dimensions().ok()
    });
    if dimensions.is_some() {
        return Details { dimensions, ..Details::default() };
    }
    let is_table = [".csv", ".tsv", ".tab"].iter().any(|ending| lower.ends_with(ending));
    let (text, text_cut) = read_text_start(path);
    if !still_wanted() {
        return Details::default();
    }
    let lang = highlight::lang_for(&name);
    let lines: Option<Vec<String>> = text.as_deref().map(|t| t.lines().map(str::to_owned).collect());
    let highlight = match (&lines, lang) {
        (Some(lines), Some(lang)) => Some(Arc::new(Highlighted { lang, spans: highlight::highlight(lines, lang) })),
        _ => None,
    };
    let json = (lang == Some(Lang::Json) && text.is_some()).then(|| load_json(path, meta.len(), text_cut, text.as_deref(), still_wanted));
    // Loose JSON gets a tree when it happens to be strict, and is otherwise simply shown as text.
    let json = json.filter(|json| !(is_loose_json(&lower) && matches!(json, JsonPreview::Invalid(_)))).map(Arc::new);
    let table = (is_table && text.is_some()).then(|| Arc::new(load_table(path, &name, still_wanted)));
    Details { text: lines.map(Arc::new), text_cut, highlight, json, table, ..Details::default() }
}

fn load_json(path: &Path, size: u64, cut: bool, start: Option<&str>, still_wanted: &dyn Fn() -> bool) -> JsonPreview {
    if size > MAX_JSON_TREE {
        return JsonPreview::TooBig;
    }
    let whole = if cut {
        match fs::read(path).ok().and_then(|bytes| String::from_utf8(bytes).ok()) {
            Some(text) => text,
            None => return JsonPreview::TooBig,
        }
    } else {
        start.unwrap_or_default().to_owned()
    };
    if !still_wanted() {
        return JsonPreview::TooBig;
    }
    match crate::jsontree::parse(whole) {
        Ok(doc) => JsonPreview::Tree(doc),
        Err(error) => JsonPreview::Invalid(error),
    }
}

fn load_table(path: &Path, name: &str, still_wanted: &dyn Fn() -> bool) -> Result<crate::table::Table, String> {
    let mut file = fs::File::open(path).map_err(|error| error.to_string())?;
    let mut start = vec![0u8; 64 * 1024];
    let read = file.read(&mut start).map_err(|error| error.to_string())?;
    start.truncate(read);
    let delimiter = crate::table::delimiter_for(name, &start);
    let reader = std::io::Cursor::new(start).chain(file);
    crate::table::read(reader, delimiter, crate::table::MAX_ROWS, crate::table::MAX_BYTES, still_wanted).map_err(|error| error.to_string())
}

fn read_text_start(path: &Path) -> (Option<String>, bool) {
    let Ok(file) = fs::File::open(path) else { return (None, false) };
    let mut bytes = Vec::with_capacity(MAX_TEXT_PREVIEW.min(8192));
    if file.take(MAX_TEXT_PREVIEW as u64).read_to_end(&mut bytes).is_err() {
        return (None, false);
    }
    (text_from_bytes(&bytes), bytes.len() == MAX_TEXT_PREVIEW)
}

/// Text only if it looks like text; the read may have cut the last character in half.
fn text_from_bytes(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() || bytes.contains(&0) {
        return None;
    }
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(text) => Some(text.to_owned()),
        Err(error) if error.error_len().is_none() => {
            Some(String::from_utf8_lossy(&bytes[..error.valid_up_to()]).into_owned())
        }
        Err(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Over budget, the least recently shown go first, down to three quarters, but never one shown
    /// this frame.
    #[test]
    fn caches_keep_to_their_memory_budget() {
        let mut cache: HashMap<u32, (usize, u64)> = (0..10).map(|n| (n, (100, u64::from(n)))).collect();
        assert!(trim_to(&mut cache, 2000, 9).is_empty(), "within budget nothing goes");
        let mut dropped = trim_to(&mut cache, 400, 9);
        dropped.sort_unstable();
        assert_eq!(dropped, [0, 1, 2, 3, 4, 5, 6]);
        let mut busy: HashMap<u32, (usize, u64)> = (0..4).map(|n| (n, (100, 5))).collect();
        assert!(trim_to(&mut busy, 100, 5).is_empty(), "what's on screen now stays");
    }

    #[test]
    fn text_detection_rejects_binary_and_tolerates_a_cut_character() {
        assert_eq!(text_from_bytes(b"hello").as_deref(), Some("hello"));
        assert_eq!(text_from_bytes(b"\xEF\xBB\xBFhi").as_deref(), Some("hi"));
        assert_eq!(text_from_bytes(b"ab\xE2\x82").as_deref(), Some("ab"));
        assert_eq!(text_from_bytes(b"a\0b"), None);
        assert_eq!(text_from_bytes(b"a\xFFb"), None);
        assert_eq!(text_from_bytes(b""), None);
    }

    /// The inspector draws the picture, which is upright, to the shape its details give.
    #[test]
    fn details_give_a_sideways_photo_its_upright_size() {
        let dir = crate::decode::tests::sandbox("details-turned");
        let path = crate::decode::tests::turned_jpeg(&dir, 400, 200, 6);
        assert_eq!(load_details(&path, &|| true).dimensions, Some((200, 400)));
        let shown = load_image(&path, PREVIEW_SIZE).unwrap();
        assert_eq!(shown.size, [200, 400]);
    }

    /// The `image` crate can't read a TIFF as it's built here, so its size comes from the system.
    #[cfg(target_os = "macos")]
    #[test]
    fn details_give_the_size_of_what_only_the_system_reads() {
        let dir = crate::decode::tests::sandbox("details-size");
        let (png, tiff) = (dir.join("p.png"), dir.join("p.tiff"));
        image::RgbaImage::from_pixel(64, 48, image::Rgba([200, 30, 30, 255])).save(&png).unwrap();
        let made = std::process::Command::new("/usr/bin/sips").args(["-s", "format", "tiff"]).arg(&png).arg("--out").arg(&tiff).output().unwrap();
        assert!(made.status.success(), "sips could not make a TIFF");
        assert_eq!(load_details(&tiff, &|| true).dimensions, Some((64, 48)));
        // A file that only claims to be a picture is still shown for what it is.
        let text = dir.join("notes.tiff");
        fs::write(&text, "just words").unwrap();
        let details = load_details(&text, &|| true);
        assert!(details.dimensions.is_none() && details.text.is_some());
    }

    /// Asks for a picture as the window does, afresh, and waits until it's come or failed.
    fn shown(loader: &mut Loader, path: &Path, size: u32) -> Option<[usize; 2]> {
        let ctx = egui::Context::default();
        let modified = fs::metadata(path).and_then(|meta| meta.modified()).ok();
        loader.textures.clear();
        let started = Instant::now();
        loop {
            if let Some(texture) = loader.image(path, size, modified) {
                return Some(texture.size());
            }
            if loader.image_failed(path, size, modified) {
                return None;
            }
            assert!(started.elapsed() < std::time::Duration::from_secs(60), "the picture never came");
            std::thread::sleep(std::time::Duration::from_millis(2));
            loader.poll(&ctx);
        }
    }

    #[test]
    fn thumbnails_are_kept_and_come_back_without_the_picture() {
        let dir = crate::decode::tests::sandbox("loader-store");
        let store = Arc::new(Store::open(dir.join("kept"), 10 << 20));
        let mut loader = Loader::new(egui::Context::default());
        loader.set_store(Some(store.clone()));
        let path = dir.join("a.png");
        image::RgbaImage::from_pixel(800, 400, image::Rgba([10, 200, 30, 255])).save(&path).unwrap();

        // Only thumbnails are kept, not the inspector's larger pictures.
        assert_eq!(shown(&mut loader, &path, PREVIEW_SIZE), Some([800, 400]));
        assert_eq!((store.usage().count, loader.first_stored()), (0, false));
        assert_eq!(shown(&mut loader, &path, THUMBNAIL_SIZE), Some([192, 96]));
        assert_eq!((store.usage().count, loader.first_stored()), (1, true));

        // The same size and time, but no longer a picture: only the store can have it.
        let meta = fs::metadata(&path).unwrap();
        fs::write(&path, vec![b'x'; meta.len() as usize]).unwrap();
        fs::OpenOptions::new().write(true).open(&path).unwrap().set_modified(meta.modified().unwrap()).unwrap();
        assert_eq!(shown(&mut loader, &path, THUMBNAIL_SIZE), Some([192, 96]));
        loader.set_store(None);
        assert_eq!(shown(&mut loader, &path, THUMBNAIL_SIZE), None);

        // Another picture under the same name is shown as it is now. With the store off it isn't
        // kept, and with it on it is.
        image::RgbaImage::from_pixel(300, 600, image::Rgba([10, 20, 230, 255])).save(&path).unwrap();
        assert_eq!(shown(&mut loader, &path, THUMBNAIL_SIZE), Some([96, 192]));
        assert_eq!(store.usage().count, 1);
        loader.set_store(Some(store.clone()));
        assert_eq!(shown(&mut loader, &path, THUMBNAIL_SIZE), Some([96, 192]));
        assert_eq!(store.usage().count, 2);
        assert_eq!(store.trim(&crate::thumbstore::presence).count, 1);
    }

    /// Thumbnails still show when none can be kept, and what's inside an archive never is.
    #[test]
    fn thumbnails_show_without_being_kept() {
        let dir = crate::decode::tests::sandbox("loader-unkept");
        let path = dir.join("a.png");
        image::RgbaImage::from_pixel(800, 400, image::Rgba([10, 200, 30, 255])).save(&path).unwrap();
        // A folder named like an archive is taken for one, by its name.
        let inside = dir.join("photos.zip");
        fs::create_dir(&inside).unwrap();
        fs::copy(&path, inside.join("a.png")).unwrap();
        let blocked = dir.join("blocked");
        fs::write(&blocked, "a file where the folder should be").unwrap();
        let mut loader = Loader::new(egui::Context::default());
        for store in [Store::open(dir.join("none"), 0), Store::open(blocked, 10 << 20)] {
            loader.set_store(Some(Arc::new(store)));
            assert_eq!(shown(&mut loader, &path, THUMBNAIL_SIZE), Some([192, 96]));
        }
        let store = Arc::new(Store::open(dir.join("kept"), 10 << 20));
        loader.set_store(Some(store.clone()));
        shown(&mut loader, &inside.join("a.png"), THUMBNAIL_SIZE);
        assert_eq!((store.usage().count, loader.first_stored()), (0, false));
    }

    /// Asks for the whole picture as the inspector does, each frame, until it's there.
    fn whole(loader: &mut Loader, ctx: &egui::Context, path: &Path, side: u32) -> [usize; 2] {
        let started = Instant::now();
        loop {
            loader.poll(ctx);
            if let Some(texture) = loader.full_image(path, None, side) {
                return texture.size();
            }
            assert!(started.elapsed() < std::time::Duration::from_secs(60), "the picture never came");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    fn held(ctx: &egui::Context) -> usize {
        ctx.tex_manager().read().num_allocated()
    }

    fn plain_png(dir: &Path, name: &str, width: u32, height: u32) -> PathBuf {
        let path = dir.join(name);
        image::RgbaImage::from_pixel(width, height, image::Rgba([10, 200, 30, 255])).save(&path).unwrap();
        path
    }

    #[test]
    fn one_whole_picture_is_held_apart_from_the_others() {
        let _figures = crate::timings::test_figures();
        crate::timings::set_on(true);
        let dir = crate::decode::tests::sandbox("loader-full");
        let (a, b) = (plain_png(&dir, "a.png", 3000, 2000), plain_png(&dir, "b.png", 1600, 100));
        let ctx = egui::Context::default();
        // A window that can show pictures this big; without one, 2048 is taken as the most.
        ctx.run_ui(egui::RawInput { max_texture_side: Some(8192), ..Default::default() }, |_| {}).textures_delta.clear();
        let mut loader = Loader::new(ctx.clone());
        let none = held(&ctx);

        assert!(loader.full_image(&a, None, 8192).is_none(), "it isn't read on the window's thread");
        assert_eq!(whole(&mut loader, &ctx, &a, 8192), [3000, 2000]);
        assert!(crate::timings::last_sharp().is_some());
        assert!(loader.textures.is_empty(), "it takes nothing from the thumbnails' room");
        assert_eq!(held(&ctx), none + 1);
        // A renderer that holds less gets it smaller.
        assert_eq!(whole(&mut loader, &ctx, &a, 1000), [1000, 667]);
        // Another picture takes its place.
        assert_eq!(whole(&mut loader, &ctx, &b, 8192), [1600, 100]);
        assert_eq!(held(&ctx), none + 1);
        loader.drop_full();
        assert_eq!(held(&ctx), none);
        crate::timings::set_on(false);
    }

    /// Held while it's asked for or kept each frame, and dropped once nothing shows it any more.
    #[test]
    fn a_whole_picture_nobody_shows_is_dropped() {
        let dir = crate::decode::tests::sandbox("loader-full-idle");
        let path = plain_png(&dir, "a.png", 1600, 100);
        let ctx = egui::Context::default();
        let mut loader = Loader::new(ctx.clone());
        let none = held(&ctx);
        whole(&mut loader, &ctx, &path, 8192);
        for _ in 0..3 {
            loader.poll(&ctx);
            loader.keep_full(&path);
        }
        assert_eq!(held(&ctx), none + 1);
        assert!(loader.holds_full(&path) && !loader.holds_full(&dir.join("b.png")));
        loader.poll(&ctx);
        loader.poll(&ctx);
        assert!(!loader.holds_full(&path));
        assert_eq!(held(&ctx), none);
    }

    #[test]
    fn a_whole_picture_no_longer_wanted_is_never_handed_over() {
        let ctx = egui::Context::default();
        // Nothing is read, so what arrives, and when, is up to the test.
        let mut loader = Loader::reading_whole_with(ctx.clone(), |_, _| loop {
            std::thread::park();
        });
        let none = held(&ctx);
        let arrived = |name: &str| ((PathBuf::from(name), None, 8192), Some(egui::ColorImage::filled([1, 1], egui::Color32::RED)));
        loader.full_image(Path::new("a"), None, 8192);
        loader.drop_full();
        let (key, image) = arrived("a");
        loader.take_full(&ctx, key, image);
        assert_eq!(held(&ctx), none);
        // Nor when another is wanted by now.
        loader.full_image(Path::new("b"), None, 8192);
        let (key, image) = arrived("a");
        loader.take_full(&ctx, key, image);
        assert_eq!(held(&ctx), none);
        let (key, image) = arrived("b");
        loader.take_full(&ctx, key, image);
        assert_eq!(held(&ctx), none + 1);
    }

    /// A picture that can't be read is tried once, not every frame.
    #[test]
    fn a_whole_picture_that_cannot_be_read_is_not_asked_for_again() {
        let dir = crate::decode::tests::sandbox("loader-full-bad");
        let path = dir.join("a.png");
        fs::write(&path, "not a picture").unwrap();
        let ctx = egui::Context::default();
        let mut loader = Loader::new(ctx.clone());
        let started = Instant::now();
        while !matches!(loader.full, Some(FullSlot { done: true, .. })) {
            loader.poll(&ctx);
            assert!(loader.full_image(&path, None, 8192).is_none());
            assert!(started.elapsed() < std::time::Duration::from_secs(60), "no answer came");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        loader.poll(&ctx);
        assert!(loader.full_image(&path, None, 8192).is_none());
        assert!(loader.next_full.0.lock().unwrap().is_none());
    }

    /// Stepping through pictures while zoomed asks for one after another, faster than they can be
    /// read. Only one is ever being read, the rest of the loading carries on meanwhile, and the last
    /// asked for is the one that ends up held.
    #[test]
    fn one_whole_picture_is_read_at_a_time() {
        use std::sync::atomic::AtomicUsize;
        let dir = crate::decode::tests::sandbox("loader-full-one");
        let thumbnail = plain_png(&dir, "t.png", 800, 400);
        let running = Arc::new(AtomicUsize::new(0));
        let most = Arc::new(AtomicUsize::new(0));
        let read = Arc::new(Mutex::new(Vec::new()));
        let (release, held_back) = std::sync::mpsc::channel::<()>();
        let held_back = Mutex::new(held_back);
        let ctx = egui::Context::default();
        let (now, peak, names) = (running.clone(), most.clone(), read.clone());
        let mut loader = Loader::reading_whole_with(ctx.clone(), move |path, _| {
            peak.fetch_max(now.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
            names.lock().unwrap().push(path.to_path_buf());
            // Each waits until the test lets it go.
            held_back.lock().map(|go| go.recv_timeout(std::time::Duration::from_secs(20))).ok();
            now.fetch_sub(1, Ordering::SeqCst);
            let width = if path == Path::new("e") { 5 } else { 1 };
            Some(egui::ColorImage::filled([width, 1], egui::Color32::RED))
        });
        for name in ["a", "b", "c", "d", "e"] {
            loader.poll(&ctx);
            assert!(loader.full_image(Path::new(name), None, 8192).is_none());
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        // A thumbnail isn't kept waiting by it.
        let modified = fs::metadata(&thumbnail).and_then(|meta| meta.modified()).ok();
        let started = Instant::now();
        while loader.image(&thumbnail, THUMBNAIL_SIZE, modified).is_none() {
            assert!(started.elapsed() < std::time::Duration::from_secs(10), "the thumbnail waited");
            std::thread::sleep(std::time::Duration::from_millis(2));
            loader.poll(&ctx);
            loader.keep_full(Path::new("e"));
        }
        for _ in 0..5 {
            release.send(()).unwrap();
        }
        assert_eq!(whole(&mut loader, &ctx, Path::new("e"), 8192), [5, 1]);
        assert_eq!(most.load(Ordering::SeqCst), 1);
        // The ones asked for in between were never read.
        assert_eq!(*read.lock().unwrap(), [PathBuf::from("a"), PathBuf::from("e")]);
    }

    /// Asks for a clip as the window does, each frame, until it's there or there's none. How
    /// many frames it has. Those in `also` are still on screen, so are asked for too.
    fn moving(loader: &mut Loader, ctx: &egui::Context, path: &Path, size: u32, also: &[(&Path, u32)]) -> usize {
        let started = Instant::now();
        loop {
            loader.poll(ctx);
            for (path, size) in also {
                loader.clip(path, *size, None);
            }
            let frames = loader.clip(path, size, None).map_or(0, |(frames, _)| frames.len());
            if frames > 0 || !loader.clip_pending(path, size) {
                return frames;
            }
            assert!(started.elapsed() < std::time::Duration::from_secs(60), "the clip never came");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    #[test]
    fn only_the_inspectors_clip_and_the_hovered_tiles_are_held() {
        let dir = crate::decode::tests::sandbox("loader-clips");
        let gif = |name: &str, frames: u8| crate::animation::tests::write_gif(&dir.join(name), frames, 50);
        let (a, b, c, still) = (gif("a.gif", 3), gif("b.gif", 4), gif("c.gif", 5), gif("s.gif", 1));
        let ctx = egui::Context::default();
        let mut loader = Loader::new(ctx.clone());
        let none = held(&ctx);
        let inspected = [(a.as_path(), PREVIEW_SIZE)];
        assert_eq!(moving(&mut loader, &ctx, &a, PREVIEW_SIZE, &[]), 3);
        // The file says nothing about repeating, so it plays once.
        assert_eq!(loader.clip(&a, PREVIEW_SIZE, None).map(|(_, plays)| plays), Some(NonZeroU32::new(1)));
        assert_eq!(moving(&mut loader, &ctx, &b, THUMBNAIL_SIZE, &inspected), 4);
        assert_eq!(held(&ctx), none + 7);
        // Another tile takes the last one's place, never the inspector's.
        assert_eq!(moving(&mut loader, &ctx, &c, THUMBNAIL_SIZE, &inspected), 5);
        assert_eq!(held(&ctx), none + 8);
        assert!(loader.textures.is_empty(), "clips take none of the pictures' room");
        assert!(loader.clip_free_for(&a) && !loader.clip_free_for(&b));
        // What nobody shows goes.
        loader.poll(&ctx);
        loader.poll(&ctx);
        assert_eq!(held(&ctx), none);
        // A still one is tried once and then left alone.
        assert_eq!(moving(&mut loader, &ctx, &still, PREVIEW_SIZE, &[]), 0);
        loader.poll(&ctx);
        assert!(loader.clip(&still, PREVIEW_SIZE, None).is_none() && !loader.clip_pending(&still, PREVIEW_SIZE));
        assert!(!loader.next_clips.0.lock().unwrap().waiting.contains(&true));
    }

    /// Pointing at one GIF after another, faster than they can be read. One is read at a time,
    /// those passed over are never read, and one no longer wanted is told to stop and is never
    /// given to the renderer.
    #[test]
    fn one_clip_is_read_at_a_time_and_only_the_one_still_wanted_is_shown() {
        use std::sync::atomic::AtomicUsize;
        let running = Arc::new(AtomicUsize::new(0));
        let most = Arc::new(AtomicUsize::new(0));
        let read = Arc::new(Mutex::new(Vec::new()));
        let (release, held_back) = std::sync::mpsc::channel::<()>();
        let held_back = Mutex::new(held_back);
        let ctx = egui::Context::default();
        let (now, peak, names) = (running.clone(), most.clone(), read.clone());
        let mut loader = Loader::reading_with(ctx.clone(), load_full, move |path, _, wanted| {
            peak.fetch_max(now.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
            // Each waits until the test lets it go.
            held_back.lock().map(|go| go.recv_timeout(std::time::Duration::from_secs(20))).ok();
            names.lock().unwrap().push((path.to_path_buf(), wanted()));
            now.fetch_sub(1, Ordering::SeqCst);
            // Frames come back even when unwanted, so that it's the loader that drops them.
            let frames = if path == Path::new("e") { 3 } else { 2 };
            let frame = egui::ColorImage::filled([1, 1], egui::Color32::RED);
            Some(crate::animation::Clip { frames: vec![frame; frames], delays: vec![std::time::Duration::from_millis(100); frames], plays: None })
        });
        let none = held(&ctx);
        for name in ["a", "b", "c", "d", "e"] {
            loader.poll(&ctx);
            assert!(loader.clip(Path::new(name), THUMBNAIL_SIZE, None).is_none());
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        for _ in 0..5 {
            release.send(()).unwrap();
        }
        assert_eq!(moving(&mut loader, &ctx, Path::new("e"), THUMBNAIL_SIZE, &[]), 3);
        assert_eq!(held(&ctx), none + 3);
        assert_eq!(most.load(Ordering::SeqCst), 1);
        assert_eq!(*read.lock().unwrap(), [(PathBuf::from("a"), false), (PathBuf::from("e"), true)]);
    }

    /// More of them than there are threads, so if one ended its thread none would be left.
    #[test]
    fn a_panic_in_reading_a_picture_leaves_its_thread_going() {
        let dir = crate::decode::tests::sandbox("loader-panic");
        let mut loader = Loader::new(egui::Context::default());
        for n in 0..8 {
            let bad = plain_png(&dir, &format!("panic-reading-{n}.png"), 40, 20);
            assert_eq!(shown(&mut loader, &bad, THUMBNAIL_SIZE), None);
        }
        assert_eq!(shown(&mut loader, &plain_png(&dir, "a.png", 40, 20), THUMBNAIL_SIZE), Some([40, 20]));
    }

    #[test]
    fn a_panic_in_reading_a_whole_picture_leaves_its_thread_going() {
        let ctx = egui::Context::default();
        let mut loader = Loader::reading_whole_with(ctx.clone(), |path, _| {
            assert!(path != Path::new("bad"), "planted");
            Some(egui::ColorImage::filled([5, 1], egui::Color32::RED))
        });
        let started = Instant::now();
        while !matches!(loader.full, Some(FullSlot { done: true, .. })) {
            loader.poll(&ctx);
            assert!(loader.full_image(Path::new("bad"), None, 8192).is_none());
            assert!(started.elapsed() < Duration::from_secs(20), "no answer came");
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(whole(&mut loader, &ctx, Path::new("good"), 8192), [5, 1]);
    }

    #[test]
    fn a_panic_in_reading_a_clip_leaves_its_thread_going() {
        let ctx = egui::Context::default();
        let mut loader = Loader::reading_with(ctx.clone(), load_full, |path, _, _| {
            assert!(path != Path::new("bad"), "planted");
            let frame = egui::ColorImage::filled([1, 1], egui::Color32::RED);
            Some(Clip { frames: vec![frame; 2], delays: vec![Duration::from_millis(100); 2], plays: None })
        });
        assert_eq!(moving(&mut loader, &ctx, Path::new("bad"), PREVIEW_SIZE, &[]), 0);
        assert_eq!(moving(&mut loader, &ctx, Path::new("good"), PREVIEW_SIZE, &[]), 2);
    }

    /// Does one picture's work on this thread, as timing is switched on for each thread in tests.
    fn work_once(path: &Path, keeping: &Keeping) {
        let queue = (Mutex::new(Queue { jobs: vec![Job::Image((path.to_path_buf(), THUMBNAIL_SIZE, None))] }), Condvar::new());
        // Nobody takes the answer, which ends the work after it.
        let (tx, _) = std::sync::mpsc::channel();
        work(&queue, &tx, &egui::Context::default(), &Mutex::new(None), keeping);
    }

    #[test]
    fn a_thumbnail_that_was_kept_is_not_counted_as_decoded() {
        let _figures = crate::timings::test_figures();
        let dir = crate::decode::tests::sandbox("loader-timed");
        let path = plain_png(&dir, "a.png", 800, 400);
        let keeping = Keeping { store: Mutex::new(Some(Arc::new(Store::open(dir.join("kept"), 10 << 20)))), stored: AtomicBool::new(false) };
        crate::timings::set_on(true);
        crate::timings::note_folder_start();
        work_once(&path, &keeping);
        let made = crate::timings::folder_totals().unwrap();
        assert!(made.decode_sum > Duration::ZERO && made.from_store == 0);
        work_once(&path, &keeping);
        let kept = crate::timings::folder_totals().unwrap();
        crate::timings::set_on(false);
        assert_eq!((kept.decode_sum, kept.from_store), (made.decode_sum, 1));
    }

    #[test]
    fn media_is_told_by_name() {
        assert_eq!(media_kind("Interview.MP3"), Some(false));
        assert_eq!(media_kind("Holiday video.mp4"), Some(true));
        assert_eq!(media_kind("notes.txt"), None);
        assert_eq!(media_kind("mp3"), None);
    }

    /// A full queue drops the oldest picture, never a PDF page or the details on screen, which
    /// would otherwise wait for an answer forever.
    #[test]
    fn a_full_queue_drops_pictures_first() {
        let image = |n: u32| Job::Image((PathBuf::from(format!("{n}.png")), 64, None));
        let mut jobs = Vec::new();
        assert!(add_job(&mut jobs, Job::Page((PathBuf::from("a.pdf"), 0, 64, None))).is_none());
        assert!(add_job(&mut jobs, Job::Details(PathBuf::from("old"), (1, None))).is_none());
        assert!(add_job(&mut jobs, Job::Details(PathBuf::from("a.pdf"), (1, None))).is_none());
        assert_eq!(jobs.len(), 2);
        for n in 0..(MAX_QUEUE as u32 + 10) {
            match add_job(&mut jobs, image(n)) {
                None => assert!(n < MAX_QUEUE as u32 - 2),
                Some(Job::Image((path, _, _))) => assert_eq!(path, PathBuf::from(format!("{}.png", n - (MAX_QUEUE as u32 - 2)))),
                Some(_) => panic!("only pictures should be dropped"),
            }
        }
        assert_eq!(jobs.len(), MAX_QUEUE);
        assert!(matches!(jobs[0], Job::Page(_)) && matches!(jobs[1], Job::Details(..)));
    }

    #[test]
    fn transport_streams_are_told_from_typescript() {
        let mut stream = vec![0u8; 188 * 3];
        for packet in 0..3 {
            stream[packet * 188] = 0x47;
        }
        assert!(is_transport_stream(&stream));
        let mut camera = vec![0u8; 192 * 2];
        camera[4] = 0x47;
        camera[196] = 0x47;
        assert!(is_transport_stream(&camera));
        assert!(!is_transport_stream(b"export const x: number = 1;\n"));
        assert!(!is_transport_stream(b"GET /index.html"));
        let mut long_text = b"Greeting".to_vec();
        long_text.resize(400, b' ');
        assert!(!is_transport_stream(&long_text));
        assert!(!is_transport_stream(b""));

        let folder = std::env::temp_dir().join(format!("waypoint-preview-ts-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let code = folder.join("app.ts");
        fs::write(&code, "export function greet(name: string): string {\n    return `Hi ${name}`;\n}\n").unwrap();
        let details = load_details(&code, &|| true);
        assert!(details.media.is_none());
        assert_eq!(details.highlight.as_ref().map(|h| h.lang), Some(Lang::TypeScript));
        let module = folder.join("tool.mts");
        fs::write(&module, "import x from './x.js';\n").unwrap();
        assert!(load_details(&module, &|| true).media.is_none());
        let video = folder.join("clip.ts");
        fs::write(&video, &stream).unwrap();
        let details = load_details(&video, &|| true);
        assert!(details.media.is_some() && details.text.is_none());
        fs::remove_dir_all(&folder).unwrap();
    }

    /// JSON with comments isn't marked as broken, though it gets a tree if it's strict after all.
    #[test]
    fn loose_json_is_shown_as_text_without_an_error() {
        let folder = std::env::temp_dir().join(format!("waypoint-preview-jsonc-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let loose = "{\n  // a comment\n  \"a\": 1,\n}\n";
        for name in ["settings.jsonc", "config.json5", ".babelrc", ".eslintrc"] {
            let path = folder.join(name);
            fs::write(&path, loose).unwrap();
            let details = load_details(&path, &|| true);
            assert!(details.json.is_none(), "{name}");
            assert_eq!(details.text.as_ref().map(|lines| lines.len()), Some(4));
            assert_eq!(details.highlight.as_ref().map(|h| h.lang), Some(Lang::Json));
        }
        let strict = folder.join("strict.jsonc");
        fs::write(&strict, "{\"a\": [1, 2]}").unwrap();
        assert!(matches!(load_details(&strict, &|| true).json.as_deref(), Some(JsonPreview::Tree(_))));
        let broken = folder.join("broken.json");
        fs::write(&broken, loose).unwrap();
        assert!(matches!(load_details(&broken, &|| true).json.as_deref(), Some(JsonPreview::Invalid(_))));
        fs::remove_dir_all(&folder).unwrap();
    }

    /// Large files are only read up to the limits, and each kind of preview is made from them.
    #[test]
    fn previews_are_built_within_their_limits() {
        let folder = std::env::temp_dir().join(format!("waypoint-preview-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let yes = || true;

        let code = folder.join("big.rs");
        let line = "fn main() { let x = \"text\"; } // comment\n";
        fs::write(&code, line.repeat(MAX_TEXT_PREVIEW / line.len() + 100)).unwrap();
        let details = load_details(&code, &yes);
        assert!(details.text_cut);
        let lines = details.text.as_ref().unwrap();
        assert!(lines.len() <= MAX_TEXT_PREVIEW / line.len() + 1);
        let highlighted = details.highlight.as_ref().unwrap();
        assert_eq!((highlighted.lang, highlighted.spans.len()), (Lang::Rust, lines.len()));
        assert!(details.json.is_none() && details.table.is_none());

        // JSON longer than the text preview is still read whole for the tree.
        let json = folder.join("data.json");
        let items: Vec<String> = (0..40_000).map(|n| format!("{{\"n\": {n}, \"name\": \"item {n}\"}}")).collect();
        fs::write(&json, format!("[{}]", items.join(",\n"))).unwrap();
        let details = load_details(&json, &yes);
        assert!(details.text_cut);
        match details.json.as_deref() {
            Some(JsonPreview::Tree(doc)) => assert_eq!(doc.nodes[0].children, 40_000),
            _ => panic!("expected a tree"),
        }
        let broken = folder.join("broken.json");
        fs::write(&broken, "{\"a\": [1, 2,, 3]}").unwrap();
        match load_details(&broken, &yes).json.as_deref() {
            Some(JsonPreview::Invalid(error)) => assert_eq!((error.line, error.column), (1, 13)),
            _ => panic!("expected an error"),
        }

        let csv = folder.join("rows.csv");
        let mut text = String::from("id;value\n");
        for n in 0..(crate::table::MAX_ROWS + 50) {
            text.push_str(&format!("{n};{}\n", n * 2));
        }
        fs::write(&csv, text).unwrap();
        let details = load_details(&csv, &yes);
        let table = details.table.as_deref().unwrap().as_ref().unwrap();
        assert_eq!((table.rows.len(), table.cut, table.delimiter), (crate::table::MAX_ROWS, Some(crate::table::Cut::Rows), b';'));
        assert_eq!(table.numeric, [true, true]);
        // Nothing is built for a file nobody is looking at any more.
        assert!(load_details(&csv, &|| false).table.is_none());

        let sound = folder.join("fake.mp3");
        fs::write(&sound, [0u8; 4096]).unwrap();
        let details = load_details(&sound, &yes);
        assert!(details.media.is_some() && details.text.is_none());
        assert!(load_image(&sound, 64).is_none());

        fs::remove_dir_all(&folder).unwrap();
    }
}
