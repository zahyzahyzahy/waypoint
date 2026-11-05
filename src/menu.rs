//! What the right-click menu holds: a tree of commands, shown as one list that can be filtered.

use std::collections::HashSet;
use std::path::PathBuf;

use eframe::egui::{Context, Pos2, TextureHandle};

use crate::app::{Action, Request};
use crate::commands::Keymap;
use crate::fsops;
use crate::theme::Icon;

#[derive(Clone)]
pub enum MenuCommand {
    App(Action),
    Request(Request),
    /// A command from the system's own menu, by its number there.
    #[cfg_attr(not(windows), allow(dead_code))]
    Shell(u32),
}

#[derive(Clone)]
pub struct MenuItem {
    pub label: String,
    /// What a pin remembers it by.
    pub id: String,
    pub keys: Vec<String>,
    pub command: Option<MenuCommand>,
    pub children: Vec<MenuItem>,
    /// A system submenu that hasn't been read yet, because some are slow to read.
    pub lazy_children: Option<isize>,
    /// Has a dividing line above it.
    pub starts_group: bool,
    pub enabled: bool,
    /// A choice that's on or off, such as the current view.
    pub on: Option<bool>,
    pub glyph: Option<Icon>,
    pub picture: Option<TextureHandle>,
}

impl MenuItem {
    pub fn new(label: impl Into<String>, id: impl Into<String>, command: Option<MenuCommand>) -> MenuItem {
        MenuItem {
            label: label.into(),
            id: id.into(),
            keys: Vec::new(),
            command,
            children: Vec::new(),
            lazy_children: None,
            starts_group: false,
            enabled: true,
            on: None,
            glyph: None,
            picture: None,
        }
    }

    pub fn action(keymap: &Keymap, label: &str, action: Action) -> MenuItem {
        MenuItem { keys: keymap.labels_for(action), ..MenuItem::new(label, format!("{action:?}"), Some(MenuCommand::App(action))) }
    }

    pub fn request(label: &str, request: Request) -> MenuItem {
        MenuItem::new(label, label, Some(MenuCommand::Request(request)))
    }

    pub fn group(label: &str, children: Vec<MenuItem>) -> MenuItem {
        MenuItem { children, ..MenuItem::new(label, label, None) }
    }

    pub fn starting_group(self) -> MenuItem {
        MenuItem { starts_group: true, ..self }
    }

    pub fn enabled_if(self, enabled: bool) -> MenuItem {
        MenuItem { enabled, ..self }
    }

    pub fn choice(self, on: bool) -> MenuItem {
        MenuItem { on: Some(on), ..self }
    }

    pub fn with_glyph(self, glyph: Icon) -> MenuItem {
        MenuItem { glyph: Some(glyph), ..self }
    }

    pub fn is_group(&self) -> bool {
        !self.children.is_empty() || self.lazy_children.is_some()
    }
}

/// Which extra commands a sidebar row adds to its menu.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PlaceKind {
    Plain,
    Bookmark,
    Recent,
}

/// Which set of choices a menu follows.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MenuScope {
    Files,
    Folders,
}

/// The menu's own way to reach its settings, which can't be hidden.
pub const SETTINGS_ITEM: &str = "MenuSettings";

/// Takes out what's hidden, at any depth, along with groups left empty. A dividing line on
/// something removed passes to the next thing still there.
pub fn remove_hidden(items: &mut Vec<MenuItem>, is_hidden: &dyn Fn(&str) -> bool) {
    let mut owed_line = false;
    let old = std::mem::take(items);
    for mut item in old {
        let was_group = !item.children.is_empty();
        remove_hidden(&mut item.children, is_hidden);
        if is_hidden(&item.id) || (was_group && item.children.is_empty()) {
            owed_line |= item.starts_group;
            continue;
        }
        item.starts_group |= owed_line;
        owed_line = false;
        items.push(item);
    }
    if let Some(first) = items.first_mut() {
        first.starts_group = false;
    }
}

#[derive(Clone)]
pub enum MenuTarget {
    /// The selected items in the list.
    Selection,
    /// The folder the list is showing.
    Background,
    /// A row in the sidebar.
    Place(PathBuf, PlaceKind),
}

pub struct MenuState {
    pub items: Vec<MenuItem>,
    pub query: String,
    /// Groups showing their contents, by where they sit in the tree.
    pub open: HashSet<Vec<usize>>,
    pub selected: usize,
    pub at: Pos2,
    /// Filtering looks inside every group, so they all get read the first time.
    pub read_everything: bool,
    pub scope: Option<MenuScope>,
    /// What the menu is about, for system lists read only when a group opens.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub paths: Vec<PathBuf>,
    /// When it opened, for easing it in.
    pub born: std::time::Instant,
    #[cfg_attr(not(windows), allow(dead_code))]
    pub ctx: Context,
    #[cfg(windows)]
    pub shell: Option<crate::shellmenu::ShellMenu>,
}

impl MenuState {
    pub fn new(at: Pos2, ctx: &Context) -> MenuState {
        MenuState {
            items: Vec::new(),
            query: String::new(),
            open: HashSet::new(),
            selected: 0,
            at,
            read_everything: false,
            scope: None,
            paths: Vec::new(),
            born: std::time::Instant::now(),
            ctx: ctx.clone(),
            #[cfg(windows)]
            shell: None,
        }
    }
}

/// One line of the list as it's shown right now.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub path: Vec<usize>,
    pub depth: usize,
    /// While filtering, the item's whole route, such as `Send to > Desktop`.
    pub text: Option<String>,
    /// Which characters of `text` matched.
    pub hits: Vec<usize>,
    pub starts_group: bool,
    pub pinned: bool,
}

pub fn item_at<'a>(items: &'a [MenuItem], path: &[usize]) -> Option<&'a MenuItem> {
    let (first, rest) = path.split_first()?;
    let item = items.get(*first)?;
    if rest.is_empty() {
        Some(item)
    } else {
        item_at(&item.children, rest)
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn item_at_mut<'a>(items: &'a mut [MenuItem], path: &[usize]) -> Option<&'a mut MenuItem> {
    let (first, rest) = path.split_first()?;
    let item = items.get_mut(*first)?;
    if rest.is_empty() {
        Some(item)
    } else {
        item_at_mut(&mut item.children, rest)
    }
}

fn find_by_id(items: &[MenuItem], id: &str, path: &mut Vec<usize>) -> Option<Vec<usize>> {
    for (index, item) in items.iter().enumerate() {
        path.push(index);
        if item.id == id && !item.is_group() {
            return Some(path.clone());
        }
        if let Some(found) = find_by_id(&item.children, id, path) {
            return Some(found);
        }
        path.pop();
    }
    None
}

/// The lines to show: pinned commands first, then the tree with its open groups. With something
/// typed, every command that matches instead, best first, whichever group it's in.
pub fn rows(items: &[MenuItem], open: &HashSet<Vec<usize>>, pins: &[String], query: &str) -> Vec<Row> {
    let needle = query.trim().to_lowercase();
    if !needle.is_empty() {
        let mut found = Vec::new();
        matching_rows(items, "", &mut Vec::new(), &needle, &mut found);
        found.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        return found.into_iter().map(|(_, row)| row).collect();
    }
    let pinned: Vec<Vec<usize>> = pins.iter().filter_map(|pin| find_by_id(items, pin, &mut Vec::new())).collect();
    let mut out: Vec<Row> = pinned.iter().map(|path| Row { path: path.clone(), depth: 0, text: None, hits: Vec::new(), starts_group: false, pinned: true }).collect();
    let pinned_count = out.len();
    tree_rows(items, open, &pinned, &mut Vec::new(), &mut out);
    if let Some(first) = out.get_mut(pinned_count) {
        first.starts_group = pinned_count > 0;
    }
    out
}

fn tree_rows(items: &[MenuItem], open: &HashSet<Vec<usize>>, pinned: &[Vec<usize>], path: &mut Vec<usize>, out: &mut Vec<Row>) {
    for (index, item) in items.iter().enumerate() {
        path.push(index);
        if !pinned.contains(path) {
            out.push(Row { path: path.clone(), depth: path.len() - 1, text: None, hits: Vec::new(), starts_group: item.starts_group, pinned: false });
            if open.contains(path) {
                tree_rows(&item.children, open, pinned, path, out);
            }
        }
        path.pop();
    }
}

fn matching_rows(items: &[MenuItem], route: &str, path: &mut Vec<usize>, needle: &str, out: &mut Vec<(i32, Row)>) {
    for (index, item) in items.iter().enumerate() {
        path.push(index);
        let text = if route.is_empty() { item.label.clone() } else { format!("{route} > {}", item.label) };
        if item.is_group() {
            matching_rows(&item.children, &text, path, needle, out);
        } else if item.command.is_some() {
            if let Some(score) = fsops::fuzzy_score(needle, &text) {
                let hits = fsops::fuzzy_positions(needle, &text);
                out.push((score, Row { path: path.clone(), depth: 0, text: Some(text), hits, starts_group: false, pinned: false }));
            }
        }
        path.pop();
    }
}

/// Puts a new item right after the one with this id, or at the end if there's no such item.
pub fn insert_after(items: &mut Vec<MenuItem>, id: &str, new: MenuItem) {
    let at = items.iter().position(|item| item.id == id).map_or(items.len(), |at| at + 1);
    items.insert(at, new);
}

/// Puts new items just before the one with this id, or at the end if there's no such item.
pub fn insert_before(items: &mut Vec<MenuItem>, id: &str, new: Vec<MenuItem>) {
    let at = items.iter().position(|item| item.id == id).unwrap_or(items.len());
    items.splice(at..at, new);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(label: &str) -> MenuItem {
        MenuItem::new(label, label, Some(MenuCommand::App(Action::Open)))
    }

    fn sample() -> Vec<MenuItem> {
        vec![
            item("Open"),
            MenuItem::group("Send to", vec![item("Desktop"), item("Mail")]).starting_group(),
            item("Properties").starting_group(),
        ]
    }

    #[test]
    fn a_closed_group_hides_its_contents_and_an_open_one_shows_them_indented() {
        let closed = rows(&sample(), &HashSet::new(), &[], "");
        assert_eq!(closed.iter().map(|r| r.path.clone()).collect::<Vec<_>>(), [vec![0], vec![1], vec![2]]);
        let open: HashSet<Vec<usize>> = [vec![1]].into_iter().collect();
        let shown = rows(&sample(), &open, &[], "");
        assert_eq!(shown.len(), 5);
        assert_eq!(shown[2].depth, 1);
        assert_eq!(item_at(&sample(), &shown[2].path).unwrap().label, "Desktop");
    }

    #[test]
    fn filtering_reaches_inside_groups_and_names_the_route() {
        let found = rows(&sample(), &HashSet::new(), &[], "desk");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].text.as_deref(), Some("Send to > Desktop"));
        assert_eq!(found[0].path, [1, 0]);
        assert!(!found[0].hits.is_empty());
    }

    #[test]
    fn filtering_leaves_out_groups_and_ranks_the_best_match_first() {
        let found = rows(&sample(), &HashSet::new(), &[], "op");
        assert_eq!(item_at(&sample(), &found[0].path).unwrap().label, "Open");
        assert!(found.iter().all(|row| !item_at(&sample(), &row.path).unwrap().is_group()));
    }

    #[test]
    fn pinned_commands_move_to_the_top_and_leave_their_old_place() {
        let shown = rows(&sample(), &HashSet::new(), &["Properties".to_owned(), "Gone".to_owned()], "");
        assert_eq!(shown[0].path, [2]);
        assert!(shown[0].pinned);
        assert_eq!(shown.len(), 3);
        assert!(shown[1].starts_group);
        assert!(!shown.iter().skip(1).any(|row| row.path == [2]));
    }

    #[test]
    fn a_command_inside_a_group_can_be_pinned() {
        let shown = rows(&sample(), &HashSet::new(), &["Mail".to_owned()], "");
        assert_eq!(shown[0].path, [1, 1]);
    }

    #[test]
    fn hidden_items_go_at_any_depth_and_lines_are_kept() {
        let mut items = sample();
        remove_hidden(&mut items, &|id| id == "Desktop");
        assert_eq!(items[1].children.len(), 1);
        remove_hidden(&mut items, &|id| id == "Mail");
        assert_eq!(items.iter().map(|item| item.label.as_str()).collect::<Vec<_>>(), ["Open", "Properties"]);
        assert!(items[1].starts_group);
        // Nothing is left to divide from at the top.
        remove_hidden(&mut items, &|id| id == "Open");
        assert!(!items[0].starts_group);
    }

    #[test]
    fn a_group_that_reads_its_contents_later_stays_until_it_does() {
        let mut items = vec![MenuItem { lazy_children: Some(1), ..MenuItem::new("Later", "Later", None) }];
        remove_hidden(&mut items, &|_| false);
        assert_eq!(items.len(), 1);
    }

    #[test]
    fn new_items_land_beside_the_named_one() {
        let mut items = sample();
        insert_after(&mut items, "Open", item("Open in"));
        assert_eq!(items[1].label, "Open in");
        insert_before(&mut items, "Properties", vec![item("Copy path")]);
        assert_eq!(items[3].label, "Copy path");
        insert_after(&mut items, "Missing", item("Last"));
        assert_eq!(items.last().unwrap().label, "Last");
    }
}
