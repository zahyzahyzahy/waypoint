//! Animated GIFs and WebPs: reading their frames, and which one is showing when.

use std::fs;
use std::io::BufReader;
use std::num::NonZeroU32;
use std::path::Path;
use std::time::Duration;

use eframe::egui;
use image::codecs::gif::GifDecoder;
use image::codecs::webp::WebPDecoder;
use image::metadata::LoopCount;
use image::{AnimationDecoder, DynamicImage, ImageDecoder, ImageFormat, ImageReader};

use crate::decode::fit_within;
use crate::preview::MAX_IMAGE_FILE;

/// How much memory one clip's frames may take.
pub const FRAME_BYTES: usize = 64 << 20;

/// The most frames one clip has.
const MOST_FRAMES: usize = 600;

/// Frames are made smaller to fit them all, but their longest side not below this.
const LEAST_SIDE: u32 = 240;

/// What a frame is counted as at least, as each costs the renderer something however small.
const LEAST_FRAME_BYTES: u64 = 4096;

/// The largest picture whose frames are read at all: each is put together whole before it's
/// scaled down, and reading holds about three such at once. Half the room still takes 4K.
const MOST_CANVAS_BYTES: u64 = FRAME_BYTES as u64 / 2;

/// Whether a file of this name could be moving.
pub fn may_animate(lower_name: &str) -> bool {
    lower_name.ends_with(".gif") || lower_name.ends_with(".webp")
}

pub struct Clip {
    pub frames: Vec<egui::ColorImage>,
    pub delays: Vec<Duration>,
    /// How many times it plays in all, as the file says. `None` is for ever.
    pub plays: Option<NonZeroU32>,
}

/// Reads a moving picture's frames, scaled to fit `size`, or smaller so that all of them fit in
/// [`FRAME_BYTES`]. Past [`LEAST_SIDE`] or [`MOST_FRAMES`] the clip is cut short. `None` for a picture with fewer than two. It's slow, so it's for background threads.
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
            let (count, plays) = survey_gif(path)?;
            let mut decoder = GifDecoder::new(file).ok()?;
            decoder.set_limits(image::Limits::default()).ok()?;
            read_frames(decoder, size, count, plays, wanted)
        }
        ImageFormat::WebP => {
            let decoder = WebPDecoder::new(file).ok()?;
            if !decoder.has_animation() {
                return None;
            }
            let plays = match decoder.loop_count() {
                LoopCount::Infinite => None,
                LoopCount::Finite(times) => Some(times),
            };
            let count = image_webp::WebPDecoder::new(BufReader::new(fs::File::open(path).ok()?)).ok()?.num_frames();
            read_frames(decoder, size, count as usize, plays, wanted)
        }
        _ => None,
    }
}

/// How many frames a GIF has, counting no further than is of use, and how many times it plays.
/// The `image` crate calls a GIF that says nothing about repeating endless, though it's one that
/// plays once, so both are asked of the `gif` crate under it.
fn survey_gif(path: &Path) -> Option<(usize, Option<NonZeroU32>)> {
    let mut options = gif::DecodeOptions::new();
    options.skip_frame_decoding(true);
    let mut gif = options.read_info(BufReader::new(fs::File::open(path).ok()?)).ok()?;
    let mut count = 0;
    while count < MOST_FRAMES && gif.next_frame_info().ok().flatten().is_some() {
        count += 1;
    }
    let plays = match gif.repeat() {
        gif::Repeat::Infinite => None,
        // It says how often to go round again after the first time.
        gif::Repeat::Finite(again) => NonZeroU32::new(u32::from(again) + 1),
    };
    Some((count, plays))
}

/// The longest side for a clip of `count` frames: the largest, no larger than `size`, at which
/// all of them fit, and no smaller than [`LEAST_SIDE`].
fn side_for(real: (u32, u32), size: u32, count: usize) -> u32 {
    let fits = |side| {
        let (width, height) = fit_within(real, side);
        frames_within(width, height, FRAME_BYTES) >= count
    };
    let mut high = size.min(real.0.max(real.1));
    let mut low = LEAST_SIDE.min(high);
    while low < high {
        let middle = low + (high - low).div_ceil(2);
        if fits(middle) {
            low = middle;
        } else {
            high = middle - 1;
        }
    }
    low
}

fn read_frames<'a>(mut decoder: impl ImageDecoder + AnimationDecoder<'a>, size: u32, count: usize, plays: Option<NonZeroU32>, wanted: &dyn Fn() -> bool) -> Option<Clip> {
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) * 4 > MOST_CANVAS_BYTES {
        return None;
    }
    let orientation = decoder.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let side = side_for((width, height), size, count.min(MOST_FRAMES));
    let mut clip = Clip { frames: Vec::new(), delays: Vec::new(), plays };
    let mut most = MOST_FRAMES;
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
        let (width, height) = fit_within((picture.width(), picture.height()), side);
        if (width, height) != (picture.width(), picture.height()) {
            picture = picture.thumbnail_exact(width, height);
        }
        if clip.frames.is_empty() {
            most = frames_within(width, height, FRAME_BYTES).min(MOST_FRAMES);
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

/// The frame showing `elapsed` after the start, looping `plays` times or for ever, and how long
/// until the next one. `(0, Duration::MAX)` where nothing ever changes, and the last frame with
/// `Duration::MAX` once it has played all its times.
pub fn frame_at(delays: &[Duration], plays: Option<NonZeroU32>, elapsed: Duration) -> (usize, Duration) {
    let total: u128 = delays.iter().map(Duration::as_nanos).sum();
    if delays.len() < 2 || total == 0 {
        return (0, Duration::MAX);
    }
    if plays.is_some_and(|plays| elapsed.as_nanos() >= total.saturating_mul(u128::from(plays.get()))) {
        return (delays.len() - 1, Duration::MAX);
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

/// How long a clip takes to play all its times, if it ever stops.
pub fn run_length(delays: &[Duration], plays: Option<NonZeroU32>) -> Option<Duration> {
    let once = delays.iter().fold(Duration::ZERO, |sum, delay| sum.saturating_add(*delay));
    plays.map(|plays| once.saturating_mul(plays.get()))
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

    /// A click: pauses or resumes, and starts a clip that has played out over again.
    pub fn click(&mut self, now: f64, length: Option<Duration>) {
        if length.is_some_and(|length| self.elapsed(now) >= length) {
            *self = Playback { started: Some(now), paused: None };
        } else {
            self.toggle(now);
        }
    }

    pub fn paused(&self) -> bool {
        self.paused.is_some()
    }
}

/// Where the clip on the tile under the pointer had got to: carried on only if the pointer was
/// on that tile the frame before, so it plays from the start each time the pointer arrives.
pub fn resumed(previous: Option<(egui::Id, u64, Playback)>, tile: egui::Id, frame: u64) -> Playback {
    previous.filter(|&(was, last, _)| was == tile && frame <= last + 1).map_or_else(Playback::default, |(_, _, playback)| playback)
}

/// Which frame to draw now. Another draw is asked for only if the clip is on screen and playing
/// in a window that has focus, so an idle window stays idle.
pub fn showing(ctx: &egui::Context, playback: &mut Playback, delays: &[Duration], plays: Option<NonZeroU32>, visible: bool) -> usize {
    let (now, focused, frame) = ctx.input(|i| (i.time, i.focused, i.predicted_dt));
    let (at, until_next) = frame_at(delays, plays, playback.elapsed(now));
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
    use std::num::NonZeroU32;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    /// A GIF of `count` frames, each a different shade, each shown for `delay_ms`.
    pub(crate) fn write_gif(path: &Path, count: u8, delay_ms: u32) -> PathBuf {
        write_sized_gif(path, 8, 4, u32::from(count), delay_ms)
    }

    pub(crate) fn write_sized_gif(path: &Path, width: u32, height: u32, count: u32, delay_ms: u32) -> PathBuf {
        write_looping_gif(path, (width, height), count, delay_ms, None)
    }

    /// As [`write_sized_gif`], saying how often to repeat. With `None` the file says nothing.
    fn write_looping_gif(path: &Path, (width, height): (u32, u32), count: u32, delay_ms: u32, repeat: Option<image::codecs::gif::Repeat>) -> PathBuf {
        let mut gif = image::codecs::gif::GifEncoder::new_with_speed(std::fs::File::create(path).unwrap(), 30);
        if let Some(repeat) = repeat {
            gif.set_repeat(repeat).unwrap();
        }
        for at in 0..count {
            let picture = image::RgbaImage::from_pixel(width, height, image::Rgba([(at % 6 * 40) as u8, 90, 200, 255]));
            gif.encode_frame(image::Frame::from_parts(picture, 0, 0, image::Delay::from_numer_denom_ms(delay_ms, 1))).unwrap();
        }
        path.to_path_buf()
    }

    /// An animated WebP, put together by hand as the `image` crate only writes still ones.
    fn write_webp(path: &Path, count: u8, delay_ms: u32) -> PathBuf {
        write_looping_webp(path, (8, 4), count, delay_ms, 0)
    }

    /// `loops` is how many times it plays, and 0 is for ever.
    fn write_looping_webp(path: &Path, (width, height): (u32, u32), count: u8, delay_ms: u32, loops: u16) -> PathBuf {
        fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
            out.extend_from_slice(kind);
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(data);
            out.resize(out.len() + data.len() % 2, 0);
        }
        let size = |out: &mut Vec<u8>| {
            out.extend_from_slice(&(width - 1).to_le_bytes()[..3]);
            out.extend_from_slice(&(height - 1).to_le_bytes()[..3]);
        };
        let mut body = b"WEBP".to_vec();
        let mut head = vec![0b10, 0, 0, 0]; // animated
        size(&mut head);
        chunk(&mut body, b"VP8X", &head);
        let [low, high] = loops.to_le_bytes();
        chunk(&mut body, b"ANIM", &[0, 0, 0, 0, low, high]);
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
        assert_eq!(frame_at(&delays, None, Duration::ZERO), (0, ms(100)));
        assert_eq!(frame_at(&delays, None, ms(120)), (1, ms(30)));
        assert_eq!(frame_at(&delays, None, ms(250)).0, 0);
        assert_eq!(frame_at(&[], None, Duration::from_secs(9)), (0, Duration::MAX));
        assert_eq!(frame_at(&[ms(10)], None, Duration::from_secs(9)), (0, Duration::MAX));
        assert_eq!(frame_at(&[Duration::ZERO; 3], None, Duration::from_secs(9)), (0, Duration::MAX));
    }

    fn times(n: u32) -> Option<NonZeroU32> {
        NonZeroU32::new(n)
    }

    #[test]
    fn a_clip_that_plays_a_set_number_of_times_stops_on_its_last_frame() {
        let delays = [ms(100), ms(50), ms(100)];
        // Still going round before the last time through.
        assert_eq!(frame_at(&delays, times(2), ms(249)), (2, ms(1)));
        assert_eq!(frame_at(&delays, times(2), ms(250)), (0, ms(100)));
        assert_eq!(frame_at(&delays, times(2), ms(499)), (2, ms(1)));
        for after in [ms(500), ms(501), ms(750), Duration::from_secs(9000)] {
            assert_eq!(frame_at(&delays, times(2), after), (2, Duration::MAX), "{after:?}");
        }
        assert_eq!(frame_at(&delays, times(1), ms(250)), (2, Duration::MAX));
        assert_eq!(frame_at(&delays, times(u32::MAX), ms(250)), (0, ms(100)));
    }

    #[test]
    fn the_file_says_how_many_times_it_plays() {
        use image::codecs::gif::Repeat;
        let dir = sandbox("clip-loops");
        let gif = |repeat| load(&write_looping_gif(&dir.join("l.gif"), (8, 4), 2, 50, repeat), 192).unwrap().plays;
        // A GIF that says nothing plays once, and one that says to repeat does so that often
        // after the first time, as browsers do.
        assert_eq!(gif(None), times(1));
        assert_eq!(gif(Some(Repeat::Finite(1))), times(2));
        assert_eq!(gif(Some(Repeat::Finite(4))), times(5));
        assert_eq!(gif(Some(Repeat::Infinite)), None);
        // A WebP says how many times in all.
        let webp = |loops| load(&write_looping_webp(&dir.join("l.webp"), (8, 4), 2, 50, loops), 192).unwrap().plays;
        assert_eq!((webp(0), webp(1), webp(3)), (None, times(1), times(3)));
    }

    #[test]
    fn a_click_on_a_finished_clip_plays_it_again() {
        let length = Some(ms(500));
        let mut playback = Playback::default();
        playback.elapsed(10.0);
        // Part way through, a click pauses, and the next lets it carry on.
        playback.click(10.25, length);
        assert!(playback.paused());
        playback.click(20.0, length);
        assert_eq!(playback.elapsed(20.125), ms(375));
        // Past the end it starts over.
        playback.click(30.0, length);
        assert!(!playback.paused());
        assert_eq!(playback.elapsed(30.0), Duration::ZERO);
        // One that goes on for ever only ever pauses.
        playback.click(99.0, None);
        assert!(playback.paused());
    }

    #[test]
    fn a_tile_plays_from_the_start_each_time_the_pointer_arrives() {
        let (tile, other) = (egui::Id::unique("a"), egui::Id::unique("b"));
        let mut playback = Playback::default();
        playback.elapsed(1.0);
        let over = Some((tile, 7, playback));
        // Still there on the next frame, or drawn twice in one.
        for frame in [7, 8] {
            assert_eq!(resumed(over, tile, frame).elapsed(3.0), Duration::from_secs(2));
        }
        // Back after being elsewhere, or on another tile.
        assert_eq!(resumed(over, tile, 9).elapsed(3.0), Duration::ZERO);
        assert_eq!(resumed(over, other, 8).elapsed(3.0), Duration::ZERO);
        assert_eq!(resumed(None, tile, 8).elapsed(3.0), Duration::ZERO);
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

    fn bytes(clip: &Clip) -> usize {
        clip.frames.iter().map(|frame| frame.pixels.len() * 4).sum()
    }

    #[test]
    fn a_clip_that_fits_is_not_made_smaller() {
        let dir = sandbox("clip-fits");
        let path = write_sized_gif(&dir.join("w.gif"), 400, 200, 2, 50);
        assert_eq!(load(&path, 1400).unwrap().frames[1].size, [400, 200]);
        assert_eq!(load(&path, 192).unwrap().frames[1].size, [192, 96]);
    }

    #[test]
    fn many_frames_are_made_smaller_so_that_all_of_them_fit() {
        let dir = sandbox("clip-shrunk");
        // Whole, 40 frames would take 160 MB.
        let gif = write_sized_gif(&dir.join("b.gif"), 1000, 1000, 40, 50);
        let webp = write_looping_webp(&dir.join("b.webp"), (1000, 1000), 40, 50, 0);
        for path in [gif, webp] {
            let clip = load(&path, 1400).unwrap();
            assert_eq!((clip.frames.len(), clip.delays.len()), (40, 40));
            let [width, height] = clip.frames[0].size;
            assert!(width == height && clip.frames.iter().all(|frame| frame.size == [width, height]));
            assert!(bytes(&clip) <= FRAME_BYTES);
            // And no smaller than they have to be.
            assert!((width + 1) * (width + 1) * 4 * 40 > FRAME_BYTES, "{width}");
        }
    }

    #[test]
    fn frames_are_not_made_smaller_than_240_pixels_and_then_the_clip_is_cut_short() {
        let dir = sandbox("clip-floor");
        // At 240 pixels square 291 frames fit.
        let path = write_sized_gif(&dir.join("f.gif"), 300, 300, 300, 50);
        let clip = load(&path, 1400).unwrap();
        assert_eq!((clip.frames[0].size, clip.frames.len()), ([240, 240], 291));
        assert!(bytes(&clip) <= FRAME_BYTES);
        // A size asked for that's under the floor is kept to.
        let tile = load(&path, 192).unwrap();
        assert_eq!((tile.frames[0].size, tile.frames.len()), ([192, 192], 300));
    }

    #[test]
    fn no_clip_has_more_than_600_frames() {
        let dir = sandbox("clip-long");
        let clip = load(&write_sized_gif(&dir.join("l.gif"), 8, 4, 610, 50), 1400).unwrap();
        assert_eq!((clip.frames.len(), clip.delays.len()), (600, 600));
    }

    #[test]
    fn a_file_cut_short_plays_as_far_as_it_reads_and_what_is_no_picture_does_not() {
        let dir = sandbox("clip-bad");
        let words = dir.join("words.gif");
        std::fs::write(&words, "just words").unwrap();
        assert!(load(&words, 192).is_none() && load(&dir.join("gone.gif"), 192).is_none() && load(&dir, 192).is_none());
        let whole = std::fs::read(write_gif(&dir.join("m.gif"), 3, 50)).unwrap();
        let cut = dir.join("cut.gif");
        for length in [6, 20] {
            std::fs::write(&cut, &whole[..length]).unwrap();
            assert!(load(&cut, 192).is_none(), "{length}");
        }
        // The end of the last frame is missing.
        std::fs::write(&cut, &whole[..whole.len() - 8]).unwrap();
        assert_eq!(load(&cut, 192).unwrap().frames.len(), 2);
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
    fn next_draw(focused: bool, paused: bool, visible: bool, plays: Option<NonZeroU32>, start: f64) -> Duration {
        let ctx = egui::Context::default();
        let mut playback = Playback::default();
        let delays = [ms(500), ms(500)];
        let mut repaint = Duration::ZERO;
        // The first frames of a new window are drawn again whatever they hold.
        for pass in 0..4 {
            let input = egui::RawInput { focused, time: Some(start + f64::from(pass) * 0.01), ..Default::default() };
            let mut output = ctx.run_ui(input, |ui| {
                playback.elapsed(0.0);
                if paused && !playback.paused() {
                    playback.toggle(0.0);
                }
                assert_eq!(showing(ui.ctx(), &mut playback, &delays, plays, visible), usize::from(start > 1.0));
            });
            // Nothing is drawn here, so the pictures to draw with are let go.
            output.textures_delta.clear();
            repaint = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        }
        repaint
    }

    #[test]
    fn another_frame_is_asked_for_only_while_playing_in_a_focused_window() {
        let playing = next_draw(true, false, true, None, 0.0);
        assert!(playing > ms(300) && playing <= ms(500), "{playing:?}");
        for idle in [next_draw(false, false, true, None, 0.0), next_draw(true, true, true, None, 0.0), next_draw(true, false, false, None, 0.0)] {
            assert_eq!(idle, Duration::MAX);
        }
        // Nor once a clip has played all its times.
        assert_eq!(next_draw(true, false, true, times(1), 5.0), Duration::MAX);
    }
}
