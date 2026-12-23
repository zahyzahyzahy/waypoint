//! Animated GIFs and WebPs: reading their frames, and which one is showing when.

use std::fs;
use std::io::BufReader;
use std::path::Path;
use std::time::Duration;

use eframe::egui;
use image::codecs::gif::GifDecoder;
use image::codecs::webp::WebPDecoder;
use image::{AnimationDecoder, DynamicImage, ImageDecoder, ImageFormat, ImageReader};

use crate::decode::fit_within;
use crate::preview::MAX_IMAGE_FILE;

/// How much memory one clip's frames may take.
pub const FRAME_BYTES: usize = 64 << 20;

/// What a frame is counted as at least, as each costs the renderer something however small.
const LEAST_FRAME_BYTES: u64 = 4096;

/// The largest picture whose frames are read at all: each is put together whole before it's
/// scaled down.
const MOST_CANVAS_BYTES: u64 = 256 << 20;

/// Whether a file of this name could be moving.
pub fn may_animate(lower_name: &str) -> bool {
    lower_name.ends_with(".gif") || lower_name.ends_with(".webp")
}

pub struct Clip {
    pub frames: Vec<egui::ColorImage>,
    pub delays: Vec<Duration>,
}

/// Reads a moving picture's frames, scaled to fit `size`, as many of them as [`frames_within`]
/// allows. `None` for a picture with fewer than two. It's slow, so it's for background threads.
#[cfg_attr(not(test), allow(dead_code))] // The loader reads with `load_while`, to be able to stop.
pub fn load(path: &Path, size: u32) -> Option<Clip> {
    load_while(path, size, &|| true)
}

/// As [`load`], but gives up, with `None`, once `wanted` says no. It's asked before each frame.
pub fn load_while(path: &Path, size: u32, wanted: &dyn Fn() -> bool) -> Option<Clip> {
    // Only regular files: opening a Unix pipe or device could wait forever.
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_IMAGE_FILE {
        return None;
    }
    let reader = ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    let format = reader.format()?;
    let file: BufReader<fs::File> = reader.into_inner();
    match format {
        ImageFormat::Gif => {
            let mut decoder = GifDecoder::new(file).ok()?;
            decoder.set_limits(image::Limits::default()).ok()?;
            read_frames(decoder, size, wanted)
        }
        ImageFormat::WebP => {
            let decoder = WebPDecoder::new(file).ok()?;
            if !decoder.has_animation() {
                return None;
            }
            read_frames(decoder, size, wanted)
        }
        _ => None,
    }
}

fn read_frames<'a>(mut decoder: impl ImageDecoder + AnimationDecoder<'a>, size: u32, wanted: &dyn Fn() -> bool) -> Option<Clip> {
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) * 4 > MOST_CANVAS_BYTES {
        return None;
    }
    let orientation = decoder.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut clip = Clip { frames: Vec::new(), delays: Vec::new() };
    let mut most = usize::MAX;
    let mut frames = decoder.into_frames();
    while clip.frames.len() < most {
        if !wanted() {
            return None;
        }
        // A file cut off or damaged part way plays as far as it can be read.
        let Some(Ok(frame)) = frames.next() else { break };
        let delay = clean_delay(frame.delay().into());
        let mut picture = DynamicImage::from(frame.into_buffer());
        picture.apply_orientation(orientation);
        let (width, height) = fit_within((picture.width(), picture.height()), size);
        if (width, height) != (picture.width(), picture.height()) {
            picture = picture.thumbnail_exact(width, height);
        }
        if clip.frames.is_empty() {
            most = frames_within(width, height, FRAME_BYTES);
        }
        let picture = picture.into_rgba8();
        clip.frames.push(egui::ColorImage::from_rgba_unmultiplied([width as usize, height as usize], picture.as_raw()));
        clip.delays.push(delay);
    }
    (clip.frames.len() >= 2).then_some(clip)
}

/// How many frames of this size fit in `budget` bytes, and never none.
pub fn frames_within(width: u32, height: u32, budget: usize) -> usize {
    let bytes = (u64::from(width) * u64::from(height) * 4).max(LEAST_FRAME_BYTES);
    (budget as u64 / bytes).max(1) as usize
}

/// A delay too short to be meant is slowed to a tenth of a second, as browsers do.
pub fn clean_delay(delay: Duration) -> Duration {
    if delay < Duration::from_millis(20) { Duration::from_millis(100) } else { delay }
}

/// The frame showing `elapsed` after the start, looping, and how long until the next one.
/// `(0, Duration::MAX)` where nothing ever changes.
pub fn frame_at(delays: &[Duration], elapsed: Duration) -> (usize, Duration) {
    let total: u128 = delays.iter().map(Duration::as_nanos).sum();
    if delays.len() < 2 || total == 0 {
        return (0, Duration::MAX);
    }
    let mut into = elapsed.as_nanos() % total;
    for (at, delay) in delays.iter().enumerate() {
        let delay = delay.as_nanos();
        if into < delay {
            return (at, Duration::from_nanos((delay - into) as u64));
        }
        into -= delay;
    }
    (0, Duration::MAX)
}

/// Where a clip has got to, in egui's own seconds.
#[derive(Clone, Copy, Debug, Default)]
pub struct Playback {
    /// When the clip would have started, had it never been paused.
    started: Option<f64>,
    paused: Option<Duration>,
}

impl Playback {
    /// How far into the clip it is. The first call starts it.
    pub fn elapsed(&mut self, now: f64) -> Duration {
        let started = *self.started.get_or_insert(now);
        self.paused.unwrap_or_else(|| Duration::try_from_secs_f64(now - started).unwrap_or_default())
    }

    pub fn toggle(&mut self, now: f64) {
        match self.paused.take() {
            Some(at) => self.started = Some(now - at.as_secs_f64()),
            None => self.paused = Some(self.elapsed(now)),
        }
    }

    pub fn paused(&self) -> bool {
        self.paused.is_some()
    }
}

/// Which frame to draw now. Another draw is asked for only if the clip is on screen and playing
/// in a window that has focus, so an idle window stays idle.
pub fn showing(ctx: &egui::Context, playback: &mut Playback, delays: &[Duration], visible: bool) -> usize {
    let (now, focused, frame) = ctx.input(|i| (i.time, i.focused, i.predicted_dt));
    let (at, until_next) = frame_at(delays, playback.elapsed(now));
    if visible && focused && !playback.paused() && until_next != Duration::MAX {
        // egui wakes a frame's length early, which would draw the same picture twice.
        ctx.request_repaint_after(until_next.saturating_add(Duration::try_from_secs_f32(frame).unwrap_or_default()));
    }
    at
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::decode::tests::sandbox;
    use eframe::egui;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    /// A GIF of `count` frames, each a different shade, each shown for `delay_ms`.
    pub(crate) fn write_gif(path: &Path, count: u8, delay_ms: u32) -> PathBuf {
        write_sized_gif(path, 8, 4, count, delay_ms)
    }

    pub(crate) fn write_sized_gif(path: &Path, width: u32, height: u32, count: u8, delay_ms: u32) -> PathBuf {
        let mut gif = image::codecs::gif::GifEncoder::new_with_speed(std::fs::File::create(path).unwrap(), 30);
        for at in 0..count {
            let picture = image::RgbaImage::from_pixel(width, height, image::Rgba([at.wrapping_mul(40), 90, 200, 255]));
            gif.encode_frame(image::Frame::from_parts(picture, 0, 0, image::Delay::from_numer_denom_ms(delay_ms, 1))).unwrap();
        }
        path.to_path_buf()
    }

    /// An animated WebP, put together by hand as the `image` crate only writes still ones.
    fn write_webp(path: &Path, count: u8, delay_ms: u32) -> PathBuf {
        fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
            out.extend_from_slice(kind);
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(data);
            out.resize(out.len() + data.len() % 2, 0);
        }
        let (width, height) = (8u32, 4u32);
        let size = |out: &mut Vec<u8>| {
            out.extend_from_slice(&(width - 1).to_le_bytes()[..3]);
            out.extend_from_slice(&(height - 1).to_le_bytes()[..3]);
        };
        let mut body = b"WEBP".to_vec();
        let mut head = vec![0b10, 0, 0, 0]; // animated
        size(&mut head);
        chunk(&mut body, b"VP8X", &head);
        chunk(&mut body, b"ANIM", &[0; 6]);
        for at in 0..count {
            let picture = image::RgbaImage::from_pixel(width, height, image::Rgba([at.wrapping_mul(40), 90, 200, 255]));
            let mut still = Vec::new();
            image::codecs::webp::WebPEncoder::new_lossless(&mut still).encode(&picture, width, height, image::ExtendedColorType::Rgba8).unwrap();
            let mut frame = vec![0; 6]; // at the top left
            size(&mut frame);
            frame.extend_from_slice(&delay_ms.to_le_bytes()[..3]);
            frame.push(0);
            frame.extend_from_slice(&still[12..]); // the picture's own blocks
            chunk(&mut body, b"ANMF", &frame);
        }
        let mut file = Vec::new();
        chunk(&mut file, b"RIFF", &body);
        std::fs::write(path, file).unwrap();
        path.to_path_buf()
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn the_frame_follows_the_clock_and_loops() {
        let delays = [ms(100), ms(50), ms(100)];
        assert_eq!(frame_at(&delays, Duration::ZERO), (0, ms(100)));
        assert_eq!(frame_at(&delays, ms(120)), (1, ms(30)));
        assert_eq!(frame_at(&delays, ms(250)).0, 0);
        assert_eq!(frame_at(&[], Duration::from_secs(9)), (0, Duration::MAX));
        assert_eq!(frame_at(&[ms(10)], Duration::from_secs(9)), (0, Duration::MAX));
        assert_eq!(frame_at(&[Duration::ZERO; 3], Duration::from_secs(9)), (0, Duration::MAX));
    }

    #[test]
    fn delays_too_short_to_show_are_slowed() {
        assert_eq!(clean_delay(Duration::ZERO), ms(100));
        assert_eq!(clean_delay(ms(10)), ms(100));
        assert_eq!(clean_delay(ms(20)), ms(20));
        assert_eq!(clean_delay(ms(40)), ms(40));
    }

    #[test]
    fn frames_are_capped_by_memory() {
        assert_eq!(frames_within(1000, 1000, 64 << 20), 16);
        assert_eq!(frames_within(20_000, 20_000, 64 << 20), 1);
        assert_eq!(frames_within(0, 0, 0), 1);
        // A tiny frame still costs the renderer something, so a great many are capped too.
        assert_eq!(frames_within(1, 1, 64 << 20), 16_384);
    }

    #[test]
    fn a_moving_gif_loads_as_a_clip_and_a_still_one_does_not() {
        let dir = sandbox("clip");
        let moving = write_gif(&dir.join("m.gif"), 3, 0); // three frames, zero delay
        let clip = load(&moving, 192).unwrap();
        assert_eq!(clip.frames.len(), 3);
        assert!(clip.delays.iter().all(|delay| *delay == ms(100)));
        let still = write_gif(&dir.join("s.gif"), 1, 0);
        assert!(load(&still, 192).is_none());
        assert!(may_animate("a.gif") && may_animate("a.webp") && !may_animate("a.png"));
    }

    #[test]
    fn a_moving_webp_loads_and_a_still_one_does_not() {
        let dir = sandbox("clip-webp");
        let clip = load(&write_webp(&dir.join("m.webp"), 3, 40), 192).unwrap();
        assert_eq!(clip.delays, [ms(40); 3]);
        assert!(clip.frames[0] != clip.frames[1]);
        assert!(load(&write_webp(&dir.join("one.webp"), 1, 40), 192).is_none());
        let still = dir.join("s.webp");
        image::RgbaImage::from_pixel(8, 4, image::Rgba([1, 2, 3, 255])).save(&still).unwrap();
        assert!(load(&still, 192).is_none());
    }

    #[test]
    fn frames_are_scaled_to_fit_and_stop_at_the_memory_cap() {
        let dir = sandbox("clip-cap");
        let small = load(&write_sized_gif(&dir.join("w.gif"), 400, 200, 2, 50), 192).unwrap();
        assert_eq!(small.frames[1].size, [192, 96]);
        // 1500 pixels square is 9 MB a frame, so only seven of the ten fit.
        let big = load(&write_sized_gif(&dir.join("b.gif"), 1500, 1500, 10, 50), 1500).unwrap();
        assert_eq!((big.frames.len(), big.delays.len()), (7, 7));
        assert!(big.frames.iter().map(|frame| frame.pixels.len() * 4).sum::<usize>() <= FRAME_BYTES);
    }

    #[test]
    fn what_is_not_a_picture_or_is_cut_short_gives_no_clip() {
        let dir = sandbox("clip-bad");
        let words = dir.join("words.gif");
        std::fs::write(&words, "just words").unwrap();
        assert!(load(&words, 192).is_none() && load(&dir.join("gone.gif"), 192).is_none() && load(&dir, 192).is_none());
        let whole = std::fs::read(write_gif(&dir.join("m.gif"), 3, 50)).unwrap();
        for length in [6, 20, whole.len() / 2] {
            let cut = dir.join("cut.gif");
            std::fs::write(&cut, &whole[..length]).unwrap();
            assert!(load(&cut, 192).is_none_or(|clip| clip.frames.len() >= 2));
        }
    }

    #[test]
    fn a_load_nobody_wants_any_more_stops() {
        let dir = sandbox("clip-stop");
        let path = write_gif(&dir.join("m.gif"), 5, 50);
        let asked = std::cell::Cell::new(0);
        let wanted = || {
            asked.set(asked.get() + 1);
            asked.get() < 2
        };
        assert!(load_while(&path, 192, &wanted).is_none());
        assert_eq!(asked.get(), 2);
    }

    #[test]
    fn pausing_holds_the_frame_and_resuming_carries_on_from_it() {
        let mut playback = Playback::default();
        assert_eq!(playback.elapsed(10.0), Duration::ZERO);
        assert_eq!(playback.elapsed(10.5), ms(500));
        playback.toggle(10.5);
        assert!(playback.paused());
        assert_eq!(playback.elapsed(60.0), ms(500));
        playback.toggle(60.0);
        assert!(!playback.paused());
        assert_eq!(playback.elapsed(60.25), ms(750));
    }

    /// How long until the window is next drawn, after one frame that showed a clip.
    fn next_draw(focused: bool, paused: bool, visible: bool) -> Duration {
        let ctx = egui::Context::default();
        let mut playback = Playback::default();
        let delays = [ms(500), ms(500)];
        let mut repaint = Duration::ZERO;
        // The first frames of a new window are drawn again whatever they hold.
        for pass in 0..4 {
            let input = egui::RawInput { focused, time: Some(f64::from(pass) * 0.01), ..Default::default() };
            let output = ctx.run_ui(input, |ui| {
                if paused && !playback.paused() {
                    playback.toggle(0.0);
                }
                assert_eq!(showing(ui.ctx(), &mut playback, &delays, visible), 0);
            });
            repaint = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        }
        repaint
    }

    #[test]
    fn another_frame_is_asked_for_only_while_playing_in_a_focused_window() {
        let playing = next_draw(true, false, true);
        assert!(playing > ms(300) && playing <= ms(500), "{playing:?}");
        for idle in [next_draw(false, false, true), next_draw(true, true, true), next_draw(true, false, false)] {
            assert_eq!(idle, Duration::MAX);
        }
    }
}
