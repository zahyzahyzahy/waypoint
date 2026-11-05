//! Loads thumbnails, image previews and text previews away from the UI thread.

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::SystemTime;

use eframe::egui;
use image::{DynamicImage, ImageDecoder, ImageReader};

const MAX_IMAGE_FILE: u64 = 256 * 1024 * 1024;
const MAX_TEXT_PREVIEW: usize = 512 * 1024;
const MOST_FOLDER_CHILDREN: usize = 5000;
const MAX_QUEUE: usize = 256;
const MAX_TEXTURES: usize = 400;

pub const THUMBNAIL_SIZE: u32 = 192;
pub const PREVIEW_SIZE: u32 = 1400;

/// The modified time is part of the key, so an edited picture is never shown stale.
type ImageKey = (PathBuf, u32, Option<SystemTime>);

enum Job {
    Image(ImageKey),
    Details(PathBuf),
}

enum Loaded {
    Image(ImageKey, Option<egui::ColorImage>),
    Details(PathBuf, Details),
}

#[derive(Clone, Default)]
pub struct Details {
    pub text: Option<std::sync::Arc<Vec<String>>>,
    /// Only the start of a long file was read.
    pub text_cut: bool,
    pub folder_items: Option<usize>,
    pub children: std::sync::Arc<Vec<(String, bool, u64)>>,
    pub dimensions: Option<(u32, u32)>,
}

#[derive(Default)]
struct Queue {
    jobs: Vec<Job>,
}

pub struct Loader {
    queue: Arc<(Mutex<Queue>, Condvar)>,
    results: Receiver<Loaded>,
    textures: HashMap<ImageKey, (Option<egui::TextureHandle>, u64)>,
    details: Option<(PathBuf, Details)>,
    details_requested: Option<PathBuf>,
    frame: u64,
}

impl Loader {
    pub fn new(ctx: egui::Context) -> Loader {
        let queue = Arc::new((Mutex::new(Queue::default()), Condvar::new()));
        let (tx, results) = std::sync::mpsc::channel();
        for _ in 0..2 {
            let queue = queue.clone();
            let tx = tx.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || work(&queue, &tx, &ctx));
        }
        Loader {
            queue,
            results,
            textures: HashMap::new(),
            details: None,
            details_requested: None,
            frame: 0,
        }
    }

    fn push(&self, job: Job) {
        let (lock, wake) = &*self.queue;
        let mut queue = lock.lock().unwrap();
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
                    self.textures.insert(key, (texture, self.frame));
                }
                Loaded::Details(path, details) => self.details = Some((path, details)),
            }
        }
        if self.textures.len() > MAX_TEXTURES {
            let mut ages: Vec<u64> = self.textures.values().map(|(_, used)| *used).collect();
            ages.sort_unstable();
            let cutoff = ages[ages.len() - MAX_TEXTURES / 2];
            self.textures.retain(|_, (_, used)| *used >= cutoff);
        }
    }

    /// The image, or `None` while it loads or if it can't be shown.
    pub fn image(&mut self, path: &Path, size: u32, modified: Option<SystemTime>) -> Option<egui::TextureHandle> {
        let key = (path.to_path_buf(), size, modified);
        if let Some((texture, used)) = self.textures.get_mut(&key) {
            *used = self.frame;
            return texture.clone();
        }
        // A placeholder stops the same picture being queued again every frame.
        self.textures.insert(key.clone(), (None, self.frame));
        self.push(Job::Image(key));
        None
    }

    pub fn details(&mut self, path: &Path) -> Option<&Details> {
        if self.details_requested.as_deref() != Some(path) {
            self.details_requested = Some(path.to_path_buf());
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
    }
}

/// Something inside an archive is previewed from a copy in the temporary folder.
fn readable(path: &Path) -> std::borrow::Cow<'_, Path> {
    if crate::archive::inside(path) {
        if let Ok(copy) = crate::archive::local_copy(path) {
            return std::borrow::Cow::Owned(copy);
        }
    }
    std::borrow::Cow::Borrowed(path)
}

fn work(queue: &(Mutex<Queue>, Condvar), tx: &Sender<Loaded>, ctx: &egui::Context) {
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
                let details = load_details(&readable(&path));
                Loaded::Details(path, details)
            }
        };
        if tx.send(loaded).is_err() {
            return;
        }
        ctx.request_repaint();
    }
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

fn load_image(path: &Path, size: u32) -> Option<egui::ColorImage> {
    if let Some(key) = path.to_str().and_then(|text| text.strip_prefix(SYSTEM_ICON)) {
        return load_system_icon(key, size);
    }
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_IMAGE_FILE {
        return None;
    }
    if path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("pdf")) {
        let page = crate::system::pdf_first_page(path, size)?;
        let rgba = page.thumbnail(size, size).to_rgba8();
        return Some(egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw()));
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
    let rgba = scaled.to_rgba8();
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [rgba.width() as usize, rgba.height() as usize],
        rgba.as_raw(),
    ))
}

fn load_details(path: &Path) -> Details {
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
        return Details { folder_items: Some(count), children: std::sync::Arc::new(children), ..Details::default() };
    }
    // Only regular files: opening a Unix pipe or device could wait forever.
    if !meta.is_file() {
        return Details::default();
    }
    let dimensions = ImageReader::open(path)
        .ok()
        .and_then(|r| r.with_guessed_format().ok())
        .filter(|r| r.format().is_some())
        .and_then(|r| r.into_dimensions().ok());
    if dimensions.is_some() {
        return Details { dimensions, ..Details::default() };
    }
    let (text, text_cut) = read_text_start(path);
    let text = text.map(|t| std::sync::Arc::new(t.lines().map(str::to_owned).collect()));
    Details { text, text_cut, ..Details::default() }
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
    use super::text_from_bytes;

    #[test]
    fn text_detection_rejects_binary_and_tolerates_a_cut_character() {
        assert_eq!(text_from_bytes(b"hello").as_deref(), Some("hello"));
        assert_eq!(text_from_bytes(b"\xEF\xBB\xBFhi").as_deref(), Some("hi"));
        assert_eq!(text_from_bytes(b"ab\xE2\x82").as_deref(), Some("ab"));
        assert_eq!(text_from_bytes(b"a\0b"), None);
        assert_eq!(text_from_bytes(b"a\xFFb"), None);
        assert_eq!(text_from_bytes(b""), None);
    }
}
