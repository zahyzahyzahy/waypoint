//! Loads thumbnails, image previews and the inspector's previews away from the UI thread: text
//! with its colours worked out, JSON trees, tables, sound and video details, and PDF pages.

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::SystemTime;

use eframe::egui;
use image::{DynamicImage, ImageDecoder, ImageReader};

use crate::highlight::{self, Lang, Span};
use crate::media::MediaInfo;

const MAX_IMAGE_FILE: u64 = 256 * 1024 * 1024;
pub const MAX_TEXT_PREVIEW: usize = 512 * 1024;
/// JSON bigger than this is shown as text only.
pub const MAX_JSON_TREE: u64 = 16 * 1024 * 1024;
const MOST_FOLDER_CHILDREN: usize = 5000;
const MAX_QUEUE: usize = 256;
const MAX_TEXTURES: usize = 400;
const MAX_PAGES: usize = 16;

pub const THUMBNAIL_SIZE: u32 = 192;
pub const PREVIEW_SIZE: u32 = 1400;

/// The modified time is part of the key, so an edited picture is never shown stale.
type ImageKey = (PathBuf, u32, Option<SystemTime>);
/// A PDF page: the file, the page, its size and the file's modified time.
type PageKey = (PathBuf, usize, u32, Option<SystemTime>);

enum Job {
    Image(ImageKey),
    Details(PathBuf),
    Page(PageKey),
}

enum Loaded {
    Image(ImageKey, Option<egui::ColorImage>),
    Details(PathBuf, Details),
    Page(PageKey, Option<(egui::ColorImage, Option<usize>)>),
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

type PageSlot = (Option<Option<(egui::TextureHandle, Option<usize>)>>, u64);

pub struct Loader {
    queue: Arc<(Mutex<Queue>, Condvar)>,
    results: Receiver<Loaded>,
    /// Each picture, when it was last used, and whether its load has finished.
    textures: HashMap<ImageKey, (Option<egui::TextureHandle>, u64, bool)>,
    /// `None` inside while a page loads; `Some(None)` if it couldn't be drawn.
    pages: HashMap<PageKey, PageSlot>,
    details: Option<(PathBuf, Details)>,
    details_requested: Option<PathBuf>,
    /// What the inspector wants details of now, so work on anything else can stop early.
    wanted: Arc<Mutex<Option<PathBuf>>>,
    frame: u64,
}

impl Loader {
    pub fn new(ctx: egui::Context) -> Loader {
        let queue = Arc::new((Mutex::new(Queue::default()), Condvar::new()));
        let wanted = Arc::new(Mutex::new(None));
        let (tx, results) = std::sync::mpsc::channel();
        for _ in 0..2 {
            let queue = queue.clone();
            let tx = tx.clone();
            let ctx = ctx.clone();
            let wanted = wanted.clone();
            std::thread::spawn(move || work(&queue, &tx, &ctx, &wanted));
        }
        Loader {
            queue,
            results,
            textures: HashMap::new(),
            pages: HashMap::new(),
            details: None,
            details_requested: None,
            wanted,
            frame: 0,
        }
    }

    fn push(&self, job: Job) {
        let (lock, wake) = &*self.queue;
        let mut queue = lock.lock().unwrap();
        // Only the newest details are wanted; older requests waiting in line are dropped.
        if matches!(job, Job::Details(_)) {
            queue.jobs.retain(|queued| !matches!(queued, Job::Details(_)));
        }
        queue.jobs.push(job);
        // The newest request is what's on screen; the oldest are the ones scrolled past.
        if queue.jobs.len() > MAX_QUEUE {
            queue.jobs.remove(0);
        }
        wake.notify_one();
    }

    /// Takes in finished work. Called once per frame.
    pub fn poll(&mut self, ctx: &egui::Context) {
        self.frame += 1;
        while let Ok(loaded) = self.results.try_recv() {
            match loaded {
                Loaded::Image(key, image) => {
                    let texture = image.map(|image| {
                        ctx.load_texture(key.0.to_string_lossy(), image, egui::TextureOptions::LINEAR)
                    });
                    self.textures.insert(key, (texture, self.frame, true));
                }
                // Details that finished after something else was chosen are of no use.
                Loaded::Details(path, details) => {
                    if self.details_requested.as_ref() == Some(&path) {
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

    pub fn details(&mut self, path: &Path) -> Option<&Details> {
        if self.details_requested.as_deref() != Some(path) {
            self.details_requested = Some(path.to_path_buf());
            if let Ok(mut wanted) = self.wanted.lock() {
                *wanted = Some(path.to_path_buf());
            }
            self.push(Job::Details(path.to_path_buf()));
        }
        match &self.details {
            Some((loaded, details)) if loaded == path => Some(details),
            _ => None,
        }
    }

    /// Forgets what's cached for a path whose contents may have changed.
    pub fn forget_details(&mut self) {
        self.details = None;
        self.details_requested = None;
        self.pages.clear();
    }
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

fn work(queue: &(Mutex<Queue>, Condvar), tx: &Sender<Loaded>, ctx: &egui::Context, wanted: &Mutex<Option<PathBuf>>) {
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
                let image = load_image(&readable(&key.0), key.1);
                Loaded::Image(key, image)
            }
            Job::Details(path) => {
                let still_wanted = || wanted.lock().map_or(true, |wanted| wanted.as_deref() == Some(path.as_path()));
                if !still_wanted() {
                    continue;
                }
                let details = load_details(&readable(&path), &still_wanted);
                Loaded::Details(path, details)
            }
            Job::Page(key) => {
                let page = crate::system::pdf_page(&readable(&key.0), key.1, key.2).map(|page| (to_color_image(&page.image), page.pages));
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
    let rgba = image.to_rgba8();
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
    match media_kind(&name) {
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
    let mut reader = ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(1024 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    let orientation = decoder.orientation().ok()?;
    let mut decoded = DynamicImage::from_decoder(decoder).ok()?;
    decoded.apply_orientation(orientation);
    let scaled = if decoded.width() > size || decoded.height() > size {
        decoded.thumbnail(size, size)
    } else {
        decoded
    };
    Some(to_color_image(&scaled))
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
    if media_kind(&name).is_some() {
        let ours = crate::media::read_info(path).unwrap_or_default();
        // The system fills in what Waypoint can't read itself, such as an MKV's length.
        let complete = ours.duration.is_some() && (media_kind(&name) == Some(false) || ours.width.is_some());
        let info = if complete { ours } else { merge_media(ours, crate::system::media_properties(path).unwrap_or_default()) };
        return Details { media: Some(Arc::new(info)), ..Details::default() };
    }
    let dimensions = ImageReader::open(path)
        .ok()
        .and_then(|r| r.with_guessed_format().ok())
        .filter(|r| r.format().is_some())
        .and_then(|r| r.into_dimensions().ok());
    if dimensions.is_some() {
        return Details { dimensions, ..Details::default() };
    }
    let lower = name.to_ascii_lowercase();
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
    let json = (lang == Some(Lang::Json) && text.is_some()).then(|| Arc::new(load_json(path, meta.len(), text_cut, text.as_deref(), still_wanted)));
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

    #[test]
    fn text_detection_rejects_binary_and_tolerates_a_cut_character() {
        assert_eq!(text_from_bytes(b"hello").as_deref(), Some("hello"));
        assert_eq!(text_from_bytes(b"\xEF\xBB\xBFhi").as_deref(), Some("hi"));
        assert_eq!(text_from_bytes(b"ab\xE2\x82").as_deref(), Some("ab"));
        assert_eq!(text_from_bytes(b"a\0b"), None);
        assert_eq!(text_from_bytes(b"a\xFFb"), None);
        assert_eq!(text_from_bytes(b""), None);
    }

    #[test]
    fn media_is_told_by_name() {
        assert_eq!(media_kind("Interview.MP3"), Some(false));
        assert_eq!(media_kind("Holiday video.mp4"), Some(true));
        assert_eq!(media_kind("notes.txt"), None);
        assert_eq!(media_kind("mp3"), None);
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
