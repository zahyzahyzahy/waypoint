//! Figures for the Show timings overlay: how long frames take, how long thumbnails take to decode
//! and hand over, and how long a folder of them, a sharp picture and a batch resize take. Nothing
//! is measured while the overlay is off.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// How far back the frame figures look.
const WINDOW: Duration = Duration::from_secs(2);

#[cfg(not(test))]
static ON: AtomicBool = AtomicBool::new(false);
// In tests each thread has its own switch. Many tests list folders, and with one switch for the
// process they would change the figures of whichever test had turned it on.
#[cfg(test)]
thread_local! {
    static ON: AtomicBool = const { AtomicBool::new(false) };
}
/// Microseconds; 0 means nothing has been timed since the overlay was turned on.
static DECODE: AtomicU64 = AtomicU64::new(0);
static HANDOVER: AtomicU64 = AtomicU64::new(0);

/// When the folder being timed was listed, in microseconds after [`EPOCH`]; 0 means none has been.
static FOLDER_START: AtomicU64 = AtomicU64::new(0);
static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
static SHOWN: AtomicU32 = AtomicU32::new(0);
static FROM_STORE: AtomicU32 = AtomicU32::new(0);
/// Microseconds.
static UNTIL_LAST: AtomicU64 = AtomicU64::new(0);
static DECODE_SUM: AtomicU64 = AtomicU64::new(0);
/// Microseconds; 0 means not timed yet.
static SHARP: AtomicU64 = AtomicU64::new(0);
static RESIZE: AtomicU64 = AtomicU64::new(0);
static RESIZED: AtomicU32 = AtomicU32::new(0);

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
    #[cfg(not(test))]
    return ON.load(Ordering::Relaxed);
    #[cfg(test)]
    return ON.with(|on| on.load(Ordering::Relaxed));
}

/// Shows or hides the overlay. Hiding it forgets the times.
pub fn set_on(on: bool) {
    #[cfg(not(test))]
    ON.store(on, Ordering::Relaxed);
    #[cfg(test)]
    ON.with(|switch| switch.store(on, Ordering::Relaxed));
    if !on {
        for slot in [&DECODE, &HANDOVER, &FOLDER_START, &UNTIL_LAST, &DECODE_SUM, &SHARP, &RESIZE] {
            slot.store(0, Ordering::Relaxed);
        }
        for count in [&SHOWN, &FROM_STORE, &RESIZED] {
            count.store(0, Ordering::Relaxed);
        }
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
    if on() {
        DECODE_SUM.fetch_add(took.as_micros() as u64, Ordering::Relaxed);
    }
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

/// What the overlay shows about the thumbnails of the folder last listed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FolderTotals {
    pub shown: u32,
    /// From the folder being listed to the last thumbnail so far.
    pub until_last: Duration,
    /// Every thread's decoding added up, so it can be more than the time that passed.
    pub decode_sum: Duration,
    /// How many came from the thumbnails kept between runs.
    pub from_store: u32,
}

/// Microseconds since the first folder was timed, never 0.
fn stamp() -> u64 {
    (EPOCH.get_or_init(Instant::now).elapsed().as_micros() as u64).max(1)
}

/// A pane listed a new folder: its thumbnails are counted from now.
pub fn note_folder_start() {
    if !on() {
        return;
    }
    for count in [&SHOWN, &FROM_STORE] {
        count.store(0, Ordering::Relaxed);
    }
    for slot in [&UNTIL_LAST, &DECODE_SUM] {
        slot.store(0, Ordering::Relaxed);
    }
    FOLDER_START.store(stamp(), Ordering::Relaxed);
}

/// A thumbnail was finished and can be drawn.
pub fn note_thumbnail_shown() {
    let start = FOLDER_START.load(Ordering::Relaxed);
    if on() && start != 0 {
        SHOWN.fetch_add(1, Ordering::Relaxed);
        UNTIL_LAST.store(stamp().saturating_sub(start), Ordering::Relaxed);
    }
}

/// A thumbnail came from those kept between runs.
pub fn note_from_store() {
    if on() {
        FROM_STORE.fetch_add(1, Ordering::Relaxed);
    }
}

/// Nothing until a folder has been listed with the overlay on.
pub fn folder_totals() -> Option<FolderTotals> {
    (FOLDER_START.load(Ordering::Relaxed) != 0).then(|| FolderTotals {
        shown: SHOWN.load(Ordering::Relaxed),
        until_last: Duration::from_micros(UNTIL_LAST.load(Ordering::Relaxed)),
        decode_sum: Duration::from_micros(DECODE_SUM.load(Ordering::Relaxed)),
        from_store: FROM_STORE.load(Ordering::Relaxed),
    })
}

/// How long a zoomed picture took to become sharp.
pub fn note_sharp(took: Duration) {
    note(&SHARP, took);
}

pub fn last_sharp() -> Option<Duration> {
    last(&SHARP)
}

/// How long a batch resize took, and how many copies it made.
pub fn note_resize(took: Duration, pictures: u32) {
    if on() {
        RESIZED.store(pictures, Ordering::Relaxed);
        note(&RESIZE, took);
    }
}

pub fn last_resize() -> Option<(Duration, u32)> {
    last(&RESIZE).map(|took| (took, RESIZED.load(Ordering::Relaxed)))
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
#[allow(clippy::too_many_arguments)]
pub(crate) fn timing_lines(
    renderer: &str,
    frames: Option<&FrameSummary>,
    waiting: usize,
    decode: Option<Duration>,
    handover: Option<Duration>,
    folder: Option<&FolderTotals>,
    sharp: Option<Duration>,
    resize: Option<(Duration, u32)>,
) -> Vec<String> {
    let counted = |count: u32, what: &str| format!("{count} {what}{}", if count == 1 { "" } else { "s" });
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
        match folder.filter(|folder| folder.shown > 0) {
            Some(f) => format!("Folder: {} in {:.2} s (decoding {:.1} s summed, {} kept)", counted(f.shown, "thumbnail"), f.until_last.as_secs_f64(), f.decode_sum.as_secs_f64(), f.from_store),
            None => "Folder: –".to_owned(),
        },
        format!("Sharp picture: {}", sharp.map_or_else(|| "–".to_owned(), |took| format!("{} ms", took.as_millis()))),
        match resize {
            Some((took, pictures)) => format!("Resize: {} in {:.1} s", counted(pictures, "picture"), took.as_secs_f64()),
            None => "Resize: –".to_owned(),
        },
    ]
}

/// Held by a test that reads the recorded figures, or turns timing off, which clears them: there's
/// one set for all the tests, though each has its own switch.
#[cfg(test)]
pub fn test_figures() -> std::sync::MutexGuard<'static, ()> {
    static FIGURES: std::sync::Mutex<()> = std::sync::Mutex::new(());
    FIGURES.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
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

    /// Everything that turns the switch on is in this one test, as the figures behind it are shared
    /// and turning it off clears them.
    #[test]
    fn times_and_folder_totals_are_kept_only_while_on() {
        let _figures = test_figures();
        set_on(false);
        note_folder_start();
        note_decode(Duration::from_millis(7));
        note_thumbnail_shown();
        note_from_store();
        note_sharp(Duration::from_millis(310));
        note_resize(Duration::from_secs(12), 100);
        assert_eq!(last_decode(), None);
        assert!(folder_totals().is_none());
        assert_eq!((last_sharp(), last_resize()), (None, None));

        set_on(true);
        // No folder has been listed since the overlay came on.
        note_thumbnail_shown();
        assert!(folder_totals().is_none());
        note_folder_start();
        note_decode(Duration::from_millis(5));
        note_decode(Duration::from_millis(7));
        std::thread::sleep(Duration::from_millis(2));
        note_thumbnail_shown();
        note_thumbnail_shown();
        note_from_store();
        // Tests on other threads list folders while this one runs; they mustn't touch its figures.
        std::thread::spawn(note_folder_start).join().unwrap();
        note_sharp(Duration::from_millis(310));
        note_resize(Duration::from_secs(12), 100);
        assert_eq!(last_decode(), Some(Duration::from_millis(7)));
        let totals = folder_totals().unwrap();
        assert_eq!((totals.shown, totals.from_store), (2, 1));
        assert_eq!(totals.decode_sum, Duration::from_millis(12));
        assert!(totals.until_last >= Duration::from_millis(2));
        assert_eq!(last_sharp(), Some(Duration::from_millis(310)));
        assert_eq!(last_resize(), Some((Duration::from_secs(12), 100)));

        note_folder_start();
        let totals = folder_totals().unwrap();
        assert_eq!((totals.shown, totals.from_store, totals.decode_sum, totals.until_last), (0, 0, Duration::ZERO, Duration::ZERO));

        set_on(false);
        assert_eq!(last_decode(), None);
        assert!(folder_totals().is_none());
        assert_eq!((last_sharp(), last_resize()), (None, None));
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
        let lines = timing_lines("Metal", None, 0, None, None, None, None, None);
        assert_eq!(lines, [
            "Drawing: Metal",
            "Frame: – ms (average –, worst –)",
            "Frames in the last second: –",
            "Thumbnails waiting: 0",
            "Last thumbnail: decode –, hand-over –",
            "Folder: –",
            "Sharp picture: –",
            "Resize: –",
        ]);
    }

    #[test]
    fn lines_show_figures_to_one_decimal() {
        let summary = FrameSummary { latest_ms: 6.0, average_ms: 6.67, worst_ms: 10.0, last_second: 2 };
        let totals = FolderTotals { shown: 412, until_last: Duration::from_millis(1840), decode_sum: Duration::from_millis(9200), from_store: 0 };
        let lines = timing_lines("OpenGL (fallback)", Some(&summary), 12, Some(Duration::from_micros(7300)), Some(Duration::from_micros(400)), Some(&totals), Some(Duration::from_millis(310)), Some((Duration::from_millis(12_400), 100)));
        assert_eq!(lines, [
            "Drawing: OpenGL (fallback)",
            "Frame: 6.0 ms (average 6.7, worst 10.0)",
            "Frames in the last second: 2",
            "Thumbnails waiting: 12",
            "Last thumbnail: decode 7.3 ms, hand-over 0.4 ms",
            "Folder: 412 thumbnails in 1.84 s (decoding 9.2 s summed, 0 kept)",
            "Sharp picture: 310 ms",
            "Resize: 100 pictures in 12.4 s",
        ]);
    }

    #[test]
    fn one_picture_is_not_called_pictures_and_an_empty_folder_shows_a_dash() {
        let one = FolderTotals { shown: 1, until_last: Duration::from_millis(40), decode_sum: Duration::from_millis(30), from_store: 1 };
        let lines = timing_lines("Metal", None, 0, None, None, Some(&one), None, Some((Duration::from_millis(900), 1)));
        assert!(lines.contains(&"Folder: 1 thumbnail in 0.04 s (decoding 0.0 s summed, 1 kept)".to_owned()), "{lines:?}");
        assert!(lines.contains(&"Resize: 1 picture in 0.9 s".to_owned()), "{lines:?}");
        let none = FolderTotals { shown: 0, ..one };
        let lines = timing_lines("Metal", None, 0, None, None, Some(&none), None, None);
        assert!(lines.contains(&"Folder: –".to_owned()), "{lines:?}");
    }
}
