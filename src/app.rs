//! The application's state and what happens between frames.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, Rect, Vec2};
use notify::Watcher;

pub use crate::commands::Action;
use crate::commands::Keymap;
use crate::fsextra::{self, Volume};
use crate::fsops::{self, Place, Worker};
use crate::pane::{ListOptions, Pane};
use crate::preview::Loader;
use crate::settings::{InspectorSide, Saved, SavedLayout, SavedNode, SavedPanel, SavedShare, SavedView, Settings, Startup, StoreRecents};
use crate::theme::{self, Palette};
use crate::thumbjobs::{Jobs, ThumbJob};
use crate::ui::settings_page::freed_text;
use crate::thumbstore::Store;
use crate::ui;
use crate::view::{self, ViewSettings};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ImageScale {
    Fit,
    Actual,
    Custom(f32),
}

/// The details pane attached to a panel.
pub struct Inspector {
    pub open: bool,
    pub side: Option<InspectorSide>,
    pub details: bool,
    pub wrap: bool,
    pub line_numbers: bool,
    pub whitespace: bool,
    pub filter: String,
    pub filter_open: bool,
    pub font_delta: f32,
    pub image_scale: ImageScale,
    pub pan: Vec2,
    pub checkerboard: bool,
    pub size: f32,
    pub find: String,
    pub find_open: bool,
    /// The find box should take the text cursor.
    pub find_focus: bool,
    /// JSON and tables are shown as their text.
    pub raw: bool,
    pub view: crate::ui::inspector::PreviewState,
}

impl Inspector {
    pub fn closed() -> Inspector {
        Inspector::new(false)
    }

    fn new(open: bool) -> Inspector {
        Inspector {
            open,
            side: None,
            details: true,
            wrap: false,
            line_numbers: true,
            whitespace: false,
            filter: String::new(),
            filter_open: false,
            font_delta: 0.0,
            image_scale: ImageScale::Fit,
            pan: Vec2::ZERO,
            checkerboard: true,
            size: 320.0,
            find: String::new(),
            find_open: false,
            find_focus: false,
            raw: false,
            view: crate::ui::inspector::PreviewState::default(),
        }
    }
}

/// A part of the window with its own tabs.
pub struct Panel {
    pub id: u64,
    pub tabs: Vec<Pane>,
    pub active: usize,
    pub inspector: Inspector,
}

impl Panel {
    pub fn pane(&self) -> &Pane {
        &self.tabs[self.active]
    }

    pub fn pane_mut(&mut self) -> &mut Pane {
        &mut self.tabs[self.active]
    }

    /// Pinned tabs always come first; this is how many there are.
    pub fn pinned_count(&self) -> usize {
        self.tabs.iter().take_while(|tab| tab.pinned).count()
    }

    /// Pins or unpins a tab. A pinned tab joins the end of the pinned ones, and an unpinned one
    /// becomes the first of the rest. The same tab stays active. Gives back where it is now.
    pub fn set_pinned(&mut self, index: usize, on: bool) -> usize {
        if index >= self.tabs.len() || self.tabs[index].pinned == on {
            return index;
        }
        let active = self.tabs[self.active].uid;
        let mut tab = self.tabs.remove(index);
        tab.pinned = on;
        let at = self.pinned_count();
        self.tabs.insert(at, tab);
        self.active = self.tabs.iter().position(|tab| tab.uid == active).unwrap_or(0);
        at
    }

    /// Adds a tab at `at`, or later if that's among the pinned ones. Gives back where it went.
    pub fn insert_tab(&mut self, at: usize, tab: Pane) -> usize {
        let at = if tab.pinned { at.min(self.pinned_count()) } else { at.max(self.pinned_count()) }.min(self.tabs.len());
        self.tabs.insert(at, tab);
        at
    }

    /// Moves a tab one place along, staying among the pinned tabs or among the rest.
    pub fn move_tab(&mut self, index: usize, right: bool) -> Option<usize> {
        let target = if right { index.checked_add(1) } else { index.checked_sub(1) }?;
        if target >= self.tabs.len() || self.tabs[target].pinned != self.tabs[index].pinned {
            return None;
        }
        self.tabs.swap(index, target);
        if self.active == index {
            self.active = target;
        } else if self.active == target {
            self.active = index;
        }
        Some(target)
    }

    /// The tabs a bulk close may take, leaving the pinned ones, and how many pinned tabs it spared.
    pub fn closable(&self, wanted: impl Fn(usize) -> bool) -> (Vec<usize>, usize) {
        let chosen: Vec<usize> = (0..self.tabs.len()).filter(|&index| wanted(index)).collect();
        let spared = chosen.iter().filter(|&&index| self.tabs[index].pinned).count();
        (chosen.into_iter().filter(|&index| !self.tabs[index].pinned).collect(), spared)
    }
}

/// How panels are arranged in the window.
pub enum Node {
    Leaf(u64),
    Split { below: bool, ratio: f32, first: Box<Node>, second: Box<Node> },
}

impl Node {
    pub fn leaves(&self, out: &mut Vec<u64>) {
        match self {
            Node::Leaf(id) => out.push(*id),
            Node::Split { first, second, .. } => {
                first.leaves(out);
                second.leaves(out);
            }
        }
    }

    fn count(&self) -> usize {
        match self {
            Node::Leaf(_) => 1,
            Node::Split { first, second, .. } => first.count() + second.count(),
        }
    }

    /// Replaces a panel with a split holding it and a new panel.
    pub fn split(&mut self, id: u64, new_id: u64, below: bool) -> bool {
        match self {
            Node::Leaf(leaf) if *leaf == id => {
                *self = Node::Split {
                    below,
                    ratio: 0.5,
                    first: Box::new(Node::Leaf(id)),
                    second: Box::new(Node::Leaf(new_id)),
                };
                true
            }
            Node::Leaf(_) => false,
            Node::Split { first, second, .. } => first.split(id, new_id, below) || second.split(id, new_id, below),
        }
    }

    /// Removes a panel, letting its neighbour take the space. The last panel can't go.
    pub fn remove(&mut self, id: u64) -> bool {
        let Node::Split { first, second, .. } = self else { return false };
        let keep = if matches!(**first, Node::Leaf(leaf) if leaf == id) {
            Some(std::mem::replace(second.as_mut(), Node::Leaf(0)))
        } else if matches!(**second, Node::Leaf(leaf) if leaf == id) {
            Some(std::mem::replace(first.as_mut(), Node::Leaf(0)))
        } else {
            None
        };
        if let Some(keep) = keep {
            *self = keep;
            return true;
        }
        first.remove(id) || second.remove(id)
    }

    /// Sizes every split so all panels end up equal.
    pub fn even(&mut self) {
        if let Node::Split { ratio, first, second, .. } = self {
            first.even();
            second.even();
            *ratio = first.count() as f32 / (first.count() + second.count()) as f32;
        }
    }
}

/// How recent each path is, with 0 the latest.
pub fn recent_ranks(recents: &[PathBuf]) -> HashMap<PathBuf, u32> {
    recents.iter().enumerate().map(|(rank, path)| (path.clone(), rank as u32)).collect()
}

#[derive(Default)]
pub struct Clip {
    pub paths: HashSet<PathBuf>,
    pub cut: bool,
}

pub struct RenameState {
    pub path: PathBuf,
    pub text: String,
    pub age: u32,
    pub drawn: bool,
    pub focused: bool,
    pub commit: Option<bool>,
    /// After saving, carry on to the next (+1) or previous (-1) item.
    pub advance: isize,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum PaletteMode {
    Commands,
    Quick,
    GoTo,
    Layouts,
}

pub struct PaletteState {
    pub mode: PaletteMode,
    pub query: String,
    pub selected: usize,
    pub fresh: bool,
    pub capture: Option<Action>,
    /// Subfolders of whatever path is being typed.
    pub completions: Option<(PathBuf, Vec<String>)>,
    pub completions_rx: Option<(PathBuf, Receiver<Vec<String>>)>,
}

pub struct BatchRename {
    pub sources: Vec<crate::fsextra::RenameSource>,
    pub pattern: String,
    pub start: u64,
    pub case: crate::fsextra::LetterCase,
}

pub struct FindReplaceState {
    pub sources: Vec<crate::fsextra::RenameSource>,
    pub options: crate::rename::FindReplace,
    /// The preview, and the options it was worked out for. Checking names touches the disk, so it
    /// only happens when something changes.
    pub preview: Option<(crate::rename::FindReplace, crate::rename::Preview)>,
    pub fresh: bool,
}

/// Bookmarks that can't be opened, and why.
pub type PlaceStates = HashMap<PathBuf, fsextra::PlaceState>;

pub enum Modal {
    Palette(PaletteState),
    SearchTabs { query: String, selected: usize, fresh: bool },
    Options(Box<crate::ui::settings_page::SettingsState>),
    BatchRename(BatchRename),
    FindReplace(Box<FindReplaceState>),
    ResizeCustom { width: u32, height: u32 },
    ConfirmDelete(Vec<PathBuf>),
    ConfirmEmptyTrash,
    /// A bookmark that can't be opened: remove it?
    ForgetPlace(PathBuf, fsextra::PlaceState),
    SaveLayout { name: String, fresh: bool },
    Types { query: String, fresh: bool },
    FolderDropdown { dir: PathBuf, children: Option<Vec<String>>, rx: Option<Receiver<Vec<String>>>, query: String, selected: usize, fresh: bool, at: egui::Pos2 },
    ContextMenu(Box<crate::menu::MenuState>),
    Connect(crate::ui::connect::ConnectState),
    Organize(Box<crate::ui::organize::OrganizeState>),
    /// Selecting by a pattern such as *.jpg; added to what's selected, or instead of it.
    SelectPattern { text: String, add: bool, fresh: bool },
    /// Closing a pinned tab asks first. The tab is known by its id, in case others move.
    ConfirmClosePinned { panel: u64, uid: u64 },
    /// Naming a search: a new one from the active panel, or one already saved (by its place).
    NameSearch { at: Option<usize>, name: String, collection: bool, fresh: bool },
}

pub struct Toast {
    pub text: String,
    pub is_error: bool,
    pub until: Instant,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum DropHow {
    Copy,
    Move,
    Link,
}

/// Things asked for while drawing, carried out once drawing has finished.
#[derive(Clone)]
pub enum Request {
    ContentZoom(f32),
    ContextMenu { target: crate::menu::MenuTarget, at: egui::Pos2, extended: bool },
    Bookmark(PathBuf),
    ConnectShare(String, String),
    /// A saved remote connection, by name: opened, or its password asked for first.
    OpenRemote(String),
    DisconnectShare(String),
    ForgetShare(String),
    RefreshVolumes,
    Open(PathBuf),
    OpenTab(PathBuf),
    OpenSplit(PathBuf, bool),
    Navigate(PathBuf),
    OpenPathText(String),
    LoadLayout(String),
    Drop { paths: Vec<PathBuf>, dest: PathBuf, how: DropHow },
    Unbookmark(PathBuf),
    ForgetRecent(PathBuf),
    ActivateTab(u64, usize),
    CloseTab(u64, usize),
    TabAction(u64, usize, Action),
    MoveTab(u64, usize, u64),
    ReopenClosedTab(usize),
    SaveViewFor(bool),
    ResizeImages(crate::resize::ResizePreset),
    Eject(PathBuf),
    CalculateFolder(PathBuf),
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    OpenWithApp(PathBuf),
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    ToggleTag(String),
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    QuickAction(String),
    ForgetViewForFolder,
    /// A saved search or collection, by its place in the list.
    RunSearch(usize),
    ForgetSearch(usize),
}

pub struct ClosedTab {
    pub path: PathBuf,
    pub at: Instant,
}

/// Text to show and whether it's an error, sent from other threads.
pub type Note = (String, bool);
pub type Notes = (std::sync::mpsc::Sender<Note>, Receiver<Note>);

/// Everything except the panels themselves, so a panel and this can be borrowed side by side.
pub struct Shared {
    pub settings: Settings,
    pub palette: Palette,
    pub keymap: Keymap,
    pub bookmarks: Vec<PathBuf>,
    pub recents: Vec<PathBuf>,
    pub recents_set: HashMap<PathBuf, u32>,
    pub places: Vec<Place>,
    pub volumes: Vec<Volume>,
    pub volumes_rx: Option<Receiver<Vec<Volume>>>,
    pub show_sidebar: bool,
    pub show_transfers: bool,
    /// Bookmarks that can't be opened now, checked in the background every few seconds.
    pub place_states: HashMap<PathBuf, fsextra::PlaceState>,
    place_check: Option<(Instant, Option<Receiver<PlaceStates>>)>,
    pub sync: Option<crate::ui::sync::SyncState>,
    pub checksums: Option<crate::ui::tools::ChecksumState>,
    pub duplicates: Option<crate::ui::tools::DuplicateState>,
    pub branches: Option<crate::ui::tools::BranchPicker>,
    pub space: Option<crate::ui::space::SpaceState>,
    pub leftovers: Option<crate::ui::tools::LeftoverState>,
    /// A content comparison for "select what differs": the panel, its folder, and the run.
    pub compare_select: Option<(u64, PathBuf, crate::sync::CompareRun)>,
    pub sidebar_filter: String,
    pub focus_sidebar_filter: bool,
    pub collapsed_sections: HashSet<String>,
    pub loader: Loader,
    pub player: crate::player::Player,
    pub worker: Worker,
    pub clip: Clip,
    pub clipboard: Option<arboard::Clipboard>,
    pub rename: Option<RenameState>,
    pub modal: Option<Modal>,
    pub path_edit: Option<(u64, String)>,
    pub focus_filter: Option<u64>,
    /// The active panel's filter box had the text cursor last frame. Esc needs this, because the
    /// window library has already taken the cursor away by the time keys are handled.
    pub filter_box_focused: bool,
    /// The frame in which the filter box used Enter or Esc. A frame can run twice over the same
    /// keys, and the list mustn't act on them a second time.
    pub filter_keys_frame: Option<u64>,
    /// A drive being ejected in the background.
    pub ejecting: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
    pub toast: Option<Toast>,
    pub pending: Vec<Action>,
    pub requests: Vec<Request>,
    pub active_panel: u64,
    pub next_panel_id: u64,
    pub panel_rects: HashMap<u64, Rect>,
    pub closed_tabs: Vec<ClosedTab>,
    pub layouts: Vec<(String, SavedLayout)>,
    pub default_view: ViewSettings,
    pub folder_views: HashMap<PathBuf, SavedView>,
    pub quick_commands: Vec<String>,
    pub menu_pins: Vec<String>,
    /// The workspace in use: the saved layout last loaded or saved, by name.
    pub workspace: Option<String>,
    /// Searches kept by name, and smart collections, in the sidebar.
    pub saved_searches: Vec<crate::settings::SavedSearch>,
    /// What was last typed into Select by pattern, offered again next time.
    pub last_pattern: String,
    /// Jobs in the transfer list that Undo takes back, newest last. Only this run's.
    pub undo: Vec<u64>,
    /// The Transfers window's search, filters and questions.
    pub history_view: crate::ui::transfers::HistoryView,
    #[cfg(target_os = "macos")]
    pub mac_menu: Option<crate::macmenu::MacMenu>,
    pub shares: Vec<SavedShare>,
    /// Where each share connected this time, by its address in lower case.
    pub mounted: HashMap<String, PathBuf>,
    /// How full each connected share is, by the same key as `mounted`. Read on another thread,
    /// since a share that has gone quiet can take seconds to answer.
    pub share_space: Arc<Mutex<HashMap<String, fsextra::DriveInfo>>>,
    /// Counts the times that's been read, so an answer that comes late from an older reading
    /// doesn't replace a newer one.
    pub share_scan: Arc<std::sync::atomic::AtomicU64>,
    pub share_scanned: Instant,
    /// Messages from work done on other threads.
    pub notes: Notes,
    pub window_size: Option<[f32; 2]>,
    pub style_dirty: bool,
    pub extra_fonts_requested: bool,
    pub title_for: Option<(PathBuf, Option<String>)>,
    pub watcher: Option<notify::RecommendedWatcher>,
    pub watched: Vec<PathBuf>,
    /// Watched folders reached through a link, so what the watcher reports matches them.
    pub watch_aliases: crate::fsguard::LinkAliases,
    /// The remote connections last handed to the remote layer.
    pub remotes_told: Vec<crate::remote::Profile>,
    /// The job Transfers last opened by itself for, so closing it keeps it closed for that job.
    pub transfers_shown_for: u64,
    /// Set by background work on a server; panels showing servers are listed again.
    pub remote_changed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Held by each fetch from a server and each change made on one, which the worker doesn't run.
    pub errands: std::sync::Arc<()>,
    /// Set when a drive is connected or removed; the drives are read again.
    pub mounts_changed: Arc<AtomicBool>,
    /// Whether the Glass style's blur is wanted, and how many frames have tried to put it in.
    pub blur_wanted: bool,
    pub blur_tries: u8,
    /// Pictures taken with --screenshot can't show what's behind the window, so they go without.
    pub no_blur: bool,
    /// The Remote storage window, while it's open.
    pub remote_manager: Option<crate::ui::remote::ManagerState>,
    /// The Remove apps window, while it's open.
    pub apps: Option<crate::ui::apps::AppsState>,
    pub changed: Arc<AtomicBool>,
    pub changed_paths: Arc<std::sync::Mutex<std::collections::HashSet<PathBuf>>>,
    pub reload_due: Option<Instant>,
    pub last_auto_reload: Instant,
    /// The search index, while it's turned on.
    pub index: Option<crate::index::IndexService>,
    /// What the index was last told to do, so it's only told again when that changes.
    index_told: Option<(crate::index::Config, bool)>,
    /// The thumbnails kept between runs, while they are, and the limit they were last given.
    pub thumbnails: Option<Arc<Store>>,
    thumbnail_limit_told: u64,
    /// Removing thumbnails that no longer fit a new limit.
    thumbnail_limit_work: Option<std::thread::JoinHandle<()>>,
    /// Trim now, Remove all, or emptying the folder as they're switched off.
    pub thumbnail_jobs: Jobs,
}

impl Shared {
    /// Looks at the drives again, after one has come or gone.
    /// Looks again at whether each bookmark can be opened, at most every few seconds.
    pub fn check_places(&mut self, ctx: &egui::Context) {
        const EVERY: Duration = Duration::from_secs(5);
        if let Some((_, Some(rx))) = &self.place_check {
            if let Ok(states) = rx.try_recv() {
                self.place_states = states;
                self.place_check = Some((Instant::now(), None));
            }
            return;
        }
        if self.place_check.as_ref().is_some_and(|(at, _)| at.elapsed() < EVERY) {
            ctx.request_repaint_after(EVERY);
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let (places, wake) = (self.bookmarks.clone(), ctx.clone());
        std::thread::spawn(move || {
            let states = places.into_iter().map(|path| (fsextra::place_state(&path), path)).filter(|(state, _)| *state != fsextra::PlaceState::Here).map(|(state, path)| (path, state)).collect();
            let _ = tx.send(states);
            wake.request_repaint();
        });
        self.place_check = Some((Instant::now(), Some(rx)));
    }

    /// Puts the Mac's blur behind the window while the Glass style is in use, and takes it away
    /// when another is chosen. The window may not be ready on the first frames, so it tries again.
    pub fn follow_blur(&mut self, ctx: &egui::Context) {
        #[cfg(target_os = "macos")]
        {
            const TRIES: u8 = 60;
            let want = self.palette.glass && !self.no_blur;
            if want != self.blur_wanted {
                self.blur_wanted = want;
                self.blur_tries = 0;
            }
            if want == theme::blur_active() || self.blur_tries >= TRIES {
                return;
            }
            self.blur_tries += 1;
            let on = crate::macblur::set(want);
            if on != theme::blur_active() {
                theme::set_blur_active(on);
                self.palette = theme::palette_for(&self.settings, ctx);
                self.palette.apply(ctx);
            }
            if want && !on {
                ctx.request_repaint();
            }
        }
        #[cfg(not(target_os = "macos"))]
        let _ = ctx;
    }

    pub fn scan_volumes(&mut self, ctx: &egui::Context) {
        let (tx, rx) = std::sync::mpsc::channel();
        let wake = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(fsextra::find_volumes());
            wake.request_repaint();
        });
        self.volumes_rx = Some(rx);
        self.scan_share_space(ctx);
    }

    /// Reads how full each connected share is, off the thread that draws. Each share is asked on
    /// a thread of its own, so one that has gone quiet holds up nobody else's answer.
    pub fn scan_share_space(&mut self, ctx: &egui::Context) {
        self.share_scanned = Instant::now();
        let reading = self.share_scan.fetch_add(1, Ordering::Relaxed) + 1;
        if let Ok(mut space) = self.share_space.lock() {
            space.retain(|key, _| self.mounted.contains_key(key));
        }
        for (key, path) in self.mounted.clone() {
            let (space, latest, wake) = (self.share_space.clone(), self.share_scan.clone(), ctx.clone());
            std::thread::spawn(move || {
                let found = fsextra::space_of(&path);
                if latest.load(Ordering::Relaxed) != reading {
                    return;
                }
                if let Ok(mut space) = space.lock() {
                    match found {
                        Some(info) => space.insert(key, info),
                        None => space.remove(&key),
                    };
                }
                wake.request_repaint();
            });
        }
    }

    /// Whether anything is being copied, moved or transferred, or waits its turn to be.
    pub fn is_transferring(&self) -> bool {
        Arc::strong_count(&self.errands) > 1 || self.worker.is_busy()
    }

    pub fn say(&mut self, text: impl Into<String>, is_error: bool) {
        let seconds = if is_error { 8 } else { 4 };
        self.toast = Some(Toast { text: text.into(), is_error, until: Instant::now() + Duration::from_secs(seconds) });
    }

    pub fn remember_recent(&mut self, path: &Path) {
        const MOST_RECENTS: usize = 200;
        if self.settings.store_recents == StoreRecents::Off || fsextra::is_virtual(path) {
            return;
        }
        self.recents.retain(|p| p != path);
        self.recents.insert(0, path.to_path_buf());
        self.recents.truncate(MOST_RECENTS);
        self.recents_set = recent_ranks(&self.recents);
    }

    pub fn list_options(&self) -> ListOptions<'_> {
        ListOptions {
            show_hidden: self.settings.show_hidden,
            show_system: self.settings.show_system,
            sort_recents: self.settings.sort_recents,
            folder_sizes: self.settings.folder_sizes,
            folder_sizes_hard_disk: self.settings.folder_sizes_hard_disk,
            folder_sizes_network: self.settings.folder_sizes_network,
            recents: &self.recents_set,
        }
    }

    /// Puts text on the system clipboard.
    pub fn copy_text(&mut self, text: String) {
        if let Some(clipboard) = &mut self.clipboard {
            if clipboard.set_text(text).is_err() {
                self.say("Couldn't reach the clipboard", true);
            }
        }
    }
}

pub struct App {
    pub panels: Vec<Panel>,
    pub layout: Node,
    pub sh: Shared,
    pub(crate) screenshot: Option<ScreenshotRun>,
    /// Recent frame times, kept only while the timings overlay is showing.
    frames: crate::timings::Frames,
    #[cfg(debug_assertions)]
    test_drive: Option<crate::testdrive::TestDrive>,
}

/// State of a `--screenshot` run: 0 = waiting, 1 = picture requested, 2 = saved, 3 = failed.
pub(crate) struct ScreenshotRun {
    target: PathBuf,
    frame: u32,
    state: Arc<AtomicU8>,
    started: Instant,
    first_frame: Option<Duration>,
    /// From Waypoint starting to its first frame being built, the renderer's start included.
    launch_to_first: Option<Duration>,
    busy: Duration,
    /// Steps of the development script still to run.
    #[cfg(debug_assertions)]
    steps: std::collections::VecDeque<String>,
    /// How many frames running nothing has been loading, for the script's `settle` step.
    #[cfg(debug_assertions)]
    quiet_frames: u32,
}

#[derive(Clone)]
pub struct Options {
    pub screenshot: Option<PathBuf>,
    pub start_dir: Option<PathBuf>,
}

/// With the system clipboard handled here, this tells the window library it's never empty,
/// which is what makes Ctrl+V reach the app even when only files are on the clipboard.
const CLIPBOARD_SEED: &str = "\u{1}waypoint\u{1}";

/// Where the operation history is kept. A picture run keeps none, so its pictures always start the
/// same and its jobs never join the real history; in development one can be named for it.
fn history_file(picture_run: bool) -> Option<PathBuf> {
    if !picture_run {
        return crate::history::default_file();
    }
    #[cfg(debug_assertions)]
    if let Some(file) = std::env::var_os("WAYPOINT_HISTORY") {
        return Some(PathBuf::from(file));
    }
    None
}

/// How often the room on connected shares is read again.
const SHARE_SPACE_EVERY: Duration = Duration::from_secs(30);

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, options: Options) -> App {
        let ctx = cc.egui_ctx.clone();
                ctx.options_mut(|o| o.zoom_with_keyboard = false);
        ctx.copy_text(CLIPBOARD_SEED.to_owned());

        // A picture run always shows the default look, whatever was saved last time.
        let saved: Saved = if options.screenshot.is_some() {
            Saved::default()
        } else {
            cc.storage.and_then(|s| eframe::get_value(s, SAVE_KEY)).unwrap_or_default()
        };
        // A first run follows the system where it has been asked to move things less. Picture
        // runs don't, so they come out the same on every computer.
        let first_run = saved.settings.is_none() && options.screenshot.is_none();
        let mut settings = saved.settings.unwrap_or_default();
        if first_run && crate::system::prefers_reduced_motion() {
            settings.set_motion(crate::settings::Motion::Reduced);
        }
        // Development only: pictures of the search index, kept in memory so nothing is saved.
        #[cfg(debug_assertions)]
        if let Some(root) = std::env::var_os("WAYPOINT_INDEX") {
            settings.index.enabled = true;
            settings.index.roots = vec![PathBuf::from(root)];
        }
        // Older saves have the default columns from before they were corrected.
        let old_columns = settings.defaults_version < 2;
        settings.bring_up_to_date();
        let palette = theme::palette_for(&settings, &ctx);
        theme::install_fonts(&ctx, &settings, palette.ledger);
        theme::apply_settings(&settings, &palette, &ctx);

        let (tx, volumes_rx) = std::sync::mpsc::channel();
        let wake = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(fsextra::find_volumes());
            wake.request_repaint();
        });

        let changed = Arc::new(AtomicBool::new(false));
        let flag = changed.clone();
        let changed_paths: Arc<std::sync::Mutex<std::collections::HashSet<PathBuf>>> = Arc::default();
        let paths = changed_paths.clone();
        let wake = ctx.clone();
        let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            let Ok(event) = event else { return };
            if !matches!(event.kind, notify::EventKind::Access(_)) {
                if let Ok(mut paths) = paths.lock() {
                    paths.extend(event.paths);
                }
                flag.store(true, Ordering::Relaxed);
                wake.request_repaint();
            }
        })
        .ok();

        let recents: Vec<PathBuf> = saved.recents;
        let mut sh = Shared {
            palette,
            keymap: Keymap::new(saved.keys),
            bookmarks: saved.bookmarks,
            recents_set: recent_ranks(&recents),
            recents,
            places: fsops::standard_places(),
            volumes: Vec::new(),
            volumes_rx: Some(volumes_rx),
            show_sidebar: true,
            show_transfers: false,
            place_states: HashMap::new(),
            place_check: None,
            sync: None,
            checksums: None,
            duplicates: None,
            branches: None,
            space: None,
            leftovers: None,
            compare_select: None,
            sidebar_filter: String::new(),
            focus_sidebar_filter: false,
            collapsed_sections: saved.collapsed_sections.into_iter().collect(),
            loader: Loader::new(ctx.clone()),
            player: crate::player::Player::default(),
            worker: Worker::with_history(ctx.clone(), history_file(options.screenshot.is_some())),
            clip: Clip::default(),
            clipboard: arboard::Clipboard::new().ok(),
            rename: None,
            modal: None,
            path_edit: None,
            focus_filter: None,
            filter_box_focused: false,
            filter_keys_frame: None,
            ejecting: None,
            toast: None,
            pending: Vec::new(),
            requests: Vec::new(),
            active_panel: 1,
            next_panel_id: 1,
            panel_rects: HashMap::new(),
            closed_tabs: Vec::new(),
            layouts: saved.layouts,
            default_view: saved.default_view.filter(|_| !old_columns).unwrap_or_default(),
            folder_views: saved.folder_views,
            quick_commands: if saved.quick_commands.is_empty() { default_quick_commands() } else { saved.quick_commands },
            menu_pins: saved.menu_pins,
            last_pattern: "*.".to_owned(),
            saved_searches: saved.saved_searches,
            workspace: None,
            undo: Vec::new(),
            history_view: Default::default(),
            #[cfg(target_os = "macos")]
            mac_menu: None,
            shares: saved.shares,
            mounted: HashMap::new(),
            share_space: Arc::default(),
            share_scan: Arc::default(),
            share_scanned: Instant::now(),
            notes: std::sync::mpsc::channel(),
            window_size: None,
            style_dirty: false,
            extra_fonts_requested: false,
            title_for: None,
            watcher,
            watched: Vec::new(),
            watch_aliases: Default::default(),
            remotes_told: Vec::new(),
            transfers_shown_for: 0,
            remote_changed: Default::default(),
            errands: Arc::default(),
            blur_wanted: false,
            blur_tries: 0,
            no_blur: options.screenshot.is_some(),
            mounts_changed: {
                let changed = Arc::new(AtomicBool::new(false));
                if options.screenshot.is_none() {
                    fsextra::watch_mounts(ctx.clone(), changed.clone());
                }
                changed
            },
            remote_manager: None,
            apps: None,
            changed,
            changed_paths,
            reload_due: None,
            last_auto_reload: Instant::now(),
            index: None,
            index_told: None,
            thumbnails: None,
            thumbnail_limit_told: 0,
            thumbnail_limit_work: None,
            thumbnail_jobs: Jobs::default(),
            settings,
        };

        // Development builds can be given test connections (with their test passwords) in a file,
        // for trying remote storage against throwaway servers without touching saved settings.
        #[cfg(debug_assertions)]
        if let Some(file) = std::env::var_os("WAYPOINT_TEST_REMOTES") {
            if let Ok(list) = std::fs::read_to_string(&file).map(|text| serde_json::from_str::<Vec<(crate::remote::Profile, String)>>(&text)) {
                for (profile, secret) in list.unwrap_or_default() {
                    let _ = crate::remote::set_secret(&crate::remote::Profile { remember: false, ..profile.clone() }, &secret);
                    sh.settings.remotes.retain(|other| other.name != profile.name);
                    sh.settings.remotes.push(profile);
                }
                crate::remote::set_profiles(&sh.settings.remotes);
            }
        }
        let home = dirs::home_dir().filter(|p| p.is_dir()).unwrap_or_else(|| PathBuf::from(fsextra::COMPUTER));
        let start_layout = match (&options.start_dir, &sh.settings.startup) {
            (Some(_), _) => None,
            (None, Startup::LastSession) => {
                // The last session was the workspace in use then, so that one carries on.
                sh.workspace = saved.workspace.clone().filter(|name| sh.layouts.iter().any(|(n, _)| n == name));
                saved.session.clone()
            }
            (None, Startup::Layout(name)) => {
                let found = sh.layouts.iter().find(|(n, _)| n == name).map(|(_, l)| l.clone());
                sh.workspace = found.as_ref().map(|_| name.clone());
                found.or(saved.session.clone())
            }
            (None, _) => None,
        };
        let mut panels = Vec::new();
        let layout = match start_layout {
            Some(saved_layout) => {
                sh.show_sidebar = saved_layout.sidebar;
                restore_node(&saved_layout.root, &mut panels, &mut sh, &ctx)
            }
            None => {
                let dir = options.start_dir.clone().unwrap_or_else(|| match sh.settings.startup {
                    Startup::Computer => PathBuf::from(fsextra::COMPUTER),
                    _ => home,
                });
                let id = sh.take_panel_id();
                panels.push(Panel { id, tabs: vec![Pane::new(dir, &ctx)], active: 0, inspector: Inspector::new(false) });
                Node::Leaf(id)
            }
        };
        sh.active_panel = panels[0].id;
        if let Some(note) = sh.worker.history_note.clone() {
            sh.say(note, true);
        }

        App {
            panels,
            layout,
            sh,
            frames: crate::timings::Frames::new(),
            screenshot: options.screenshot.map(|target| ScreenshotRun {
                target,
                frame: 0,
                state: Arc::new(AtomicU8::new(0)),
                started: Instant::now(),
                first_frame: None,
                launch_to_first: None,
                busy: Duration::ZERO,
                #[cfg(debug_assertions)]
                steps: Default::default(),
                #[cfg(debug_assertions)]
                quiet_frames: 0,
            }),
            #[cfg(debug_assertions)]
            test_drive: crate::testdrive::TestDrive::from_env(),
        }
    }

    pub fn panel_index(&self, id: u64) -> usize {
        self.panels.iter().position(|panel| panel.id == id).unwrap_or(0)
    }

    pub fn panel(&self) -> &Panel {
        &self.panels[self.panel_index(self.sh.active_panel)]
    }

    pub fn panel_mut(&mut self) -> &mut Panel {
        let index = self.panel_index(self.sh.active_panel);
        &mut self.panels[index]
    }

    pub fn pane(&self) -> &Pane {
        self.panel().pane()
    }

    pub fn pane_mut(&mut self) -> &mut Pane {
        self.panel_mut().pane_mut()
    }

    pub fn snapshot_layout(&self) -> SavedLayout {
        SavedLayout { root: self.snapshot_node(&self.layout), sidebar: self.sh.show_sidebar, size: self.sh.window_size }
    }

    fn snapshot_node(&self, node: &Node) -> SavedNode {
        match node {
            Node::Leaf(id) => {
                SavedNode::Panel(saved_panel(&self.panels[self.panel_index(*id)]))
            }
            Node::Split { below, ratio, first, second } => SavedNode::Split {
                below: *below,
                ratio: *ratio,
                first: Box::new(self.snapshot_node(first)),
                second: Box::new(self.snapshot_node(second)),
            },
        }
    }

    pub fn load_layout(&mut self, saved: &SavedLayout, ctx: &egui::Context) {
        let mut panels = Vec::new();
        let layout = restore_node(&saved.root, &mut panels, &mut self.sh, ctx);
        self.panels = panels;
        self.layout = layout;
        self.sh.active_panel = self.panels[0].id;
        self.sh.show_sidebar = saved.sidebar;
        self.sh.modal = None;
        self.sh.rename = None;
        if let Some([width, height]) = saved.size {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(width, height)));
        }
    }

    /// Which saved view, if any, a folder wants.
    fn resolve_views(&mut self) {
        let sh = &self.sh;
        for panel in &mut self.panels {
            for pane in &mut panel.tabs {
                if !pane.needs_view {
                    continue;
                }
                pane.needs_view = false;
                if std::mem::take(&mut pane.restored_view) && crate::settings::view_for(&sh.folder_views, &pane.dir).is_none() {
                    // A tab coming back from a workspace keeps the view it was left with.
                    pane.mark_view_dirty();
                    continue;
                }
                let base = |columns: Vec<view::Column>| ViewSettings { columns, ..ViewSettings::default() };
                if fsextra::is_computer(&pane.dir) {
                    pane.view_settings = base(view::drive_columns());
                    pane.view_is_special = true;
                } else if fsextra::is_trash(&pane.dir) {
                    pane.view_settings = base(view::trash_columns());
                    pane.view_is_special = true;
                } else if let Some((saved, _)) = crate::settings::view_for(&sh.folder_views, &pane.dir).filter(|_| !pane.use_default_view) {
                    pane.view_settings = saved.view.clone();
                    pane.view_is_special = true;
                } else if pane.view_is_special {
                    // Otherwise the current view simply carries on into the next folder.
                    pane.view_settings = sh.default_view.clone();
                    pane.view_is_special = false;
                }
                pane.mark_view_dirty();
            }
        }
    }

    fn visible_dirs(&self) -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> =
            self.panels.iter().map(|panel| panel.pane().dir.clone()).filter(|dir| !fsextra::is_virtual(dir)).collect();
        dirs.sort();
        dirs.dedup();
        dirs
    }

    /// Watches only the folders on screen, and refreshes them when the disk changes.
    fn sync_watcher(&mut self, ctx: &egui::Context) {
        let wanted = self.visible_dirs();
        if wanted != self.sh.watched {
            if let Some(watcher) = &mut self.sh.watcher {
                for dir in &self.sh.watched {
                    let _ = watcher.unwatch(dir);
                }
                for dir in &wanted {
                    let _ = watcher.watch(dir, notify::RecursiveMode::NonRecursive);
                }
            }
            self.sh.watch_aliases = crate::fsguard::LinkAliases::for_paths(&wanted);
            self.sh.watched = wanted;
        }

        let now = Instant::now();
        if self.sh.changed.swap(false, Ordering::Relaxed) && self.sh.reload_due.is_none() {
            // A busy folder is refreshed less often the longer it takes to read.
            let slowest = self.panels.iter().map(|panel| panel.pane().list_took).max().unwrap_or_default();
            let gap = (slowest * 5).max(Duration::from_millis(200));
            let due = (now + Duration::from_millis(150)).max(self.sh.last_auto_reload + gap);
            self.sh.reload_due = Some(due);
            ctx.request_repaint_after(due - now);
        }
        if self.sh.reload_due.is_some_and(|due| now >= due) {
            self.sh.reload_due = None;
            self.sh.last_auto_reload = now;
            let changed: std::collections::HashSet<PathBuf> = self.sh.changed_paths.lock().map(|mut paths| std::mem::take(&mut *paths)).unwrap_or_default().into_iter().map(|path| self.sh.watch_aliases.shown(path)).collect();
            for panel in &mut self.panels {
                panel.pane_mut().folders_changed(&changed);
            }
            self.refresh_visible(ctx);
        }
    }

    /// Lists the folders on screen again. The inspector's preview follows by itself: it's read
    /// again only if the listing shows the file's size or modified time has changed.
    pub fn refresh_visible(&mut self, ctx: &egui::Context) {
        for panel in &mut self.panels {
            let pane = panel.pane_mut();
            if !pane.deep {
                pane.refresh(ctx);
            }
        }
    }

    fn poll_everything(&mut self, ctx: &egui::Context) {
        self.sh.loader.poll(ctx);
        self.poll_compare();
        self.sh.check_places(ctx);
        self.poll_mac_extras(ctx);
        if let Some(outcome) = self.sh.ejecting.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.sh.ejecting = None;
            match outcome {
                Ok(message) => self.sh.say(message, false),
                Err(message) => self.sh.say(message, true),
            }
            self.sh.scan_volumes(ctx);
        }
        while let Ok((text, is_error)) = self.sh.notes.1.try_recv() {
            self.sh.say(text, is_error);
        }
        if let Some(rx) = &self.sh.volumes_rx {
            if let Ok(volumes) = rx.try_recv() {
                self.sh.volumes = volumes;
                self.sh.volumes_rx = None;
            }
        }
        if self.sh.style_dirty {
            self.sh.style_dirty = false;
            self.sh.palette = theme::palette_for(&self.sh.settings, ctx);
            if theme::follow_fonts(ctx, &self.sh.settings, &self.sh.palette) {
                self.sh.extra_fonts_requested = false;
            }
            theme::apply_settings(&self.sh.settings, &self.sh.palette, ctx);
        }
        self.resolve_views();
        self.sh.sync_index();
        self.sh.follow_transfer_settings();
        self.sh.follow_thumbnail_settings(ctx);
        self.sh.say_once_thumbnails_are_kept();
        // Room on a share changes as files come and go, here or from another computer.
        if !self.sh.mounted.is_empty() && self.sh.share_scanned.elapsed() > SHARE_SPACE_EVERY {
            self.sh.scan_share_space(ctx);
        }
        if self.sh.mounts_changed.swap(false, Ordering::Relaxed) {
            // A drive came or went: the sidebar and any Computer tab show the new list.
            self.sh.scan_volumes(ctx);
            for panel in &mut self.panels {
                if fsextra::is_computer(&panel.pane().dir) {
                    panel.pane_mut().refresh(ctx);
                }
            }
        }
        if self.sh.remote_changed.swap(false, Ordering::Relaxed) {
            for panel in &mut self.panels {
                if crate::remote::is_remote(&panel.pane().dir) {
                    panel.pane_mut().refresh(ctx);
                }
            }
        }
        if self.sh.remotes_told != self.sh.settings.remotes {
            // Listing and copying happen on other threads, which look connections up there.
            crate::remote::set_profiles(&self.sh.settings.remotes);
            self.sh.remotes_told = self.sh.settings.remotes.clone();
        }
        self.follow_collections(ctx);
        if self.sh.index.is_none() {
            // The index was turned off: panels searching it go back to their own folder.
            for panel in &mut self.panels {
                for pane in &mut panel.tabs {
                    if pane.indexed {
                        pane.set_search_scope(crate::pane::SearchScope::Folder, &[], ctx);
                    }
                }
            }
        }

        let check_fonts = !self.sh.extra_fonts_requested;
        let mut needs_fonts = false;
        let opts = ListOptions {
            show_hidden: self.sh.settings.show_hidden,
            show_system: self.sh.settings.show_system,
            sort_recents: self.sh.settings.sort_recents,
            folder_sizes: self.sh.settings.folder_sizes,
            folder_sizes_hard_disk: self.sh.settings.folder_sizes_hard_disk,
            folder_sizes_network: self.sh.settings.folder_sizes_network,
            recents: &self.sh.recents_set,
        };
        for panel in &mut self.panels {
            for pane in &mut panel.tabs {
                needs_fonts |= pane.poll(&opts, ctx, check_fonts);
            }
        }
        if needs_fonts {
            self.sh.extra_fonts_requested = true;
            theme::load_extra_fonts(ctx.clone());
        }

        let finished = std::mem::take(&mut self.sh.worker.progress.lock().unwrap_or_else(std::sync::PoisonError::into_inner).finished);
        for result in finished {
            if result.undo.is_some() {
                self.sh.undo.push(result.id);
            }
            self.sh.say(result.message, result.errors > 0);
            self.refresh_visible(ctx);
        }

        if self.pane().rename_pending && !self.pane().loading {
            let pane = self.pane_mut();
            pane.rename_pending = false;
            if pane.selected_count == 1 {
                self.start_inline_rename();
            }
        }

        if self.sh.toast.as_ref().is_some_and(|t| Instant::now() >= t.until) {
            self.sh.toast = None;
        }
        if let Some(toast) = &self.sh.toast {
            ctx.request_repaint_after(toast.until.saturating_duration_since(Instant::now()));
        }

        let dir = self.pane().dir.clone();
        let wanted = (dir, self.sh.workspace.clone());
        if self.sh.title_for.as_ref() != Some(&wanted) {
            let title = match &wanted.1 {
                Some(workspace) => format!("{} — {workspace} — Waypoint", self.pane().title()),
                None => format!("{} — Waypoint", self.pane().title()),
            };
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
            self.sh.title_for = Some(wanted);
        }
        self.sh.window_size = ctx.input(|i| i.viewport().inner_rect.map(|r| [r.width(), r.height()]));
    }

    fn run_screenshot(&mut self, ctx: &egui::Context, frame_started: Instant) {
        const FRAMES: u32 = 120;
        const MAX_WAIT_FRAMES: u32 = 900;
        #[cfg(debug_assertions)]
        let driving = self.test_drive.as_ref().is_some_and(|d| !d.finished());
        #[cfg(not(debug_assertions))]
        let driving = false;
        let loading = driving || self.panels.iter().any(|panel| panel.pane().loading);
        #[cfg(debug_assertions)]
        let settled = !loading && !self.sh.loader.busy() && !self.sh.worker.progress.lock().is_ok_and(|progress| progress.running);
        let (list_took, items) = (self.pane().list_took, self.pane().view.len());
        let Some(run) = &mut self.screenshot else { return };
        run.frame += 1;
        run.busy += frame_started.elapsed();
        run.first_frame.get_or_insert_with(|| run.started.elapsed());
        if run.launch_to_first.is_none() {
            run.launch_to_first = crate::timings::since_launch();
        }
        ctx.request_repaint();
        #[cfg(debug_assertions)]
        let script_due = {
            if run.frame == 10 {
                let script = std::env::var("WAYPOINT_SCRIPT").unwrap_or_default();
                run.steps = script.split(',').filter(|s| !s.is_empty()).map(str::to_owned).collect();
            }
            run.quiet_frames = if settled { run.quiet_frames + 1 } else { 0 };
            !run.steps.is_empty()
        };
        // A script may wait for slow work, so it isn't cut off after a count of frames. The limit
        // on it is the one on every picture run: `main` exits with an error after two minutes.
        #[cfg(debug_assertions)]
        let loading = loading || script_due;
        #[cfg(debug_assertions)]
        let max_wait = if script_due { u32::MAX } else { MAX_WAIT_FRAMES };
        #[cfg(not(debug_assertions))]
        let max_wait = MAX_WAIT_FRAMES;

        match run.state.load(Ordering::Relaxed) {
            0 if run.frame >= FRAMES && (!loading || run.frame >= max_wait) => {
                run.state.store(1, Ordering::Relaxed);
                let target = run.target.clone();
                let state = run.state.clone();
                ctx.request_screenshot(move |image| {
                    let saved = save_png(&target, &image);
                    if let Err(error) = &saved {
                        eprintln!("Couldn't save the picture: {error}");
                    }
                    state.store(if saved.is_ok() { 2 } else { 3 }, Ordering::Relaxed);
                });
            }
            2 | 3 => {
                if let Some(path) = std::env::var_os("WAYPOINT_TIMINGS") {
                    let report = format!(
                        "launch to first frame: {:.1} ms\nfirst frame: {:.1} ms\nfolder read: {:.1} ms ({} items)\naverage ui time: {:.3} ms over {} frames\n",
                        run.launch_to_first.unwrap_or_default().as_secs_f64() * 1000.0,
                        run.first_frame.unwrap_or_default().as_secs_f64() * 1000.0,
                        list_took.as_secs_f64() * 1000.0,
                        items,
                        run.busy.as_secs_f64() * 1000.0 / run.frame as f64,
                        run.frame,
                    );
                    let _ = std::fs::write(path, report);
                }
                if run.state.load(Ordering::Relaxed) == 3 {
                    if let Some(store) = &self.sh.thumbnails {
                        store.flush();
                    }
                    std::process::exit(1);
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            _ => {}
        }
        #[cfg(debug_assertions)]
        if script_due {
            self.run_test_script(ctx);
        }
    }

    /// Development only: drives the window through a list of steps so each state can be pictured.
    /// `settle` holds the steps after it until nothing is loading, and `record:NAME` prints the
    /// folder, sharp picture and resize figures, so they can be read without a person.
    #[cfg(debug_assertions)]
    fn run_test_script(&mut self, ctx: &egui::Context) {
        /// Long enough for a new folder to be listed, drawn and its pictures asked for.
        const QUIET_FRAMES: u32 = 30;
        loop {
            let Some(run) = &mut self.screenshot else { return };
            if run.steps.front().is_some_and(|step| step == "settle") {
                if run.quiet_frames >= QUIET_FRAMES {
                    run.steps.pop_front();
                    run.quiet_frames = 0;
                }
                return;
            }
            let Some(step) = run.steps.pop_front() else { return };
            // Whatever this step starts has to be waited for afresh.
            run.quiet_frames = 0;
            let step = step.as_str();
            if let Some(text) = step.strip_prefix("filter:") {
                let pane = self.pane_mut();
                pane.filter = text.to_owned();
                pane.filter_changed(ctx);
            } else if let Some(zoom) = step.strip_prefix("zoom:") {
                ctx.set_pixels_per_point(zoom.parse().unwrap_or(1.0));
            } else if let Some(label) = step.strip_prefix("record:") {
                use crate::timings;
                let lines = timings::timing_lines("", None, 0, None, None, timings::folder_totals().as_ref(), timings::last_sharp(), timings::last_resize());
                eprintln!("record {label}: {}", lines[5..].join(" | "));
            } else if let Some(name) = step.strip_prefix("resize:") {
                match self.sh.settings.resize_presets.iter().find(|preset| preset.name == name).cloned() {
                    Some(preset) => self.resize_selected(preset),
                    None => eprintln!("No such size in test script: {name}"),
                }
            } else if step == "Down" {
                self.pane_mut().move_cursor(1, false);
            } else if step == "ExtendDown" {
                self.pane_mut().move_cursor(1, true);
            } else if let Some(command) = crate::commands::COMMANDS.iter().find(|c| format!("{:?}", c.action) == step) {
                self.run(command.action, ctx);
            } else {
                eprintln!("Unknown step in test script: {step}");
            }
        }
    }

    /// The timings overlay, while it's on. It describes the frames that are drawn anyway and
    /// never asks for another, so an idle window stays idle.
    fn show_timings(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        use crate::timings;
        if !timings::on() {
            return;
        }
        let now = Instant::now();
        // How long the frame before this one took, as the window library measured it.
        if let Some(seconds) = frame.info().cpu_usage {
            self.frames.push(now, seconds);
        }
        let lines = timings::timing_lines(
            &crate::render::in_use(),
            self.frames.summary(now).as_ref(),
            self.sh.loader.waiting(),
            timings::last_decode(),
            timings::last_handover(),
            timings::folder_totals().as_ref(),
            timings::last_sharp(),
            timings::last_resize(),
        );
        ui::overlays::timings_panel(ctx, &self.sh.palette, &lines);
    }

    /// Text copied in a text box goes to the system clipboard from here.
    fn forward_copied_text(&mut self, ctx: &egui::Context) {
        let copied: Vec<String> = ctx.output_mut(|output| {
            output
                .commands
                .iter()
                .filter_map(|command| match command {
                    egui::OutputCommand::CopyText(text) if text != CLIPBOARD_SEED => Some(text.clone()),
                    _ => None,
                })
                .collect()
        });
        for text in copied {
            self.sh.copy_text(text);
        }
    }
}

fn default_quick_commands() -> Vec<String> {
    [Action::NewFolder, Action::SplitRight, Action::ToggleInspector, Action::ToggleHidden, Action::Options]
        .iter()
        .map(|action| format!("{action:?}"))
        .collect()
}

impl Shared {
    /// Hands the copy settings to the transfer worker, and opens Transfers once a job has been
    /// running a couple of seconds (quick ones never show a window).
    fn follow_transfer_settings(&mut self) {
        let wanted = crate::fsops::TransferOptions {
            verify: self.settings.verify_copies,
            conflict: self.settings.on_conflict,
            limit: (self.settings.copy_speed_limit.max(0.0) as f64 * 1024.0 * 1024.0) as u64,
        };
        {
            let mut options = self.worker.options.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if *options != wanted {
                *options = wanted;
            }
        }
        let running = self.worker.running_id.load(Ordering::Relaxed);
        if running != 0 && running != self.transfers_shown_for && self.settings.show_long_transfers {
            let long = self.worker.transfers.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter().find(|transfer| transfer.id == running).and_then(|transfer| transfer.started).is_some_and(|started| started.elapsed() > Duration::from_secs(2));
            if long {
                self.transfers_shown_for = running;
                self.show_transfers = true;
            }
        }
    }

    /// Starts, stops or updates the search index to match the settings.
    fn sync_index(&mut self) {
        let settings = &self.settings.index;
        if !settings.enabled {
            // It saves on its own thread; the window doesn't wait for that.
            if let Some(index) = self.index.take() {
                index.turn_off();
            }
            self.index_told = None;
            return;
        }
        let wanted = (crate::index::config_for(settings), settings.paused);
        match &self.index {
            None => {
                let file = if cfg!(debug_assertions) && std::env::var_os("WAYPOINT_INDEX").is_some() { None } else { crate::index::default_file() };
                self.index = Some(crate::index::IndexService::start(wanted.0.clone(), file, wanted.1));
            }
            Some(index) if self.index_told.as_ref() != Some(&wanted) => {
                let told = self.index_told.as_ref();
                if told.is_none_or(|(config, _)| *config != wanted.0) {
                    index.configure(wanted.0.clone());
                }
                if told.is_none_or(|(_, paused)| *paused != wanted.1) {
                    index.set_paused(wanted.1);
                }
            }
            Some(_) => {}
        }
        self.index_told = Some(wanted);
    }

    /// Opens or closes the thumbnails kept between runs as the settings say, and gives them a new
    /// limit. The disk is only touched on other threads.
    fn follow_thumbnail_settings(&mut self, ctx: &egui::Context) {
        let limit = self.settings.thumbnail_limit_bytes();
        self.thumbnail_jobs.at_start(self.settings.keep_thumbnails, crate::thumbstore::folder());
        match &self.thumbnails {
            None if self.settings.keep_thumbnails => {
                // Switched back on while the folder is still being emptied: wait, or what's newly
                // kept could be removed with the rest.
                if self.thumbnail_jobs.busy() {
                    ctx.request_repaint_after(Duration::from_millis(100));
                    return;
                }
                let Some(folder) = crate::thumbstore::folder() else { return };
                let store = Arc::new(Store::open(folder, limit));
                Store::tend(&store);
                self.loader.set_store(Some(store.clone()));
                self.thumbnails = Some(store);
                self.thumbnail_limit_told = limit;
            }
            Some(store) if !self.settings.keep_thumbnails => {
                self.loader.set_store(None);
                let (notes, wake) = (self.notes.0.clone(), ctx.clone());
                self.thumbnail_jobs.switch_off(store.clone(), move |freed| {
                    let _ = notes.send((freed_text(&freed), false));
                    wake.request_repaint();
                });
                self.thumbnails = None;
            }
            Some(store) if self.thumbnail_limit_told != limit => {
                // One at a time, so an earlier limit can't be set after a later one.
                if self.thumbnail_limit_work.as_ref().is_some_and(|work| !work.is_finished()) {
                    ctx.request_repaint_after(Duration::from_millis(100));
                    return;
                }
                let store = store.clone();
                self.thumbnail_limit_work = Some(std::thread::spawn(move || store.set_limit(limit)));
                self.thumbnail_limit_told = limit;
            }
            _ => {}
        }
    }

    /// Trims or removes the kept thumbnails on another thread, and says what that freed.
    pub fn start_thumbnail_job(&mut self, job: ThumbJob, ctx: &egui::Context) {
        let Some(store) = self.thumbnails.clone() else {
            self.say("Thumbnails aren't being kept between runs", false);
            return;
        };
        let (notes, wake) = (self.notes.0.clone(), ctx.clone());
        let started = self.thumbnail_jobs.start(store, job, move |freed| {
            let _ = notes.send((freed_text(&freed), false));
            wake.request_repaint();
        });
        if !started {
            self.say("Still working on the thumbnails", false);
        }
    }

    /// The first time any thumbnail is kept, says so, and where to look. Never again.
    fn say_once_thumbnails_are_kept(&mut self) {
        if self.settings.keep_thumbnails && !self.settings.thumbnails_notice_shown && self.loader.first_stored() {
            self.toast = Some(kept_note());
            self.settings.thumbnails_notice_shown = true;
        }
    }

    /// The drives a search of whole drives covers: those chosen, or else every SSD.
    pub fn search_roots(&self) -> Vec<PathBuf> {
        self.volumes
            .iter()
            .filter(|volume| match &self.settings.search_drives {
                Some(chosen) => chosen.contains(&volume.place.path),
                None => volume.is_ssd(),
            })
            .map(|volume| volume.place.path.clone())
            .collect()
    }

    pub fn take_panel_id(&mut self) -> u64 {
        let id = self.next_panel_id;
        self.next_panel_id += 1;
        id
    }
}

/// The one-time note. It's long, so it stays up as long as an error does.
fn kept_note() -> Toast {
    let text = "Thumbnails are now kept between runs. Settings › Files and folders shows where, and can remove them.";
    Toast { text: text.to_owned(), is_error: false, until: Instant::now() + Duration::from_secs(8) }
}

/// One panel as it's saved: its tabs, which is active, which are pinned and how each shows its
/// folder.
pub fn saved_panel(panel: &Panel) -> SavedPanel {
    SavedPanel {
        tabs: panel.tabs.iter().map(|tab| tab.dir.clone()).collect(),
        active: panel.active,
        inspector: panel.inspector.open,
        pinned: if panel.pinned_count() > 0 { panel.tabs.iter().map(|tab| tab.pinned).collect() } else { Vec::new() },
        views: panel.tabs.iter().map(|tab| tab.view_settings.clone()).collect(),
    }
}

/// A panel made again from how it was saved. Tabs whose folders have gone are left out; pinned
/// ones come first; and each tab gets back the view it had, unless the place has its own (drives,
/// the trash, or a folder with a saved view).
pub fn panel_from_saved(saved: &SavedPanel, id: u64, ctx: &egui::Context) -> Panel {
    let usable = |dir: &PathBuf| fsextra::is_virtual(dir) || dir.is_dir() || crate::archive::is_archive_file(dir);
    let mut tabs = Vec::new();
    let mut active = None;
    for (at, dir) in saved.tabs.iter().enumerate().filter(|(_, dir)| usable(dir)) {
        let mut tab = Pane::new(dir.clone(), ctx);
        tab.pinned = saved.pinned.get(at).copied().unwrap_or(false);
        if let Some(view) = saved.views.get(at).filter(|_| !fsextra::is_virtual(dir)) {
            tab.view_settings = view.clone();
            tab.view_is_special = false;
            tab.restored_view = true;
        }
        if at == saved.active {
            active = Some(tab.uid);
        }
        tabs.push(tab);
    }
    // Pinned tabs come first, whatever the save said.
    tabs.sort_by_key(|tab| !tab.pinned);
    if tabs.is_empty() {
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from(fsextra::COMPUTER));
        tabs.push(Pane::new(home, ctx));
    }
    let active = active.and_then(|uid| tabs.iter().position(|tab| tab.uid == uid)).unwrap_or_else(|| saved.active.min(tabs.len() - 1));
    Panel { id, tabs, active, inspector: Inspector::new(saved.inspector) }
}

/// Keeps a workspace's new state under its name, in the place it already had in the list.
pub fn remember_workspace(layouts: &mut Vec<(String, SavedLayout)>, name: &str, layout: SavedLayout) {
    match layouts.iter_mut().find(|(existing, _)| existing == name) {
        Some((_, old)) => *old = layout,
        None => layouts.push((name.to_owned(), layout)),
    }
}

fn restore_node(node: &SavedNode,
 panels: &mut Vec<Panel>, sh: &mut Shared, ctx: &egui::Context) -> Node {
    match node {
        SavedNode::Panel(saved) => {
            let id = sh.take_panel_id();
            panels.push(panel_from_saved(saved, id, ctx));
            Node::Leaf(id)
        }
        SavedNode::Split { below, ratio, first, second } => Node::Split {
            below: *below,
            ratio: *ratio,
            first: Box::new(restore_node(first, panels, sh, ctx)),
            second: Box::new(restore_node(second, panels, sh, ctx)),
        },
    }
}

pub const SAVE_KEY: &str = "waypoint";

impl eframe::App for App {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        // See-through only where the Glass style's blur is behind; solid everywhere else, since
        // the window itself is see-through on a Mac.
        if self.sh.palette.frost { [0.0; 4] } else { self.sh.palette.side.to_normalized_gamma_f32() }
    }

    /// Runs even while the window is minimised, when `ui` doesn't.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // The new version is running and waits for this one, which still finishes any copying.
        if crate::update::reopened() && !self.sh.is_transferring() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let started = Instant::now();
        let ctx = ui.ctx().clone();
        if self.screenshot.is_none() {
            crate::update::window_is_up();
            if self.sh.settings.check_updates {
                crate::update::check(&ctx);
            } else {
                crate::update::stop();
            }
        }
        self.poll_everything(&ctx);
        self.sh.follow_blur(&ctx);
        self.sync_watcher(&ctx);
        self.handle_keys(&ctx);
        self.apply_requests(&ctx);
        ui::draw(self, ui);
        self.finish_rename(&ctx);
        self.apply_requests(&ctx);
        self.forward_copied_text(&ctx);
        self.show_timings(&ctx, frame);
        self.run_screenshot(&ctx, started);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        // Also called as Waypoint closes: the history's last changes are written before it goes.
        self.sh.worker.flush_history();
        if self.screenshot.is_some() {
            return;
        }
        // The workspace in use keeps how it was left, as switching away does.
        if self.sh.settings.keep_workspace_changes {
            if let Some(name) = self.sh.workspace.clone() {
                let layout = self.snapshot_layout();
                remember_workspace(&mut self.sh.layouts, &name, layout);
            }
        }
        let sh = &self.sh;
        let saved = Saved {
            settings: Some(sh.settings.clone()),
            session: Some(self.snapshot_layout()),
            layouts: sh.layouts.clone(),
            bookmarks: sh.bookmarks.clone(),
            recents: if sh.settings.store_recents == StoreRecents::Always { sh.recents.clone() } else { Vec::new() },
            default_view: Some(sh.default_view.clone()),
            folder_views: sh.folder_views.clone(),
            keys: sh.keymap.overrides.clone(),
            quick_commands: sh.quick_commands.clone(),
            collapsed_sections: sh.collapsed_sections.iter().cloned().collect(),
            menu_pins: sh.menu_pins.clone(),
            shares: sh.shares.clone(),
            saved_searches: sh.saved_searches.clone(),
            workspace: sh.workspace.clone(),
        };
        eframe::set_value(storage, SAVE_KEY, &saved);
    }

    /// Every way of closing ends here, a picture run's too. `save` is also called now and then
    /// while Waypoint runs, when writing the list of thumbnails would hold up the window.
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        crate::update::leave();
        self.sh.thumbnail_jobs.finish();
        if let Some(store) = &self.sh.thumbnails {
            store.flush();
        }
    }

    fn persist_egui_memory(&self) -> bool {
        false
    }

    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        #[cfg(debug_assertions)]
        if let Some(drive) = &mut self.test_drive {
            drive.feed(raw_input);
        }
        for event in &mut raw_input.events {
            match event {
                // Text boxes get what's really on the system clipboard.
                egui::Event::Paste(text) => {
                    *text = self.sh.clipboard.as_mut().and_then(|c| c.get_text().ok()).unwrap_or_default();
                }
                egui::Event::MouseWheel { delta, .. } if self.sh.settings.reverse_scroll => *delta = -*delta,
                _ => {}
            }
        }
    }
}

fn save_png(target: &Path, picture: &egui::ColorImage) -> Result<(), String> {
    if let Some(parent) = target.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let rgba: Vec<u8> = picture.pixels.iter().flat_map(|c| c.to_srgba_unmultiplied()).collect();
    let [width, height] = picture.size;
    let buffer = image::RgbaImage::from_raw(width as u32, height as u32, rgba).ok_or("bad picture size")?;
    buffer.save_with_format(target, image::ImageFormat::Png).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_note_about_kept_thumbnails_names_the_page_and_stays_up_as_long_as_an_error() {
        let before = Instant::now();
        let note = kept_note();
        assert_eq!(note.text, "Thumbnails are now kept between runs. Settings › Files and folders shows where, and can remove them.");
        assert!(!note.is_error);
        assert!(note.until >= before + Duration::from_secs(8) && note.until <= Instant::now() + Duration::from_secs(8));
    }

    fn leaves(node: &Node) -> Vec<u64> {
        let mut out = Vec::new();
        node.leaves(&mut out);
        out
    }

    #[test]
    fn panels_split_and_close_like_a_tree() {
        let mut layout = Node::Leaf(1);
        assert!(layout.split(1, 2, false));
        assert!(layout.split(2, 3, true));
        assert_eq!(leaves(&layout), [1, 2, 3]);

        assert!(layout.remove(2));
        assert_eq!(leaves(&layout), [1, 3]);
        assert!(layout.remove(1));
        assert_eq!(leaves(&layout), [3]);
        assert!(!layout.remove(3), "the last panel stays");
    }

    /// A panel of tabs on one empty folder, named so tests can tell them apart by id.
    fn panel_of(count: usize) -> (Panel, Vec<u64>) {
        let ctx = egui::Context::default();
        let tabs: Vec<Pane> = (0..count).map(|_| Pane::new(std::env::temp_dir(), &ctx)).collect();
        let ids = tabs.iter().map(|tab| tab.uid).collect();
        (Panel { id: 1, tabs, active: 0, inspector: Inspector::closed() }, ids)
    }

    fn order(panel: &Panel) -> Vec<u64> {
        panel.tabs.iter().map(|tab| tab.uid).collect()
    }

    #[test]
    fn pinned_tabs_stay_first_and_keep_their_order() {
        let (mut panel, ids) = panel_of(4);
        panel.active = 3;
        assert_eq!(panel.set_pinned(3, true), 0, "a pinned tab goes to the front");
        assert_eq!(panel.active, 0, "and stays the active one");
        assert_eq!(panel.set_pinned(3, true), 1, "the next joins the end of the pinned ones");
        assert_eq!(order(&panel), [ids[3], ids[2], ids[0], ids[1]]);
        assert_eq!(panel.pinned_count(), 2);

        assert_eq!(panel.move_tab(1, true), None, "a pinned tab can't move among the others");
        assert_eq!(panel.move_tab(2, false), None, "nor can another move among the pinned");
        assert_eq!(panel.move_tab(1, false), Some(0));
        let at = panel.insert_tab(0, Pane::new(std::env::temp_dir(), &egui::Context::default()));
        assert_eq!(at, 2, "a new tab never goes among the pinned ones");

        assert_eq!(panel.set_pinned(0, false), 1, "an unpinned tab becomes the first of the rest");
        assert_eq!(panel.pinned_count(), 1);
    }

    #[test]
    fn closing_many_tabs_spares_the_pinned_ones() {
        let (mut panel, _) = panel_of(4);
        panel.set_pinned(2, true);
        let (closing, spared) = panel.closable(|index| index != 1);
        assert_eq!(closing, [2, 3]);
        assert_eq!(spared, 1);
        let (closing, spared) = panel.closable(|_| true);
        assert_eq!((closing.len(), spared), (3, 1), "even closing everything leaves it");
    }

    #[test]
    fn pinned_tabs_are_saved_and_old_layouts_still_load() {
        let saved = SavedPanel { tabs: vec![PathBuf::from("/a"), PathBuf::from("/b")], active: 0, inspector: false, pinned: vec![true, false], views: Vec::new() };
        let back: SavedPanel = ron::from_str(&ron::ser::to_string(&saved).unwrap()).unwrap();
        assert_eq!(back.pinned, [true, false]);
        let old: SavedPanel = ron::from_str("(tabs: [\"/a\"], active: 0, inspector: true)").unwrap();
        assert!(old.pinned.is_empty(), "a save from before pinning has no pinned tabs");
    }

    #[test]
    fn a_workspace_comes_back_with_its_tabs_pins_and_views() {
        let ctx = egui::Context::default();
        let dirs: Vec<PathBuf> = (0..3)
            .map(|n| {
                let dir = std::env::temp_dir().join(format!("waypoint-workspace-{n}-{}", std::process::id()));
                std::fs::create_dir_all(&dir).unwrap();
                dir
            })
            .collect();
        let tabs = dirs.iter().map(|dir| Pane::new(dir.clone(), &ctx)).collect();
        let mut panel = Panel { id: 1, tabs, active: 1, inspector: Inspector::new(true) };
        panel.set_pinned(2, true);
        panel.pane_mut().view_settings.mode = view::ViewMode::Large;
        panel.pane_mut().view_settings.sort = fsops::SortKey::Extension;
        let active_dir = panel.pane().dir.clone();

        let layout = SavedLayout { root: SavedNode::Panel(saved_panel(&panel)), sidebar: false, size: None };
        let text = ron::ser::to_string(&layout).unwrap();
        let back: SavedLayout = ron::from_str(&text).unwrap();
        let SavedNode::Panel(saved) = &back.root else { panic!() };
        let restored = panel_from_saved(saved, 7, &ctx);
        assert_eq!(restored.tabs.iter().map(|tab| tab.dir.clone()).collect::<Vec<_>>(), [dirs[2].clone(), dirs[0].clone(), dirs[1].clone()]);
        assert!(restored.tabs[0].pinned && !restored.tabs[1].pinned);
        assert_eq!(restored.pane().dir, active_dir, "the same tab is active");
        assert_eq!(restored.tabs[2].view_settings.mode, view::ViewMode::Large, "each tab keeps its view");
        assert_eq!(restored.tabs[2].view_settings.sort, fsops::SortKey::Extension);
        assert!(restored.tabs[2].restored_view);
        assert!(restored.inspector.open);

        // A folder that's gone is left out, and the rest still load.
        std::fs::remove_dir_all(&dirs[0]).unwrap();
        let restored = panel_from_saved(saved, 8, &ctx);
        assert_eq!(restored.tabs.len(), 2);
        for dir in &dirs {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn layouts_saved_before_workspaces_still_load() {
        let old = "(root: Panel((tabs: [\"/a\", \"/b\"], active: 1, inspector: false)), sidebar: true, size: None)";
        let layout: SavedLayout = ron::from_str(old).unwrap();
        let SavedNode::Panel(saved) = layout.root else { panic!() };
        assert!(saved.views.is_empty() && saved.pinned.is_empty());
        let old_saved: Saved = ron::from_str("(layouts: [(\"work\", (root: Panel((tabs: [\"/a\"], active: 0, inspector: false)), sidebar: true, size: None))])").unwrap();
        assert_eq!(old_saved.layouts.len(), 1);
        assert_eq!(old_saved.workspace, None);
    }

    #[test]
    fn switching_workspaces_keeps_each_ones_place_in_the_list() {
        let layout = |sidebar| SavedLayout { root: SavedNode::Panel(SavedPanel { tabs: vec![], active: 0, inspector: false, pinned: vec![], views: vec![] }), sidebar, size: None };
        let mut layouts = vec![("home".to_owned(), layout(true)), ("work".to_owned(), layout(true))];
        remember_workspace(&mut layouts, "home", layout(false));
        assert_eq!(layouts.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["home", "work"]);
        assert!(!layouts[0].1.sidebar, "updated where it was");
        remember_workspace(&mut layouts, "photos", layout(true));
        assert_eq!(layouts.len(), 3);
    }

    #[test]
    fn evening_panels_gives_each_the_same_space() {
        let mut layout = Node::Leaf(1);
        layout.split(1, 2, false);
        layout.split(2, 3, false);
        layout.even();
        let Node::Split { ratio, second, .. } = &layout else { panic!() };
        assert!((ratio - 1.0 / 3.0).abs() < 0.001);
        let Node::Split { ratio: inner, .. } = &**second else { panic!() };
        assert!((inner - 0.5).abs() < 0.001);
    }
}
