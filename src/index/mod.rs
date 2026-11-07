//! The optional search index: the names of everything in chosen folders and drives, kept in
//! memory and on disk so a search of millions of names is instant.
//!
//! One background thread owns all the changes. It reads the chosen folders at a gentle pace, keeps
//! up with the folder watcher, notices drives coming and going, and saves now and then. Searches
//! run on their own threads and only ever read.

pub mod scan;
pub mod search;
pub mod store;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, RwLock, Weak};
use std::time::{Duration, Instant, SystemTime};

use eframe::egui;
use notify::Watcher;

pub use scan::Config;
pub use search::{ResultSort, RESULT_SORTS};
use store::Index;

use crate::fsops::{self, CancelOnDrop, ListMsg};

/// The most results shown for one search; there's a note when there were more.
pub const MOST_RESULTS: usize = 20_000;
/// How often drives are looked at, to notice one coming or going.
const ROOT_CHECK_EVERY: Duration = Duration::from_secs(10);
/// The least time between saves while things are changing.
const SAVE_EVERY: Duration = Duration::from_secs(30);
/// Beyond this many waiting changes, everything is checked again instead.
const MOST_WAITING_CHANGES: usize = 200_000;

/// Where the index is kept between runs.
pub fn default_file() -> Option<PathBuf> {
    dirs::data_local_dir().map(|dir| dir.join("Waypoint").join("index").join("names.wpi"))
}

/// What to index, from the settings. The index's own folder is always left out.
pub fn config_for(settings: &crate::settings::IndexSettings) -> Config {
    let own = default_file().and_then(|file| file.parent().map(Path::to_path_buf));
    Config::new(&settings.chosen_roots(), &settings.exclude_folders, &settings.exclude_extensions, settings.contents, own)
}

/// Folders most people never want searched, which change all the time.
pub fn default_exclusions() -> Vec<String> {
    let mut list: Vec<&str> = vec!["node_modules", ".git", "__pycache__"];
    if cfg!(windows) {
        list.extend(["AppData", "$Recycle.Bin", "System Volume Information"]);
    } else if cfg!(target_os = "macos") {
        list.extend(["Library", ".Trash", ".cache"]);
    } else {
        list.extend([".cache", ".local/share/Trash"]);
    }
    list.into_iter().map(str::to_owned).collect()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    /// Reading the saved index.
    Starting,
    /// Reading folders: the first time, or checking what changed.
    Working,
    Ready,
    Paused,
}

/// How the index is doing, for the settings page.
#[derive(Clone, Debug)]
pub struct Status {
    pub state: State,
    pub items: usize,
    pub waiting: usize,
    pub last_change: Option<SystemTime>,
    pub saved: Option<SystemTime>,
    pub offline: Vec<PathBuf>,
    /// Something worth saying, such as why it's being built again.
    pub note: Option<String>,
    /// Changes are followed as they happen. Without, they're found at the next start.
    pub watching: bool,
    pub text_bytes: usize,
}

impl Status {
    fn starting() -> Status {
        Status { state: State::Starting, items: 0, waiting: 0, last_change: None, saved: None, offline: Vec::new(), note: None, watching: false, text_bytes: 0 }
    }

    /// One line saying what's happening.
    pub fn summary(&self) -> String {
        let items = fsops::format_count(self.items as u64);
        match self.state {
            State::Starting => "Opening the saved index…".to_owned(),
            State::Working => format!("Indexing… {items} items so far, {} folders to go", fsops::format_count(self.waiting as u64)),
            State::Ready => format!("Up to date: {items} items"),
            State::Paused => format!("Paused with {items} items"),
        }
    }
}

enum Command {
    Configure(Config),
    Pause(bool),
    Rebuild,
    Stop,
}

/// The running index. Dropping it stops the thread, after a last save, waiting a little for that
/// unless it was let go with `turn_off`.
pub struct IndexService {
    data: Arc<RwLock<Index>>,
    status: Arc<Mutex<Status>>,
    commands: Sender<Command>,
    finished: Option<Receiver<()>>,
    /// Set by `turn_off`: the thread never saves again, so it can't bring back a saved index the
    /// person has deleted since, or put an old one over a newer index's.
    retired: Arc<AtomicBool>,
}

/// Held while the index is written to its file or that file is deleted, so a save already under
/// way when the index is turned off finishes before anything else touches the file.
static SAVING: Mutex<()> = Mutex::new(());

/// Deletes the saved index. If a save is under way it says so rather than waiting, so the window
/// never waits on a big index being written.
pub fn delete_saved(file: &Path) -> Result<(), String> {
    let _saving = match SAVING.try_lock() {
        Ok(guard) => guard,
        Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => return Err("it's being saved right now. Try again in a moment".into()),
    };
    std::fs::remove_file(file).map_err(|error| fsops::describe_error(&error))
}

/// What a panel keeps to search the index. It doesn't keep the index alive.
#[derive(Clone)]
pub struct IndexHandle {
    data: Weak<RwLock<Index>>,
    status: Weak<Mutex<Status>>,
}

impl IndexService {
    /// Starts indexing. `file` is where it's saved; without one it's kept in memory only.
    pub fn start(config: Config, file: Option<PathBuf>, paused: bool) -> IndexService {
        let data = Arc::new(RwLock::new(Index::default()));
        let status = Arc::new(Mutex::new(Status::starting()));
        let (commands, inbox) = mpsc::channel();
        let (done, finished) = mpsc::channel();
        let (thread_data, thread_status) = (data.clone(), status.clone());
        let retired = Arc::new(AtomicBool::new(false));
        let thread_retired = retired.clone();
        let spawned = std::thread::Builder::new().name("waypoint-index".into()).spawn(move || {
            let status = thread_status.clone();
            let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(thread_data, thread_status, inbox, config, file, paused, &thread_retired)));
            if ran.is_err() {
                // Searches keep answering from what it had; it's said that it no longer follows changes.
                let mut status = status.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                status.watching = false;
                status.note = Some("The index stopped after a problem and no longer follows changes. Searches still use what it has. Turn it off and on again to restart it.".into());
            }
            let _ = done.send(());
        });
        if spawned.is_err() {
            status.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).note = Some("The index couldn't be started.".into());
        }
        IndexService { data, status, commands, finished: Some(finished), retired }
    }

    /// Stops indexing without waiting, and without a last save: what changed since the last one
    /// is found again by the check at the next start. For turning the index off while Waypoint
    /// carries on, which mustn't hold up the window.
    pub fn turn_off(mut self) {
        self.retired.store(true, std::sync::atomic::Ordering::SeqCst);
        self.finished = None;
    }

    pub fn configure(&self, config: Config) {
        let _ = self.commands.send(Command::Configure(config));
    }

    pub fn set_paused(&self, paused: bool) {
        let _ = self.commands.send(Command::Pause(paused));
    }

    pub fn rebuild(&self) {
        let _ = self.commands.send(Command::Rebuild);
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
    }

    pub fn handle(&self) -> IndexHandle {
        IndexHandle { data: Arc::downgrade(&self.data), status: Arc::downgrade(&self.status) }
    }
}

impl Drop for IndexService {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Stop);
        // A drive that's stopped answering mustn't hold up closing; the save is skipped then.
        if let Some(finished) = &self.finished {
            let _ = finished.recv_timeout(Duration::from_secs(5));
        }
    }
}

impl IndexHandle {
    /// Searches on its own thread, sending results the best first in batches, as a folder
    /// listing does, then a note saying how many there were.
    pub fn search(&self, text: String, sort: ResultSort, ctx: egui::Context) -> (Receiver<ListMsg>, CancelOnDrop) {
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop = cancel.clone();
        let (data, status) = (self.data.clone(), self.status.clone());
        std::thread::spawn(move || {
            // Whatever goes wrong, the panel hears that the search is over, so it doesn't wait forever.
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| search_now(&data, &text, sort, &stop, &tx, &ctx))).unwrap_or_else(|_| Err("The search stopped because something went wrong.".to_owned()));
            if let Ok(Some(note)) = &outcome {
                // Results from an index still being built may be missing things; it's worth saying.
                let busy = status.upgrade().is_some_and(|status| matches!(status.lock().map(|status| status.state), Ok(State::Starting | State::Working)));
                let _ = tx.send(ListMsg::Note(if busy { format!("{note}, while indexing carries on") } else { note.clone() }));
            }
            let _ = tx.send(ListMsg::Done(outcome.err()));
            ctx.request_repaint();
        });
        (rx, CancelOnDrop(cancel))
    }
}

/// Gives back what to say about the results, if the search ran to the end.
fn search_now(data: &Weak<RwLock<Index>>, text: &str, sort: ResultSort, stop: &AtomicBool, tx: &Sender<ListMsg>, ctx: &egui::Context) -> Result<Option<String>, String> {
    let now = store::stamp_of(Some(SystemTime::now()));
    let query = search::parse(text, now);
    if query.is_empty() {
        if !query.problems.is_empty() {
            return Err(not_understood(&query.problems));
        }
        return Ok(None);
    }
    let data = data.upgrade().ok_or("The search index is turned off.")?;
    let (entries, total) = {
        let index = data.read().unwrap_or_else(|poisoned| poisoned.into_inner());
        let found = search::run(&index, &query, query.sort.unwrap_or(sort), MOST_RESULTS, now, stop);
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            return Ok(None);
        }
        let offline: Vec<u32> = index.roots.iter().filter(|root| !root.online).map(|root| root.item).collect();
        let entries: Vec<fsops::Entry> = found.ids.iter().map(|&id| search::entry_for(&index, id, &offline)).collect();
        (entries, found.total)
    };
    // The index is let go before anything on disk is looked at, so a link to a drive that's
    // stopped answering holds up only this search, never indexing or other searches.
    drop(data);
    let shown = entries.len();
    let mut entries = entries.into_iter();
    // The first few go straight away, so the best matches show at once.
    let mut size = 200;
    loop {
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            return Ok(None);
        }
        let mut batch: Vec<fsops::Entry> = entries.by_ref().take(size).collect();
        if batch.is_empty() {
            break;
        }
        size = 2000;
        for entry in &mut batch {
            search::settle_link(entry);
        }
        if tx.send(ListMsg::Batch(batch)).is_err() {
            return Ok(None);
        }
        ctx.request_repaint();
    }
    let mut note = if total > shown {
        format!("{} found, showing the best {}", fsops::format_count(total as u64), fsops::format_count(shown as u64))
    } else {
        format!("{total} found in the index")
    };
    if query.unused_words > 0 {
        note = format!("{note}. Only the first {} words were looked for", search::MOST_WORDS);
    }
    if !query.problems.is_empty() {
        note = format!("{note}. {}", not_understood(&query.problems));
    }
    Ok(Some(note))
}

fn not_understood(problems: &[String]) -> String {
    format!("Not understood: {}. Try ext:pdf, type:image, size:>10mb, modified:<7d or in:folder.", problems.join(", "))
}

/// What the folder watcher has seen and not yet been taken in.
#[derive(Default)]
struct Changes {
    paths: HashSet<PathBuf>,
    /// The watcher lost track, so everything needs checking.
    everything: bool,
    /// The watcher reported a failure, so its watches are made again from scratch.
    lost: bool,
    /// Some folders couldn't be watched (the system's limit, or no permission).
    limited: bool,
}

fn make_watcher(seen: Arc<Mutex<Changes>>) -> Option<notify::RecommendedWatcher> {
    notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let mut seen = seen.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let event = match event {
            Ok(event) => event,
            // Linux's limit on watched folders was reached, or a folder can't be watched (it can't
            // be read, or it went): nothing was lost from the watches already made, and doing them
            // all again would only hit the same wall, so those folders wait for the next start.
            Err(error) if matches!(error.kind, notify::ErrorKind::MaxFilesWatch | notify::ErrorKind::PathNotFound | notify::ErrorKind::WatchNotFound) => {
                seen.limited = true;
                return;
            }
            Err(error) if matches!(&error.kind, notify::ErrorKind::Io(io) if io.kind() == std::io::ErrorKind::PermissionDenied) => {
                seen.limited = true;
                return;
            }
            // The watcher itself failed (a share dropped): anything may have been missed, and the
            // watches may be dead, so both are made again.
            Err(_) => {
                seen.everything = true;
                seen.lost = true;
                return;
            }
        };
        if event.need_rescan() {
            seen.everything = true;
        }
        if matches!(event.kind, notify::EventKind::Access(_)) {
            return;
        }
        if seen.paths.len() > MOST_WAITING_CHANGES {
            seen.paths.clear();
            seen.everything = true;
        } else {
            seen.paths.extend(event.paths);
        }
    })
    .ok()
}

/// Indexing is never in a hurry: on Windows the thread asks for background priority, which also
/// makes its disk reads wait behind everyone else's.
fn be_gentle() {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN};
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
    }
}

/// Reads the saved index, if there is one that suits these settings. Says why if it's not used.
fn open_saved(file: Option<&Path>, config: &Config) -> (Option<Index>, Option<String>) {
    let Some(file) = file.filter(|file| file.exists()) else { return (None, None) };
    match Index::load(file) {
        Ok(index) if index.settings_key == config.settings_key() => (Some(index), None),
        Ok(_) => (None, Some("What's left out changed, so the index is being built again.".to_owned())),
        Err(problem) => (None, Some(format!("The saved index couldn't be used because {problem}, so it's being built again."))),
    }
}

/// The index thread.
fn run(data: Arc<RwLock<Index>>, status: Arc<Mutex<Status>>, inbox: Receiver<Command>, config: Config, file: Option<PathBuf>, mut paused: bool, retired: &AtomicBool) {
    be_gentle();
    if let Some(file) = &file {
        store::clear_leftovers(file);
    }
    let (saved, mut note) = open_saved(file.as_deref(), &config);
    let started_from_saved = saved.is_some();
    if let Some(index) = saved {
        *data.write().unwrap_or_else(|poisoned| poisoned.into_inner()) = index;
    }
    let mut indexer = scan::Indexer::new(data.clone(), config);
    indexer.sync_roots();
    // Nothing changed yet that needs saving, if it all came from the saved file.
    indexer.dirty = !started_from_saved;

    let seen = Arc::new(Mutex::new(Changes::default()));
    let mut watcher = make_watcher(seen.clone());
    let mut watched: Vec<PathBuf> = Vec::new();
    let mut watching = false;
    let mut last_root_check = Instant::now();
    let mut last_save = Instant::now();
    let mut saved_at = None;
    let mut rewatch = true;
    // Folders that couldn't be watched are tried again, less and less often.
    let mut rewatch_wait = ROOT_CHECK_EVERY;
    let mut last_rewatch = Instant::now();

    loop {
        let wait = if indexer.busy() && !paused { Duration::ZERO } else { Duration::from_millis(400) };
        let mut commands = Vec::new();
        match inbox.recv_timeout(wait) {
            Ok(command) => commands.push(command),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => commands.push(Command::Stop),
        }
        commands.extend(inbox.try_iter());
        let mut stop = false;
        for command in commands {
            match command {
                Command::Configure(new) => {
                    let rebuild = new.settings_key() != indexer.config.settings_key();
                    indexer.config = new;
                    if rebuild {
                        note = Some("What's left out changed, so the index is being built again.".to_owned());
                        indexer.rebuild();
                    } else {
                        indexer.sync_roots();
                    }
                    rewatch = true;
                }
                Command::Pause(on) => paused = on,
                Command::Rebuild => {
                    note = None;
                    indexer.rebuild();
                    rewatch = true;
                }
                Command::Stop => stop = true,
            }
        }
        if stop {
            break;
        }

        if std::mem::take(&mut seen.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).lost) {
            if let Some(watcher) = watcher.as_mut() {
                for path in watched.drain(..) {
                    let _ = watcher.unwatch(&path);
                }
            }
            rewatch = true;
        }
        if rewatch {
            rewatch = false;
            last_rewatch = Instant::now();
            watching = follow_roots(&mut watcher, &mut watched, &data);
        }
        if !paused {
            let (paths, everything, limited) = {
                let mut seen = seen.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                (std::mem::take(&mut seen.paths), std::mem::take(&mut seen.everything), std::mem::take(&mut seen.limited))
            };
            if limited && note.is_none() {
                note = Some("Some folders can't be followed as they change (the system's limit on watched folders, or no permission to read them). Changes there are found at the next start.".to_owned());
            }
            if everything {
                indexer.check_everything();
            }
            if !paths.is_empty() {
                indexer.apply_changes(paths);
            }
            if indexer.busy() {
                indexer.step();
                // A short rest between batches keeps the disk free for everything else.
                std::thread::sleep(Duration::from_millis(2));
            }
            if last_root_check.elapsed() >= ROOT_CHECK_EVERY {
                last_root_check = Instant::now();
                if !indexer.check_roots().is_empty() {
                    rewatch = true;
                    rewatch_wait = ROOT_CHECK_EVERY;
                } else if !watching && last_rewatch.elapsed() >= rewatch_wait {
                    // A share not there yet, say: tried again, waiting twice as long each time, up to an hour.
                    rewatch = true;
                    rewatch_wait = (rewatch_wait * 2).min(Duration::from_secs(3600));
                }
            }
        }

        let quiet = indexer.changed_at.is_none_or(|(at, _)| at.elapsed() > Duration::from_secs(2));
        let due = indexer.dirty && quiet && last_save.elapsed() >= SAVE_EVERY && (!indexer.busy() || last_save.elapsed() >= SAVE_EVERY * 4);
        if due {
            last_save = Instant::now();
            if let Some(problem) = save(&data, file.as_deref(), !indexer.busy(), retired) {
                note = Some(problem);
            } else {
                saved_at = Some(SystemTime::now());
            }
            indexer.dirty = false;
        }

        let index = data.read().unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut shown = status.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        *shown = Status {
            state: if paused { State::Paused } else if indexer.busy() { State::Working } else { State::Ready },
            items: index.live(),
            waiting: indexer.waiting(),
            last_change: indexer.changed_at.map(|(_, when)| when),
            saved: saved_at,
            offline: index.roots.iter().filter(|root| !root.online).map(|root| root.path.clone()).collect(),
            note: note.clone(),
            watching,
            text_bytes: index.content_bytes,
        };
    }
    if indexer.dirty {
        save(&data, file.as_deref(), false, retired);
    }
}

/// Saves the index, closing up gaps first when nothing's waiting on the numbers. Gives back a
/// problem to tell the person about, if it couldn't be saved.
fn save(data: &RwLock<Index>, file: Option<&Path>, may_tidy: bool, retired: &AtomicBool) -> Option<String> {
    let file = file?;
    if may_tidy {
        let mut index = data.write().unwrap_or_else(|poisoned| poisoned.into_inner());
        if index.removed() > index.live() / 4 + 1000 {
            *index = index.compacted();
        }
    }
    let body = data.read().unwrap_or_else(|poisoned| poisoned.into_inner()).encode();
    // Checked with the file held, so once `turn_off` has been called nothing more is written.
    let _saving = SAVING.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if retired.load(std::sync::atomic::Ordering::SeqCst) {
        return None;
    }
    store::write_file(file, &body).err().map(|error| format!("The index couldn't be saved: {}", fsops::describe_error(&error)))
}

/// Watches every connected chosen folder and everything inside. Gives back whether that worked.
fn follow_roots(watcher: &mut Option<notify::RecommendedWatcher>, watched: &mut Vec<PathBuf>, data: &RwLock<Index>) -> bool {
    let Some(watcher) = watcher else { return false };
    let wanted: Vec<PathBuf> = data.read().unwrap_or_else(|poisoned| poisoned.into_inner()).roots.iter().filter(|root| root.online).map(|root| root.path.clone()).collect();
    for path in watched.iter().filter(|path| !wanted.contains(path)) {
        let _ = watcher.unwatch(path);
    }
    let mut all = true;
    let mut now = Vec::new();
    for path in wanted {
        if watched.contains(&path) || watcher.watch(&path, notify::RecursiveMode::Recursive).is_ok() {
            now.push(path);
        } else {
            all = false;
        }
    }
    *watched = now;
    all && !watched.is_empty()
}

#[cfg(test)]
mod tests;
