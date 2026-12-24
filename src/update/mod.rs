//! Finds out whether a newer Waypoint is out, by asking GitHub for the newest release once each
//! time the app starts, and puts it in when asked to. A click on the note in the status bar
//! fetches the new version, checks it and leaves it ready beside this one; a second click moves
//! this one aside, puts the new one in its place, starts it and closes. Nothing is fetched and
//! nothing restarts without a click.
//!
//! The new version is started with `--updated-from` and where the old one was moved to. It says
//! it's running (`handover.rs`), waits for the old one to close, so it finds the last session
//! saved, and removes the old copy once its window is up. Later versions have to keep to this, as
//! it's an older one that starts them.

mod fetch;
mod handover;
mod place;
mod release;
mod stage;
mod swap;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use eframe::egui;

use crate::github::Release;
pub use place::program;
pub use stage::Note;
use stage::{Click, Stage};

/// Where releases are published.
const REPO: &str = "zahyzahyzahy/waypoint";
/// The page a newer version is downloaded from by hand. Always this address, never one GitHub sent back.
const DOWNLOADS: &str = "https://github.com/zahyzahyzahy/waypoint/releases/latest";
/// What the new version is started with, before the path of the old one.
pub const FROM_ARGUMENT: &str = "--updated-from";
/// How long the new version has to say it's running. A virus scanner may read all of it first.
const START_LIMIT: Duration = Duration::from_secs(30);
/// How long the new version waits for the old one to close before opening its window anyway.
const CLOSE_LIMIT: Duration = Duration::from_secs(60);

static ASKED: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);
static STATE: Mutex<State> = Mutex::new(State { stage: Stage::Nothing, release: None, swapping: None });

struct State {
    stage: Stage,
    release: Option<Release>,
    /// The swap under way, so closing the window waits for it.
    swapping: Option<JoinHandle<()>>,
}

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

fn set_stage(stage: Stage, ctx: &egui::Context) {
    state().stage = stage;
    ctx.request_repaint();
}

/// A version's numbers, from `v0.2.0` or `0.2.0`. Nothing if it isn't just numbers and dots.
fn numbers(version: &str) -> Option<Vec<u64>> {
    let version = version.trim().trim_start_matches(['v', 'V']);
    let parts: Option<Vec<u64>> = version.split('.').map(|part| part.parse().ok()).collect();
    parts.filter(|parts| !parts.is_empty() && parts.len() <= 4)
}

/// Whether `latest` comes after `current`. Anything that can't be read counts as not newer.
fn is_newer(latest: &str, current: &str) -> bool {
    match (numbers(latest), numbers(current)) {
        (Some(mut latest), Some(mut current)) => {
            let length = latest.len().max(current.len());
            latest.resize(length, 0);
            current.resize(length, 0);
            latest > current
        }
        _ => false,
    }
}

/// A version as it's shown: `0.4.0`, not `v0.4.0`.
fn shown(release: &Release) -> String {
    release.tag.trim_start_matches(['v', 'V']).to_owned()
}

/// Development builds can be given a file to read instead of asking GitHub, with an answer like
/// GitHub's in it. The downloads are then taken from the folder it's in.
#[cfg(debug_assertions)]
fn stand_in() -> Option<PathBuf> {
    std::env::var_os("WAYPOINT_TEST_RELEASE").map(PathBuf::from)
}

fn latest() -> Result<Option<Release>, String> {
    #[cfg(debug_assertions)]
    if let Some(file) = stand_in() {
        return crate::github::read_release(&std::fs::read_to_string(file).map_err(|error| error.to_string())?);
    }
    crate::github::latest_release(REPO)
}

/// What every download's address has to start with.
fn from() -> String {
    #[cfg(debug_assertions)]
    if let Some(folder) = stand_in().as_deref().and_then(Path::parent) {
        return format!("file:///{}/", folder.to_string_lossy().replace('\\', "/").trim_matches('/'));
    }
    release::FROM.to_owned()
}

/// What this Waypoint would be replaced at, if it can be.
fn installed() -> Option<PathBuf> {
    release::file_for(std::env::consts::OS, std::env::consts::ARCH)?;
    crate::instances::id()?;
    place::replaceable(program()?, cfg!(target_os = "macos"), &place::can_write)
}

/// Where each running Waypoint's downloads are kept, in a folder named by its id.
fn downloads() -> PathBuf {
    crate::own::cache().unwrap_or_else(|| std::env::temp_dir().join("Waypoint")).join("update")
}

/// Asks once, in the background. Calling it again does nothing.
pub fn check(ctx: &egui::Context) {
    if ASKED.swap(true, Ordering::Relaxed) {
        return;
    }
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let Ok(Some(release)) = latest() else { return };
        if is_newer(&release.tag, env!("CARGO_PKG_VERSION")) {
            let found = Stage::Found { version: shown(&release), here: installed().is_some() };
            state().release = Some(release);
            set_stage(found, &ctx);
        }
    });
}

/// What the status bar says, if anything. `busy` is while a copy, move or transfer is under way.
pub fn note(busy: bool) -> Option<Note> {
    state().stage.note(busy)
}

/// Does what a click on the note asks for.
pub fn click(busy: bool, ctx: &egui::Context) {
    let click = state().stage.click(busy);
    match click {
        Click::Nothing => {}
        Click::OpenPage => {
            let _ = open::that(DOWNLOADS);
        }
        Click::Fetch => start_fetching(false, ctx),
        Click::Retry => start_fetching(true, ctx),
        Click::Stop => stop(),
        Click::Restart => restart(ctx),
    }
}

/// Stops a download, if there is one.
pub fn stop() {
    STOP.store(true, Ordering::Relaxed);
}

/// Fetches the new version and makes it ready, in the background. `again` asks GitHub afresh, as
/// what it said before may be why the last try failed.
fn start_fetching(again: bool, ctx: &egui::Context) {
    let mut state = state();
    let Some(mut release) = state.release.clone() else { return };
    STOP.store(false, Ordering::Relaxed);
    state.stage = Stage::Fetching { version: shown(&release), percent: 0 };
    drop(state);
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let outcome = (|| {
            if again {
                release = latest()?.filter(|release| is_newer(&release.tag, env!("CARGO_PKG_VERSION"))).ok_or("GitHub lists no newer version now.")?;
                crate::update::state().release = Some(release.clone());
            }
            get_ready(&release, &ctx)
        })();
        let version = shown(&release);
        set_stage(
            match outcome {
                Ok(()) => Stage::Ready { version },
                Err(why) if why == crate::fsops::STOPPED => Stage::Found { version, here: true },
                Err(why) => Stage::Failed { version, why },
            },
            &ctx,
        );
    });
}

fn get_ready(release: &Release, ctx: &egui::Context) -> Result<(), String> {
    let installed = installed().ok_or("This copy can't be replaced where it is any more.")?;
    let id = crate::instances::id().unwrap_or_default();
    let name = release::file_for(std::env::consts::OS, std::env::consts::ARCH).unwrap_or_default();
    let download = release::choose(release, name, &from())?;
    let folder = downloads().join(id);
    let mut last = 0;
    let made = fetch::fetch(&download, &folder, &mut |percent| {
        if percent != last {
            last = percent;
            set_stage(Stage::Fetching { version: download.version.clone(), percent }, ctx);
        }
        !STOP.load(Ordering::Relaxed)
    })
    .and_then(|file| fetch::make_ready(&file, &folder, &place::fresh(&installed, id)));
    place::remove(&folder);
    made
}

/// Swaps the new version in and starts it, in the background.
fn restart(ctx: &egui::Context) {
    let mut state = state();
    let Stage::Ready { version } = state.stage.clone() else { return };
    state.stage = Stage::Restarting { version: version.clone() };
    let ctx = ctx.clone();
    state.swapping = Some(std::thread::spawn(move || {
        let next = match swap_in() {
            Ok(()) => Stage::Reopened { version },
            Err(why) => Stage::Failed { version, why },
        };
        set_stage(next, &ctx);
    }));
}

fn swap_in() -> Result<(), String> {
    let installed = installed().ok_or("This copy can't be replaced where it is any more.")?;
    let id = crate::instances::id().unwrap_or_default();
    let (fresh, aside) = (place::fresh(&installed, id), place::aside(&installed, id));
    let folder = downloads().join(id);
    let swapped = swap::Swap { installed: &installed, fresh: &fresh, aside: &aside }.run(&mut || start(&installed, &aside, &folder));
    if swapped.is_err() {
        place::remove(&fresh);
        place::remove(&folder);
    }
    swapped
}

/// Starts the new version and waits until it says it's running.
fn start(installed: &Path, aside: &Path, folder: &Path) -> Result<(), String> {
    handover::open(folder)?;
    let mut command = if cfg!(target_os = "macos") {
        let mut open = Command::new("/usr/bin/open");
        open.arg("-n").arg(installed).arg("--args");
        open
    } else {
        Command::new(installed)
    };
    let mut started = command
        .arg(FROM_ARGUMENT)
        .arg(aside)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| crate::fsops::describe_error(&error))?;
    // On a Mac what was started is `open`, which ends well as soon as the app is on its way.
    let waited = handover::wait(folder, START_LIMIT, &mut || started.try_wait().is_ok_and(|ended| ended.is_some_and(|how| !(cfg!(target_os = "macos") && how.success()))));
    if waited.is_err() {
        let _ = started.kill();
        let _ = started.wait();
    }
    waited
}

/// Whether the new version is running and only waits for this one to close.
pub fn reopened() -> bool {
    matches!(state().stage, Stage::Reopened { .. })
}

/// Called as Waypoint closes. A swap under way is seen through, never cut off half way, and a new
/// version nobody restarted into is taken away.
pub fn leave() {
    stop();
    let swapping = state().swapping.take();
    if let Some(swapping) = swapping {
        let _ = swapping.join();
    }
    if !matches!(state().stage, Stage::Ready { .. }) {
        return;
    }
    if let (Some(installed), Some(id)) = (installed(), crate::instances::id()) {
        place::remove(&place::fresh(&installed, id));
    }
}

/// Called at the start of a version that was swapped in, before its window opens: says it's
/// running and waits for the old one to close. False if the old one has given up on this one and
/// carries on itself, so this one should end.
pub fn take_over(old: &Path) -> bool {
    let place = program().and_then(|program| place::replaceable(program, cfg!(target_os = "macos"), &|_| true));
    let Some(id) = place.and_then(|installed| place::id_of_aside(&installed, old)) else { return true };
    if !handover::say_started(&downloads().join(&id)) {
        return false;
    }
    let since = Instant::now();
    while crate::instances::is_running(&id) && since.elapsed() < CLOSE_LIMIT {
        std::thread::sleep(Duration::from_millis(50));
    }
    true
}

/// Called for each frame drawn. Once the window has been up for a moment, clears away what earlier
/// updates left: old versions, ones never restarted into, and downloads.
pub fn window_is_up() {
    const FRAME: u32 = 3;
    static FRAMES: AtomicU32 = AtomicU32::new(0);
    if FRAMES.load(Ordering::Relaxed) >= FRAME || FRAMES.fetch_add(1, Ordering::Relaxed) + 1 != FRAME {
        return;
    }
    std::thread::spawn(|| {
        place::clear_downloads(&downloads(), &crate::instances::is_running);
        let Some(installed) = installed() else { return };
        // Tried for a while: Windows holds on to a program for a moment after it has closed.
        const TRIES: u32 = 10;
        for _ in 0..TRIES {
            // Another Waypoint may still be running from an old copy. Windows keeps that one safe
            // by itself; elsewhere old copies wait until this Waypoint is the only one.
            let keep_old = !cfg!(windows) && crate::instances::others_are_running();
            place::clear(&installed, keep_old, &crate::instances::is_running);
            std::thread::sleep(Duration::from_secs(1));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn later_versions_are_newer() {
        assert!(is_newer("v0.2.0", "0.1.0"));
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(is_newer("1.0", "0.9.9"));
        assert!(is_newer("0.2.0.1", "0.2.0"));
    }

    #[test]
    fn the_same_or_older_is_not_newer() {
        assert!(!is_newer("v0.2.0", "0.2.0"));
        assert!(!is_newer("0.1.9", "0.2.0"));
        assert!(!is_newer("0.2", "0.2.0"));
    }

    #[test]
    fn versions_that_cant_be_read_are_never_newer() {
        assert!(!is_newer("nightly", "0.2.0"));
        assert!(!is_newer("v0.3.0-beta", "0.2.0"));
        assert!(!is_newer("", "0.2.0"));
        assert!(!is_newer("9.9.9.9.9", "0.2.0"));
    }
}
