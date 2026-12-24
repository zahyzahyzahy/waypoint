//! The right-click menu: a filter box above one list. Groups open in place rather than flying out,
//! and on Windows the list holds the system's own commands too.

use eframe::egui::{self, pos2, text::LayoutJob, vec2, Color32, Context, FontId, Frame, Key, Margin, Modifiers, Pos2, Rect, ScrollArea, Sense, Stroke, TextEdit, TextFormat, Ui};

use super::overlays::{clicked_outside, list_keys, step};
use super::{gid, paint_centered_y, paint_right_y};
use crate::app::{Action, App, Modal, Request};
use crate::commands::Keymap;
use crate::fsextra;
use crate::fsops::SortKey;
use crate::menu::{self, insert_after, insert_before, MenuCommand, MenuItem, MenuScope, MenuState, MenuTarget, PlaceKind, Row};
use crate::theme::{draw_icon, Icon, Palette};
use crate::view::{GroupKey, ViewMode};

/// Taller than a file row by a little, so the list is easy to hit.
const ROW_H: f32 = 28.0;
const FILTER_H: f32 = 36.0;
const GROUP_GAP: f32 = 13.0;
const MIN_WIDTH: f32 = 300.0;
const MARGIN: f32 = 6.0;
const TEXT_LEFT: f32 = 34.0;
const INDENT: f32 = 24.0;
/// The most of the window's height the menu may cover.
const MOST_OF_WINDOW: f32 = 0.9;

// ------------------------------------------------------------------------------------------------
// What's in it

/// What the file menu holds before it's first been opened, for Settings. The second is the label.
pub const FILE_ITEMS: &[(&str, &str)] = &[
    ("Open", "Open"),
    ("Open in", "Open in"),
    ("Reveal", "Show in file manager"),
    ("Resize pictures", "Resize pictures"),
    ("Cut", "Cut"),
    ("Copy", "Copy"),
    ("CopyName", "Copy name"),
    ("SelectSameType", "Select same type"),
    ("SelectPattern", "Select by pattern"),
    ("Copy path as", "Copy path as"),
    ("CopyToNextPanel", "Copy to next panel"),
    ("MoveToNextPanel", "Move to next panel"),
    ("Duplicate", "Duplicate"),
    ("MakeShortcut", "Make a shortcut"),
    ("Trash", "Move to trash"),
    ("DeleteForever", "Delete permanently"),
    ("Rename", "Rename"),
    ("BatchRename", "Rename many at once"),
    ("FindReplaceNames", "Find and replace in names"),
    ("NewFolderWithSelection", "New folder with selection"),
    ("CopyPath", "Copy path"),
    ("ToggleBookmark", "Bookmark"),
    ("RefreshStats", "Refresh folder size"),
    ("Properties", "Properties"),
];

/// The same for the Mac's extra commands.
pub const MAC_FILE_ITEMS: &[(&str, &str)] = &[("Open with", "Open with"), ("QuickLook", "Quick Look"), ("ShareFiles", "Share"), ("Tags", "Tags"), ("Quick Actions", "Quick Actions"), ("Compress", "Compress")];

/// The same for the empty space in a folder.
pub const FOLDER_ITEMS: &[(&str, &str)] = &[
    ("View", "View"),
    ("Sort by", "Sort by"),
    ("Group by", "Group by"),
    ("Reload", "Refresh"),
    ("Paste", "Paste"),
    ("PasteShortcut", "Paste shortcut"),
    ("New", "New"),
    ("CopyPath", "Copy path"),
    ("Copy path as", "Copy path as"),
    ("SelectPattern", "Select by pattern"),
    ("ToggleBookmark", "Bookmark this folder"),
    ("OpenTerminal", "Open terminal here"),
    ("SplitRight", "Split right"),
    ("SplitBottom", "Split below"),
    ("RefreshStats", "Refresh folder sizes"),
    ("Undo", "Undo"),
    ("ComparePanels", "Compare with next panel"),
    ("Properties", "Properties"),
];

fn view_group(keymap: &Keymap, current: ViewMode) -> MenuItem {
    let choices = [
        ("Details", Action::ViewDetails, ViewMode::Details, Icon::List),
        ("Tree", Action::ViewTree, ViewMode::Tree, Icon::Tree),
        ("List", Action::ViewList, ViewMode::List, Icon::List),
        ("Medium icons", Action::ViewMedium, ViewMode::Medium, Icon::Grid),
        ("Large icons", Action::ViewLarge, ViewMode::Large, Icon::Grid),
        ("Extra large icons", Action::ViewHuge, ViewMode::Huge, Icon::Grid),
    ];
    let children = choices.into_iter().map(|(label, action, mode, glyph)| MenuItem::action(keymap, label, action).choice(mode == current).with_glyph(glyph)).collect();
    MenuItem::group("View", children)
}

fn sort_group(keymap: &Keymap, current: SortKey, dir: &std::path::Path) -> MenuItem {
    let mut choices = vec![("Name", Action::SortName, SortKey::Name)];
    if fsextra::is_computer(dir) {
        choices.extend([("Type", Action::SortType, SortKey::Kind), ("File system", Action::SortFileSystem, SortKey::FileSystem), ("Free space", Action::SortFree, SortKey::FreeSpace), ("Size", Action::SortSize, SortKey::Size), ("How full", Action::SortPercent, SortKey::PercentFull)]);
    } else if fsextra::is_trash(dir) {
        choices.extend([("Original location", Action::SortOriginal, SortKey::Original), ("Date deleted", Action::SortDeleted, SortKey::Deleted), ("Type", Action::SortType, SortKey::Kind), ("Size", Action::SortSize, SortKey::Size)]);
    } else {
        choices.extend([("Date modified", Action::SortModified, SortKey::Modified), ("Date created", Action::SortCreated, SortKey::Created), ("Date accessed", Action::SortAccessed, SortKey::Accessed), ("Type", Action::SortType, SortKey::Kind), ("Extension", Action::SortExtension, SortKey::Extension), ("Size", Action::SortSize, SortKey::Size), ("Number of items", Action::SortItems, SortKey::Items)]);
    }
    let mut children: Vec<MenuItem> = choices.into_iter().map(|(label, action, key)| MenuItem::action(keymap, label, action).choice(key == current)).collect();
    children.push(MenuItem::action(keymap, "Folders first, files first or mixed", Action::CycleFolderOrder).starting_group());
    MenuItem::group("Sort by", children)
}

fn group_group(keymap: &Keymap, current: GroupKey, dir: &std::path::Path) -> MenuItem {
    let mut choices = vec![("None", Action::GroupNone, GroupKey::None), ("Name", Action::GroupName, GroupKey::Name)];
    if fsextra::is_computer(dir) {
        choices.extend([("Type", Action::GroupType, GroupKey::Kind), ("File system", Action::GroupFileSystem, GroupKey::FileSystem), ("Free space", Action::GroupFree, GroupKey::FreeSpace), ("How full", Action::GroupPercent, GroupKey::PercentFull)]);
    } else if fsextra::is_trash(dir) {
        choices.extend([("Original location", Action::GroupOriginal, GroupKey::Original), ("Date deleted", Action::GroupDeleted, GroupKey::Deleted), ("Type", Action::GroupType, GroupKey::Kind), ("Size", Action::GroupSize, GroupKey::Size)]);
    } else {
        choices.extend([("Date modified", Action::GroupModified, GroupKey::Modified), ("Date created", Action::GroupCreated, GroupKey::Created), ("Date accessed", Action::GroupAccessed, GroupKey::Accessed), ("Type", Action::GroupType, GroupKey::Kind), ("Size", Action::GroupSize, GroupKey::Size), ("Number of items", Action::GroupItems, GroupKey::Items)]);
    }
    let children = choices.into_iter().map(|(label, action, key)| MenuItem::action(keymap, label, action).choice(key == current)).collect();
    MenuItem::group("Group by", children)
}

fn copy_path_group(keymap: &Keymap) -> MenuItem {
    MenuItem::group(
        "Copy path as",
        vec![
            MenuItem::action(keymap, "Plain text", Action::CopyPathPlain),
            MenuItem::action(keymap, "In quotes", Action::CopyPath),
            MenuItem::action(keymap, "file:// link", Action::CopyPathUrl),
            MenuItem::action(keymap, "Markdown link", Action::CopyPathMarkdown),
            MenuItem::action(keymap, "With forward slashes", Action::CopyPathForward),
        ],
    )
}

fn open_in_group(keymap: &Keymap) -> MenuItem {

    MenuItem::group(
        "Open in",
        vec![
            MenuItem::action(keymap, "New tab", Action::OpenInTab),
            MenuItem::action(keymap, "Right split", Action::OpenInRightSplit),
            MenuItem::action(keymap, "Bottom split", Action::OpenInBottomSplit),
            MenuItem::action(keymap, "New window", Action::OpenInWindow),
        ],
    )
}

fn file_manager_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "Show in Finder"
    } else if cfg!(windows) {
        "Show in Explorer"
    } else {
        "Show in file manager"
    }
}

fn trash_name() -> &'static str {
    if cfg!(windows) {
        "Move to Recycle Bin"
    } else {
        "Move to Trash"
    }
}

fn properties_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "Get Info"
    } else {
        "Properties"
    }
}

/// What every system gets when there's no system menu to read. On Windows that's the fallback for
/// items from different folders, such as search results.
fn plain_selection(keymap: &Keymap, files_can_change: bool) -> Vec<MenuItem> {
    let mut items = vec![MenuItem::action(keymap, "Open", Action::Open)];
    if cfg!(target_os = "macos") {
        // Its apps are only looked up when it's opened.
        items.push(MenuItem { lazy_children: Some(1), enabled: files_can_change, ..MenuItem::new("Open with", "Open with", None) });
        items.push(MenuItem::action(keymap, "Quick Look", Action::QuickLook));
    } else if cfg!(windows) {
        items.push(MenuItem::action(keymap, "Open with…", Action::OpenWith));
    }
    items.push(MenuItem::action(keymap, file_manager_name(), Action::Reveal));
    if cfg!(target_os = "macos") {
        items.push(MenuItem::action(keymap, "Share…", Action::ShareFiles).starting_group().enabled_if(files_can_change));
        items.push(MenuItem::action(keymap, "Compress", Action::Compress).enabled_if(files_can_change));
    }
    if !cfg!(target_os = "macos") {
        items.push(MenuItem::action(keymap, "Compress", Action::Compress).starting_group().enabled_if(files_can_change));
    }
    items.push(MenuItem::action(keymap, "Extract", Action::Extract));
    items.push(MenuItem::action(keymap, "Cut", Action::Cut).starting_group().enabled_if(files_can_change));
    items.push(MenuItem::action(keymap, "Copy", Action::Copy).enabled_if(files_can_change));
    items.push(MenuItem::action(keymap, "Duplicate", Action::Duplicate).enabled_if(files_can_change));
    let shortcut = if cfg!(target_os = "macos") { "Make alias" } else { "Create shortcut" };
    items.push(MenuItem::action(keymap, shortcut, Action::MakeShortcut).starting_group().enabled_if(files_can_change));
    items.push(MenuItem::action(keymap, trash_name(), Action::Trash).enabled_if(files_can_change));
    items.push(MenuItem::action(keymap, "Rename", Action::Rename).enabled_if(files_can_change));
    items.push(MenuItem::action(keymap, "Copy path", Action::CopyPath).starting_group());
    if cfg!(any(windows, target_os = "macos")) {
        items.push(MenuItem::action(keymap, properties_name(), Action::Properties).starting_group());
    }
    items
}

/// Commands of ours that the system's menu doesn't have, in the places they belong.
fn add_our_selection_items(items: &mut Vec<MenuItem>, app: &App, any_folder: bool, many: bool, path: Option<&std::path::Path>) {
    let keymap = &app.sh.keymap;
    let pane = app.pane();
    if !items.iter().any(|item| item.id == "Reveal") {
        insert_after(items, "Open", MenuItem::action(keymap, file_manager_name(), Action::Reveal));
    }
    if pane.deep || !pane.filter.is_empty() {
        insert_after(items, "Open", MenuItem::action(keymap, "Open the folder it's in", Action::OpenItsFolder));
    }
    if any_folder {
        insert_after(items, "Open", open_in_group(keymap));
    }
    if app.sh.panel_rects.len() > 1 {
        insert_after(items, "Copy", MenuItem::action(keymap, "Move to next panel", Action::MoveToNextPanel));
        insert_after(items, "Copy", MenuItem::action(keymap, "Copy to next panel", Action::CopyToNextPanel));
    }
    insert_after(items, "Trash", MenuItem::action(keymap, "Delete permanently…", Action::DeleteForever).enabled_if(!pane.is_virtual()));
    if many {
        insert_after(items, "Rename", MenuItem::action(keymap, "Rename many at once…", Action::BatchRename));
    }
    insert_after(items, "Copy", MenuItem::action(keymap, "Copy name", Action::CopyName));
    insert_after(items, "CopyName", MenuItem::action(keymap, "Select same type", Action::SelectSameType));
    insert_after(items, "SelectSameType", MenuItem::action(keymap, "Select by pattern…", Action::SelectPattern));
    let copy_at = if items.iter().any(|item| item.id == "CopyPath") { "CopyPath" } else { "SelectPattern" };
    insert_after(items, copy_at, copy_path_group(keymap));
    let can_change = !pane.is_virtual();
    if can_change && many {
        insert_after(items, "Rename", MenuItem::action(keymap, "New folder with selection", Action::NewFolderWithSelection));
    }
    add_finder_items(items, app, can_change);
    insert_after(items, "Rename", MenuItem::action(keymap, "Find and replace in names…", Action::FindReplaceNames).enabled_if(can_change));
    if can_change && pane.selected_entries().any(|entry| entry.is_file && crate::resize::can_resize(&entry.path)) {
        let mut sizes: Vec<MenuItem> = app.sh.settings.resize_presets.iter().map(|preset| MenuItem::request(&format!("{}  ({} × {})", preset.name, preset.width, preset.height), Request::ResizeImages(preset.clone()))).collect();
        sizes.push(MenuItem::action(keymap, "Custom size…", Action::ResizeCustom).starting_group());
        sizes.push(MenuItem::action(keymap, "Resize settings…", Action::ResizeSettings));
        insert_after(items, "Reveal", MenuItem::group("Resize pictures", sizes));
    }
    if let Some(entry) = pane.selected_entries().find(|entry| entry.drive.as_ref().is_some_and(|drive| drive.ejectable)) {
        items.insert(1.min(items.len()), MenuItem::request("Eject", Request::Eject(entry.path.clone())));
    }
    if any_folder {
        let bookmarked = path.is_some_and(|path| app.sh.bookmarks.iter().any(|b| b == path));
        let extras = vec![
            MenuItem::action(keymap, if bookmarked { "Remove bookmark" } else { "Bookmark" }, Action::ToggleBookmark).starting_group(),
            MenuItem::action(keymap, "Refresh folder size", Action::RefreshStats),
        ];
        let before = if items.iter().any(|item| item.id == "properties") { "properties" } else { "Properties" };
        insert_before(items, before, extras);
    }
}

/// Tags and Quick Actions, as in Finder's menu.
#[cfg(target_os = "macos")]
fn add_finder_items(items: &mut Vec<MenuItem>, app: &App, can_change: bool) {
    use crate::macfinder;
    if !can_change {
        return;
    }
    let paths = app.pane().selected_paths();
    let quick_actions = macfinder::quick_actions();
    if !quick_actions.is_empty() {
        let children = quick_actions.iter().map(|name| MenuItem::request(name, Request::QuickAction(name.clone()))).collect();
        insert_after(items, "Compress", MenuItem::group("Quick Actions", children));
    }
    // Asking every file would be slow with thousands selected, and these only show whether it's on.
    let sample: Vec<Vec<String>> = paths.iter().take(50).map(|path| macfinder::tags_of(path)).collect();
    let children = macfinder::TAGS
        .iter()
        .map(|tag| MenuItem::request(tag, Request::ToggleTag((*tag).to_owned())).choice(!sample.is_empty() && sample.iter().all(|tags| tags.iter().any(|name| name == tag))))
        .collect();
    insert_after(items, "Compress", MenuItem::group("Tags", children));
}

#[cfg(not(target_os = "macos"))]
fn add_finder_items(_items: &mut Vec<MenuItem>, _app: &App, _can_change: bool) {}

fn selection_menu(app: &App, state: &mut MenuState, _extended: bool) {
    let pane = app.pane();
    let keymap = &app.sh.keymap;
    if fsextra::is_trash(&pane.dir) {
        state.items = vec![
            MenuItem::action(keymap, "Restore", Action::Restore),
            MenuItem::action(keymap, "Remove for good…", Action::DeleteForever),
            MenuItem::action(keymap, "Copy path", Action::CopyPath).starting_group(),
        ];
        return;
    }
    if crate::github::is_github(&pane.dir) {
        state.items = vec![
            MenuItem::action(keymap, "Open", Action::Open),
            MenuItem::action(keymap, "Open on GitHub's website", Action::OpenOnGitHub),
            MenuItem::action(keymap, "Copy GitHub link", Action::CopyGitHubLink).starting_group(),
        ];
        return;
    }
    let paths = pane.selected_paths();
    let any_folder = pane.selected_entries().any(|entry| entry.is_dir);
    let many = paths.len() > 1;
    let first = paths.first().map(std::path::PathBuf::as_path);
    let files_can_change = !pane.is_virtual();
    state.paths.clone_from(&paths);

    #[cfg(windows)]
    {
        let one_folder = paths.iter().all(|path| path.parent() == first.and_then(std::path::Path::parent));
        let directory = if pane.is_virtual() { first.unwrap_or(&pane.dir) } else { pane.dir.as_path() };
        if one_folder && !paths.is_empty() {
            state.shell = crate::shellmenu::ShellMenu::for_items(&paths, directory, _extended);
        }
    }
    state.items = system_items(state, keymap, true, !files_can_change, None);
    if state.items.is_empty() {
        state.items = plain_selection(keymap, files_can_change);
    }
    add_our_selection_items(&mut state.items, app, any_folder, many, first);
}

fn background_menu(app: &mut App, state: &mut MenuState, _extended: bool) {
    let has_files = !app.clipboard_files().0.is_empty();
    let app_undo_empty = app.sh.undo.is_empty();
    let many_panels = app.sh.panel_rects.len() > 1;
    let pane = app.pane();
    let keymap = &app.sh.keymap;
    let dir = pane.dir.clone();
    let view = &pane.view_settings;
    let mut top = vec![view_group(keymap, view.mode), sort_group(keymap, view.sort, &dir), group_group(keymap, view.group, &dir)];
    top.push(MenuItem::action(keymap, "Refresh", Action::Reload));
    if fsextra::is_trash(&dir) {
        top.push(MenuItem::action(keymap, "Restore everything", Action::RestoreAll).starting_group());
        top.push(MenuItem::action(keymap, "Empty the trash…", Action::EmptyTrash));
        state.items = top;
        return;
    }
    if crate::github::is_github(&dir) {
        top.push(MenuItem::action(keymap, "Open on GitHub's website", Action::OpenOnGitHub).starting_group());
        top.push(MenuItem::action(keymap, "Copy GitHub link", Action::CopyGitHubLink));
        state.items = top;
        return;
    }
    if fsextra::is_computer(&dir) {
        top.push(MenuItem::action(keymap, "Connect to a shared folder…", Action::ConnectShare).starting_group());
        state.items = top;
        return;
    }

    #[cfg(windows)]
    {
        state.shell = crate::shellmenu::ShellMenu::for_background(&dir, _extended);
    }
    let mut items = system_items(state, keymap, false, false, Some(has_files));
    items.retain(|item| item.id != "Reload");
    if items.is_empty() {
        items.push(MenuItem::action(keymap, "Paste", Action::Paste).enabled_if(has_files));
        items.push(MenuItem::action(keymap, if cfg!(target_os = "macos") { "Paste as alias" } else { "Paste shortcut" }, Action::PasteShortcut).enabled_if(has_files));
        items.push(MenuItem::group("New", vec![MenuItem::action(keymap, "Folder", Action::NewFolder), MenuItem::action(keymap, "File", Action::NewFile)]).starting_group());
        if cfg!(any(windows, target_os = "macos")) {
            items.push(MenuItem::action(keymap, properties_name(), Action::Properties).starting_group());
        }
    }
    if let Some(first) = items.first_mut() {
        first.starts_group = true;
    }
    let extras = vec![
        MenuItem::action(keymap, "Copy path", Action::CopyPath).starting_group(),
        copy_path_group(keymap),
        MenuItem::action(keymap, "Select by pattern…", Action::SelectPattern),
        MenuItem::action(keymap, "Bookmark this folder", Action::ToggleBookmark),
        MenuItem::action(keymap, "Open terminal here", Action::OpenTerminal),
        MenuItem::action(keymap, "Split right", Action::SplitRight),
        MenuItem::action(keymap, "Split below", Action::SplitBottom),
        MenuItem::action(keymap, "Refresh folder sizes", Action::RefreshStats),
        MenuItem::action(keymap, "Undo", Action::Undo).enabled_if(!app_undo_empty),
        MenuItem::action(keymap, "Compare with next panel", Action::ComparePanels).enabled_if(many_panels),
    ];
    let before = if items.iter().any(|item| item.id == "properties") { "properties" } else { "Properties" };
    insert_before(&mut items, before, extras);
    top.append(&mut items);
    state.items = top;
}

fn place_menu(app: &App, state: &mut MenuState, path: &std::path::Path, kind: PlaceKind, _extended: bool) {
    let keymap = &app.sh.keymap;
    #[cfg(windows)]
    {
        if !fsextra::is_virtual(path) {
            let directory = path.parent().unwrap_or(path);
            state.shell = crate::shellmenu::ShellMenu::for_items(&[path.to_path_buf()], directory, _extended);
        }
    }
    // The selection in the list has nothing to do with this row, so commands that would act on the
    // selection stay visible but can't be used.
    let mut items = system_items(state, keymap, true, true, None);
    if let Some(open) = items.iter_mut().find(|item| item.id == "Open") {
        open.command = Some(MenuCommand::Request(Request::Open(path.to_path_buf())));
        open.enabled = true;
        open.keys.clear();
    }
    if items.is_empty() {
        items.push(MenuItem::request("Open", Request::Open(path.to_path_buf())));
    }
    let open_in = MenuItem::group(
        "Open in",
        vec![MenuItem::request("New tab", Request::OpenTab(path.to_path_buf())), MenuItem::request("Right split", Request::OpenSplit(path.to_path_buf(), false)), MenuItem::request("Bottom split", Request::OpenSplit(path.to_path_buf(), true))],
    );
    let after_open = items.iter().position(|item| item.id == "Open").map_or(0, |at| at + 1);
    items.insert(after_open, open_in);
    let mut extras = Vec::new();
    match kind {
        PlaceKind::Bookmark => {
            extras.push(MenuItem::request("Remove bookmark", Request::Unbookmark(path.to_path_buf())).starting_group());
            extras.push(MenuItem::action(keymap, "Clear all bookmarks", Action::ClearBookmarks));
        }
        PlaceKind::Recent => {
            extras.push(MenuItem::request("Remove from this list", Request::ForgetRecent(path.to_path_buf())).starting_group());
            extras.push(MenuItem::action(keymap, "Clear recent paths", Action::ClearRecents));
        }
        PlaceKind::Plain => {
            if !fsextra::is_virtual(path) && !app.sh.bookmarks.iter().any(|b| b == path) {
                extras.push(MenuItem::request("Bookmark", Request::Bookmark(path.to_path_buf())).starting_group());
            }
            if app.sh.volumes.iter().any(|volume| volume.place.path == path && volume.info.ejectable) {
                extras.push(MenuItem::request("Eject", Request::Eject(path.to_path_buf())).starting_group());
            }
        }
    }
    let before = if items.iter().any(|item| item.id == "properties") { "properties" } else { "" };
    insert_before(&mut items, before, extras);
    state.items = items;
}

#[cfg(windows)]
fn app_action_for(verb: &str) -> Option<Action> {
    Some(match verb {
        "open" => Action::Open,
        "cut" => Action::Cut,
        "copy" => Action::Copy,
        "paste" => Action::Paste,
        "pastelink" => Action::PasteShortcut,
        "delete" => Action::Trash,
        "rename" => Action::Rename,
        "refresh" => Action::Reload,
        "newfolder" => Action::NewFolder,
        "copyaspath" => Action::CopyPath,
        _ => return None,
    })
}

/// Commands the menu leaves out: its own groups replace these, or they make no sense here.
#[cfg(windows)]
fn hidden_verb(verb: &str, for_items: bool) -> bool {
    matches!(verb, "pintohome" | "viewcustomwizard" | "undo" | "redo" | "view" | "arrange" | "groupby") || (verb == "windows.share" && !for_items)
}

/// Turns one level of the system's menu into our items.
#[cfg(windows)]
fn convert_shell_items(raw: Vec<crate::shellmenu::RawItem>, keymap: &Keymap, top: bool, for_items: bool, disable_app_commands: bool, has_files: Option<bool>, ctx: &Context) -> Vec<MenuItem> {
    let mut items = Vec::with_capacity(raw.len());
    let mut owed_line = false;
    for raw in raw {
        if top && hidden_verb(&raw.verb, for_items) {
            owed_line |= raw.starts_group;
            continue;
        }
        let id = if raw.verb.is_empty() { raw.label.clone() } else { raw.verb.clone() };
        let mut item = match app_action_for(&raw.verb) {
            Some(action) => {
                let mut item = MenuItem::action(keymap, &raw.label, action);
                item.enabled = !raw.disabled && !(disable_app_commands && action != Action::Open);
                if matches!(action, Action::Paste | Action::PasteShortcut) {
                    if let Some(has_files) = has_files {
                        item.enabled = has_files;
                    }
                }
                item
            }
            None => {
                let command = raw.id.map(MenuCommand::Shell);
                MenuItem { enabled: !raw.disabled, ..MenuItem::new(&raw.label, id, command) }
            }
        };
        item.lazy_children = raw.submenu;
        item.starts_group = raw.starts_group || owed_line;
        owed_line = false;
        if let Some((size, pixels)) = &raw.picture {
            let image = egui::ColorImage::from_rgba_premultiplied(*size, pixels);
            item.picture = Some(ctx.load_texture(format!("menu-{}", item.id), image, egui::TextureOptions::LINEAR));
        }
        items.push(item);
    }
    items
}

/// The system's commands at the top level, if there's a system menu to read.
#[allow(unused_variables)]
fn system_items(state: &MenuState, keymap: &Keymap, for_items: bool, disable_app_commands: bool, has_files: Option<bool>) -> Vec<MenuItem> {
    #[cfg(windows)]
    if let Some(shell) = &state.shell {
        return convert_shell_items(shell.items(None), keymap, true, for_items, disable_app_commands, has_files, &state.ctx);
    }
    Vec::new()
}

/// An app's icon for "Open with". The same few apps come up on every right-click, so each icon is
/// made once and kept (a few kilobytes each), rather than asked of the system every time.
#[cfg(target_os = "macos")]
fn app_icon(ctx: &egui::Context, app: &std::path::Path) -> Option<egui::TextureHandle> {
    use std::collections::HashMap;
    thread_local! {
        static ICONS: std::cell::RefCell<HashMap<std::path::PathBuf, Option<egui::TextureHandle>>> = std::cell::RefCell::new(HashMap::new());
    }
    /// Plenty for everything installed; past it the icons are simply made again.
    const MOST_KEPT: usize = 512;
    if let Some(kept) = ICONS.with_borrow(|icons| icons.get(app).cloned()) {
        return kept;
    }
    let texture = crate::macfinder::icon_for_path(app, 32).map(|picture| {
        let rgba = picture.to_rgba8();
        let image = egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw());
        ctx.load_texture(format!("app-{}", app.display()), image, egui::TextureOptions::LINEAR)
    });
    ICONS.with_borrow_mut(|icons| {
        if icons.len() >= MOST_KEPT {
            icons.clear();
        }
        icons.insert(app.to_path_buf(), texture.clone());
    });
    texture
}

/// Reads the contents of a system submenu the first time it's needed.
#[allow(unused_variables)]
fn read_children(state: &mut MenuState, path: &[usize], keymap: &Keymap) {
    #[cfg(target_os = "macos")]
    {
        use crate::macfinder;
        if menu::item_at(&state.items, path).is_none_or(|item| item.lazy_children.is_none()) {
            return;
        }
        let mut children: Vec<MenuItem> = state.paths.first().map_or_else(Vec::new, |first| macfinder::apps_for(first)).into_iter().map(|app| {
            let label = if app.is_default { format!("{} (default)", app.name) } else { app.name.clone() };
            let mut item = MenuItem::request(&label, Request::OpenWithApp(app.path.clone()));
            item.picture = app_icon(&state.ctx, &app.path);
            item
        }).collect();
        children.push(MenuItem::action(keymap, "Other…", Action::OpenWith).starting_group());
        if let Some(item) = menu::item_at_mut(&mut state.items, path) {
            item.children = children;
            item.lazy_children = None;
        }
    }
    #[cfg(windows)]
    {
        let Some(handle) = menu::item_at(&state.items, path).and_then(|item| item.lazy_children) else { return };
        let children = match &state.shell {
            Some(shell) => convert_shell_items(shell.items(Some(handle)), keymap, false, true, false, None, &state.ctx),
            None => Vec::new(),
        };
        if let Some(item) = menu::item_at_mut(&mut state.items, path) {
            item.children = children;
            item.lazy_children = None;
        }
    }
}

/// The next submenu that hasn't been read yet, outermost first. Ones inside it are found once it's read.
fn next_unread(items: &[MenuItem]) -> Option<Vec<usize>> {
    fn find(items: &[MenuItem], path: &mut Vec<usize>) -> bool {
        for (index, item) in items.iter().enumerate() {
            path.push(index);
            if item.lazy_children.is_some() || find(&item.children, path) {
                return true;
            }
            path.pop();
        }
        false
    }
    let mut path = Vec::new();
    find(items, &mut path).then_some(path)
}

/// Filtering looks everywhere, so every submenu has to be read first.
fn read_all_children(state: &mut MenuState, keymap: &Keymap) {
    // System menus don't go deep, but a submenu that never says it's read mustn't loop for ever.
    for _ in 0..64 {
        let Some(path) = next_unread(&state.items) else { return };
        read_children(state, &path, keymap);
        if let Some(item) = menu::item_at_mut(&mut state.items, &path) {
            item.lazy_children = None;
        }
    }
}

/// Reads one submenu ahead of time, so that by the time anything is typed into the filter there's
/// nothing left to wait for. Some take a good part of a second (Windows' "Open with" above all) and
/// the system only lets them be read on the window's own thread, so it's one per frame, starting once
/// the menu is on screen. Gives back whether there's more to read.
fn read_one_ahead(state: &mut MenuState, keymap: &Keymap) -> bool {
    let Some(path) = next_unread(&state.items) else { return false };
    read_children(state, &path, keymap);
    if let Some(item) = menu::item_at_mut(&mut state.items, &path) {
        item.lazy_children = None;
    }
    true
}

fn apply_choices(state: &mut MenuState, settings: &crate::settings::Settings) {
    let choices = match state.scope {
        Some(MenuScope::Files) => &settings.menu_files,
        Some(MenuScope::Folders) => &settings.menu_folders,
        None => return,
    };
    menu::remove_hidden(&mut state.items, &|id| choices.is_hidden(id));
}

impl App {
    fn menu_choices(&mut self, scope: MenuScope) -> &mut crate::settings::MenuChoices {
        match scope {
            MenuScope::Files => &mut self.sh.settings.menu_files,
            MenuScope::Folders => &mut self.sh.settings.menu_folders,
        }
    }

    pub fn open_context_menu(&mut self, target: MenuTarget, at: Pos2, extended: bool, ctx: &Context) {
        let mut state = MenuState::new(at, ctx);
        match target {
            MenuTarget::Selection => {
                state.scope = Some(MenuScope::Files);
                selection_menu(self, &mut state, extended);
            }
            MenuTarget::Background => {
                state.scope = Some(MenuScope::Folders);
                background_menu(self, &mut state, extended);
            }
            MenuTarget::Place(path, kind) => place_menu(self, &mut state, &path, kind, extended),
        }
        if let Some(scope) = state.scope {
            let choices = self.menu_choices(scope);
            for item in &state.items {
                choices.note(&item.id, &item.label);
            }
            apply_choices(&mut state, &self.sh.settings);
            let footer = MenuItem::action(&self.sh.keymap, "Customize this menu…", Action::MenuSettings);
            state.items.push(MenuItem { id: menu::SETTINGS_ITEM.to_owned(), ..footer }.starting_group());
        }
        if !state.items.is_empty() {
            self.sh.modal = Some(Modal::ContextMenu(Box::new(state)));
        }
    }
}

// ------------------------------------------------------------------------------------------------
// Drawing it

fn row_width(ui: &Ui, row: &Row, item: &MenuItem) -> f32 {
    let label = row.text.as_deref().unwrap_or(&item.label);
    let text = ui.painter().layout_no_wrap(label.to_owned(), FontId::proportional(13.5), Color32::PLACEHOLDER).size().x;
    let keys: f32 = item.keys.iter().map(|key| ui.painter().layout_no_wrap(key.clone(), FontId::proportional(12.5), Color32::PLACEHOLDER).size().x + 14.0).sum();
    // Room for the picture on the left and the star, eye or arrow on the right.
    TEXT_LEFT + row.depth as f32 * INDENT + text + keys + 78.0
}

/// A row's text, with matching letters picked out while filtering.
fn row_job(row: &Row, label: &str, color: Color32, accent: Color32, width: f32) -> LayoutJob {
    let mut job = LayoutJob { wrap: egui::text::TextWrapping::truncate_at_width(width.max(1.0)), ..Default::default() };
    let font = FontId::proportional(13.5);
    if row.hits.is_empty() {
        job.append(label, 0.0, TextFormat { font_id: font, color, ..Default::default() });
        return job;
    }
    for (at, c) in label.chars().enumerate() {
        let color = if row.hits.contains(&at) { accent } else { color };
        job.append(c.encode_utf8(&mut [0; 4]), 0.0, TextFormat { font_id: font.clone(), color, ..Default::default() });
    }
    job
}

struct RowOutcome {
    clicked: bool,
    star_clicked: bool,
    hide_clicked: bool,
    hovered: bool,
}

#[allow(clippy::too_many_arguments)]
fn draw_row(ui: &mut Ui, row: &Row, item: &MenuItem, selected: bool, group_open: bool, width: f32, scroll_here: bool, can_hide: bool, p: &Palette) -> RowOutcome {
    if row.starts_group {
        let (line, _) = ui.allocate_exact_size(vec2(width, GROUP_GAP), Sense::hover());
        let y = line.center().y;
        ui.painter().line_segment([pos2(line.left(), y), pos2(line.right(), y)], Stroke::new(1.0, p.border));
    }
    let (rect, response) = ui.allocate_exact_size(vec2(width, ROW_H), Sense::click());
    if scroll_here {
        ui.scroll_to_rect(rect, None);
    }
    let shade = rect.shrink2(vec2(MARGIN, 1.0));
    if selected {
        ui.painter().rect_filled(shade, p.radius, p.selected);
    }
    let color = if !item.enabled {
        p.faint
    } else if selected {
        p.on_selected
    } else {
        p.text
    };
    let center_y = rect.center().y;
    let indent = row.depth as f32 * INDENT;
    let picture = Rect::from_center_size(pos2(rect.left() + 19.0 + indent, center_y), vec2(16.0, 16.0));
    if let Some(texture) = &item.picture {
        ui.painter().image(texture.id(), picture, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    } else if let Some(glyph) = item.glyph {
        draw_icon(ui.painter(), picture.shrink(1.0), glyph, color);
    }

    let mut right = rect.right() - MARGIN - 8.0;
    if item.is_group() {
        let arrow = Rect::from_center_size(pos2(right - 5.0, center_y), vec2(11.0, 11.0));
        draw_icon(ui.painter(), arrow, if group_open { Icon::Collapse } else { Icon::Expand }, color);
        right -= 16.0;
    }
    if let Some(on) = item.on {
        let center = pos2(right - 7.0, center_y);
        ui.painter().circle_stroke(center, 6.5, Stroke::new(1.0, if on { p.accent } else { p.border }));
        if on {
            ui.painter().circle_filled(center, 3.5, p.accent);
        }
        right -= 22.0;
    }
    // A star on the highlighted command pins it to the top; pinned ones keep theirs.
    let mut star_clicked = false;
    let can_pin = !item.is_group() && item.command.is_some();
    if can_pin && (selected || row.pinned) {
        let star = Rect::from_center_size(pos2(right - 7.0, center_y), vec2(15.0, 15.0));
        let click = ui.interact(star.expand(3.0), ui.scope_id().with(("menu-star", &row.path)), Sense::click());
        star_clicked = click.clicked();
        let click = click.on_hover_text(if row.pinned { "Remove from the top" } else { "Move to the top" });
        draw_icon(ui.painter(), star, Icon::Star, if row.pinned || click.hovered() { p.accent } else { color });
        right -= 22.0;
    }
    // The highlighted command can also be taken out of the menu.
    let mut hide_clicked = false;
    if can_hide && selected {
        let eye = Rect::from_center_size(pos2(right - 7.0, center_y), vec2(15.0, 15.0));
        let click = ui.interact(eye.expand(3.0), ui.scope_id().with(("menu-hide", &row.path)), Sense::click());
        hide_clicked = click.clicked();
        let click = click.on_hover_text("Hide from this menu. Bring it back under Settings, Right-click menu");
        draw_icon(ui.painter(), eye, Icon::Hidden, if click.hovered() { p.accent } else { color });
        right -= 22.0;
    }
    let key_color = if selected { p.on_selected } else if item.enabled { p.dim } else { p.faint };
    for key in item.keys.iter().rev() {
        let galley = ui.painter().layout_no_wrap(key.clone(), FontId::proportional(12.5), key_color);
        let width = galley.size().x;
        paint_right_y(ui, rect, right, galley);
        right -= width + 14.0;
    }

    let label = row.text.as_deref().unwrap_or(&item.label);
    let left = rect.left() + TEXT_LEFT + indent;
    let galley = ui.painter().layout_job(row_job(row, label, color, p.accent, right - left));
    paint_centered_y(ui, rect, left, galley);
    RowOutcome { clicked: response.clicked(), star_clicked, hide_clicked, hovered: response.hovered() }
}

/// Reading submenus ahead starts once the menu has been on screen this long, so it shows at once.
const READ_AHEAD_AFTER: std::time::Duration = std::time::Duration::from_millis(40);

pub fn context_menu(app: &mut App, ui: &mut Ui, mut state: Box<MenuState>) -> Option<Modal> {
    let ctx = ui.ctx().clone();
    let p = app.sh.palette;
    if !state.read_everything {
        if !state.query.trim().is_empty() {
            // Typed before everything was read ahead: the rest is read now.
            state.read_everything = true;
            read_all_children(&mut state, &app.sh.keymap);
            apply_choices(&mut state, &app.sh.settings);
        } else if state.born.elapsed() >= READ_AHEAD_AFTER {
            let more = read_one_ahead(&mut state, &app.sh.keymap);
            apply_choices(&mut state, &app.sh.settings);
            state.read_everything = !more;
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(READ_AHEAD_AFTER);
        }
    }
    let list = menu::rows(&state.items, &state.open, &app.sh.menu_pins, &state.query);
    let (down, up, enter, escape, _) = list_keys(&ctx);
    step(&mut state.selected, list.len(), down, up);
    let moved_by_keys = down || up;
    let (right_key, left_key) = if state.query.is_empty() {
        ctx.input_mut(|i| (i.consume_key(Modifiers::NONE, Key::ArrowRight), i.consume_key(Modifiers::NONE, Key::ArrowLeft)))
    } else {
        (false, false)
    };

    let content = ctx.content_rect();
    let widest = list.iter().filter_map(|row| Some(row_width(ui, row, menu::item_at(&state.items, &row.path)?))).fold(MIN_WIDTH, f32::max);
    let width = widest.min(content.width() - 16.0);
    let lines: f32 = list.iter().map(|row| ROW_H + if row.starts_group { GROUP_GAP } else { 0.0 }).sum();
    let most = (content.height() * MOST_OF_WINDOW - FILTER_H).max(ROW_H);
    let list_h = lines.min(most);
    let total_h = FILTER_H + list_h + 12.0;
    let position = pos2(
        (state.at.x + 8.0).min(content.right() - width - 8.0).max(content.left() + 8.0),
        state.at.y.min(content.bottom() - total_h - 8.0).max(content.top() + 8.0),
    );

    let appear_time = ui.style().animation_time;
    let appeared = if appear_time > 0.0 { (state.born.elapsed().as_secs_f32() / appear_time).min(1.0) } else { 1.0 };
    if appeared < 1.0 {
        ctx.request_repaint();
    }
    let eased = egui::emath::easing::cubic_out(appeared);
    // The menu fades in, and drops into place only where things move.
    let position = if crate::motion::moves() { position + vec2(0.0, (1.0 - eased) * -6.0) } else { position };

    let mut close = false;
    let mut activate: Option<Vec<usize>> = None;
    let mut toggle_pin: Option<String> = None;
    let mut hide: Option<(String, String)> = None;
    let scope = state.scope;
    let mut hovered_row: Option<usize> = None;
    let pointer_moved = ctx.input(|i| i.pointer.delta() != egui::Vec2::ZERO);
    let filter_id = gid("context-menu-filter");
    let area = egui::Area::new(gid("context-menu")).order(egui::Order::Foreground).fixed_pos(position).default_size(vec2(width, total_h)).show(&ctx, |ui| {
        ui.set_opacity(eased);
        Frame::new().fill(p.side).stroke(Stroke::new(1.0, p.border)).corner_radius(p.radius + 3.0).inner_margin(Margin::symmetric(0, 6)).show(ui, |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            ui.horizontal(|ui| {
                ui.set_height(FILTER_H - 8.0);
                ui.add_space(12.0);
                let (icon, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                draw_icon(ui.painter(), icon, Icon::Search, p.dim);
                ui.add_space(8.0);
                let before = state.query.clone();
                let edit = TextEdit::singleline(&mut state.query).id(filter_id).frame(Frame::NONE).hint_text("Select a command…").desired_width(width - 70.0);
                let response = ui.add(edit);
                if !response.has_focus() {
                    response.request_focus();
                }
                if state.query != before {
                    state.selected = 0;
                }
                let (close_rect, close_response) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::click());
                draw_icon(ui.painter(), close_rect, Icon::Close, if close_response.hovered() { p.text } else { p.dim });
                close |= close_response.clicked();
            });
            ui.add_space(4.0);
            let (line, _) = ui.allocate_exact_size(vec2(width, 4.0), Sense::hover());
            ui.painter().line_segment([line.left_top(), line.right_top()], Stroke::new(1.0, p.border));
            ScrollArea::vertical().id_salt("context-menu-list").max_height(list_h).min_scrolled_height(list_h).auto_shrink([false, true]).show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                for (index, row) in list.iter().enumerate() {
                    let Some(item) = menu::item_at(&state.items, &row.path) else { continue };
                    let selected = index == state.selected;
                    let group_open = state.open.contains(&row.path);
                    let can_hide = scope.is_some() && item.id != menu::SETTINGS_ITEM;
                    let outcome = draw_row(ui, row, item, selected, group_open, width, selected && moved_by_keys, can_hide, &p);
                    if outcome.hovered && pointer_moved {
                        hovered_row = Some(index);
                    }
                    if outcome.hide_clicked {
                        hide = Some((item.id.clone(), item.label.clone()));
                    } else if outcome.star_clicked {
                        toggle_pin = Some(item.id.clone());
                    } else if outcome.clicked {
                        activate = Some(row.path.clone());
                    }
                }
                if list.is_empty() {
                    let (rect, _) = ui.allocate_exact_size(vec2(width, ROW_H), Sense::hover());
                    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, "Nothing matches", FontId::proportional(13.0), p.dim);
                }
            });
        });
    });

    if let Some(index) = hovered_row {
        state.selected = index;
    }
    if let (Some((id, label)), Some(scope)) = (hide, scope) {
        let choices = app.menu_choices(scope);
        choices.note(&id, &label);
        choices.set_hidden(&id, true);
        apply_choices(&mut state, &app.sh.settings);
        // Places in the tree have shifted.
        state.open.clear();
        state.selected = 0;
        return Some(Modal::ContextMenu(state));
    }
    if let Some(id) = toggle_pin {
        if let Some(at) = app.sh.menu_pins.iter().position(|pin| *pin == id) {
            app.sh.menu_pins.remove(at);
        } else {
            app.sh.menu_pins.push(id);
        }
    }
    let current: Option<Vec<usize>> = list.get(state.selected).map(|row| row.path.clone());
    if enter {
        activate.clone_from(&current);
    }
    if right_key || left_key {
        if let Some(path) = &current {
            let is_group = menu::item_at(&state.items, path).is_some_and(MenuItem::is_group);
            let is_open = state.open.contains(path);
            if is_group && ((right_key && !is_open) || (left_key && is_open)) {
                activate = Some(path.clone());
            } else if left_key && path.len() > 1 {
                // Step out to the group this command is inside.
                let parent = &path[..path.len() - 1];
                if let Some(at) = list.iter().position(|row| row.path == parent) {
                    state.selected = at;
                }
            }
        }
    }
    if let Some(path) = activate {
        let Some(item) = menu::item_at(&state.items, &path) else { return Some(Modal::ContextMenu(state)) };
        if item.is_group() {
            read_children(&mut state, &path, &app.sh.keymap);
            if let Some(scope) = scope {
                let choices = app.menu_choices(scope).clone();
                if let Some(item) = menu::item_at_mut(&mut state.items, &path) {
                    menu::remove_hidden(&mut item.children, &|id| choices.is_hidden(id));
                }
            }
            if !state.open.remove(&path) {
                state.open.insert(path);
            }
            return Some(Modal::ContextMenu(state));
        }
        if !item.enabled {
            return Some(Modal::ContextMenu(state));
        }
        let Some(command) = item.command.clone() else { return Some(Modal::ContextMenu(state)) };
        match command {
            MenuCommand::App(action) => app.run(action, &ctx),
            MenuCommand::Request(request) => app.sh.requests.push(request),
            MenuCommand::Shell(_id) => {
                #[cfg(windows)]
                if let Some(shell) = &state.shell {
                    if let Err(message) = shell.invoke(_id) {
                        app.sh.say(format!("That command didn't work: {message}"), true);
                    }
                }
            }
        }
        return None;
    }
    if escape {
        // The first press clears the filter; the next one closes the menu.
        if state.query.is_empty() {
            return None;
        }
        state.query.clear();
        state.selected = 0;
    }
    if close || clicked_outside(&ctx, area.response.rect) {
        return None;
    }
    Some(Modal::ContextMenu(state))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lazy(label: &str) -> MenuItem {
        MenuItem { lazy_children: Some(1), ..MenuItem::new(label, label, None) }
    }

    /// Submenus are read ahead outermost first, one at a time, and ones found inside a submenu
    /// once it's read come next; when none are left, there's nothing more to do.
    #[test]
    fn submenus_are_read_ahead_one_at_a_time() {
        let mut items = vec![MenuItem::new("Copy", "Copy", None), lazy("Open with"), lazy("Send to")];
        assert_eq!(next_unread(&items), Some(vec![1]));
        items[1].lazy_children = None;
        items[1].children = vec![MenuItem::new("Notepad", "Notepad", None), lazy("More")];
        assert_eq!(next_unread(&items), Some(vec![1, 1]), "what turned up inside comes next");
        items[1].children[1].lazy_children = None;
        assert_eq!(next_unread(&items), Some(vec![2]));
        items[2].lazy_children = None;
        assert_eq!(next_unread(&items), None);
    }
}
