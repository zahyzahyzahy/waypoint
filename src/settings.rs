//! Everything the person can change in Options, plus what's remembered between runs.

use std::collections::HashMap;
use std::path::PathBuf;

use crate::pane::ViewSettings;
use crate::resize::{ResizeFit, ResizePreset};

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum CharacterKeys {
    /// Letters start filtering the folder.
    Filter,
    /// Letters jump to the item whose name starts with them.
    Jump,
    /// Letters trigger whatever key they're assigned to.
    Hotkeys,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum InspectorSide {
    Auto,
    Right,
    Below,
}

#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum Startup {
    LastSession,
    Home,
    Computer,
    Layout(String),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum NewTabPlace {
    Current,
    Home,
    Computer,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum StoreRecents {
    Off,
    ThisRun,
    Always,
}

/// What one kind of right-click menu leaves out, and everything it's been seen to hold, which
/// includes commands other programs add to the system's menu.
#[derive(Clone, Default, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MenuChoices {
    pub hidden: Vec<String>,
    pub known: Vec<(String, String)>,
}

impl MenuChoices {
    pub fn is_hidden(&self, id: &str) -> bool {
        self.hidden.iter().any(|hidden| hidden == id)
    }

    pub fn set_hidden(&mut self, id: &str, hidden: bool) {
        self.hidden.retain(|old| old != id);
        if hidden {
            self.hidden.push(id.to_owned());
        }
    }

    pub fn note(&mut self, id: &str, label: &str) {
        const MOST_REMEMBERED: usize = 300;
        if self.known.len() < MOST_REMEMBERED && !self.known.iter().any(|(known, _)| known == id) {
            self.known.push((id.to_owned(), label.to_owned()));
        }
    }
}

/// When pictures get thumbnails.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LoadThumbnails {
    Never,
    LocalDisk,
    Always,
}

#[derive(Clone, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Settings {
    /// In points, 8 to 32.
    pub font_size: f32,
    /// Scales everything in the window, in percent.
    pub ui_zoom: f32,
    /// The font files chosen in Settings. Empty means the system's font.
    pub ui_font: String,
    pub mono_font: String,
    /// Added above and below each row, 1 to 10.
    pub spacing: f32,
    /// The two settings Motion was before it had four choices. Still read from older saves, and
    /// still written, so an older Waypoint reading these settings moves as much as it can.
    pub animations: bool,
    pub lively_motion: bool,
    /// How much moves. Nothing here means a save from before this was a setting.
    pub motion: Option<Motion>,
    /// The icon pack's name, from theme::ICON_PACKS.
    pub icon_pack: String,
    pub round_corners: bool,
    pub follow_system_theme: bool,
    pub scheme: String,
    pub light_scheme: String,
    pub dark_scheme: String,
    pub custom_colors: HashMap<String, [u8; 3]>,
    pub alternating_rows: bool,
    /// How strongly a panel without focus shows through, in percent.
    pub inactive_opacity: f32,
    pub show_extension: bool,
    pub compact_paths: bool,
    pub breadcrumb_trail: bool,
    pub show_hidden: bool,
    pub show_system: bool,
    pub thumbnails: bool,
    pub thumbnails_network: bool,
    /// Thumbnails are kept on disk, so a folder seen before shows them straight away.
    pub keep_thumbnails: bool,
    /// How many megabytes they may take; [`THUMBNAIL_LIMIT_RANGE`].
    pub thumbnail_limit_mb: u32,
    /// Whether it's been said once that thumbnails are kept, and where.
    pub thumbnails_notice_shown: bool,
    /// Animated GIFs and WebPs move in the inspector and under the pointer.
    pub play_animations: bool,
    pub store_recents: StoreRecents,
    pub highlight_recents: bool,
    pub sort_recents: bool,
    pub tooltips: bool,
    /// Asks GitHub, each time the app starts, whether a newer version is out.
    pub check_updates: bool,
    pub folder_sizes: bool,
    pub folder_sizes_hard_disk: bool,
    pub folder_sizes_network: bool,
    pub selection_boxes: bool,
    pub single_click: bool,
    pub single_click_folders_only: bool,
    pub hover_select: bool,
    pub underline_hover: bool,
    pub double_click_parent: bool,
    pub scroll_past_end: bool,
    pub reverse_scroll: bool,
    pub character_keys: CharacterKeys,
    /// On a Mac, whether the space bar opens Quick Look rather than the inspector.
    pub space_quick_look: bool,
    /// Sidebar sections turned off.
    pub hidden_sections: Vec<String>,
    /// Which round of default changes this person's settings have been through.
    pub defaults_version: u32,
    pub inspector_side: InspectorSide,
    pub inspector_font: f32,
    /// Between a tree's arrows and the checkboxes beside them.
    pub tree_gap: f32,
    /// The drives a search of whole drives covers. None means every SSD.
    pub search_drives: Option<Vec<PathBuf>>,
    pub resize_presets: Vec<ResizePreset>,
    pub resize_fit: ResizeFit,
    /// Leaves pictures alone that are already smaller than the size chosen.
    pub resize_shrink_only: bool,
    pub resize_jpeg_quality: u8,
    /// What's left out of the right-click menus.
    pub menu_files: MenuChoices,
    pub menu_folders: MenuChoices,
    /// On a Mac, the system's icons for apps and files.
    pub system_icons: bool,
    /// On a Mac, Return renames as it does in Finder. Cmd and Down still opens.
    pub return_renames: bool,
    pub startup: Startup,
    pub new_tab: NewTabPlace,
    pub index: IndexSettings,
    /// Saved remote connections (SFTP, FTP, WebDAV, S3). Their passwords are never kept here.
    pub remotes: Vec<crate::remote::Profile>,
    /// Each copied file is read back and compared with its original before it counts as copied.
    pub verify_copies: bool,
    /// What a copy or move does when the name is taken where it's going.
    pub on_conflict: crate::fsops::Conflict,
    /// Megabytes a second copies may use; 0 for as fast as possible.
    pub copy_speed_limit: f32,
    /// The Transfers window opens by itself when a job takes more than a couple of seconds.
    pub show_long_transfers: bool,
    /// The rules for organizing files, in the order they're checked.
    pub organize_rules: Vec<crate::organize::Rule>,
    /// Switching away from a workspace, or closing, keeps how it was left.
    pub keep_workspace_changes: bool,
}

/// The optional search index.
#[derive(Clone, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct IndexSettings {
    pub enabled: bool,
    /// The folders and drives indexed. Empty means the home folder.
    pub roots: Vec<PathBuf>,
    /// Folder names, or full paths, that are left out.
    pub exclude_folders: Vec<String>,
    /// File endings that are left out, without the dot.
    pub exclude_extensions: Vec<String>,
    /// Also keeps the words inside small text files and office documents, for `content:` searches.
    pub contents: bool,
    pub paused: bool,
    pub sort: crate::index::ResultSort,
}

impl Default for IndexSettings {
    fn default() -> Self {
        IndexSettings {
            enabled: false,
            roots: Vec::new(),
            exclude_folders: crate::index::default_exclusions(),
            exclude_extensions: Vec::new(),
            contents: false,
            paused: false,
            sort: crate::index::ResultSort::Relevance,
        }
    }
}

impl IndexSettings {
    /// The folders indexed: those chosen, or else the home folder.
    pub fn chosen_roots(&self) -> Vec<PathBuf> {
        if self.roots.is_empty() {
            dirs::home_dir().into_iter().collect()
        } else {
            self.roots.clone()
        }
    }
}

/// How much moves as things open, change and settle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Motion {
    Off,
    /// Fades only: nothing slides, grows or shrinks.
    Reduced,
    #[default]
    Fast,
    /// Springy, and a little slower so the spring can be seen.
    Lively,
}

const IS_MAC: bool = cfg!(target_os = "macos");
/// A Mac's text looks right a little larger: its usual interface size is 13 pixels, not 12.
pub const DEFAULT_FONT_SIZE: f32 = if IS_MAC { 10.0 } else { 9.0 };
const CURRENT_DEFAULTS: u32 = 5;
pub const UI_ZOOM_RANGE: std::ops::RangeInclusive<f32> = 50.0..=250.0;
pub const SIDEBAR_SECTIONS: &[&str] = &["Bookmarks", "Saved searches", "Collections", "Storage", "Network", "GitHub", "Places", "Recent", "Open tabs"];
pub const DEFAULT_SPACING: f32 = 4.0;
/// In megabytes.
pub const THUMBNAIL_LIMIT_RANGE: std::ops::RangeInclusive<u32> = 50..=20_000;
pub const DEFAULT_TREE_GAP: f32 = 10.0;
pub const TREE_GAP_RANGE: std::ops::RangeInclusive<f32> = 0.0..=30.0;
pub const FONT_SIZE_RANGE: std::ops::RangeInclusive<f32> = 8.0..=32.0;
pub const SPACING_RANGE: std::ops::RangeInclusive<f32> = 1.0..=10.0;

impl Settings {
    pub fn load_thumbnails(&self) -> LoadThumbnails {
        match (self.thumbnails, self.thumbnails_network) {
            (false, _) => LoadThumbnails::Never,
            (true, false) => LoadThumbnails::LocalDisk,
            (true, true) => LoadThumbnails::Always,
        }
    }

    pub fn set_load_thumbnails(&mut self, choice: LoadThumbnails) {
        self.thumbnails = choice != LoadThumbnails::Never;
        self.thumbnails_network = choice == LoadThumbnails::Always;
    }

    /// How many bytes the thumbnails kept between runs may take.
    pub fn thumbnail_limit_bytes(&self) -> u64 {
        u64::from(self.thumbnail_limit_mb.clamp(*THUMBNAIL_LIMIT_RANGE.start(), *THUMBNAIL_LIMIT_RANGE.end())) << 20
    }

    /// How much moves: what was chosen, or for an older save what its two settings come to.
    /// Gentle, as it was called, is Fast now.
    pub fn motion_level(&self) -> Motion {
        self.motion.unwrap_or(if !self.animations {
            Motion::Off
        } else if self.lively_motion {
            Motion::Lively
        } else {
            Motion::Fast
        })
    }

    pub fn set_motion(&mut self, level: Motion) {
        self.motion = Some(level);
        self.animations = level != Motion::Off;
        self.lively_motion = level == Motion::Lively;
    }

    /// Gives settings saved by an older version the look newer ones start with.
    pub fn bring_up_to_date(&mut self) {
        if self.defaults_version < 1 && IS_MAC {
            let fresh = Settings::default();
            self.follow_system_theme = fresh.follow_system_theme;
            self.scheme = fresh.scheme;
            self.light_scheme = fresh.light_scheme;
            self.dark_scheme = fresh.dark_scheme;
            self.font_size = fresh.font_size;
        }
        // Ledger became the default: anyone still on the old stock schemes, or on Mist, the
        // default before it, moves to Ledger. Other schemes someone chose themself are left alone.
        if self.defaults_version < 4 {
            let stock: &[&str] = if self.defaults_version < 3 { &["Mac Dark", "Mac Light", "Harbor", "Paper"] } else { &[] };
            let was_default = |scheme: &str| stock.contains(&scheme) || scheme.starts_with("Mist ");
            if was_default(&self.light_scheme) && was_default(&self.dark_scheme) && was_default(&self.scheme) {
                if let Some(ledger) = crate::theme::STYLES.iter().find(|style| style.name == "Ledger") {
                    ledger.choose(self);
                }
            }
        }
        // Carbon became the default after Ledger: anyone still on Ledger, which nobody had to
        // choose, moves to it. Every other look was chosen, so it stays.
        if self.defaults_version < 5 {
            let was_default = |scheme: &str| scheme.starts_with("Ledger ");
            if was_default(&self.light_scheme) && was_default(&self.dark_scheme) && was_default(&self.scheme) {
                if let Some(carbon) = crate::theme::STYLES.iter().find(|style| style.name == "Carbon") {
                    carbon.choose(self);
                }
            }
        }
        self.defaults_version = CURRENT_DEFAULTS;
    }

    /// The interface is laid out for 13.5 point text, so this turns the chosen size into a scale.
    pub fn ui_scale(&self) -> f32 {
        self.font_size * 4.0 / 3.0 / 13.5 * self.ui_zoom / 100.0
    }
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            font_size: DEFAULT_FONT_SIZE,
            ui_zoom: 100.0,
            ui_font: String::new(),
            mono_font: String::new(),
            spacing: DEFAULT_SPACING,
            animations: true,
            lively_motion: false,
            motion: None,
            icon_pack: "Phosphor".to_owned(),
            round_corners: true,
            follow_system_theme: IS_MAC,
            scheme: "Carbon Dark".to_owned(),
            light_scheme: "Carbon Light".to_owned(),
            dark_scheme: "Carbon Dark".to_owned(),
            custom_colors: HashMap::new(),
            alternating_rows: true,
            inactive_opacity: 60.0,
            show_extension: true,
            compact_paths: true,
            breadcrumb_trail: true,
            show_hidden: false,
            show_system: false,
            thumbnails: true,
            thumbnails_network: false,
            keep_thumbnails: true,
            thumbnail_limit_mb: 500,
            thumbnails_notice_shown: false,
            play_animations: true,
            store_recents: StoreRecents::Always,
            highlight_recents: false,
            sort_recents: false,
            tooltips: true,
            check_updates: true,
            folder_sizes: true,
            folder_sizes_hard_disk: false,
            folder_sizes_network: false,
            selection_boxes: true,
            single_click: false,
            single_click_folders_only: false,
            hover_select: false,
            underline_hover: true,
            double_click_parent: false,
            scroll_past_end: false,
            reverse_scroll: false,
            character_keys: CharacterKeys::Filter,
            space_quick_look: true,
            hidden_sections: Vec::new(),
            defaults_version: CURRENT_DEFAULTS,
            inspector_side: InspectorSide::Auto,
            inspector_font: 10.0,
            tree_gap: DEFAULT_TREE_GAP,
            search_drives: None,
            resize_presets: crate::resize::standard_presets(),
            resize_fit: ResizeFit::Fit,
            resize_shrink_only: true,
            resize_jpeg_quality: 90,
            menu_files: MenuChoices::default(),
            menu_folders: MenuChoices::default(),
            system_icons: true,
            return_renames: false,
            startup: Startup::LastSession,
            new_tab: NewTabPlace::Current,
            index: IndexSettings::default(),
            remotes: Vec::new(),
            verify_copies: false,
            on_conflict: crate::fsops::Conflict::KeepBoth,
            copy_speed_limit: 0.0,
            show_long_transfers: true,
            organize_rules: Vec::new(),
            keep_workspace_changes: true,
        }
    }
}

/// A shared folder to offer in the sidebar. Its password is never kept.
#[derive(Clone, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub struct SavedShare {
    pub address: String,
    pub user: String,
}

/// A search kept by name: what was typed, where it looked and which file types were hidden. A
/// smart collection is one that searches the index, shown as a folder whose results follow the
/// index as it changes.
#[derive(Clone, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SavedSearch {
    pub name: String,
    pub text: String,
    pub scope: crate::pane::SearchScope,
    /// The folder searched, for a search of a folder or its subfolders.
    pub folder: Option<PathBuf>,
    pub hidden_types: Vec<String>,
    pub collection: bool,
}

impl Default for SavedSearch {
    fn default() -> Self {
        SavedSearch { name: String::new(), text: String::new(), scope: crate::pane::SearchScope::Folder, folder: None, hidden_types: Vec::new(), collection: false }
    }
}

impl SavedSearch {
    /// The search a panel is showing now.
    pub fn of_pane(pane: &crate::pane::Pane, name: &str) -> SavedSearch {
        let scope = pane.search_scope();
        let folder = matches!(scope, crate::pane::SearchScope::Folder | crate::pane::SearchScope::Subfolders).then(|| pane.dir.clone());
        let mut hidden_types: Vec<String> = pane.hidden_types.iter().cloned().collect();
        hidden_types.sort();
        SavedSearch { name: name.trim().to_owned(), text: pane.filter.trim().to_owned(), scope, folder, hidden_types, collection: false }
    }

    /// "invoice" in Documents and its subfolders, and so on.
    pub fn describe(&self) -> String {
        let folder = self.folder.as_deref().map(|folder| folder.file_name().map_or_else(|| folder.to_string_lossy().into_owned(), |name| name.to_string_lossy().into_owned())).unwrap_or_default();
        let place = match self.scope {
            crate::pane::SearchScope::Folder => format!("in {folder}"),
            crate::pane::SearchScope::Subfolders => format!("in {folder} and its subfolders"),
            crate::pane::SearchScope::Drives => "on whole drives".to_owned(),
            crate::pane::SearchScope::Index => "in the search index".to_owned(),
        };
        let mut text = if self.text.is_empty() { format!("Everything {place}") } else { format!("\"{}\" {place}", self.text) };
        if !self.hidden_types.is_empty() {
            text.push_str(&format!(", hiding {}", self.hidden_types.iter().map(|ext| if ext.is_empty() { "files without an extension".to_owned() } else { format!(".{ext}") }).collect::<Vec<_>>().join(" ")));
        }
        text
    }
}

/// A view remembered for one folder, and optionally everything below it.

#[derive(Clone, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub struct SavedView {
    pub view: ViewSettings,
    pub subfolders: bool,
}

/// One panel in a saved arrangement.
#[derive(Clone, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub struct SavedPanel {
    pub tabs: Vec<PathBuf>,
    pub active: usize,
    pub inspector: bool,
    /// Which tabs are pinned, in the same order. Older saves have none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pinned: Vec<bool>,
    /// How each tab was showing its folder, in the same order. Older saves have none, and those
    /// tabs take the usual view.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub views: Vec<ViewSettings>,
}

#[derive(Clone, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub enum SavedNode {
    Panel(SavedPanel),
    Split { below: bool, ratio: f32, first: Box<SavedNode>, second: Box<SavedNode> },
}

#[derive(Clone, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub struct SavedLayout {
    pub root: SavedNode,
    pub sidebar: bool,
    pub size: Option<[f32; 2]>,
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Saved {
    pub settings: Option<Settings>,
    pub session: Option<SavedLayout>,
    pub layouts: Vec<(String, SavedLayout)>,
    pub bookmarks: Vec<PathBuf>,
    pub recents: Vec<PathBuf>,
    pub default_view: Option<ViewSettings>,
    pub folder_views: HashMap<PathBuf, SavedView>,
    pub keys: HashMap<String, Vec<String>>,
    pub quick_commands: Vec<String>,
    pub collapsed_sections: Vec<String>,
    pub menu_pins: Vec<String>,
    pub shares: Vec<SavedShare>,
    pub saved_searches: Vec<SavedSearch>,
    /// The workspace (a saved layout, by name) in use when Waypoint last closed.
    pub workspace: Option<String>,
}

/// The saved view that applies to a folder: its own, or one a parent passes down.
pub fn view_for<'a>(views: &'a HashMap<PathBuf, SavedView>, dir: &std::path::Path) -> Option<(&'a SavedView, bool)> {
    if let Some(saved) = views.get(dir) {
        return Some((saved, false));
    }
    dir.ancestors().skip(1).find_map(|parent| views.get(parent).filter(|saved| saved.subfolders).map(|saved| (saved, true)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// Everything saved goes through the same text format the app stores it in.
    #[test]
    fn saved_state_comes_back_the_same() {
        let panel = |dir: &str| SavedNode::Panel(SavedPanel { tabs: vec![PathBuf::from(dir)], active: 0, inspector: true, pinned: Vec::new(), views: Vec::new() });
        let layout = SavedLayout {
            root: SavedNode::Split { below: true, ratio: 0.25, first: Box::new(panel("/a")), second: Box::new(panel("computer:")) },
            sidebar: false,
            size: Some([800.0, 600.0]),
        };
        let mut settings = Settings { startup: Startup::Layout("work".to_owned()), character_keys: CharacterKeys::Jump, ..Settings::default() };
        settings.custom_colors.insert("Accent".to_owned(), [1, 2, 3]);
        let mut saved = Saved {
            settings: Some(settings.clone()),
            session: Some(layout.clone()),
            layouts: vec![("work".to_owned(), layout.clone())],
            bookmarks: vec![PathBuf::from("/b")],
            recents: vec![PathBuf::from("/c")],
            default_view: Some(ViewSettings { content_zoom: 0.5, ..ViewSettings::default() }),
            quick_commands: vec!["Rename".to_owned()],
            collapsed_sections: vec!["Recent".to_owned()],
            ..Saved::default()
        };
        saved.folder_views.insert(PathBuf::from("/d"), SavedView { view: ViewSettings::default(), subfolders: true });
        saved.keys.insert("Rename".to_owned(), vec!["F9".to_owned()]);

        let text = ron::ser::to_string(&saved).unwrap();
        let back: Saved = ron::from_str(&text).unwrap();
        assert_eq!(back.settings, Some(settings));
        assert_eq!(back.session, Some(layout));
        assert_eq!(back.layouts.len(), 1);
        assert_eq!(back.bookmarks, saved.bookmarks);
        assert_eq!(back.default_view.unwrap().content_zoom, 0.5);
        assert!(back.folder_views[&PathBuf::from("/d")].subfolders);
        assert_eq!(back.keys["Rename"], ["F9"]);
    }

    #[test]
    fn animated_pictures_play_unless_switched_off() {
        let old: Settings = ron::from_str("(thumbnails: false)").unwrap();
        assert!(old.play_animations && Settings::default().play_animations);
        let off: Settings = ron::from_str("(play_animations: false)").unwrap();
        assert!(!off.play_animations);
    }

    #[test]
    fn older_saves_keep_thumbnails_within_the_usual_limit() {
        let old: Settings = ron::from_str("(thumbnails: false)").unwrap();
        assert!(!old.thumbnails && old.keep_thumbnails && !old.thumbnails_notice_shown);
        assert_eq!((old.thumbnail_limit_mb, old.thumbnail_limit_bytes()), (500, 500 << 20));
        for (chosen, bytes) in [(0, 50 << 20), (50, 50 << 20), (u32::MAX, 20_000 << 20)] {
            assert_eq!(Settings { thumbnail_limit_mb: chosen, ..Settings::default() }.thumbnail_limit_bytes(), bytes);
        }
    }

    #[test]
    fn saved_searches_come_back_the_same_and_older_saves_have_none() {
        use crate::pane::SearchScope;
        let search = SavedSearch { name: "Invoices".into(), text: "invoice 2026".into(), scope: SearchScope::Subfolders, folder: Some(PathBuf::from("/docs")), hidden_types: vec!["tmp".into()], collection: false };
        let collection = SavedSearch { name: "Big videos".into(), text: "type:video size:>1gb".into(), scope: SearchScope::Index, collection: true, ..SavedSearch::default() };
        let saved = Saved { saved_searches: vec![search.clone(), collection.clone()], ..Saved::default() };
        let back: Saved = ron::from_str(&ron::ser::to_string(&saved).unwrap()).unwrap();
        assert_eq!(back.saved_searches, [search.clone(), collection.clone()]);
        assert_eq!(search.describe(), "\"invoice 2026\" in docs and its subfolders, hiding .tmp");
        assert_eq!(collection.describe(), "\"type:video size:>1gb\" in the search index");
        let old: Saved = ron::from_str("(bookmarks: [\"/b\"])").unwrap();
        assert!(old.saved_searches.is_empty());
    }

    #[test]
    fn a_search_is_saved_as_the_panel_shows_it() {
        let ctx = eframe::egui::Context::default();
        let dir = std::env::temp_dir();
        let mut pane = crate::pane::Pane::new(dir.clone(), &ctx);
        pane.filter = "  report ".into();
        pane.set_search_scope(crate::pane::SearchScope::Subfolders, &[], &ctx);
        pane.hidden_types.insert("log".into());
        let search = SavedSearch::of_pane(&pane, " Reports ");
        assert_eq!((search.name.as_str(), search.text.as_str()), ("Reports", "report"));
        assert_eq!(search.scope, crate::pane::SearchScope::Subfolders);
        assert_eq!(search.folder, Some(dir));
        assert_eq!(search.hidden_types, ["log"]);
        assert!(!search.collection);
    }

    fn saved(subfolders: bool) -> SavedView {
        SavedView { view: ViewSettings::default(), subfolders }
    }

    #[test]
    fn menu_choices_remember_what_was_hidden_and_seen() {
        let mut choices = MenuChoices::default();
        choices.note("Copy", "Copy");
        choices.note("Copy", "Copy again");
        assert_eq!(choices.known.len(), 1);
        choices.set_hidden("Copy", true);
        choices.set_hidden("Copy", true);
        assert!(choices.is_hidden("Copy"));
        assert_eq!(choices.hidden.len(), 1);
        choices.set_hidden("Copy", false);
        assert!(!choices.is_hidden("Copy"));
    }

    #[test]
    fn interface_zoom_scales_on_top_of_the_font_size() {
        let settings = Settings { font_size: 9.0, ui_zoom: 200.0, ..Settings::default() };
        let plain = Settings { font_size: 9.0, ui_zoom: 100.0, ..Settings::default() };
        assert!((settings.ui_scale() - plain.ui_scale() * 2.0).abs() < 0.001);
    }

    #[test]
    fn motion_follows_what_was_chosen_and_older_saves_keep_their_meaning() {
        let old = |animations, lively_motion| Settings { animations, lively_motion, motion: None, ..Settings::default() }.motion_level();
        assert_eq!(old(false, false), Motion::Off);
        assert_eq!(old(false, true), Motion::Off);
        assert_eq!(old(true, true), Motion::Lively);
        assert_eq!(old(true, false), Motion::Fast, "Gentle became Fast");
        assert_eq!(Settings::default().motion_level(), Motion::Fast);
        let mut settings = Settings::default();
        settings.set_motion(Motion::Reduced);
        assert_eq!(settings.motion_level(), Motion::Reduced);
        assert!(settings.animations && !settings.lively_motion);
        let saved = ron::to_string(&settings).unwrap();
        assert_eq!(ron::from_str::<Settings>(&saved).unwrap().motion_level(), Motion::Reduced);
        let before: Settings = ron::from_str("(animations: false)").unwrap();
        assert_eq!(before.motion_level(), Motion::Off);
    }

    #[test]
    fn older_settings_are_brought_up_to_date_only_once() {
        let mut settings = Settings { defaults_version: 0, ..Settings::default() };
        settings.bring_up_to_date();
        assert_eq!(settings.defaults_version, Settings::default().defaults_version);
        settings.font_size = 20.0;
        settings.bring_up_to_date();
        assert_eq!(settings.font_size, 20.0);
    }

    #[test]
    fn the_old_default_style_moves_to_ledger_but_a_chosen_one_stays() {
        let on = |light: &str, dark: &str| {
            let mut settings = Settings { defaults_version: 3, scheme: dark.to_owned(), light_scheme: light.to_owned(), dark_scheme: dark.to_owned(), ..Settings::default() };
            settings.bring_up_to_date();
            (settings.light_scheme, settings.dark_scheme)
        };
        // Mist goes to Ledger, the default after it, and on from there to Carbon, today's.
        assert_eq!(on("Mist Light", "Mist Dark"), ("Carbon Light".to_owned(), "Carbon Dark".to_owned()));
        assert_eq!(on("Sage Light", "Sage Dark"), ("Sage Light".to_owned(), "Sage Dark".to_owned()));
        assert_eq!(on("Mist Light", "Dusk Dark"), ("Mist Light".to_owned(), "Dusk Dark".to_owned()));
        assert_eq!(Settings::default().light_scheme, "Carbon Light");
    }

    #[test]
    fn ledger_as_the_old_default_moves_to_carbon_but_a_chosen_look_stays() {
        let on = |light: &str, dark: &str| {
            let mut settings = Settings { defaults_version: 4, scheme: dark.to_owned(), light_scheme: light.to_owned(), dark_scheme: dark.to_owned(), ..Settings::default() };
            settings.bring_up_to_date();
            assert_eq!(settings.defaults_version, 5);
            (settings.light_scheme, settings.dark_scheme)
        };
        assert_eq!(on("Ledger Light", "Ledger Dark"), ("Carbon Light".to_owned(), "Carbon Dark".to_owned()));
        assert_eq!(on("Dusk Light", "Dusk Dark"), ("Dusk Light".to_owned(), "Dusk Dark".to_owned()));
        assert_eq!(on("Ledger Light", "Glass Dark"), ("Ledger Light".to_owned(), "Glass Dark".to_owned()));
        assert_eq!(Settings::default().dark_scheme, "Carbon Dark");
    }

    #[test]
    fn a_folder_uses_its_own_view_first_then_an_inherited_one() {
        let mut views = HashMap::new();
        views.insert(PathBuf::from("/a"), saved(true));
        views.insert(PathBuf::from("/a/b"), saved(false));

        assert!(matches!(view_for(&views, Path::new("/a/b")), Some((_, false))));
        assert!(matches!(view_for(&views, Path::new("/a/c/d")), Some((_, true))));
        assert!(view_for(&views, Path::new("/z")).is_none());
    }

    #[test]
    fn a_view_saved_for_one_folder_only_is_not_passed_down() {
        let mut views = HashMap::new();
        views.insert(PathBuf::from("/a"), saved(false));
        assert!(view_for(&views, Path::new("/a/b")).is_none());
    }
}
