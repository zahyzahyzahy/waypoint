//! Figures for the Show timings overlay: how long frames take, and how long thumbnails take to
//! decode and hand over. Nothing is measured while the overlay is off.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// How far back the frame figures look.
const WINDOW: Duration = Duration::from_secs(2);

static ON: AtomicBool = AtomicBool::new(false);
/// Microseconds; 0 means nothing has been timed since the overlay was turned on.
static DECODE: AtomicU64 = AtomicU64::new(0);
static HANDOVER: AtomicU64 = AtomicU64::new(0);

static LAUNCHED: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

/// Notes when Waypoint started. Called first thing; later calls change nothing.
pub fn mark_launch() {
    let _ = LAUNCHED.set(Instant::now());
}

/// How long Waypoint has been running, once [`mark_launch`] has been called.
pub fn since_launch() -> Option<Duration> {
    LAUNCHED.get().map(Instant::elapsed)
}

/// Whether the overlay is showing. Read by the thumbnail threads, which time nothing otherwise.
pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// Shows or hides the overlay. Hiding it forgets the thumbnail times.
pub fn set_on(on: bool) {
    ON.store(on, Ordering::Relaxed);
    if !on {
        DECODE.store(0, Ordering::Relaxed);
        HANDOVER.store(0, Ordering::Relaxed);
    }
}

fn note(slot: &AtomicU64, took: Duration) {
    if on() {
        slot.store((took.as_micros() as u64).max(1), Ordering::Relaxed);
    }
}

fn last(slot: &AtomicU64) -> Option<Duration> {
    match slot.load(Ordering::Relaxed) {
        0 => None,
        micros => Some(Duration::from_micros(micros)),
    }
}

/// How long a thumbnail took to read and decode, on its background thread.
pub fn note_decode(took: Duration) {
    note(&DECODE, took);
}

/// How long a finished thumbnail took to hand to the renderer. The copy to the graphics card
/// happens inside the renderer afterwards, where it can't be timed for one picture.
pub fn note_handover(took: Duration) {
    note(&HANDOVER, took);
}

pub fn last_decode() -> Option<Duration> {
    last(&DECODE)
}

pub fn last_handover() -> Option<Duration> {
    last(&HANDOVER)
}

/// The frames of the last two seconds: when each was drawn and how long it took to build.
pub struct Frames {
    recent: VecDeque<(Instant, f32)>,
}

/// What the overlay shows about frames, in milliseconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameSummary {
    pub latest_ms: f32,
    pub average_ms: f32,
    pub worst_ms: f32,
    /// How many frames were drawn in the last second.
    pub last_second: u32,
}

impl Frames {
    pub fn new() -> Frames {
        Frames { recent: VecDeque::new() }
    }

    /// Adds a frame drawn at `at` that took `seconds` to build.
    pub fn push(&mut self, at: Instant, seconds: f32) {
        while self.recent.front().is_some_and(|(then, _)| at.duration_since(*then) > WINDOW) {
            self.recent.pop_front();
        }
        self.recent.push_back((at, seconds));
    }

    /// The figures for the two seconds before `now`, or nothing if no frame was drawn in them.
    pub fn summary(&self, now: Instant) -> Option<FrameSummary> {
        let fresh = || self.recent.iter().filter(move |(then, _)| now.saturating_duration_since(*then) <= WINDOW);
        let count = fresh().count();
        let (_, latest) = fresh().next_back()?;
        let total: f32 = fresh().map(|(_, seconds)| seconds).sum();
        let worst = fresh().map(|(_, seconds)| *seconds).fold(0.0, f32::max);
        let last_second = fresh().filter(|(then, _)| now.saturating_duration_since(*then) <= Duration::from_secs(1)).count();
        Some(FrameSummary {
            latest_ms: latest * 1000.0,
            average_ms: total / count as f32 * 1000.0,
            worst_ms: worst * 1000.0,
            last_second: last_second as u32,
        })
    }
}

/// What the overlay says, a line at a time. A dash stands for anything not known yet.
pub(crate) fn timing_lines(
    renderer: &str,
    frames: Option<&FrameSummary>,
    waiting: usize,
    decode: Option<Duration>,
    handover: Option<Duration>,
) -> Vec<String> {
    let ms = |took: Option<Duration>| took.map_or_else(|| "–".to_owned(), |took| format!("{:.1} ms", took.as_secs_f64() * 1000.0));
    let (frame, last_second) = match frames {
        Some(f) => (format!("Frame: {:.1} ms (average {:.1}, worst {:.1})", f.latest_ms, f.average_ms, f.worst_ms), f.last_second.to_string()),
        None => ("Frame: – ms (average –, worst –)".to_owned(), "–".to_owned()),
    };
    vec![
        format!("Drawing: {renderer}"),
        frame,
        format!("Frames in the last second: {last_second}"),
        format!("Thumbnails waiting: {waiting}"),
        format!("Last thumbnail: decode {}, hand-over {}", ms(decode), ms(handover)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_recorded_gives_no_summary() {
        assert!(Frames::new().summary(Instant::now()).is_none());
    }

    #[test]
    fn summarises_the_last_two_seconds() {
        let start = Instant::now();
        let mut frames = Frames::new();
        frames.push(start, 0.050); // too old by the time we ask
        frames.push(start + Duration::from_millis(1500), 0.004);
        frames.push(start + Duration::from_millis(2600), 0.010);
        frames.push(start + Duration::from_millis(3000), 0.006);
        let summary = frames.summary(start + Duration::from_millis(3000)).unwrap();
        assert!((summary.latest_ms - 6.0).abs() < 0.01);
        assert!((summary.worst_ms - 10.0).abs() < 0.01);
        assert!((summary.average_ms - 20.0 / 3.0).abs() < 0.01);
        assert_eq!(summary.last_second, 2);
    }

    #[test]
    fn frames_older_than_two_seconds_give_no_summary() {
        let start = Instant::now();
        let mut frames = Frames::new();
        frames.push(start, 0.004);
        assert!(frames.summary(start + Duration::from_secs(5)).is_none());
    }

    #[test]
    fn thumbnail_times_are_kept_only_while_on() {
        set_on(false);
        note_decode(Duration::from_millis(7));
        assert_eq!(last_decode(), None);
        set_on(true);
        note_decode(Duration::from_millis(7));
        assert_eq!(last_decode(), Some(Duration::from_millis(7)));
        set_on(false);
        assert_eq!(last_decode(), None);
    }

    #[test]
    fn time_since_launch_is_known_once_marked() {
        mark_launch();
        let first = since_launch().expect("marked");
        mark_launch(); // a second mark changes nothing
        assert!(since_launch().expect("marked") >= first);
    }

    #[test]
    fn lines_show_dashes_for_what_is_not_known() {
        let lines = timing_lines("Metal", None, 0, None, None);
        assert_eq!(lines, [
            "Drawing: Metal",
            "Frame: – ms (average –, worst –)",
            "Frames in the last second: –",
            "Thumbnails waiting: 0",
            "Last thumbnail: decode –, hand-over –",
        ]);
    }

    #[test]
    fn lines_show_figures_to_one_decimal() {
        let summary = FrameSummary { latest_ms: 6.0, average_ms: 6.67, worst_ms: 10.0, last_second: 2 };
        let lines = timing_lines("OpenGL (fallback)", Some(&summary), 12, Some(Duration::from_micros(7300)), Some(Duration::from_micros(400)));
        assert_eq!(lines, [
            "Drawing: OpenGL (fallback)",
            "Frame: 6.0 ms (average 6.7, worst 10.0)",
            "Frames in the last second: 2",
            "Thumbnails waiting: 12",
            "Last thumbnail: decode 7.3 ms, hand-over 0.4 ms",
        ]);
    }
}
