//! Making resized copies of pictures. The originals are never changed.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{BufWriter, ErrorKind, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Condvar, Mutex, PoisonError};

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageError, ImageFormat, ImageReader};

#[derive(Clone, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub struct ResizePreset {
    pub name: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum ResizeFit {
    /// Keeps the whole picture inside the size.
    Fit,
    /// Covers the size, cutting off what sticks out.
    Fill,
    /// Exactly the size, even if that changes the picture's shape.
    Stretch,
}

/// One round of resizing.
#[derive(Clone, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub struct ResizeSpec {
    pub preset: ResizePreset,
    pub fit: ResizeFit,
    pub shrink_only: bool,
    pub jpeg_quality: u8,
}

pub const LARGEST_SIDE: u32 = 20_000;

pub fn standard_presets() -> Vec<ResizePreset> {
    [("Small", 854, 480), ("Medium", 1366, 768), ("Large", 1920, 1080), ("Phone", 320, 568)]
        .into_iter()
        .map(|(name, width, height)| ResizePreset { name: name.to_owned(), width, height })
        .collect()
}

fn format_of(path: &Path) -> Option<ImageFormat> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    match extension.as_str() {
        "jpg" | "jpeg" => Some(ImageFormat::Jpeg),
        "png" => Some(ImageFormat::Png),
        "webp" => Some(ImageFormat::WebP),
        "bmp" => Some(ImageFormat::Bmp),
        // Left out on purpose: GIFs would lose their animation, and SVGs have no fixed size.
        _ => None,
    }
}

/// HEIC, raw and the like, on the systems that have a decoder of their own for them.
fn read_by_the_system(path: &Path) -> bool {
    cfg!(any(windows, target_os = "macos")) && path.extension().and_then(|extension| extension.to_str()).is_some_and(|extension| crate::decode::only_system_reads(&extension.to_ascii_lowercase()))
}

pub fn can_resize(path: &Path) -> bool {
    format_of(path).is_some() || read_by_the_system(path)
}

/// `real` is the size of the picture in its file, which a very large one is read smaller than.
fn resized(picture: &DynamicImage, real: (u32, u32), spec: &ResizeSpec) -> Option<DynamicImage> {
    let (width, height) = (spec.preset.width.clamp(1, LARGEST_SIDE), spec.preset.height.clamp(1, LARGEST_SIDE));
    if spec.shrink_only && real.0 <= width && real.1 <= height {
        return None;
    }
    Some(match spec.fit {
        ResizeFit::Fit => picture.resize(width, height, FilterType::Lanczos3),
        ResizeFit::Fill => picture.resize_to_fill(width, height, FilterType::Lanczos3),
        ResizeFit::Stretch => picture.resize_exact(width, height, FilterType::Lanczos3),
    })
}

/// Passes on what's written, and remembers what went wrong the first time it couldn't be. The PNG
/// encoder only gives that as text, which doesn't say whether the disk is full.
struct Noting<W> {
    file: W,
    problem: Option<String>,
}

impl<W> Noting<W> {
    fn note<T>(&mut self, done: std::io::Result<T>) -> std::io::Result<T> {
        done.inspect_err(|error| {
            // One that was interrupted is tried again.
            if error.kind() != ErrorKind::Interrupted {
                self.problem.get_or_insert_with(|| crate::fsops::describe_error(error));
            }
        })
    }
}

impl<W: Write> Write for Noting<W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let done = self.file.write(bytes);
        self.note(done)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let done = self.file.flush();
        self.note(done)
    }
}

impl<W: Seek> Seek for Noting<W> {
    fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
        let done = self.file.seek(to);
        self.note(done)
    }
}

fn save(picture: &DynamicImage, file: impl Write + Seek, format: ImageFormat, quality: u8) -> Result<(), String> {
    let mut writer = BufWriter::new(Noting { file, problem: None });
    let saved = if format == ImageFormat::Jpeg {
        // JPEG has no see-through parts.
        JpegEncoder::new_with_quality(&mut writer, quality.clamp(1, 100)).encode_image(&picture.to_rgb8())
    } else if format == ImageFormat::WebP {
        picture.to_rgba8().write_to(&mut writer, format)
    } else {
        picture.write_to(&mut writer, format)
    };
    // Up to the last few kilobytes are still waiting to be written, and dropping the writer would
    // hide it if they couldn't be.
    let saved = saved.and_then(|()| writer.flush().map_err(ImageError::IoError)).map_err(|error| error.to_string());
    // Said the way every job says it, which is what ends the job when the disk is full.
    match writer.get_mut().problem.take() {
        Some(problem) => Err(problem),
        None => saved,
    }
}

/// What the copy of this picture would be called, if nothing had that name yet.
fn copy_of(path: &Path, spec: &ResizeSpec) -> String {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    // What can't be written back as it was read is saved as a JPEG.
    let extension = if format_of(path).is_some() { path.extension().unwrap_or_default().to_string_lossy() } else { "jpg".into() };
    let label = spec.preset.name.replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], "-");
    format!("{stem} ({label}).{extension}")
}

/// Stands in for a bug in a decoder or an encoder, which no real file can be relied on to set off.
#[cfg(test)]
pub(crate) fn planted_fault(path: &Path, stem: &str) {
    assert!(path.file_stem().is_none_or(|name| !name.to_string_lossy().starts_with(stem)), "planted: {stem}");
}

/// Reads a picture and shrinks it, and says what to save it as. Nothing is written yet.
fn shrink(path: &Path, spec: &ResizeSpec) -> Result<Option<(DynamicImage, ImageFormat)>, String> {
    #[cfg(test)]
    planted_fault(path, "panic-reading");
    let (picture, real, format) = match format_of(path) {
        Some(format) => {
            let picture = read_as_is(path)?;
            let real = (picture.width(), picture.height());
            (picture, real, format)
        }
        None if read_by_the_system(path) => {
            let (picture, real) = read_through_the_system(path)?;
            (picture, real, ImageFormat::Jpeg)
        }
        None => return Err("That kind of picture can't be resized.".to_owned()),
    };
    Ok(resized(&picture, real, spec).map(|result| (result, format)))
}

/// Reads one of the formats that can be written too, the right way up.
fn read_as_is(path: &Path) -> Result<DynamicImage, String> {
    let reader = ImageReader::open(path).map_err(|error| crate::fsops::describe_error(&error))?.with_guessed_format().map_err(|error| error.to_string())?;
    let mut decoder = reader.into_decoder().map_err(|error| error.to_string())?;
    let orientation = image::ImageDecoder::orientation(&mut decoder).map_err(|error| error.to_string())?;
    let mut picture = DynamicImage::from_decoder(decoder).map_err(|error| error.to_string())?;
    picture.apply_orientation(orientation);
    Ok(picture)
}

/// The picture as it looks on white paper: what JPEG, which has no see-through parts, is given.
/// It's done within the picture's own memory, as a second copy of a large one is a lot to hold.
fn on_white(picture: image::RgbaImage) -> image::RgbImage {
    let (width, height) = picture.dimensions();
    let mut bytes = picture.into_raw();
    let pixels = width as usize * height as usize;
    // Three bytes are written for every four read, so nothing is written over before it's read.
    for at in 0..pixels {
        let [red, green, blue, alpha]: [u8; 4] = std::array::from_fn(|channel| bytes[at * 4 + channel]);
        let blend = |colour: u8| ((u32::from(colour) * u32::from(alpha) + 255 * u32::from(255 - alpha) + 127) / 255) as u8;
        bytes[at * 3..at * 3 + 3].copy_from_slice(&[blend(red), blend(green), blend(blue)]);
    }
    bytes.truncate(pixels * 3);
    image::RgbImage::from_raw(width, height, bytes).expect("three bytes for every pixel")
}

/// Reads any other format, with the size it has in its file.
fn read_through_the_system(path: &Path) -> Result<(DynamicImage, (u32, u32)), String> {
    // `decode` only says that it failed; a file that's gone or locked is better told apart. Only a
    // regular file is opened, since opening a pipe could wait forever.
    let describe = |error| crate::fsops::describe_error(&error);
    if fs::metadata(path).map_err(describe)?.is_file() {
        fs::File::open(path).map_err(describe)?;
    }
    let picture = crate::decode::decode(path, None).ok_or("This picture couldn't be read.")?;
    // Flattened before it's shrunk, so the colour hidden in see-through pixels can't darken edges.
    Ok((DynamicImage::ImageRgb8(on_white(picture.image)), picture.real))
}

/// A copy's file while it's being made.
struct Claim {
    // Before the guard, so it's closed by the time the guard removes it.
    file: fs::File,
    unfinished: Unfinished,
}

/// Removes the file when dropped, however the making of it ends, unless it was finished.
struct Unfinished(Option<PathBuf>);

impl Drop for Unfinished {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            let _ = fs::remove_file(path);
        }
    }
}

/// Makes the copy's file, empty, under a name nothing else has. It's taken and made in one step, so
/// two copies can't be given the same one.
fn claim(path: &Path, spec: &ResizeSpec) -> Result<Claim, String> {
    let folder = path.parent().ok_or("This can't be resized.")?;
    let name = copy_of(path, spec);
    loop {
        let target = crate::fsops::unique_path(folder, std::ffi::OsStr::new(&name));
        match fs::OpenOptions::new().write(true).create_new(true).open(&target) {
            Ok(file) => return Ok(Claim { file, unfinished: Unfinished(Some(target)) }),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(crate::fsops::describe_error(&error)),
        }
    }
}

/// Puts the picture into the file made for it, which is removed again if that fails.
fn fill(claim: Claim, picture: &DynamicImage, format: ImageFormat, quality: u8) -> Result<PathBuf, String> {
    let Claim { file, mut unfinished } = claim;
    // Part of the file is written first, as an encoder that gave up half way would have.
    #[cfg(test)]
    {
        std::io::Write::write_all(&mut &file, b"half").unwrap();
        planted_fault(unfinished.0.as_deref().unwrap(), "panic-writing");
        std::io::Seek::rewind(&mut &file).unwrap();
    }
    // Can't be written to from here on, as when the disk has just filled up.
    #[cfg(test)]
    let file = if unfinished.0.as_deref().unwrap().to_string_lossy().contains("full-disk") { fs::File::open(unfinished.0.as_deref().unwrap()).unwrap() } else { file };
    save(picture, file, format, quality)?;
    Ok(unfinished.0.take().expect("a claimed file has a name"))
}

/// Runs one step of one picture's work. A bug that panics there fails that picture and no other.
fn contained<T>(step: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(step)).unwrap_or_else(|_| Err("This picture couldn't be read.".to_owned()))
}

/// Makes `Name (Small).jpg` next to the original. Returns nothing if the picture was already small
/// enough and only shrinking is allowed. The app goes through `resize_many`; this is the same steps
/// for one picture, for the tests.
#[cfg(test)]
pub fn resize_one(path: &Path, spec: &ResizeSpec) -> Result<Option<PathBuf>, String> {
    let Some((picture, format)) = shrink(path, spec)? else { return Ok(None) };
    fill(claim(path, spec)?, &picture, format, spec.jpeg_quality).map(Some)
}

/// How many pictures to resize at once: one processor is left for everything else, and each
/// picture under way is held in memory whole.
pub fn workers() -> usize {
    std::thread::available_parallelism().map_or(1, |cores| cores.get().saturating_sub(1)).clamp(1, 4)
}

/// Which pictures have their copy's name, or turned out to need none.
struct Named {
    done: Mutex<Vec<bool>>,
    changed: Condvar,
}

impl Named {
    fn wait_for(&self, at: usize) {
        let done = self.done.lock().unwrap_or_else(PoisonError::into_inner);
        drop(self.changed.wait_while(done, |done| !done[at]).unwrap_or_else(PoisonError::into_inner));
    }
}

/// Says a picture has its name when dropped, so those after it can't be left waiting.
struct Naming<'a>(&'a Named, usize);

impl Drop for Naming<'_> {
    fn drop(&mut self) {
        self.0.done.lock().unwrap_or_else(PoisonError::into_inner)[self.1] = true;
        self.0.changed.notify_all();
    }
}

/// For each picture, the one before it whose copy would be called the same, if any. That one has
/// to be named first, so names go out in the order of the pictures however long each takes.
fn namesakes(sources: &[PathBuf], spec: &ResizeSpec) -> Vec<Option<usize>> {
    let mut last = HashMap::new();
    sources.iter().enumerate().map(|(at, path)| last.insert((path.parent(), copy_of(path, spec).to_lowercase()), at)).collect()
}

/// The most pixels the pictures being resized at once may have between them, to bound the memory
/// they take.
const PIXELS_AT_ONCE: u64 = 100_000_000;

/// The room there is for pictures under way, counted in their pixels.
struct Room {
    limit: u64,
    taken: Mutex<Vec<u64>>,
    freed: Condvar,
    /// The sizes under way each time one more was let in.
    #[cfg(test)]
    seen: Mutex<Vec<Vec<u64>>>,
}

impl Room {
    fn new(limit: u64) -> Self {
        Room {
            limit,
            taken: Mutex::default(),
            freed: Condvar::new(),
            #[cfg(test)]
            seen: Mutex::default(),
        }
    }

    /// The pixels a picture counts as, from what its file says about itself. One that can't say
    /// counts as all there is room for.
    fn pixels_of(&self, path: &Path) -> u64 {
        let size = contained(|| Ok(crate::decode::real_size(path))).ok().flatten();
        size.map_or(self.limit, |(width, height)| u64::from(width) * u64::from(height))
    }

    /// Waits until there's room, and takes it. A picture larger than all the room there is waits to
    /// have it to itself.
    fn take(&self, pixels: u64) -> Place<'_> {
        let counted = |pixels: &u64| (*pixels).min(self.limit);
        let taken = self.taken.lock().unwrap_or_else(PoisonError::into_inner);
        let mut taken = self.freed.wait_while(taken, |taken| !taken.is_empty() && taken.iter().map(counted).sum::<u64>() + counted(&pixels) > self.limit).unwrap_or_else(PoisonError::into_inner);
        taken.push(pixels);
        #[cfg(test)]
        self.seen.lock().unwrap().push(taken.clone());
        Place(self, pixels)
    }
}

/// One picture's share of the room, given back when dropped.
struct Place<'a>(&'a Room, u64);

impl Drop for Place<'_> {
    fn drop(&mut self) {
        let mut taken = self.0.taken.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(at) = taken.iter().position(|&pixels| pixels == self.1) {
            taken.remove(at);
        }
        self.0.freed.notify_all();
    }
}

/// What became of one picture: the copy made, or none because it was already small enough.
pub type Made = Result<Option<PathBuf>, String>;

/// Resizes up to `workers` pictures at once, fewer if they're large. `done` is called on this thread, once for each
/// picture, in their order. After `stopped` turns true no more are started, and `done` isn't called
/// for those; the ones under way are finished and reported.
pub fn resize_many(sources: &[PathBuf], spec: &ResizeSpec, workers: usize, stopped: &(dyn Fn() -> bool + Sync), done: &mut dyn FnMut(&Path, Made)) {
    resize_within(&Room::new(PIXELS_AT_ONCE), sources, spec, workers, stopped, done);
}

/// `resize_many`, with the room for pictures under way given.
fn resize_within(room: &Room, sources: &[PathBuf], spec: &ResizeSpec, workers: usize, stopped: &(dyn Fn() -> bool + Sync), done: &mut dyn FnMut(&Path, Made)) {
    let namesakes = namesakes(sources, spec);
    let named = Named { done: Mutex::new(vec![false; sources.len()]), changed: Condvar::new() };
    // Held while a picture waits for room, so they are let in one at a time and in order: a large
    // one can't be passed over for ever by smaller ones that would fit.
    let next = Mutex::new(0);
    let (send, results) = mpsc::channel();
    std::thread::scope(|scope| {
        for _ in 0..workers.clamp(1, sources.len().max(1)) {
            let (send, namesakes, named, next) = (send.clone(), &namesakes, &named, &next);
            scope.spawn(move || {
                // Pictures are taken in order, so the ones started are always the first ones.
                loop {
                    let mut next = next.lock().unwrap_or_else(PoisonError::into_inner);
                    // Also where a paused job waits.
                    if stopped() {
                        break;
                    }
                    let at = *next;
                    let Some(path) = sources.get(at) else { break };
                    let _place = room.take(room.pixels_of(path));
                    // Stop or Pause may have been pressed while it waited.
                    if stopped() {
                        break;
                    }
                    *next += 1;
                    drop(next);
                    let naming = Naming(named, at);
                    let shrunk = contained(|| shrink(path, spec));
                    if let Some(before) = namesakes[at] {
                        named.wait_for(before);
                    }
                    let claimed = shrunk.and_then(|shrunk| contained(|| shrunk.map(|(picture, format)| Ok((claim(path, spec)?, picture, format))).transpose()));
                    drop(naming);
                    let result = claimed.and_then(|claimed| contained(|| claimed.map(|(claim, picture, format)| fill(claim, &picture, format, spec.jpeg_quality)).transpose()));
                    if send.send((at, result)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(send);
        let mut early = BTreeMap::new();
        let mut turn = 0;
        for (at, result) in results {
            early.insert(at, result);
            while let Some(result) = early.remove(&turn) {
                done(&sources[turn], result);
                turn += 1;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::tests::Sandbox;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// Removed when the test is done with it.
    fn sandbox(name: &str) -> Sandbox {
        crate::decode::tests::sandbox(&format!("resize-{name}"))
    }

    fn picture(dir: &Path, name: &str, width: u32, height: u32) -> PathBuf {
        let path = dir.join(name);
        DynamicImage::new_rgb8(width, height).save(&path).unwrap();
        path
    }

    fn spec(width: u32, height: u32, fit: ResizeFit) -> ResizeSpec {
        ResizeSpec { preset: ResizePreset { name: "Small".to_owned(), width, height }, fit, shrink_only: true, jpeg_quality: 85 }
    }

    fn size(path: &Path) -> (u32, u32) {
        image::image_dimensions(path).unwrap()
    }

    #[test]
    fn fitting_keeps_the_shape_and_the_original() {
        let dir = sandbox("fit");
        let original = picture(&dir, "a.png", 400, 200);
        let made = resize_one(&original, &spec(100, 100, ResizeFit::Fit)).unwrap().unwrap();
        assert_eq!(made.file_name().unwrap(), "a (Small).png");
        assert_eq!(size(&made), (100, 50));
        assert_eq!(size(&original), (400, 200));
    }

    #[test]
    fn filling_and_stretching_give_the_exact_size() {
        let dir = sandbox("fill");
        let original = picture(&dir, "a.jpg", 400, 200);
        let filled = resize_one(&original, &spec(100, 100, ResizeFit::Fill)).unwrap().unwrap();
        assert_eq!(size(&filled), (100, 100));
        let stretched = resize_one(&original, &spec(50, 100, ResizeFit::Stretch)).unwrap().unwrap();
        assert_eq!(size(&stretched), (50, 100));
    }

    #[test]
    fn small_pictures_are_left_alone_when_only_shrinking() {
        let dir = sandbox("small");
        let original = picture(&dir, "a.png", 50, 50);
        assert_eq!(resize_one(&original, &spec(100, 100, ResizeFit::Fit)).unwrap(), None);
        let grow = ResizeSpec { shrink_only: false, ..spec(100, 100, ResizeFit::Fit) };
        assert_eq!(size(&resize_one(&original, &grow).unwrap().unwrap()), (100, 100));
    }

    #[test]
    fn nothing_is_overwritten() {
        let dir = sandbox("again");
        let original = picture(&dir, "a.png", 400, 200);
        let first = resize_one(&original, &spec(100, 100, ResizeFit::Fit)).unwrap().unwrap();
        let second = resize_one(&original, &spec(100, 100, ResizeFit::Fit)).unwrap().unwrap();
        assert_ne!(first, second);
        assert!(first.exists() && second.exists());
    }

    #[test]
    fn every_listed_format_can_be_written() {
        let dir = sandbox("formats");
        for name in ["a.png", "a.jpg", "a.jpeg", "a.bmp", "a.webp"] {
            let original = picture(&dir, name, 40, 20);
            let made = resize_one(&original, &spec(20, 20, ResizeFit::Fit)).unwrap().unwrap();
            assert_eq!(size(&made), (20, 10), "{name}");
        }
        assert!(!can_resize(Path::new("a.gif")));
        assert!(!can_resize(Path::new("a.svg")));
    }

    #[test]
    fn a_damaged_picture_leaves_nothing_behind() {
        let dir = sandbox("broken");
        let path = dir.join("a.png");
        fs::write(&path, "not a picture").unwrap();
        assert!(resize_one(&path, &spec(10, 10, ResizeFit::Fit)).is_err());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    /// A HEIC, made by the Mac's own picture tool from a PNG that's then removed.
    #[cfg(target_os = "macos")]
    fn heic_picture(dir: &Path, width: u32, height: u32) -> PathBuf {
        let png = picture(dir, "from.png", width, height);
        let heic = dir.join("a.heic");
        let made = std::process::Command::new("/usr/bin/sips").args(["-s", "format", "heic"]).arg(&png).arg("--out").arg(&heic).output().unwrap();
        assert!(made.status.success(), "sips could not make a HEIC");
        fs::remove_file(png).unwrap();
        heic
    }

    #[test]
    fn many_are_resized_at_once_and_reported_in_order() {
        let dir = sandbox("many");
        let sources: Vec<PathBuf> = (0..12).map(|n| picture(&dir, &format!("p{n:02}.png"), 400, 300)).collect();
        let mut seen = Vec::new();
        resize_many(&sources, &spec(100, 100, ResizeFit::Fit), 4, &|| false, &mut |path, result| {
            seen.push(path.to_path_buf());
            assert_eq!(size(&result.unwrap().unwrap()), (100, 75));
        });
        assert_eq!(seen, sources);
    }

    #[test]
    fn stopping_starts_no_more() {
        let dir = sandbox("many-stop");
        let sources: Vec<PathBuf> = (0..40).map(|n| picture(&dir, &format!("p{n:02}.png"), 400, 300)).collect();
        let stop = AtomicBool::new(false);
        let mut count = 0;
        let mut made_files = Vec::new();
        resize_many(&sources, &spec(100, 100, ResizeFit::Fit), 2, &|| stop.load(Ordering::Relaxed), &mut |_, result| {
            count += 1;
            made_files.extend(result.unwrap());
            stop.store(true, Ordering::Relaxed);
        });
        assert!(count < 40);
        let made = fs::read_dir(&dir).unwrap().count() - 40;
        assert!(made <= count + 2, "no more than the ones already under way");
        // Every copy that's there was reported, and is whole.
        assert_eq!(made, made_files.len());
        assert!(made_files.iter().all(|file| image::open(file).is_ok()));
    }

    #[test]
    fn a_failure_among_many_is_reported_for_its_own_picture() {
        let dir = sandbox("many-bad");
        let good = picture(&dir, "good.png", 400, 300);
        let bad = dir.join("bad.png");
        fs::write(&bad, b"rubbish").unwrap();
        let mut results = Vec::new();
        resize_many(&[good, bad.clone()], &spec(100, 100, ResizeFit::Fit), 2, &|| false, &mut |path, result| results.push((path.to_path_buf(), result.is_ok())));
        assert_eq!(results[1], (bad, false));
        assert!(results[0].1);
    }

    /// Copies that want the same name get theirs in the order of the pictures, as one at a time
    /// would, even when a later picture is ready first.
    #[test]
    fn copies_wanting_one_name_are_named_in_order() {
        let dir = sandbox("same-name");
        let original = picture(&dir, "a.png", 400, 300);
        let sources = vec![original; 8];
        let mut made = Vec::new();
        resize_many(&sources, &spec(100, 100, ResizeFit::Fit), 4, &|| false, &mut |_, result| {
            made.push(result.unwrap().unwrap().file_name().unwrap().to_string_lossy().into_owned());
        });
        let mut expected = vec!["a (Small).png".to_owned(), "a (Small) copy.png".to_owned()];
        expected.extend((2..8).map(|n| format!("a (Small) copy {n}.png")));
        assert_eq!(made, expected);
        assert_eq!(names(&dir).len(), 9);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_heic_is_resized_into_a_jpeg() {
        let dir = sandbox("heic-resize");
        let heic = heic_picture(&dir, 400, 300);
        assert!(can_resize(&heic));
        let made = resize_one(&heic, &spec(100, 100, ResizeFit::Fit)).unwrap().unwrap();
        assert_eq!(made.file_name().unwrap(), "a (Small).jpg");
        assert_eq!(size(&made), (100, 75));
        assert_eq!(image::ImageReader::open(&made).unwrap().with_guessed_format().unwrap().format(), Some(ImageFormat::Jpeg));
    }

    /// A HEIC and a JPEG of the same name, as phones leave them, both want "a (Small).jpg".
    #[cfg(target_os = "macos")]
    #[test]
    fn a_heic_and_a_jpeg_of_one_name_do_not_overwrite_each_other() {
        let dir = sandbox("heic-jpg");
        let heic = heic_picture(&dir, 1600, 1200);
        let jpg = picture(&dir, "a.jpg", 200, 200);
        let mut made = Vec::new();
        resize_many(&[heic, jpg], &spec(100, 100, ResizeFit::Fit), 2, &|| false, &mut |_, result| made.push(result.unwrap().unwrap()));
        assert_eq!(made[0].file_name().unwrap(), "a (Small).jpg");
        assert_eq!(made[1].file_name().unwrap(), "a (Small) copy.jpg");
        assert_eq!((size(&made[0]), size(&made[1])), ((100, 75), (100, 100)));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_tiff_already_small_is_left_alone_and_a_damaged_one_leaves_nothing() {
        let dir = sandbox("tiff");
        let png = picture(&dir, "a.png", 50, 50);
        let tiff = dir.join("a.tiff");
        let made = std::process::Command::new("/usr/bin/sips").args(["-s", "format", "tiff"]).arg(&png).arg("--out").arg(&tiff).output().unwrap();
        assert!(made.status.success(), "sips could not make a TIFF");
        assert_eq!(resize_one(&tiff, &spec(100, 100, ResizeFit::Fit)).unwrap(), None);
        fs::write(&tiff, b"rubbish").unwrap();
        assert!(resize_one(&tiff, &spec(10, 10, ResizeFit::Fit)).is_err());
        assert_eq!(names(&dir), ["a.png", "a.tiff"]);
    }

    #[test]
    fn colours_are_blended_with_white_by_how_see_through_they_are() {
        let glass = image::RgbaImage::from_fn(3, 1, |x, _| image::Rgba([[200, 100, 40, 128], [0, 0, 0, 0], [200, 100, 40, 255]][x as usize]));
        let flat = on_white(glass);
        assert_eq!(flat.pixels().map(|pixel| pixel.0).collect::<Vec<_>>(), [[227, 177, 147], [255, 255, 255], [200, 100, 40]]);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_see_through_tiff_is_laid_on_white() {
        let dir = sandbox("see-through");
        let (png, tiff) = (dir.join("from.png"), dir.join("glass.tiff"));
        image::RgbaImage::from_fn(200, 100, |x, _| if x < 100 { image::Rgba([200, 100, 40, 128]) } else { image::Rgba([0, 0, 0, 0]) }).save(&png).unwrap();
        let made = std::process::Command::new("/usr/bin/sips").args(["-s", "format", "tiff"]).arg(&png).arg("--out").arg(&tiff).output().unwrap();
        assert!(made.status.success(), "sips could not make a TIFF");
        let copy = image::open(resize_one(&tiff, &spec(100, 100, ResizeFit::Fit)).unwrap().unwrap()).unwrap().to_rgb8();
        assert_eq!(copy.dimensions(), (100, 50));
        for (x, wanted) in [(25, [227u8, 177, 147]), (75, [255, 255, 255])] {
            let got = copy.get_pixel(x, 25);
            assert!(got.0.iter().zip(wanted).all(|(got, wanted)| got.abs_diff(wanted) <= 4), "{x}: {got:?}");
        }
        // No dark fringe where the two meet.
        assert!(copy.pixels().all(|pixel| pixel[0] > 200), "a pixel was darkened");
    }

    #[test]
    fn what_only_the_system_reads_can_be_resized_where_there_is_one() {
        for name in ["a.HEIC", "a.avif", "a.tif", "a.dng"] {
            assert_eq!(can_resize(Path::new(name)), cfg!(any(windows, target_os = "macos")), "{name}");
        }
    }

    #[test]
    fn a_panic_on_one_picture_fails_that_one_alone() {
        let dir = sandbox("panics");
        let names_in = ["a.png", "panic-reading.png", "b.png", "panic-writing.png", "c.png", "d.png"];
        let sources: Vec<PathBuf> = names_in.iter().map(|name| picture(&dir, name, 400, 300)).collect();
        let mut seen = Vec::new();
        resize_many(&sources, &spec(100, 100, ResizeFit::Fit), 3, &|| false, &mut |path, result| seen.push((path.to_path_buf(), result)));
        assert_eq!(seen.iter().map(|(path, _)| path.clone()).collect::<Vec<_>>(), sources);
        for (path, result) in &seen {
            if path.file_name().unwrap().to_string_lossy().starts_with("panic") {
                assert_eq!(result, &Err("This picture couldn't be read.".to_owned()));
            } else {
                assert_eq!(size(result.as_ref().unwrap().as_ref().unwrap()), (100, 75));
            }
        }
        // Six originals, four copies, and nothing empty or half written.
        assert_eq!(names(&dir).len(), 10, "{:?}", names(&dir));
    }

    /// A disk with no room left.
    struct FullDisk;

    impl Write for FullDisk {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::from_raw_os_error(if cfg!(windows) { 112 } else { 28 }))
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Seek for FullDisk {
        fn seek(&mut self, _: std::io::SeekFrom) -> std::io::Result<u64> {
            Ok(0)
        }
    }

    /// A small copy is all still waiting to be written when the encoder is done; a large one fails
    /// on the way. Either ends the whole job, as the rest would fail too.
    #[test]
    fn a_full_disk_is_noticed_however_late() {
        for side in [8, 600] {
            let picture = DynamicImage::ImageRgb8(image::RgbImage::from_fn(side, side, |x, y| image::Rgb([(x * 7) as u8, (y * 13) as u8, (x * y) as u8])));
            for format in [ImageFormat::Jpeg, ImageFormat::Png, ImageFormat::WebP, ImageFormat::Bmp] {
                let error = save(&picture, FullDisk, format, 85).expect_err(&format!("{format:?} {side}"));
                assert!(crate::fsops::ends_the_job(&error), "{format:?} {side}: {error}");
            }
        }
    }

    #[test]
    fn what_is_saved_is_exactly_what_the_encoder_makes() {
        let picture = DynamicImage::ImageRgb8(image::RgbImage::from_fn(300, 200, |x, y| image::Rgb([(x * 7) as u8, (y * 13) as u8, (x * y) as u8])));
        for format in [ImageFormat::Jpeg, ImageFormat::Png, ImageFormat::WebP, ImageFormat::Bmp] {
            let (mut saved, mut plain) = (std::io::Cursor::new(Vec::new()), std::io::Cursor::new(Vec::new()));
            save(&picture, &mut saved, format, 85).unwrap();
            match format {
                ImageFormat::Jpeg => JpegEncoder::new_with_quality(&mut plain, 85).encode_image(&picture).unwrap(),
                ImageFormat::WebP => picture.to_rgba8().write_to(&mut plain, format).unwrap(),
                _ => picture.write_to(&mut plain, format).unwrap(),
            }
            assert!(saved.into_inner() == plain.into_inner(), "{format:?}");
        }
    }

    #[test]
    fn a_copy_whose_last_part_cannot_be_written_is_removed() {
        let dir = sandbox("full");
        let sources = [picture(&dir, "full-disk.png", 400, 300), picture(&dir, "a.png", 400, 300)];
        let mut made = Vec::new();
        resize_many(&sources, &spec(100, 100, ResizeFit::Fit), 1, &|| false, &mut |_, result| made.push(result.is_ok()));
        assert_eq!(made, [false, true]);
        assert_eq!(names(&dir), ["a (Small).png", "a.png", "full-disk.png"]);
    }

    /// Resizes with room for only `limit` pixels at once, and says which pictures' sizes were
    /// under way each time one more was started.
    fn resize_in_room(sources: &[PathBuf], limit: u64) -> (Vec<PathBuf>, Vec<Vec<u64>>) {
        let room = Room::new(limit);
        let mut done = Vec::new();
        resize_within(&room, sources, &spec(100, 100, ResizeFit::Fit), 4, &|| false, &mut |path, _| done.push(path.to_path_buf()));
        (done, room.seen.into_inner().unwrap())
    }

    fn within(under_way: &[u64], limit: u64) -> bool {
        under_way.len() == 1 || under_way.iter().sum::<u64>() <= limit
    }

    #[test]
    fn pictures_under_way_stay_within_the_room_for_them() {
        let dir = sandbox("room");
        // Each a different size, so the order they were started in can be told. The fourth alone is
        // more than there's room for, with smaller ones before and after it.
        let sizes: [(u32, u32); 10] = [(400, 300), (401, 300), (402, 300), (900, 700), (403, 300), (404, 300), (405, 300), (406, 300), (407, 300), (408, 300)];
        let sources: Vec<PathBuf> = sizes.iter().enumerate().map(|(n, &(width, height))| picture(&dir, &format!("p{n}.png"), width, height)).collect();
        let (done, seen) = resize_in_room(&sources, 300_000);
        assert_eq!(done, sources);
        assert!(seen.iter().all(|under_way| within(under_way, 300_000)), "{seen:?}");
        // Started in order, so the big one wasn't passed over for those that would have fitted.
        let started: Vec<u64> = seen.iter().map(|under_way| *under_way.last().unwrap()).collect();
        assert_eq!(started, sizes.map(|(width, height)| u64::from(width) * u64::from(height)));
        assert!(seen.iter().any(|under_way| under_way.len() == 2), "two fit at once: {seen:?}");
        assert!(seen.iter().all(|under_way| under_way.len() <= 2), "{seen:?}");
    }

    #[test]
    fn a_picture_of_unknown_size_is_resized_alone() {
        let dir = sandbox("room-unknown");
        let mut sources: Vec<PathBuf> = (0..6).map(|n| picture(&dir, &format!("p{n}.png"), 400, 300)).collect();
        sources.insert(3, dir.join("bad.png"));
        fs::write(&sources[3], b"rubbish").unwrap();
        let (done, seen) = resize_in_room(&sources, 1_000_000);
        assert_eq!(done, sources);
        assert_eq!(seen[3], [1_000_000]);
        assert!(seen.iter().all(|under_way| within(under_way, 1_000_000)), "{seen:?}");
    }

    #[test]
    fn stopping_does_not_start_a_picture_that_was_waiting_for_room() {
        let dir = sandbox("room-stop");
        let sources: Vec<PathBuf> = (0..10).map(|n| picture(&dir, &format!("p{n}.png"), 400, 300)).collect();
        let stop = AtomicBool::new(false);
        let mut count = 0;
        resize_within(&Room::new(1), &sources, &spec(100, 100, ResizeFit::Fit), 4, &|| stop.load(Ordering::Relaxed), &mut |_, _| {
            count += 1;
            stop.store(true, Ordering::Relaxed);
        });
        assert!(count <= 2, "{count}");
        assert_eq!(names(&dir).len(), 10 + count);
    }

    #[test]
    fn there_are_between_one_and_four_workers() {
        assert!((1..=4).contains(&workers()));
    }
}
