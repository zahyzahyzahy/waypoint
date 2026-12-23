//! One folder view: what it lists, what's selected and where the keyboard cursor is.
//! Drawing lives in the `ui` folder.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use eframe::egui;

use crate::fsextra::{self, DirStats};
use crate::fsops::{self, CancelOnDrop, Entry, ListMsg, SortKey};
use crate::theme;
pub use crate::view::{GroupKey, ViewMode, ViewSettings};

/// Options that apply to every folder, passed in when a listing is worked out.
pub struct ListOptions<'a> {
    pub show_hidden: bool,
    pub show_system: bool,
    pub sort_recents: bool,
    pub folder_sizes: bool,
    pub folder_sizes_hard_disk: bool,
    pub folder_sizes_network: bool,
    /// Recently used paths and how recent each is, with 0 the latest.
    pub recents: &'a HashMap<PathBuf, u32>,
}

pub struct Group {
    pub label: String,
    /// Where its items start in `view`; a closed group has none there.
    pub start: usize,
    pub len: usize,
    pub total: usize,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum RowKind {
    Group(usize),
    Items { start: usize, len: usize },
}

#[derive(Clone, Copy)]
pub struct Row {
    pub top: f32,
    pub height: f32,
    pub kind: RowKind,
}

static NEXT_PANE: AtomicU64 = AtomicU64::new(1);

/// Where the filter box looks.
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum SearchScope {
    Folder,
    Subfolders,
    Drives,
    /// The search index, when it's turned on.
    Index,
}

pub struct Pane {
    /// When this folder was opened, for easing it in.
    pub shown_at: Instant,
    pub uid: u64,
    /// A pinned tab stays at the start and isn't closed along with others.
    pub pinned: bool,
    /// Showing a smart collection by this name: an index search that follows the index.
    pub collection: Option<String>,
    /// When the index last changed, as of this collection's last search.
    pub index_seen: Option<std::time::SystemTime>,
    /// The next search keeps what's listed until its results are in, as a refresh does.
    quiet_rerun: bool,
    /// Its view came back from a saved workspace and is to be kept as it is.
    pub restored_view: bool,
    pub dir: PathBuf,
    pub back: Vec<PathBuf>,
    pub forward: Vec<PathBuf>,
    /// The deepest folder visited along this path, shown faintly in the breadcrumbs.
    pub trail: Option<PathBuf>,
    pub view_settings: ViewSettings,
    pub needs_view: bool,
    /// The current view came from a saved view or a special place, so it shouldn't follow into other folders.
    pub view_is_special: bool,

    pub entries: Vec<Entry>,
    /// Indexes into `entries`: what's visible, in display order.
    pub view: Vec<u32>,
    pub groups: Vec<Group>,
    pub collapsed: HashSet<String>,
    pub view_generation: u64,
    pub error: Option<String>,
    pub loading: bool,
    list_rx: Option<Receiver<ListMsg>>,
    /// A refresh collects here and swaps in when complete, so the list never flickers.
    incoming: Vec<Entry>,
    refreshing: bool,
    list_started: Instant,
    pub list_took: Duration,

    pub filter: String,
    /// What the filter said when typing began, which Esc goes back to.
    pub filter_start: Option<String>,
    /// Shift+Enter left the box on purpose, so Backspace is free to leave the folder.
    pub filter_kept: bool,
    /// This folder has a saved view, but the default one was asked for.
    pub use_default_view: bool,
    /// Folders someone clicked the size of, worked out even where sizes are normally left alone.
    stats_requested: HashSet<PathBuf>,
    /// Sizes to do again because the folder changed. The old numbers stay until the new ones arrive.
    stats_stale: HashSet<PathBuf>,
    /// What's listed right now, for the buttons in the status bar.
    pub listed_folders: usize,
    pub listed_files: usize,
    pub pin_filter: bool,
    pub hidden_types: HashSet<String>,
    pub deep: bool,
    /// Unfinished copies left here by a copy that was cut off.
    pub leftovers: usize,
    /// Searching whole drives rather than below this folder. Only while `deep`.
    pub everywhere: bool,
    pub search_roots: Vec<PathBuf>,
    /// Searching the index rather than the disk. Only while `deep`.
    pub indexed: bool,
    index: Option<crate::index::IndexHandle>,
    pub index_sort: crate::index::ResultSort,
    /// The order last chosen for the index's results, which a clicked column with no order of its
    /// own in the index goes back to.
    index_chosen: crate::index::ResultSort,
    /// A column header was clicked while showing the index's results, so they're sorted by the
    /// view's column rather than shown in the index's order. Choosing an index order clears it.
    pub index_by_column: bool,
    /// What the search had to say about its results, such as how many there were.
    pub search_note: Option<String>,
    deep_guard: Option<CancelOnDrop>,
    deep_start_at: Option<Instant>,

    pub expanded: HashSet<PathBuf>,
    tree_rx: Vec<(PathBuf, u16, Receiver<ListMsg>, Vec<Entry>)>,
    /// Folders still to open for "open everything below".
    open_all: Vec<PathBuf>,

    stats_rx: Option<Receiver<(PathBuf, DirStats)>>,
    stats_guard: Option<CancelOnDrop>,
    stats_index: HashMap<PathBuf, u32>,

    pub cursor: Option<usize>,
    anchor: Option<usize>,
    pub selected_count: usize,
    /// Goes up whenever what's selected is counted again, so summaries of it can be kept until then.
    pub selection_generation: u64,
    pub selected_size: u64,
    pub hidden_count: usize,
    /// Everything in the folder added up, for the share-of-folder bars.
    pub total_size: u64,

    pub scroll_y: f32,
    pub viewport_h: f32,
    pub scroll_to: Option<usize>,
    pub center_on: Option<usize>,
    pub set_scroll: Option<f32>,
    pub columns: usize,
    pub rows: Vec<Row>,
    pub rows_key: (u64, usize, u32, usize),
    pub marquee_start: Option<egui::Pos2>,
    pub jump_text: String,
    pub jump_at: Option<Instant>,

    pending_select: Option<String>,
    pub rename_pending: bool,
    view_dirty: bool,
    last_rebuild: Instant,
}

impl Pane {
    pub fn new(dir: PathBuf, ctx: &egui::Context) -> Pane {
        let mut pane = Pane {
            uid: NEXT_PANE.fetch_add(1, Ordering::Relaxed),
            pinned: false,
            collection: None,
            index_seen: None,
            quiet_rerun: false,
            restored_view: false,
            dir: dir.clone(),
            back: Vec::new(),
            forward: Vec::new(),
            trail: None,
            view_settings: ViewSettings::default(),
            needs_view: true,
            view_is_special: true,
            entries: Vec::new(),
            view: Vec::new(),
            groups: Vec::new(),
            collapsed: HashSet::new(),
            view_generation: 0,
            error: None,
            loading: false,
            list_rx: None,
            incoming: Vec::new(),
            refreshing: false,
            list_started: Instant::now(),
            list_took: Duration::ZERO,
            filter: String::new(),
            pin_filter: false,
            hidden_types: HashSet::new(),
            deep: false,
            leftovers: 0,
            everywhere: false,
            search_roots: Vec::new(),
            indexed: false,
            index: None,
            index_sort: crate::index::ResultSort::Relevance,
            index_chosen: crate::index::ResultSort::Relevance,
            index_by_column: false,
            search_note: None,
            deep_guard: None,
            deep_start_at: None,
            expanded: HashSet::new(),
            tree_rx: Vec::new(),
            open_all: Vec::new(),
            stats_rx: None,
            stats_guard: None,
            stats_index: HashMap::new(),
            cursor: None,
            anchor: None,
            selected_count: 0,
            selection_generation: 0,
            selected_size: 0,
            hidden_count: 0,
            total_size: 0,
            scroll_y: 0.0,
            viewport_h: 400.0,
            scroll_to: None,
            center_on: None,
            set_scroll: None,
            columns: 1,
            rows: Vec::new(),
            rows_key: (u64::MAX, 0, 0, 0),
            marquee_start: None,
            jump_text: String::new(),
            jump_at: None,
            pending_select: None,
            rename_pending: false,
            view_dirty: false,
            last_rebuild: Instant::now(),
            shown_at: Instant::now(),
            filter_start: None,
            filter_kept: false,
            use_default_view: false,
            stats_requested: HashSet::new(),
            stats_stale: HashSet::new(),
            listed_folders: 0,
            listed_files: 0,
        };
        pane.load(dir, ctx);
        pane
    }

    /// Not a real folder, so nothing may be put in it or changed: also true for the top of an
    /// archive being browsed.
    pub fn is_virtual(&self) -> bool {
        fsextra::is_virtual(&self.dir) || crate::archive::is_archive_file(&self.dir)
    }

    /// The tab's title.
    pub fn title(&self) -> String {
        if let Some(name) = &self.collection {
            return name.clone();
        }
        if fsextra::is_computer(&self.dir) {
            return "Computer".to_owned();
        }
        if fsextra::is_trash(&self.dir) {
            return "Trash".to_owned();
        }
        if crate::github::is_github(&self.dir) {
            return crate::github::title(&self.dir);
        }
        if crate::remote::is_remote(&self.dir) {
            return crate::remote::title(&self.dir);
        }
        self.dir.file_name().map_or_else(|| self.dir.to_string_lossy().into_owned(), |n| n.to_string_lossy().into_owned())
    }

    fn load(&mut self, dir: PathBuf, ctx: &egui::Context) {
        if self.dir != dir {
            self.shown_at = Instant::now();
            self.filter_start = None;
            self.filter_kept = false;
            self.use_default_view = false;
            self.stats_requested.clear();
            self.stats_stale.clear();
        }
        self.dir = dir.clone();
        self.entries.clear();
        self.view.clear();
        self.groups.clear();
        self.view_generation += 1;
        self.incoming.clear();
        self.refreshing = false;
        self.error = None;
        self.search_note = None;
        self.cursor = None;
        self.anchor = None;
        self.selected_count = 0;
        self.selected_size = 0;
        self.hidden_count = 0;
        self.total_size = 0;
        self.set_scroll = Some(0.0);
        self.deep_guard = None;
        self.deep_start_at = None;
        self.tree_rx.clear();
        self.expanded.clear();
        self.open_all.clear();
        self.stats_rx = None;
        self.stats_guard = None;
        self.needs_view = true;
        crate::timings::note_folder_start();
        self.start_listing(dir, ctx);
    }

    fn start_listing(&mut self, dir: PathBuf, ctx: &egui::Context) {
        self.loading = true;
        self.list_started = Instant::now();
        self.list_rx = Some(fsops::spawn_list(dir, ctx.clone()));
    }

    fn note_trail(&mut self, dir: &Path) {
        let keep = self.trail.as_deref().is_some_and(|trail| trail.starts_with(dir));
        if !keep {
            self.trail = Some(dir.to_path_buf());
        }
    }

    /// Goes to a folder, remembering where we came from.
    pub fn navigate(&mut self, dir: PathBuf, ctx: &egui::Context) {
        if dir == self.dir && !self.deep {
            return;
        }
        let previous = std::mem::replace(&mut self.dir, dir.clone());
        self.back.push(previous);
        self.forward.clear();
        self.enter(dir, None, ctx);
    }

    fn enter(&mut self, dir: PathBuf, select: Option<String>, ctx: &egui::Context) {
        if !self.pin_filter {
            self.filter.clear();
        }
        self.deep = false;
        self.everywhere = false;
        self.indexed = false;
        self.collection = None;
        self.pending_select = select;
        self.note_trail(&dir);
        self.load(dir, ctx);
    }

    pub fn go_back(&mut self, ctx: &egui::Context) {
        if let Some(dir) = self.back.pop() {
            let leaving = std::mem::replace(&mut self.dir, dir.clone());
            let select = child_name_within(&leaving, &dir);
            self.forward.push(leaving);
            self.enter(dir, select, ctx);
        }
    }

    pub fn go_forward(&mut self, ctx: &egui::Context) {
        if let Some(dir) = self.forward.pop() {
            let leaving = std::mem::replace(&mut self.dir, dir.clone());
            self.back.push(leaving);
            self.enter(dir, None, ctx);
        }
    }

    pub fn can_go_up(&self) -> bool {
        !fsextra::is_computer(&self.dir)
    }

    /// From the top of a drive, "up" leads to the list of all drives.
    pub fn go_up(&mut self, ctx: &egui::Context) {
        if !self.can_go_up() {
            return;
        }
        let parent = if let Some(higher) = crate::github::parent(&self.dir).filter(|_| crate::github::is_github(&self.dir)) {
            higher
        } else if let Some(higher) = crate::remote::parent(&self.dir) {
            higher
        } else if self.is_virtual() {
            PathBuf::from(fsextra::COMPUTER)
        } else {
            self.dir.parent().map_or_else(|| PathBuf::from(fsextra::COMPUTER), Path::to_path_buf)
        };
        let select = child_name_within(&self.dir, &parent);
        let leaving = std::mem::replace(&mut self.dir, parent.clone());
        self.back.push(leaving);
        self.forward.clear();
        self.enter(parent, select, ctx);
    }

    /// Re-reads the folder, keeping selection and scroll position.
    pub fn refresh(&mut self, ctx: &egui::Context) {
        if self.deep {
            self.deep_start_at = Some(Instant::now());
            ctx.request_repaint();
            return;
        }
        // A listing still streaming in is simply restarted from a clean slate.
        if self.loading && !self.refreshing {
            self.entries.clear();
            self.view.clear();
            self.groups.clear();
            self.view_generation += 1;
        } else {
            self.refreshing = true;
            self.incoming.clear();
        }
        let dir = self.dir.clone();
        self.start_listing(dir, ctx);
    }

    /// Forgets folder sizes so they're worked out afresh: these folders, or all that are listed.
    pub fn refresh_stats(&mut self, only: Option<&[PathBuf]>, opts: &ListOptions, ctx: &egui::Context) {
        let targets: Vec<PathBuf> = match only {
            Some(paths) if !paths.is_empty() => paths.to_vec(),
            // A link is only followed if it's asked for by name.
            _ => self.entries.iter().filter(|e| e.is_dir && !e.is_link).map(|e| e.path.clone()).collect(),
        };
        fsextra::forget_stats(&targets);
        for entry in &mut self.entries {
            if targets.contains(&entry.path) {
                entry.stats = None;
            }
        }
        self.stats_requested.extend(targets);
        self.start_stats(opts, ctx);
    }

    /// The chosen folders, or the whole folder if nothing's chosen. With only files chosen there's
    /// nothing to do.
    pub fn refresh_chosen_stats(&mut self, opts: &ListOptions, ctx: &egui::Context) {
        let chosen: Vec<PathBuf> = self.selected_entries().filter(|e| e.is_dir).map(|e| e.path.clone()).collect();
        if chosen.is_empty() && self.selected_entries().next().is_some() {
            return;
        }
        self.refresh_stats(Some(&chosen), opts, ctx);
    }

    /// The disk says these changed. Folders that were quick to add up are done again when the list
    /// is next read; slow ones keep their numbers until asked.
    pub fn folders_changed(&mut self, changed: &HashSet<PathBuf>) {
        for entry in &self.entries {
            if entry.is_dir && entry.stats.is_some_and(|stats| !stats.is_slow()) && changed.contains(&entry.path) {
                self.stats_stale.insert(entry.path.clone());
            }
        }
    }

    /// Works out one folder's size, wherever it is.
    pub fn calculate_folder(&mut self, path: PathBuf, opts: &ListOptions, ctx: &egui::Context) {
        self.stats_requested.insert(path);
        self.start_stats(opts, ctx);
    }

    /// Being worked out right now.
    pub fn is_calculating(&self, path: &Path) -> bool {
        self.stats_rx.is_some() && self.stats_index.contains_key(path)
    }

    fn start_stats(&mut self, opts: &ListOptions, ctx: &egui::Context) {
        let wanted = opts.folder_sizes
            && match fsextra::disk_class(&self.dir) {
                fsextra::DiskClass::HardDisk => opts.folder_sizes_hard_disk,
                fsextra::DiskClass::Network => opts.folder_sizes_network,
                fsextra::DiskClass::Other => true,
            };
        if (!wanted && self.stats_requested.is_empty()) || fsextra::is_virtual(&self.dir) {
            return;
        }
        self.stats_index.clear();
        let mut missing = Vec::new();
        for (index, entry) in self.entries.iter_mut().enumerate() {
            if !entry.is_dir || !(self.stats_requested.contains(&entry.path) || (wanted && !entry.is_link)) {
                continue;
            }
            if let Some(stats) = fsextra::cached_stats(&entry.path) {
                entry.stats = Some(stats);
                if !self.stats_stale.contains(&entry.path) {
                    continue;
                }
            }
            self.stats_index.insert(entry.path.clone(), index as u32);
            missing.push(entry.path.clone());
        }
        self.view_dirty = true;
        if missing.is_empty() {
            self.stats_rx = None;
            self.stats_guard = None;
            return;
        }
        let (rx, guard) = fsextra::spawn_stats(missing, ctx.clone());
        self.stats_rx = Some(rx);
        self.stats_guard = Some(guard);
    }

    pub fn select_when_loaded(&mut self, name: String, then_rename: bool) {
        self.pending_select = Some(name);
        self.rename_pending = then_rename;
    }

    /// Lists everything below this folder as well. With a filter, this is a search.
    pub fn set_deep(&mut self, on: bool, ctx: &egui::Context) {
        if self.deep == on {
            return;
        }
        self.deep = on;
        if !on {
            self.everywhere = false;
            self.indexed = false;
            self.collection = None;
            self.search_note = None;
        }
        if on {
            self.deep_start_at = Some(Instant::now());
            ctx.request_repaint();
        } else {
            let dir = self.dir.clone();
            self.load(dir, ctx);
            self.needs_view = false;
            self.view_dirty = true;
        }
    }

    pub fn search_scope(&self) -> SearchScope {
        match (self.deep, self.everywhere, self.indexed) {
            (false, ..) => SearchScope::Folder,
            (true, _, true) => SearchScope::Index,
            (true, false, false) => SearchScope::Subfolders,
            (true, true, false) => SearchScope::Drives,
        }
    }

    /// Searches the index from now on, in this order. Searching again if the order changed.
    pub fn search_index(&mut self, index: crate::index::IndexHandle, sort: crate::index::ResultSort, ctx: &egui::Context) {
        self.index = Some(index);
        let resort = self.indexed && self.deep && self.index_sort != sort;
        self.index_sort = sort;
        self.index_chosen = sort;
        if std::mem::take(&mut self.index_by_column) {
            self.mark_view_dirty();
        }
        if resort {
            self.deep_start_at = Some(Instant::now());
            ctx.request_repaint();
        } else {
            self.set_search_scope(SearchScope::Index, &[], ctx);
        }
    }

    /// A column header was clicked while the index's results are shown: they're sorted by that
    /// column from now on. The index is asked again in the nearest of its own orders, so when it
    /// keeps only some of many, the ones kept are the first by that column. A column it has no
    /// order for goes back to the order last chosen, so the ones kept are the best matches rather
    /// than, say, the biggest shown as if they were the smallest. Searches typed afterwards keep
    /// asking in that order. Asking again costs a search, which takes milliseconds.
    pub fn sort_index_by_column(&mut self, key: crate::fsops::SortKey, ascending: bool, ctx: &egui::Context) {
        use crate::{fsops::SortKey, index::ResultSort};
        if !(self.deep && self.indexed) {
            return;
        }
        self.index_by_column = true;
        let wanted = match (key, ascending) {
            (SortKey::Name, true) => ResultSort::Name,
            (SortKey::Modified, false) => ResultSort::Modified,
            (SortKey::Size, false) => ResultSort::Size,
            _ => self.index_chosen,
        };
        if wanted != self.index_sort {
            self.index_sort = wanted;
            self.quiet_rerun = true;
            self.deep_start_at = Some(Instant::now());
            ctx.request_repaint();
        }
        self.mark_view_dirty();
    }

    /// Searches the index again without emptying the list first, for a collection whose results
    /// may have changed.
    pub fn rerun_quietly(&mut self, ctx: &egui::Context) {
        if self.deep && self.indexed && self.deep_start_at.is_none() && !self.loading {
            self.quiet_rerun = true;
            self.deep_start_at = Some(Instant::now());
            ctx.request_repaint();
        }
    }

    /// Switches where the filter box looks. `roots` are the drives, for a search of whole drives.
    /// The index can only be chosen once `search_index` has said which.
    pub fn set_search_scope(&mut self, scope: SearchScope, roots: &[PathBuf], ctx: &egui::Context) {
        if scope == SearchScope::Folder || (scope == SearchScope::Index && self.index.is_none()) {
            self.set_deep(false, ctx);
            return;
        }
        let everywhere = scope == SearchScope::Drives;
        let indexed = scope == SearchScope::Index;
        if self.deep && self.everywhere == everywhere && self.indexed == indexed && (!everywhere || self.search_roots == roots) {
            return;
        }
        self.everywhere = everywhere;
        self.indexed = indexed;
        if everywhere {
            self.search_roots = roots.to_vec();
        }
        if self.deep {
            self.deep_start_at = Some(Instant::now());
            ctx.request_repaint();
        } else {
            self.set_deep(true, ctx);
        }
    }

    /// The filter text changed.
    /// Esc in the filter box: back to what it said before this typing began.
    pub fn revert_filter(&mut self, ctx: &egui::Context) {
        let before = self.filter_start.take().unwrap_or_default();
        if self.deep && before.is_empty() {
            self.filter.clear();
            self.set_deep(false, ctx);
        } else if self.filter != before {
            self.filter = before;
            self.filter_changed(ctx);
        }
    }

    pub fn filter_changed(&mut self, ctx: &egui::Context) {
        // Changing what's searched for makes it an ordinary search, not the collection any more.
        self.collection = None;
        self.view_dirty = true;
        self.filter_kept = false;
        self.cursor = None;
        self.set_scroll = Some(0.0);
        if self.deep {
            // Waits for a pause in typing before starting a new walk.
            self.deep_start_at = Some(Instant::now() + Duration::from_millis(200));
            ctx.request_repaint_after(Duration::from_millis(200));
        }
    }

    /// A search is waiting for a pause in typing before it starts.
    #[cfg(test)]
    pub fn search_waiting(&self) -> bool {
        self.deep_start_at.is_some()
    }

    pub fn mark_view_dirty(&mut self) {
        self.view_dirty = true;
    }

    // --------------------------------------------------------------------------------------------
    // The tree view

    pub fn is_expanded(&self, path: &Path) -> bool {
        self.expanded.contains(path)
    }

    pub fn expand(&mut self, path: PathBuf, depth: u16, ctx: &egui::Context) {
        if self.expanded.insert(path.clone()) {
            self.request_children(path, depth, ctx);
        }
        self.view_dirty = true;
    }

    fn request_children(&mut self, path: PathBuf, depth: u16, ctx: &egui::Context) {
        let rx = fsops::spawn_list(path.clone(), ctx.clone());
        self.tree_rx.push((path, depth, rx, Vec::new()));
    }

    pub fn collapse(&mut self, path: &Path) {
        self.expanded.remove(path);
        self.view_dirty = true;
    }

    pub fn collapse_below(&mut self, path: &Path) {
        self.expanded.retain(|open| !open.starts_with(path));
        self.open_all.retain(|open| !open.starts_with(path));
        self.view_dirty = true;
    }

    pub fn expand_all_below(&mut self, path: PathBuf, depth: u16, ctx: &egui::Context) {
        self.open_all.push(path.clone());
        if self.expanded.contains(&path) {
            let children: Vec<(PathBuf, u16)> = self
                .entries
                .iter()
                .filter(|e| e.is_dir && !e.is_link && e.path.parent() == Some(path.as_path()))
                .map(|e| (e.path.clone(), e.depth))
                .collect();
            for (child, child_depth) in children {
                self.expand_all_below(child, child_depth, ctx);
            }
        } else {
            self.expand(path, depth, ctx);
        }
    }

    /// Slots a freshly listed folder's contents into the tree.
    fn accept_children(&mut self, parent: PathBuf, depth: u16, children: Vec<Entry>, opts: &ListOptions, ctx: &egui::Context) {
        const MOST_FOLDERS_OPENED_AT_ONCE: usize = 5000;
        let selected: HashSet<PathBuf> = self.entries.iter().filter(|e| e.selected).map(|e| e.path.clone()).collect();
        let cursor_path = self.cursor_entry().map(|e| e.path.clone());

        self.entries.retain(|e| e.depth == 0 || e.path.parent() != Some(parent.as_path()));
        let keep_opening = self.open_all.iter().any(|root| parent.starts_with(root)) && self.expanded.len() < MOST_FOLDERS_OPENED_AT_ONCE;
        let mut to_open = Vec::new();
        for mut child in children {
            child.depth = depth + 1;
            child.selected = selected.contains(&child.path);
            if keep_opening && child.is_dir && !child.is_link {
                to_open.push(child.path.clone());
            }
            self.entries.push(child);
        }
        for path in to_open {
            self.expand(path, depth + 1, ctx);
        }
        self.cursor = None;
        self.rebuild_view(opts);
        self.cursor = cursor_path.and_then(|path| self.view.iter().position(|&i| self.entries[i as usize].path == path));
    }

    fn poll_tree(&mut self, opts: &ListOptions, ctx: &egui::Context) {
        let mut finished = Vec::new();
        self.tree_rx.retain_mut(|(path, depth, rx, buffer)| {
            let mut done = false;
            while let Some(message) = fsops::next_message(rx) {
                match message {
                    ListMsg::Batch(batch) => buffer.extend(batch),
                    ListMsg::Note(_) => {}
                    ListMsg::Done(_) => {
                        done = true;
                        break;
                    }
                }
            }
            if done {
                finished.push((path.clone(), *depth, std::mem::take(buffer)));
            }
            !done
        });
        for (path, depth, children) in finished {
            self.accept_children(path, depth, children, opts, ctx);
        }
    }

    // --------------------------------------------------------------------------------------------

    /// Takes in loaded entries; returns true if a name was seen that needs the extra fonts.
    pub fn poll(&mut self, opts: &ListOptions, ctx: &egui::Context, check_fonts: bool) -> bool {
        let mut needs_fonts = false;
        if let Some(start_at) = self.deep_start_at {
            if Instant::now() >= start_at {
                self.deep_start_at = None;
                // A collection catching up with the index keeps its list, and selection, until
                // the new results are all in.
                let quiet = std::mem::take(&mut self.quiet_rerun) && self.indexed && !self.entries.is_empty();
                if !quiet {
                    self.entries.clear();
                    self.view.clear();
                    self.groups.clear();
                    self.view_generation += 1;
                    self.cursor = None;
                    self.anchor = None;
                    self.search_note = None;
                }
                self.stats_rx = None;
                self.stats_guard = None;
                let query = self.filter.trim().to_owned();
                self.refreshing = quiet;
                self.incoming.clear();
                self.list_started = Instant::now();
                self.error = None;
                let index = self.index.clone().filter(|_| self.indexed);
                if (self.everywhere || self.indexed) && (query.is_empty() || (self.everywhere && self.search_roots.is_empty())) {
                    // A whole drive, or the index, is only searched for something typed.
                    self.list_rx = None;
                    self.deep_guard = None;
                    self.loading = false;
                    self.view_dirty = true;
                } else if let Some(index) = index {
                    let (rx, guard) = index.search(query, self.index_sort, ctx.clone());
                    self.list_rx = Some(rx);
                    self.deep_guard = Some(guard);
                    self.loading = true;
                } else {
                    let (roots, relative_to) = if self.everywhere { (self.search_roots.clone(), None) } else { (vec![self.dir.clone()], Some(self.dir.clone())) };
                    let (rx, guard) = fsops::spawn_deep_search(roots, relative_to, query, ctx.clone());
                    self.list_rx = Some(rx);
                    self.deep_guard = Some(guard);
                    self.loading = true;
                }
            } else {
                ctx.request_repaint_after(Duration::from_millis(50));
            }
        }

        let mut done = false;
        if let Some(rx) = &self.list_rx {
            while let Some(message) = fsops::next_message(rx) {
                match message {
                    ListMsg::Batch(batch) => {
                        needs_fonts |= check_fonts && batch.iter().any(|e| theme::needs_extra_fonts(&e.name));
                        if self.refreshing {
                            self.incoming.extend(batch);
                        } else {
                            self.entries.extend(batch);
                            self.view_dirty = true;
                        }
                    }
                    ListMsg::Note(note) => self.search_note = Some(note),
                    ListMsg::Done(error) => {
                        self.error = error;
                        done = true;
                        break;
                    }
                }
            }
        }
        if done {
            self.list_rx = None;
            self.loading = false;
            self.leftovers = if self.deep { 0 } else { self.entries.iter().filter(|entry| fsops::is_abandoned(&entry.path)).count() };
            self.deep_guard = None;
            self.list_took = self.list_started.elapsed();
            self.view_dirty = true;
            if self.refreshing {
                self.refreshing = false;
                self.swap_in_refresh(opts, ctx);
            }
            if !self.deep {
                self.start_stats(opts, ctx);
            }
        }

        self.poll_tree(opts, ctx);
        let sizes_arrived = self.poll_stats();
        if sizes_arrived && self.sorting_uses_sizes() {
            self.view_dirty = true;
        } else if sizes_arrived {
            self.recount();
        }

        // While a huge folder streams in, re-sort a few times a second rather than for each batch.
        let busy = self.loading || self.stats_rx.is_some();
        let throttled = busy && !self.view.is_empty() && self.last_rebuild.elapsed() < Duration::from_millis(250);
        if self.view_dirty && !throttled {
            self.rebuild_view(opts);
        }
        if done {
            self.apply_pending_selection();
        }
        needs_fonts
    }

    fn sorting_uses_sizes(&self) -> bool {
        let view = &self.view_settings;
        matches!(view.sort, SortKey::Size | SortKey::Items) || matches!(view.group, GroupKey::Size | GroupKey::Items)
    }

    fn poll_stats(&mut self) -> bool {
        let Some(rx) = &self.stats_rx else { return false };
        let mut arrived = false;
        loop {
            match rx.try_recv() {
                Ok((path, stats)) => {
                    self.stats_stale.remove(&path);
                    if let Some(&index) = self.stats_index.get(&path) {
                        if let Some(entry) = self.entries.get_mut(index as usize).filter(|e| e.path == path) {
                            entry.stats = Some(stats);
                            arrived = true;
                        }
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.stats_rx = None;
                    self.stats_guard = None;
                    arrived = true;
                    break;
                }
            }
        }
        arrived
    }

    fn swap_in_refresh(&mut self, opts: &ListOptions, ctx: &egui::Context) {
        let selected: HashSet<PathBuf> = self.entries.iter().filter(|e| e.selected).map(|e| e.path.clone()).collect();
        let cursor_path = self.cursor_entry().map(|e| e.path.clone());
        let old_cursor = self.cursor;

        self.entries = std::mem::take(&mut self.incoming);
        for entry in &mut self.entries {
            entry.selected = selected.contains(&entry.path);
        }
        self.cursor = None;
        self.rebuild_view(opts);
        self.cursor = cursor_path.and_then(|path| self.view.iter().position(|&i| self.entries[i as usize].path == path));
        // The item under the cursor went away (say, it was deleted): land on its neighbour.
        if self.cursor.is_none() && !self.view.is_empty() {
            if let Some(old) = old_cursor {
                let at = old.min(self.view.len() - 1);
                self.cursor = Some(at);
                self.anchor = Some(at);
                if self.selected_count == 0 {
                    self.entries[self.view[at] as usize].selected = true;
                }
            }
        }
        self.recount();
        // Open tree folders are read again, deepest last.
        let mut open: Vec<PathBuf> = self.expanded.iter().cloned().collect();
        open.sort();
        let base = self.dir.components().count();
        for path in open {
            let depth = path.components().count().saturating_sub(base + 1) as u16;
            self.request_children(path, depth, ctx);
        }
    }

    fn apply_pending_selection(&mut self) {
        let Some(name) = self.pending_select.take() else { return };
        let found = self.view.iter().position(|&i| self.entries[i as usize].name == name);
        if let Some(at) = found {
            self.select_only(at);
            self.scroll_to = Some(at);
        } else {
            self.rename_pending = false;
        }
    }

    fn passes(&self, entry: &Entry, opts: &ListOptions) -> bool {
        let view = &self.view_settings;
        if (entry.hidden && !opts.show_hidden) || (entry.system && !opts.show_system) {
            return false;
        }
        if entry.is_dir { view.show_folders } else { view.show_files && !self.hidden_types.contains(entry.extension()) }
    }

    pub fn rebuild_view(&mut self, opts: &ListOptions) {
        self.view_dirty = false;
        self.last_rebuild = Instant::now();
        self.view_generation += 1;
        let cursor_entry = self.cursor.and_then(|at| self.view.get(at).copied());
        // The index has already matched and ordered its results; they're shown as they came,
        // unless a column header has been clicked since.
        let index_results = self.deep && self.indexed;
        let index_order = index_results && !self.index_by_column;
        let needle = if index_results { String::new() } else { self.filter.trim().to_lowercase() };

        for entry in &mut self.entries {
            entry.recent = opts.recents.contains_key(&entry.path);
        }
        let settings = self.view_settings.clone();
        let tree_mode = settings.mode == ViewMode::Tree && needle.is_empty() && !self.deep;
        // Filled in below for what's shown; empty for the rest, which are never compared.
        let mut name_keys: Vec<Vec<u8>> = Vec::new();
        let compare_entries = |a: &Entry, b: &Entry, names: &dyn Fn() -> std::cmp::Ordering| -> std::cmp::Ordering {
            let recent = if !opts.sort_recents {
                std::cmp::Ordering::Equal
            } else if a.recent && b.recent {
                // The latest used comes first.
                opts.recents.get(&a.path).cmp(&opts.recents.get(&b.path))
            } else {
                b.recent.cmp(&a.recent)
            };
            recent.then_with(|| fsops::compare_with_names(a, b, settings.sort, settings.ascending, settings.folder_order, names))
        };

        let mut hidden = 0;
        let mut shown: Vec<u32> = Vec::with_capacity(self.entries.len());
        let mut scores: Vec<i32> = Vec::new();
        let fuzzy = fsops::FuzzyNeedle::new(&needle);
        for (index, entry) in self.entries.iter().enumerate() {
            if tree_mode && entry.depth > 0 {
                continue;
            }
            if !self.passes(entry, opts) {
                hidden += 1;
                continue;
            }
            if needle.is_empty() {
                shown.push(index as u32);
            } else if let Some(score) = fuzzy.score(&entry.name) {
                shown.push(index as u32);
                scores.push(score);
            }
        }
        self.hidden_count = hidden;
        self.listed_folders = shown.iter().filter(|&&index| self.entries[index as usize].is_dir).count();
        self.listed_files = shown.len() - self.listed_folders;
        self.total_size = self.entries.iter().filter(|e| e.depth == 0).map(Entry::effective_size).sum();
        self.groups.clear();

        if !index_order {
            name_keys.resize(self.entries.len(), Vec::new());
            for &index in &shown {
                name_keys[index as usize] = fsops::natural_key(&self.entries[index as usize].name);
            }
            if tree_mode {
                for (index, entry) in self.entries.iter().enumerate() {
                    if entry.depth > 0 {
                        name_keys[index] = fsops::natural_key(&entry.name);
                    }
                }
            }
        }
        let entries = &self.entries;
        let compare = |a: u32, b: u32| -> std::cmp::Ordering {
            let (a, b) = (a as usize, b as usize);
            compare_entries(&entries[a], &entries[b], &|| name_keys[a].cmp(&name_keys[b]))
        };
        if !needle.is_empty() {
            // Best match first; ties fall back to the normal order.
            let mut scored: Vec<(i32, u32)> = scores.into_iter().zip(shown.iter().copied()).collect();
            scored.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| compare(a.1, b.1)));
            self.view = scored.into_iter().map(|(_, index)| index).collect();
        } else if index_order {
            self.view = shown;
        } else if tree_mode {
            self.view = self.tree_order(shown, opts, &compare);
        } else if settings.group != GroupKey::None {
            let (view, groups) = self.grouped_order(shown, &compare);
            self.view = view;
            self.groups = groups;
        } else {
            shown.sort_unstable_by(|&a, &b| compare(a, b));
            self.view = shown;
        }

        self.cursor = cursor_entry.and_then(|entry| self.view.iter().position(|&i| i == entry));
        self.anchor = self.cursor.or(self.anchor.filter(|a| *a < self.view.len()));
        if self.cursor.is_none() && (!needle.is_empty() || index_results) && !self.view.is_empty() {
            // While filtering, the best match is ready for Enter.
            self.cursor = Some(0);
            self.anchor = Some(0);
        }
        self.recount();
    }

    fn tree_order(&self, mut roots: Vec<u32>, opts: &ListOptions, compare: &impl Fn(u32, u32) -> std::cmp::Ordering) -> Vec<u32> {
        let entries = &self.entries;
        let mut children: HashMap<&Path, Vec<u32>> = HashMap::new();
        for (index, entry) in entries.iter().enumerate() {
            if entry.depth > 0 && self.passes(entry, opts) {
                if let Some(parent) = entry.path.parent() {
                    children.entry(parent).or_default().push(index as u32);
                }
            }
        }
        for list in children.values_mut() {
            list.sort_unstable_by(|&a, &b| compare(a, b));
        }
        roots.sort_unstable_by(|&a, &b| compare(a, b));
        let mut out = Vec::with_capacity(roots.len());
        let mut stack: Vec<u32> = roots.into_iter().rev().collect();
        while let Some(index) = stack.pop() {
            out.push(index);
            let entry = &entries[index as usize];
            if entry.is_dir && self.expanded.contains(&entry.path) {
                if let Some(list) = children.get(entry.path.as_path()) {
                    stack.extend(list.iter().rev());
                }
            }
        }
        out
    }

    fn grouped_order(&self, shown: Vec<u32>, compare: &impl Fn(u32, u32) -> std::cmp::Ordering) -> (Vec<u32>, Vec<Group>) {
        let now = chrono::Local::now();
        let (today, offset) = (now.date_naive(), *now.offset());
        let key = self.view_settings.group;
        let entries = &self.entries;
        let mut keyed: Vec<((i64, std::borrow::Cow<'static, str>), u32)> = shown
            .into_iter()
            .map(|index| (crate::view::group_of_at(&entries[index as usize], key, today, offset), index))
            .collect();
        keyed.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| compare(a.1, b.1)));

        let mut out = Vec::with_capacity(keyed.len());
        let mut groups: Vec<Group> = Vec::new();
        // Whether the current group is closed, looked up once per group rather than per item.
        let mut closed = false;
        for ((_, label), index) in keyed {
            if groups.last().is_none_or(|group| group.label != *label) {
                closed = self.collapsed.contains(label.as_ref());
                groups.push(Group { label: label.into_owned(), start: out.len(), len: 0, total: 0 });
            }
            let group = groups.last_mut().expect("just added");
            group.total += 1;
            if !closed {
                group.len += 1;
                out.push(index);
            }
        }
        (out, groups)
    }

    pub fn toggle_group(&mut self, label: &str) {
        if !self.collapsed.remove(label) {
            self.collapsed.insert(label.to_owned());
        }
        self.view_dirty = true;
    }

    pub fn collapse_all_groups(&mut self) {
        self.collapsed = self.groups.iter().map(|group| group.label.clone()).collect();
        self.view_dirty = true;
    }

    pub fn expand_all_groups(&mut self) {
        self.collapsed.clear();
        self.view_dirty = true;
    }

    /// Stacks group headers and rows of items, ready to draw. Only redone when something changed.
    pub fn layout_rows(&mut self, columns: usize, row_h: f32, group_h: f32) {
        let key = (self.view_generation, columns, (row_h * 8.0) as u32, self.view.len());
        if key == self.rows_key {
            return;
        }
        self.rows_key = key;
        self.rows.clear();
        if self.groups.is_empty() {
            add_items_after(&mut self.rows, 0.0, 0, self.view.len(), columns, row_h);
        } else {
            for (index, group) in self.groups.iter().enumerate() {
                let group_top = self.rows.last().map_or(0.0, |r| r.top + r.height);
                self.rows.push(Row { top: group_top, height: group_h, kind: RowKind::Group(index) });
                add_items_after(&mut self.rows, group_top + group_h, group.start, group.len, columns, row_h);
            }
        }
    }

    /// Total height of everything in the list.
    pub fn content_height(&self) -> f32 {
        self.rows.last().map_or(0.0, |row| row.top + row.height)
    }

    /// The row holding the item at this position in the view.
    pub fn row_of(&self, at: usize) -> Option<&Row> {
        let index = self.rows.partition_point(|row| match row.kind {
            RowKind::Items { start, .. } => start <= at,
            RowKind::Group(group) => self.groups[group].start <= at,
        });
        self.rows[..index].iter().rev().find(|row| matches!(row.kind, RowKind::Items { start, len } if start <= at && at < start + len))
    }

    pub fn recount(&mut self) {
        self.selection_generation += 1;
        let mut count = 0;
        let mut size = 0;
        for &index in &self.view {
            let entry = &self.entries[index as usize];
            if entry.selected {
                count += 1;
                size += entry.effective_size();
            }
        }
        self.selected_count = count;
        self.selected_size = size;
    }

    pub fn cursor_entry(&self) -> Option<&Entry> {
        self.cursor.and_then(|at| self.view.get(at)).map(|&i| &self.entries[i as usize])
    }

    pub fn selected_entries(&self) -> impl Iterator<Item = &Entry> {
        self.view.iter().map(|&i| &self.entries[i as usize]).filter(|e| e.selected)
    }

    /// Only ever what's visible: items hidden by a filter are never acted on by accident.
    pub fn selected_paths(&self) -> Vec<PathBuf> {
        self.selected_entries().map(|e| e.path.clone()).collect()
    }

    fn clear_flags(&mut self) {
        for entry in &mut self.entries {
            entry.selected = false;
        }
    }

    pub fn select_only(&mut self, at: usize) {
        self.clear_flags();
        if let Some(&index) = self.view.get(at) {
            self.entries[index as usize].selected = true;
            self.cursor = Some(at);
            self.anchor = Some(at);
        }
        self.recount();
    }

    pub fn toggle(&mut self, at: usize) {
        if let Some(&index) = self.view.get(at) {
            let entry = &mut self.entries[index as usize];
            entry.selected = !entry.selected;
            self.cursor = Some(at);
            self.anchor = Some(at);
        }
        self.recount();
    }

    pub fn select_range_to(&mut self, at: usize) {
        let anchor = self.anchor.unwrap_or(at).min(self.view.len().saturating_sub(1));
        self.clear_flags();
        let (low, high) = (anchor.min(at), anchor.max(at));
        for pos in low..=high.min(self.view.len().saturating_sub(1)) {
            let index = self.view[pos] as usize;
            self.entries[index].selected = true;
        }
        self.cursor = Some(at);
        self.anchor = Some(anchor);
        self.recount();
    }

    /// Selects exactly these positions, for dragging a rectangle.
    pub fn select_positions(&mut self, positions: impl Iterator<Item = usize>, keep_existing: bool) {
        if !keep_existing {
            self.clear_flags();
        }
        for at in positions {
            if let Some(&index) = self.view.get(at) {
                self.entries[index as usize].selected = true;
            }
        }
        self.recount();
    }

    /// Selects what's listed whose name fits the patterns, such as `*.jpg; *.png`. With `add`, it
    /// keeps what's selected already. Gives back how many matched.
    pub fn select_matching(&mut self, patterns: &str, add: bool) -> usize {
        let matching: Vec<usize> = self.view.iter().enumerate().filter(|(_, index)| crate::organize::matches_any(patterns, &self.entries[**index as usize].name)).map(|(at, _)| at).collect();
        let count = matching.len();
        self.select_positions(matching.into_iter(), add);
        count
    }

    pub fn select_all(&mut self) {

        for pos in 0..self.view.len() {
            let index = self.view[pos] as usize;
            self.entries[index].selected = true;
        }
        self.recount();
    }

    pub fn select_none(&mut self) {
        self.clear_flags();
        self.recount();
    }

    pub fn invert_selection(&mut self) {
        for pos in 0..self.view.len() {
            let index = self.view[pos] as usize;
            let entry = &mut self.entries[index];
            entry.selected = !entry.selected;
        }
        self.recount();
    }

    /// Moves the keyboard cursor by a number of positions. With `extend`, grows the selection.
    pub fn move_cursor(&mut self, delta: isize, extend: bool) {
        if self.view.is_empty() {
            return;
        }
        let last = self.view.len() as isize - 1;
        let target = match self.cursor {
            Some(at) => (at as isize + delta).clamp(0, last),
            None if delta < 0 => last,
            None => 0,
        } as usize;
        self.cursor_to(target, extend);
    }

    /// Moves the highlight without touching what's selected.
    pub fn move_cursor_only(&mut self, delta: isize) {
        if self.view.is_empty() {
            return;
        }
        let last = self.view.len() as isize - 1;
        let target = self.cursor.map_or(0, |at| (at as isize + delta).clamp(0, last)) as usize;
        self.cursor = Some(target);
        self.anchor = Some(target);
        self.scroll_to = Some(target);
    }

    pub fn cursor_to(&mut self, target: usize, extend: bool) {
        if self.view.is_empty() {
            return;
        }
        let target = target.min(self.view.len() - 1);
        if extend {
            self.select_range_to(target);
        } else {
            self.select_only(target);
        }
        self.scroll_to = Some(target);
    }

    /// Jumps to the next item whose name starts with what's been typed.
    pub fn jump_to_typed(&mut self, typed: &str) {
        const PAUSE_BEFORE_NEW_WORD: Duration = Duration::from_millis(900);
        if self.jump_at.is_none_or(|at| at.elapsed() > PAUSE_BEFORE_NEW_WORD) {
            self.jump_text.clear();
        }
        self.jump_text.push_str(&typed.to_lowercase());
        self.jump_at = Some(Instant::now());
        let found = self.view.iter().position(|&i| self.entries[i as usize].lower.starts_with(&self.jump_text));
        if let Some(at) = found {
            self.cursor_to(at, false);
        }
    }

    /// All the extensions in this listing with how many of each, for the types dropdown.
    pub fn type_counts(&self) -> Vec<(String, usize)> {
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for entry in self.entries.iter().filter(|e| !e.is_dir) {
            *counts.entry(entry.extension()).or_default() += 1;
        }
        let mut list: Vec<(String, usize)> = counts.into_iter().map(|(ext, n)| (ext.to_owned(), n)).collect();
        list.sort();
        list
    }
}

/// Lays out one group's items below its header.
fn add_items_after(rows: &mut Vec<Row>, mut top: f32, start: usize, len: usize, columns: usize, row_h: f32) {
    let mut at = start;
    while at < start + len {
        let count = columns.min(start + len - at);
        rows.push(Row { top, height: row_h, kind: RowKind::Items { start: at, len: count } });
        top += row_h;
        at += count;
    }
}

/// `C:\a\b\c` within `C:\a` gives `b`, so the folder we came from is selected on the way back up.
fn child_name_within(path: &Path, ancestor: &Path) -> Option<String> {
    if fsextra::is_computer(ancestor) {
        return None;
    }
    let rest = path.strip_prefix(ancestor).ok()?;
    rest.components().next().map(|c| c.as_os_str().to_string_lossy().into_owned())
}

#[cfg(test)]
#[path = "pane_tests.rs"]
mod tests;
