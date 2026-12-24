//! The inspector: details and a preview of whatever is selected. Pictures and PDF pages zoom and
//! pan; code is coloured and can be searched; JSON opens as a tree, CSV as a sortable table; sound
//! and video show their details, a picture, and a way to play them.

use std::collections::HashSet;
use std::path::PathBuf;

use eframe::egui::{
    self, pos2, text::LayoutJob, vec2, Align2, Color32, FontId, Frame, Key, Rect, RichText, ScrollArea, Sense, Stroke, TextEdit, TextFormat,
    TextWrapMode, Ui, Vec2,
};

use super::files::draw_entry_icon;
use super::{divider, gid, paint_centered_y, small_icon_button, text_galley, tip_for};
use crate::animation::{self, Playback};
use crate::app::{Action, ImageScale, Inspector, Panel, Shared};
use crate::fsextra::{self, DirStats};
use crate::fsops::{self, Entry, Kind};
use crate::highlight::{Span, Tok};
use crate::jsontree;
use crate::media::MediaInfo;
use crate::sharp;
use crate::preview::{Details, JsonPreview, PageState, MAX_TEXT_PREVIEW, PREVIEW_SIZE};
use crate::settings::FONT_SIZE_RANGE;
use crate::table::{self, Table};
use crate::theme::{draw_folder, draw_file, rgb, Icon, Palette};

/// The text looked for, whether it was in the JSON tree, and each match as line, start and end
/// (or, in the tree, the node).
type Found = (String, bool, Vec<(u32, u32, u32)>);
/// A column to sort by, and whether it goes down rather than up.
type Sort = Option<(usize, bool)>;

/// What the inspector remembers about the file it's showing, forgotten when another is chosen.
#[derive(Default)]
pub struct PreviewState {
    path: Option<PathBuf>,
    /// Matches for the find box: the text looked for, whether it was in the JSON tree, and each
    /// match as line, start and end (or, in the tree, the node).
    found: Option<Found>,
    current: usize,
    /// The view should bring the current match, or the JSON error, into sight.
    scroll_to_match: bool,
    collapsed: Option<HashSet<u32>>,
    json_rows: Option<Vec<u32>>,
    selected_node: Option<u32>,
    sort: Option<(usize, bool)>,
    /// The table's rows for a filter and sort.
    table_rows: Option<(String, Sort, Vec<u32>)>,
    widths: Option<Vec<f32>>,
    page: usize,
    pages: Option<usize>,
    /// Pages to move by, from the page commands.
    pub page_step: i32,
    /// Play or pause was asked for from a command.
    pub toggle_play: bool,
    /// Where an animated picture has got to, and whether a click has paused it.
    playback: Playback,
    /// Where the JSON stops making sense has been brought into view once.
    error_shown: bool,
    /// Which reading of the file the rest is about (see [`Details::generation`]).
    generation: u64,
}

impl PreviewState {
    /// When the file has been read again, as when it changes on disk while shown, forgets
    /// everything that points into the old contents: matches, open and closed nodes, rows, column
    /// widths and the sort. `None`, while the details are still being read, changes nothing.
    fn follow(&mut self, generation: Option<u64>) {
        let Some(generation) = generation.filter(|&generation| generation != self.generation) else { return };
        *self = PreviewState {
            path: self.path.take(),
            generation,
            page: self.page,
            pages: self.pages,
            page_step: self.page_step,
            toggle_play: self.toggle_play,
            playback: self.playback,
            ..PreviewState::default()
        };
    }
}

/// What the preview area shows.
enum Shows<'a> {
    Picture,
    Pdf,
    Media(&'a MediaInfo),
    JsonTree(&'a jsontree::Doc),
    Table(&'a Table),
    Text,
    Children,
    Nothing,
}

pub fn draw(ui: &mut Ui, panel: &mut Panel, sh: &mut Shared, area: Rect) {
    let p = sh.palette;
    ui.painter().rect_filled(area, 0.0, p.frosted(p.side, false));
    ui.spacing_mut().item_spacing = vec2(2.0, 4.0);
    let id = panel.id;
    let Panel { tabs, active, inspector, .. } = panel;
    let pane = &tabs[*active];

    let mut content = ui.new_child(egui::UiBuilder::new().max_rect(area.shrink(8.0)).layout(egui::Layout::top_down(egui::Align::LEFT)));
    let selected_count = pane.selected_count;
    let single = if selected_count > 1 { None } else { pane.cursor_entry() };
    let loaded = single.and_then(|entry| sh.loader.details(&entry.path, (entry.size, entry.modified)).cloned());
    let generation = loaded.as_ref().map(|details| details.generation);
    let details = single.map(|_| loaded.unwrap_or_default());
    let shown_path = single.map(|entry| entry.path.clone());
    if inspector.view.path != shown_path {
        // The whole picture of what was shown before is of no more use.
        if inspector.view.path.as_deref().is_some_and(|before| sh.loader.holds_full(before)) {
            sh.loader.drop_full();
        }
        inspector.view = PreviewState { path: shown_path.clone(), ..PreviewState::default() };
    }
    inspector.view.follow(generation);
    if !inspector.view.error_shown && matches!(details.as_ref().and_then(|d| d.json.as_deref()), Some(JsonPreview::Invalid(_))) {
        inspector.view.error_shown = true;
        inspector.view.scroll_to_match = true;
    }
    // A sound stops when something else is chosen in the panel that played it.
    if sh.player.owner == id && sh.player.current().is_some() && sh.player.origin != shown_path {
        sh.player.stop();
    }
    let shows = match (single, &details) {
        (Some(entry), Some(details)) => what_shows(entry, details, inspector.raw),
        _ => Shows::Nothing,
    };
    let has_text = matches!(shows, Shows::Text);
    let raw_label = details.as_ref().filter(|d| d.text.is_some()).and_then(|d| {
        if matches!(d.json.as_deref(), Some(JsonPreview::Tree(_))) {
            Some("Show as a tree or as text")
        } else if matches!(d.table.as_deref(), Some(Ok(_))) {
            Some("Show as a table or as text")
        } else {
            None
        }
    });
    let tree = if let Shows::JsonTree(doc) = shows { Some(doc) } else { None };
    toolbar(&mut content, sh, inspector, &shows, raw_label);

    if inspector.filter_open {
        let filter_id = gid(("inspector-filter", id));
        let hint = match shows {
            Shows::Text => "Filter lines…",
            Shows::Table(_) => "Filter rows…",
            _ => "Filter items…",
        };
        let width = content.available_width();
        let response = content.add(TextEdit::singleline(&mut inspector.filter).id(filter_id).hint_text(hint).desired_width(width));
        if response.lost_focus() && content.input(|i| i.key_pressed(Key::Escape)) {
            inspector.filter_open = false;
            inspector.filter.clear();
        }
    }
    if inspector.find_open && (has_text || tree.is_some()) {
        match (tree, &details) {
            (Some(doc), _) => update_tree_matches(&mut inspector.view, doc, &inspector.find),
            (None, Some(details)) => update_text_matches(&mut inspector.view, details.text.as_deref().map_or(&[], |lines| lines.as_slice()), &inspector.find),
            _ => {}
        }
        find_bar(&mut content, inspector, id, &p);
    }

    if selected_count > 1 {
        many_selected(&mut content, pane, &p);
        return;
    }
    let Some(entry) = single else {
        folder_summary(&mut content, pane, &p);
        return;
    };
    let no_details = Details::default();
    let details = details.as_ref().unwrap_or(&no_details);

    if inspector.details {
        title(&mut content, entry, &p);
        info_block(&mut content, entry, details, &p);
    }
    let width = content.available_width();
    let rest = content.available_rect_before_wrap();
    if rest.height() < 20.0 {
        return;
    }
    divider(&content, pos2(rest.left(), rest.top()), pos2(rest.left() + width, rest.top()), &p);
    content.add_space(4.0);

    let font_size = text_size(&content, inspector, sh);
    match shows {
        Shows::Picture => image_view(&mut content, sh, inspector, entry, details, id),
        Shows::Pdf => pdf_view(&mut content, sh, inspector, entry, id),
        Shows::Media(info) => media_view(&mut content, sh, inspector, entry, info, id),
        Shows::JsonTree(doc) => json_view(&mut content, sh, inspector, doc, font_size),
        Shows::Table(table) => table_view(&mut content, sh, inspector, table, font_size),
        Shows::Text => {
            let lines = details.text.as_deref().map_or(&[][..], |lines| lines.as_slice());
            let mut error_line = None;
            match details.json.as_deref() {
                Some(JsonPreview::Invalid(error)) => {
                    let message = format!("Not valid JSON: {} (line {}, column {}). Shown as text.", error.message, error.line, error.column);
                    note(&mut content, &message, p.danger);
                    error_line = Some(error.line.saturating_sub(1));
                }
                Some(JsonPreview::TooBig) => {
                    let limit = fsops::format_size(crate::preview::MAX_JSON_TREE);
                    note(&mut content, &format!("Too big to show as a tree (over {limit}). Shown as text."), p.faint);
                }
                _ => {}
            }
            if let Some(Err(error)) = details.table.as_deref() {
                note(&mut content, &format!("Couldn't read this as a table: {error}"), p.danger);
            }
            let spans = details.highlight.as_ref().map(|h| h.spans.as_slice());
            let look = TextLook { lines, spans, cut: details.text_cut, error_line };
            text_view(&mut content, &look, inspector, font_size, &p);
        }
        Shows::Children => children_view(&mut content, details, inspector, &p),
        Shows::Nothing if !inspector.details => {
            let icon = Rect::from_center_size(rest.center(), vec2(72.0, 72.0));
            draw_entry_icon(&content, icon, entry, &p, false);
        }
        Shows::Nothing if !entry.is_dir => {
            let room = content.available_rect_before_wrap();
            content.painter().text(room.center(), Align2::CENTER_CENTER, "No preview for this kind of file", FontId::proportional(12.5), p.faint);
        }
        Shows::Nothing => {}
    }
}

fn what_shows<'a>(entry: &Entry, details: &'a Details, raw: bool) -> Shows<'a> {
    if entry.is_file && entry.is_pdf() {
        return Shows::Pdf;
    }
    if entry.is_file && entry.kind == Kind::Image {
        return Shows::Picture;
    }
    if let Some(info) = details.media.as_deref() {
        return Shows::Media(info);
    }
    if !raw {
        if let Some(JsonPreview::Tree(doc)) = details.json.as_deref() {
            return Shows::JsonTree(doc);
        }
        if let Some(Ok(table)) = details.table.as_deref() {
            return Shows::Table(table);
        }
    }
    if details.text.is_some() {
        return Shows::Text;
    }
    if !details.children.is_empty() {
        return Shows::Children;
    }
    Shows::Nothing
}

/// The text size someone chose, in whole points from 8 to 32, as the original allows.
fn text_points(inspector: &Inspector, sh: &Shared) -> i32 {
    (sh.settings.inspector_font + inspector.font_delta).clamp(*FONT_SIZE_RANGE.start(), *FONT_SIZE_RANGE.end()).round() as i32
}

/// The preview's text size in points: the inspector's own size, following the interface zoom.
fn text_size(ui: &Ui, inspector: &Inspector, sh: &Shared) -> f32 {
    (sh.settings.inspector_font + inspector.font_delta).clamp(*FONT_SIZE_RANGE.start(), *FONT_SIZE_RANGE.end()) * 4.0 / 3.0 / ui.ctx().zoom_factor() * sh.settings.ui_zoom / 100.0
}

fn note(ui: &mut Ui, text: &str, color: Color32) {
    ui.add(egui::Label::new(RichText::new(text).size(11.5).color(color)).wrap_mode(TextWrapMode::Wrap));
}

fn toolbar(ui: &mut Ui, sh: &mut Shared, inspector: &mut Inspector, shows: &Shows, raw_label: Option<&str>) {
    let p = sh.palette;
    let is_picture = matches!(shows, Shows::Picture | Shows::Pdf);
    let has_text = matches!(shows, Shows::Text);
    let tree = matches!(shows, Shows::JsonTree(_));
    let can_filter = matches!(shows, Shows::Text | Shows::Children | Shows::Table(_));
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 1.0;
        let toggle = |ui: &mut Ui, sh: &mut Shared, icon: Icon, label: &str, action: Action, on: bool| {
            let tip = tip_for(sh, label, action);
            if small_icon_button(ui, &p, icon, &tip, on).clicked() {
                sh.pending.push(action);
            }
        };
        toggle(ui, sh, Icon::Close, "Close inspector", Action::ToggleInspector, false);
        toggle(ui, sh, Icon::Sort, "Extra details", Action::InspectorDetails, inspector.details);
        toggle(ui, sh, Icon::Preview, "Switch inspector side", Action::InspectorLayout, false);
        if is_picture || has_text || tree || matches!(shows, Shows::Table(_)) {
            toggle(ui, sh, Icon::Plus, "Bigger", Action::InspectorBigger, false);
            toggle(ui, sh, Icon::Up, "Smaller", Action::InspectorSmaller, false);
        }
        // Text shows its size in points beside the buttons, as the original's footer does
        // (`0x14009ab90`: "%d", in the range 8 to 32).
        if has_text || tree {
            let size = text_points(inspector, sh);
            ui.label(RichText::new(format!("{size}")).size(11.5).color(p.dim)).on_hover_text("Text size in points, 8 to 32");
        }
        if has_text {
            toggle(ui, sh, Icon::Forward, "Wrap long lines", Action::InspectorWrap, inspector.wrap);
            toggle(ui, sh, Icon::List, "Line numbers", Action::InspectorLines, inspector.line_numbers);
            toggle(ui, sh, Icon::Menu, "Show spaces and tabs", Action::InspectorWhitespace, inspector.whitespace);
        }
        if has_text || tree {
            toggle(ui, sh, Icon::Search, "Find in preview", Action::InspectorFind, inspector.find_open);
        }
        if can_filter {
            toggle(ui, sh, Icon::Funnel, "Filter contents", Action::InspectorFilter, inspector.filter_open);
        }
        if let Some(label) = raw_label {
            toggle(ui, sh, Icon::Tree, label, Action::InspectorRaw, !inspector.raw);
        }
        if let Shows::JsonTree(doc) = shows {
            if small_icon_button(ui, &p, Icon::Collapse, "Open everything", false).clicked() {
                inspector.view.collapsed = Some(HashSet::new());
                inspector.view.json_rows = None;
            }
            if small_icon_button(ui, &p, Icon::Expand, "Close everything but the top", false).clicked() {
                let closed = doc.nodes.iter().enumerate().filter(|(_, node)| node.is_container() && node.depth > 0).map(|(at, _)| at as u32).collect();
                inspector.view.collapsed = Some(closed);
                inspector.view.json_rows = None;
            }
        }
        if is_picture {
            toggle(ui, sh, Icon::Grid, "Checkerboard behind pictures", Action::InspectorGrid, inspector.checkerboard);
            toggle(ui, sh, Icon::Layers, "Fit or actual size", Action::InspectorScale, inspector.image_scale != ImageScale::Fit);
        }
    });
}

/// The find box, with how many matches there are and buttons to step through them.
fn find_bar(ui: &mut Ui, inspector: &mut Inspector, id: u64, p: &Palette) {
    let count = inspector.view.found.as_ref().map_or(0, |(_, _, found)| found.len());
    let mut step = 0i32;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let width = (ui.available_width() - 120.0).max(60.0);
        let find_id = gid(("inspector-find", id));
        let response = ui.add(TextEdit::singleline(&mut inspector.find).id(find_id).hint_text("Find…").desired_width(width));
        if std::mem::take(&mut inspector.find_focus) {
            response.request_focus();
        }
        if response.changed() {
            inspector.view.scroll_to_match = true;
        }
        if response.lost_focus() {
            let (enter, escape, shift) = ui.input(|i| (i.key_pressed(Key::Enter), i.key_pressed(Key::Escape), i.modifiers.shift));
            if enter {
                step = if shift { -1 } else { 1 };
                response.request_focus();
            } else if escape {
                inspector.find_open = false;
                inspector.find.clear();
            }
        }
        let label = match (count, inspector.find.trim().is_empty()) {
            (_, true) => String::new(),
            (0, false) => "No matches".to_owned(),
            (count, false) => format!("{} of {count}", inspector.view.current.min(count - 1) + 1),
        };
        let (rect, _) = ui.allocate_exact_size(vec2(64.0, 22.0), Sense::hover());
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, label, FontId::proportional(11.5), p.faint);
        if small_icon_button(ui, p, Icon::Back, "Previous match  (Shift+Enter)", false).clicked() {
            step = -1;
        }
        if small_icon_button(ui, p, Icon::Forward, "Next match  (Enter)", false).clicked() {
            step = 1;
        }
    });
    if step != 0 && count > 0 {
        let current = inspector.view.current.min(count - 1) as i64 + i64::from(step);
        inspector.view.current = current.rem_euclid(count as i64) as usize;
        inspector.view.scroll_to_match = true;
    }
}

/// Finds the text in the lines, ignoring letter case, if it's changed since last time.
fn update_text_matches(view: &mut PreviewState, lines: &[String], find: &str) {
    let needle = find.trim().to_lowercase();
    if view.found.as_ref().is_some_and(|(text, tree, _)| *text == needle && !tree) {
        return;
    }
    view.found = Some((needle.clone(), false, text_matches(lines, &needle)));
    view.current = 0;
}

/// The most matches the find box collects.
const MAX_MATCHES: usize = 100_000;

/// Each place a lower-case needle appears, as line, start and end, up to [`MAX_MATCHES`].
fn text_matches(lines: &[String], needle: &str) -> Vec<(u32, u32, u32)> {
    let mut found = Vec::new();
    if needle.is_empty() {
        return found;
    }
    'lines: for (at, line) in lines.iter().enumerate() {
        for (start, end) in match_ranges(line, needle) {
            found.push((at as u32, start as u32, end as u32));
            if found.len() >= MAX_MATCHES {
                break 'lines;
            }
        }
    }
    found
}

fn update_tree_matches(view: &mut PreviewState, doc: &jsontree::Doc, find: &str) {
    let needle = find.trim().to_lowercase();
    if view.found.as_ref().is_some_and(|(text, tree, _)| *text == needle && *tree) {
        return;
    }
    let found = doc.search(&needle).into_iter().map(|node| (node, 0, 0)).collect();
    view.found = Some((needle, true, found));
    view.current = 0;
}

/// Where a lower-case needle appears in a line, in the line's own bytes.
fn match_ranges(line: &str, needle: &str) -> Vec<(usize, usize)> {
    let lower = line.to_lowercase();
    // Lower-casing can change a few characters' lengths; then only exact matches are safe to mark.
    let haystack = if lower.len() == line.len() { lower.as_str() } else { line };
    haystack
        .match_indices(needle)
        .map(|(start, found)| (start, start + found.len()))
        .filter(|&(start, end)| line.is_char_boundary(start) && line.is_char_boundary(end))
        .collect()
}

fn title(ui: &mut Ui, entry: &Entry, p: &Palette) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::hover());
        draw_entry_icon(ui, rect, entry, p, false);
        ui.add(egui::Label::new(RichText::new(&entry.name).size(14.5).strong()).wrap_mode(TextWrapMode::Wrap));
    });
}

fn info_row(ui: &mut Ui, label: &str, value: &str, p: &Palette) {
    if value.is_empty() {
        return;
    }
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let (rect, _) = ui.allocate_exact_size(vec2(82.0, 17.0), Sense::hover());
        let galley = text_galley(ui, label, 12.0, p.faint, rect.width());
        paint_centered_y(ui, rect, rect.left(), galley);
        ui.add(egui::Label::new(RichText::new(value).size(12.0).color(p.text)).wrap_mode(TextWrapMode::Wrap));
    });
}

fn info_block(ui: &mut Ui, entry: &Entry, details: &Details, p: &Palette) {
    if let Some(drive) = &entry.drive {
        info_row(ui, "File system", &drive.file_system, p);
        info_row(ui, "Capacity", &fsops::format_size(drive.total), p);
        info_row(ui, "Free", &fsops::format_size(drive.free), p);
        info_row(ui, "Full", &format!("{}%", drive.percent_full()), p);
        return;
    }
    info_row(ui, "Type", &entry.kind_label(), p);
    if entry.is_dir {
        if let Some(stats) = entry.stats {
            let partial = if stats.unreadable > 0 { " (some folders couldn't be read)" } else { "" };
            info_row(ui, "Size", &format!("{}{partial}", fsops::format_size(stats.size)), p);
            info_row(ui, "Subfolders", &stats.folders.to_string(), p);
            info_row(ui, "Files", &stats.files.to_string(), p);
        } else if let Some(items) = details.folder_items {
            info_row(ui, "Contains", &format!("{items} items"), p);
        }
    } else {
        info_row(ui, "Size", &format!("{} ({} bytes)", fsops::format_size(entry.size), entry.size), p);
    }
    if let Some((width, height)) = details.dimensions {
        info_row(ui, "Dimensions", &format!("{width} × {height}"), p);
    }
    if let Some(lines) = &details.text {
        let more = if details.text_cut { "+" } else { "" };
        info_row(ui, "Text", &format!("UTF-8, {}{more} lines", lines.len()), p);
    }
    if let Some(highlighted) = &details.highlight {
        info_row(ui, "Language", crate::highlight::lang_name(highlighted.lang), p);
    }
    if let Some(JsonPreview::Tree(doc)) = details.json.as_deref() {
        info_row(ui, "JSON", &format!("{} values", doc.nodes.len()), p);
    }
    if let Some(Ok(table)) = details.table.as_deref() {
        let more = if table.cut.is_some() { "+" } else { "" };
        let between = match table.delimiter {
            b'\t' => "tabs",
            b';' => "semicolons",
            b'|' => "bars",
            _ => "commas",
        };
        info_row(ui, "Table", &format!("{} columns, {}{more} rows, split by {between}", table.headers.len(), table.rows.len()), p);
    }
    info_row(ui, "Created", &fsops::format_date(entry.created), p);
    info_row(ui, "Modified", &fsops::format_date(entry.modified), p);
    info_row(ui, "Accessed", &fsops::format_date(entry.accessed), p);
    if let Some(deleted) = entry.deleted {
        info_row(ui, "Deleted", &fsops::format_date(Some(deleted)), p);
    }
    if let Some(original) = &entry.original {
        info_row(ui, "Was in", original, p);
    } else {
        info_row(ui, "Path", &entry.path.to_string_lossy(), p);
    }
    if entry.is_link {
        let target = std::fs::read_link(&entry.path).map_or_else(|_| String::new(), |t: PathBuf| t.to_string_lossy().into_owned());
        info_row(ui, "Points to", &target, p);
    }
}

fn folder_summary(ui: &mut Ui, pane: &crate::pane::Pane, p: &Palette) {
    ui.add_space(8.0);
    ui.label(RichText::new(pane.title()).size(14.5).strong());
    ui.add_space(4.0);
    let (folders, files) = pane.view.iter().fold((0, 0), |(folders, files), &i| {
        if pane.entries[i as usize].is_dir { (folders + 1, files) } else { (folders, files + 1) }
    });
    info_row(ui, "Folders", &folders.to_string(), p);
    info_row(ui, "Files", &files.to_string(), p);
    info_row(ui, "Size", &fsops::format_size(pane.total_size), p);
    if !fsextra::is_virtual(&pane.dir) {
        info_row(ui, "Path", &pane.dir.to_string_lossy(), p);
    }
}

/// What's said about a selection of many items, worked out once per change of selection rather
/// than on every repaint (a hundred thousand selected items made each frame slow).
#[derive(Clone)]
struct SelectionSummary {
    count: usize,
    folders: usize,
    size: u64,
    below: (u64, u64),
    types: String,
}

fn summarise(pane: &crate::pane::Pane) -> SelectionSummary {
    let (mut count, mut folders, mut size) = (0, 0, 0);
    let mut below = DirStats::default();
    let mut types: Vec<&str> = Vec::new();
    for entry in pane.selected_entries() {
        count += 1;
        size += entry.effective_size();
        if entry.is_dir {
            folders += 1;
        } else if !entry.extension().is_empty() {
            types.push(entry.extension());
        }
        if let Some(stats) = &entry.stats {
            below.add(stats);
        }
    }
    types.sort_unstable();
    types.dedup();
    SelectionSummary { count, folders, size, below: (below.folders, below.files), types: types.join(", ") }
}

fn many_selected(ui: &mut Ui, pane: &crate::pane::Pane, p: &Palette) {
    let id = gid("selection-summary");
    let stamp = (pane as *const crate::pane::Pane as usize, pane.view_generation, pane.selection_generation);
    let summary = match ui.ctx().data(|d| d.get_temp::<((usize, u64, u64), SelectionSummary)>(id)) {
        Some((at, summary)) if at == stamp => summary,
        _ => {
            let summary = summarise(pane);
            ui.ctx().data_mut(|d| d.insert_temp(id, (stamp, summary.clone())));
            summary
        }
    };
    ui.add_space(8.0);
    ui.label(RichText::new(format!("{} selected", summary.count)).size(14.5).strong());
    ui.add_space(4.0);
    info_row(ui, "Folders", &summary.folders.to_string(), p);
    info_row(ui, "Files", &(summary.count - summary.folders).to_string(), p);
    info_row(ui, "Total size", &fsops::format_size(summary.size), p);
    if summary.below.0 + summary.below.1 > 0 {
        info_row(ui, "Subfolders", &summary.below.0.to_string(), p);
        info_row(ui, "Files inside", &summary.below.1.to_string(), p);
    }
    if !summary.types.is_empty() {
        info_row(ui, "Types", &summary.types, p);
    }
    ui.add_space(6.0);
    let dim = p.dim;
    let names: Vec<&str> = pane.selected_entries().take(500).map(|entry| entry.name.as_str()).collect();
    let row = ui.text_style_height(&egui::TextStyle::Body);
    ScrollArea::vertical().id_salt("selected-list").auto_shrink(false).show_rows(ui, row, names.len(), |ui, rows| {
        for name in &names[rows] {
            ui.add(egui::Label::new(RichText::new(*name).size(12.0).color(dim)).truncate());
        }
    });
}

fn checkerboard(ui: &Ui, rect: Rect, p: &Palette) {
    const TILE: f32 = 12.0;
    let (light, dark) = if p.dark { (Color32::from_gray(58), Color32::from_gray(42)) } else { (Color32::from_gray(245), Color32::from_gray(222)) };
    ui.painter().rect_filled(rect, 0.0, light);
    let painter = ui.painter_at(rect);
    let (columns, rows) = ((rect.width() / TILE).ceil() as i32, (rect.height() / TILE).ceil() as i32);
    for row in 0..rows.min(200) {
        for column in 0..columns.min(200) {
            if (row + column) % 2 == 1 {
                let tile = Rect::from_min_size(rect.min + vec2(column as f32 * TILE, row as f32 * TILE), vec2(TILE, TILE));
                painter.rect_filled(tile, 0.0, dark);
            }
        }
    }
}

/// The scale a picture of `real` size is shown at in `area`, from the inspector's zoom.
fn current_scale(inspector: &Inspector, area: Rect, real: Vec2) -> f32 {
    let fit = (area.width() / real.x.max(1.0)).min(area.height() / real.y.max(1.0)).min(1.0);
    match inspector.image_scale {
        ImageScale::Fit => fit,
        ImageScale::Actual => 1.0,
        ImageScale::Custom(value) => value,
    }
}

/// Shows a picture that zooms with the scroll wheel (with Ctrl or Cmd while it fits), pans when
/// dragged, and switches between fitting and actual size on a double-click.
fn zoomable(ui: &mut Ui, inspector: &mut Inspector, area: Rect, response: &egui::Response, texture: &egui::TextureHandle, real: Vec2, p: &Palette) {
    let scale = current_scale(inspector, area, real);
    if response.hovered() {
        let (scroll, command) = ui.input(|i| (i.smooth_scroll_delta.y, i.modifiers.command));
        if scroll != 0.0 && (command || inspector.image_scale != ImageScale::Fit) {
            let factor = (scroll * 0.004).exp();
            inspector.image_scale = ImageScale::Custom((scale * factor).clamp(0.05, 32.0));
        }
    }
    if response.dragged() && inspector.image_scale != ImageScale::Fit {
        inspector.pan += response.drag_delta();
    }
    if response.double_clicked() {
        inspector.pan = vec2(0.0, 0.0);
        inspector.image_scale = if inspector.image_scale == ImageScale::Fit { ImageScale::Actual } else { ImageScale::Fit };
    }

    let shown = real * scale;
    let pan = if inspector.image_scale == ImageScale::Fit { vec2(0.0, 0.0) } else { inspector.pan };
    let rect = Rect::from_center_size(area.center() + pan, shown);
    let painter = ui.painter_at(area);
    if inspector.checkerboard {
        checkerboard(ui, rect.intersect(area), p);
    }
    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    painter.image(texture.id(), rect, uv, Color32::WHITE);
    let label = format!("{:.0}%", scale * 100.0);
    painter.text(area.right_bottom() - vec2(6.0, 4.0), Align2::RIGHT_BOTTOM, label, FontId::proportional(11.5), p.dim);
}

fn image_view(ui: &mut Ui, sh: &mut Shared, inspector: &mut Inspector, entry: &Entry, details: &Details, id: u64) {
    let p = sh.palette;
    let area = ui.available_rect_before_wrap();
    let response = ui.interact(area, gid(("inspector-image", id)), Sense::click_and_drag());
    let Some(texture) = sh.loader.image(&entry.path, PREVIEW_SIZE, entry.modified) else {
        let failed = sh.loader.image_failed(&entry.path, PREVIEW_SIZE, entry.modified);
        let message = if failed { "This picture can't be shown here" } else { "Loading…" };
        ui.painter().text(area.center(), Align2::CENTER_CENTER, message, FontId::proportional(12.5), p.faint);
        return;
    };
    // The preview may be scaled down from the file; "actual size" means the file's own pixels.
    let real = details.dimensions.map_or(texture.size_vec2(), |(w, h)| vec2(w as f32, h as f32));
    // A moving picture is drawn from its own frames however far it's zoomed: the whole picture
    // is a still one.
    let shown = match moving_picture(ui, sh, inspector, entry, &response, id) {
        Moving::Frame(frame) => frame,
        Moving::Reading => texture,
        Moving::Still => whole_if_zoomed(ui, sh, inspector, entry, area, real, texture, id),
    };
    zoomable(ui, inspector, area, &response, &shown, real, &p);
}

enum Moving {
    /// The frame to draw now.
    Frame(egui::TextureHandle),
    /// Not yet known whether it moves.
    Reading,
    Still,
}

/// The selected picture as it plays, if it moves. A click pauses it and another lets it go on,
/// or plays it again once it has finished.
fn moving_picture(ui: &Ui, sh: &mut Shared, inspector: &mut Inspector, entry: &Entry, response: &egui::Response, id: u64) -> Moving {
    // An inspector sliding shut asks for nothing.
    if !sh.settings.play_animations || !inspector.open || !animation::may_animate(&entry.name.to_lowercase()) {
        return Moving::Still;
    }
    // There's room for one inspector's. With two, the panel in use has it.
    if sh.active_panel != id && !sh.loader.clip_free_for(&entry.path) {
        return Moving::Still;
    }
    let Some((frames, plays)) = sh.loader.clip(&entry.path, PREVIEW_SIZE, entry.modified) else {
        return if sh.loader.clip_pending(&entry.path, PREVIEW_SIZE) { Moving::Reading } else { Moving::Still };
    };
    let delays: Vec<_> = frames.iter().map(|(_, delay)| *delay).collect();
    if response.clicked() {
        inspector.view.playback.click(ui.input(|i| i.time), animation::run_length(&delays, plays));
    }
    let at = animation::showing(ui.ctx(), &mut inspector.view.playback, &delays, plays, ui.is_rect_visible(response.rect));
    Moving::Frame(frames[at].0.clone())
}

/// The whole picture, once the zoom would show more than the preview has and it has arrived, and
/// the preview until then.
#[allow(clippy::too_many_arguments)]
fn whole_if_zoomed(ui: &Ui, sh: &mut Shared, inspector: &Inspector, entry: &Entry, area: Rect, real: Vec2, preview: egui::TextureHandle, id: u64) -> egui::TextureHandle {
    // An inspector sliding shut asks for nothing.
    if !inspector.open {
        return preview;
    }
    let side = sharp::full_side(ui.ctx().input(|i| i.max_texture_side));
    let points = current_scale(inspector, area, real) * real.x.max(real.y);
    let have = preview.size().into_iter().max().unwrap_or(0) as u32;
    if !sharp::needs_full((real.x as u32, real.y as u32), points, ui.ctx().pixels_per_point(), have, side) {
        sh.loader.keep_full(&entry.path);
        return preview;
    }
    // There's room for one. With two inspectors zoomed, the panel in use has it, so they don't
    // take it from each other every frame.
    if sh.active_panel != id && !sh.loader.full_free_for(&entry.path) {
        return preview;
    }
    sh.loader.full_image(&entry.path, entry.modified, side).unwrap_or(preview)
}

/// A PDF, a page at a time, drawn in the background. Zooming in asks for a sharper drawing.
fn pdf_view(ui: &mut Ui, sh: &mut Shared, inspector: &mut Inspector, entry: &Entry, id: u64) {
    let p = sh.palette;
    let view = &mut inspector.view;
    let last = view.pages.map_or(0, |pages| pages.saturating_sub(1));
    let mut step = std::mem::take(&mut view.page_step);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        if small_icon_button(ui, &p, Icon::Back, &tip_for(sh, "Previous page", Action::InspectorPreviousPage), false).clicked() {
            step -= 1;
        }
        let label = match view.pages {
            Some(pages) => format!("Page {} of {pages}", view.page + 1),
            None => format!("Page {}", view.page + 1),
        };
        let response = ui.label(RichText::new(label).size(12.0).color(p.dim));
        if view.pages.is_none() && cfg!(not(windows)) {
            response.on_hover_text("Only the first page can be shown on this system");
        }
        if small_icon_button(ui, &p, Icon::Forward, &tip_for(sh, "Next page", Action::InspectorNextPage), false).clicked() {
            step += 1;
        }
    });
    if step != 0 {
        let page = (view.page as i64 + i64::from(step)).clamp(0, last as i64) as usize;
        if page != view.page {
            view.page = page;
            inspector.pan = Vec2::ZERO;
        }
    }
    let page = inspector.view.page;
    let area = ui.available_rect_before_wrap();
    let response = ui.interact(area, gid(("inspector-image", id)), Sense::click_and_drag());
    match sh.loader.pdf_page(&entry.path, page, PREVIEW_SIZE, entry.modified) {
        PageState::Loading => {
            ui.painter().text(area.center(), Align2::CENTER_CENTER, "Loading…", FontId::proportional(12.5), p.faint);
        }
        PageState::Failed => {
            let message = if cfg!(any(windows, target_os = "macos")) { "This page couldn't be drawn" } else { "PDF pages can't be drawn on this system" };
            ui.painter().text(area.center(), Align2::CENTER_CENTER, message, FontId::proportional(12.5), p.faint);
        }
        PageState::Ready(texture, pages) => {
            inspector.view.pages = pages.or(inspector.view.pages);
            let size = texture.size_vec2();
            let real = size * (PREVIEW_SIZE as f32 / size.x.max(size.y).max(1.0));
            let wanted = current_scale(inspector, area, real) * real.x.max(real.y) * ui.ctx().pixels_per_point();
            let mut shown = texture;
            if wanted > PREVIEW_SIZE as f32 * 1.2 {
                if let PageState::Ready(sharper, _) = sh.loader.pdf_page(&entry.path, page, PREVIEW_SIZE * 2, entry.modified) {
                    shown = sharper;
                }
            }
            zoomable(ui, inspector, area, &response, &shown, real, &p);
            // The next page is drawn ahead, so turning to it is quick.
            if inspector.view.pages.is_some_and(|pages| page + 1 < pages) {
                let _ = sh.loader.pdf_page(&entry.path, page + 1, PREVIEW_SIZE, entry.modified);
            }
        }
    }
}

/// A round button with a play triangle, or pause bars while playing, and words beside it.
fn play_button(ui: &mut Ui, p: &Palette, pause: bool, label: &str) -> egui::Response {
    let galley = text_galley(ui, label, 12.0, p.text, 400.0);
    let (rect, response) = ui.allocate_exact_size(vec2(galley.size().x + 40.0, 28.0), Sense::click());
    let lit = ui.ctx().animate_bool(response.id.with("lit"), response.hovered());
    ui.painter().rect_filled(rect, p.radius, p.bar);
    if lit > 0.0 {
        ui.painter().rect_filled(rect, p.radius, p.hover.gamma_multiply(lit));
    }
    let center = pos2(rect.left() + 16.0, rect.center().y);
    if pause {
        for x in [-3.5, 3.5] {
            ui.painter().rect_filled(Rect::from_center_size(center + vec2(x, 0.0), vec2(3.5, 11.0)), 1.0, p.accent);
        }
    } else {
        let points = vec![center + vec2(-4.0, -6.0), center + vec2(6.0, 0.0), center + vec2(-4.0, 6.0)];
        ui.painter().add(egui::Shape::convex_polygon(points, p.accent, Stroke::NONE));
    }
    paint_centered_y(ui, rect, rect.left() + 30.0, galley);
    response
}

/// Sound and video: a picture (a video's frame or a sound's cover), a way to play it, and what
/// the file says about itself.
fn media_view(ui: &mut Ui, sh: &mut Shared, inspector: &mut Inspector, entry: &Entry, info: &MediaInfo, id: u64) {
    let p = sh.palette;
    let is_video = crate::preview::media_kind(&entry.name) == Some(true);
    let room = ui.available_rect_before_wrap();
    let height = (room.height() * 0.45).clamp(64.0, 360.0).min(room.width());
    let size = if is_video { PREVIEW_SIZE } else { 600 };
    let picture = sh.loader.image(&entry.path, size, entry.modified);
    let failed = picture.is_none() && sh.loader.image_failed(&entry.path, size, entry.modified);
    let (rect, _) = ui.allocate_exact_size(vec2(room.width(), height), Sense::hover());
    match picture {
        Some(texture) => {
            let real = texture.size_vec2();
            let scale = (rect.width() / real.x).min(rect.height() / real.y);
            let shown = Rect::from_center_size(rect.center(), real * scale);
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            ui.painter().image(texture.id(), shown, uv, Color32::WHITE);
        }
        None if failed => {
            let side = height.min(72.0);
            draw_entry_icon(ui, Rect::from_center_size(rect.center(), vec2(side, side)), entry, &p, false);
        }
        None => {
            ui.painter().text(rect.center(), Align2::CENTER_CENTER, "Loading…", FontId::proportional(12.5), p.faint);
        }
    }
    ui.add_space(6.0);
    let toggle = std::mem::take(&mut inspector.view.toggle_play);
    if is_video || !crate::player::Player::available() {
        if play_button(ui, &p, false, "Play in the system's player").clicked() || toggle {
            sh.pending.push(Action::Open);
        }
        let why = if is_video { "Videos play in the system's own player." } else { "Sound plays in the system's own player here." };
        note(ui, why, p.faint);
    } else {
        player_controls(ui, sh, entry, info, id, toggle);
    }
    ui.add_space(4.0);
    ScrollArea::vertical().id_salt("inspector-media").auto_shrink(false).show(ui, |ui| media_rows(ui, info, &p));
}

fn player_controls(ui: &mut Ui, sh: &mut Shared, entry: &Entry, info: &MediaInfo, id: u64, toggle: bool) {
    let p = sh.palette;
    let mine = sh.player.current().is_some() && sh.player.origin.as_ref() == Some(&entry.path);
    let status = if mine { sh.player.status() } else { crate::player::Status::default() };
    let length = status.length.or(info.duration);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let pause = status.playing && !status.paused;
        let label = if pause { "Pause" } else { "Play" };
        if play_button(ui, &p, pause, label).clicked() || toggle {
            if mine && status.playing {
                sh.player.toggle_pause();
            } else {
                // Something inside an archive plays from a copy in the temporary folder.
                sh.player.play(&crate::preview::readable(&entry.path), info.duration);
                sh.player.owner = id;
                sh.player.origin = Some(entry.path.clone());
            }
        }
        if mine && status.playing && small_icon_button(ui, &p, Icon::Close, "Stop", false).clicked() {
            sh.player.stop();
        }
        let time = match length {
            Some(length) => format!("{} / {}", crate::player::format_time(status.position), crate::player::format_time(length)),
            None => crate::player::format_time(status.position),
        };
        ui.label(RichText::new(time).size(12.0).color(p.dim));
    });
    // How far it's got; on Windows, clicking moves there.
    let (bar, response) = ui.allocate_exact_size(vec2(ui.available_width(), 14.0), if status.can_seek { Sense::click() } else { Sense::hover() });
    let track = Rect::from_center_size(bar.center(), vec2(bar.width(), 4.0));
    ui.painter().rect_filled(track, 2.0, p.border);
    if let Some(length) = length.filter(|&l| l > 0.0) {
        let done = (status.position / length).clamp(0.0, 1.0) as f32;
        ui.painter().rect_filled(Rect::from_min_size(track.min, vec2(track.width() * done, track.height())), 2.0, p.accent);
        if mine && response.clicked() {
            if let Some(pointer) = response.interact_pointer_pos() {
                sh.player.seek(f64::from((pointer.x - track.left()) / track.width()) * length);
            }
        }
    }
    if let Some(error) = &status.error {
        note(ui, error, p.danger);
    }
    if status.playing && !status.paused {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
    }
}

fn media_rows(ui: &mut Ui, info: &MediaInfo, p: &Palette) {
    let text = |value: &Option<String>| value.clone().unwrap_or_default();
    info_row(ui, "Length", &info.duration.map(crate::player::format_time).unwrap_or_default(), p);
    info_row(ui, "Format", &info.format, p);
    info_row(ui, "Codec", &text(&info.codec), p);
    if let (Some(width), Some(height)) = (info.width, info.height) {
        info_row(ui, "Picture", &format!("{width} × {height}"), p);
    }
    if let Some(rate) = info.frame_rate {
        let rate = format!("{rate:.3}");
        info_row(ui, "Frame rate", &format!("{} fps", rate.trim_end_matches('0').trim_end_matches('.')), p);
    }
    if let Some(rate) = info.sample_rate {
        let khz = format!("{:.1}", f64::from(rate) / 1000.0);
        info_row(ui, "Sample rate", &format!("{} kHz", khz.trim_end_matches(".0")), p);
    }
    let channels = match info.channels {
        Some(1) => "Mono".to_owned(),
        Some(2) => "Stereo".to_owned(),
        Some(n) => format!("{n} channels"),
        None => String::new(),
    };
    info_row(ui, "Channels", &channels, p);
    info_row(ui, "Bit depth", &info.bits.map(|bits| format!("{bits}-bit")).unwrap_or_default(), p);
    info_row(ui, "Bit rate", &info.bitrate.map(|rate| format!("{rate} kbit/s")).unwrap_or_default(), p);
    info_row(ui, "Title", &text(&info.title), p);
    info_row(ui, "Artist", &text(&info.artist), p);
    info_row(ui, "Album", &text(&info.album), p);
    info_row(ui, "Year", &text(&info.year), p);
    info_row(ui, "Track", &text(&info.track), p);
    info_row(ui, "Genre", &text(&info.genre), p);
    if info.has_artwork {
        info_row(ui, "Cover", "Inside the file", p);
    }
    if info.format.is_empty() && info.duration.is_none() {
        note(ui, "Nothing more could be read from this file.", p.faint);
    }
}

fn show_whitespace(line: &str) -> String {
    line.replace(' ', "·").replace('\t', "→   ")
}

/// The colour of each kind of token, in the dark and light schemes.
fn tok_color(tok: Tok, plain: Color32, p: &Palette) -> Color32 {
    let (dark, light) = match tok {
        Tok::Plain => return plain,
        Tok::Punct => return p.dim,
        Tok::Keyword => (0xC586C0, 0xAF00DB),
        Tok::Type => (0x4EC9B0, 0x267F99),
        Tok::Literal => (0x569CD6, 0x0000FF),
        Tok::Str => (0xCE9178, 0xA31515),
        Tok::Num => (0xB5CEA8, 0x098658),
        Tok::Comment => (0x6A9955, 0x008000),
        Tok::Func => (0xDCDCAA, 0x795E26),
        Tok::Macro => (0xD7BA7D, 0x811F3F),
        Tok::Tag => (0x569CD6, 0x800000),
        Tok::Attr => (0x9CDCFE, 0xC50000),
        Tok::Key => (0x9CDCFE, 0x0451A5),
        Tok::Heading => (0x4FC1FF, 0x0000FF),
    };
    rgb(if p.dark { dark } else { light })
}

/// Lines longer than this are cut short on screen.
const MAX_SHOWN_LINE: usize = 10_000;

/// One line of text laid out with its colours, the find box's matches and, if wanted, a line number.
#[allow(clippy::too_many_arguments)]
fn line_job(line: &str, spans: &[Span], number: Option<String>, font: &FontId, plain: Color32, p: &Palette, whitespace: bool, marks: &[(usize, usize, bool)], wrap: Option<f32>) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = wrap.unwrap_or(f32::INFINITY);
    let format = |color: Color32, background: Color32| TextFormat { font_id: font.clone(), color, background, ..Default::default() };
    if let Some(number) = number {
        job.append(&number, 0.0, format(p.faint, Color32::TRANSPARENT));
    }
    let mut end = line.len().min(MAX_SHOWN_LINE);
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    let mut cuts: Vec<usize> = vec![0, end];
    for span in spans {
        cuts.extend([span.start as usize, span.end as usize]);
    }
    for &(start, stop, _) in marks {
        cuts.extend([start, stop]);
    }
    cuts.retain(|&cut| cut <= end && line.is_char_boundary(cut));
    cuts.sort_unstable();
    cuts.dedup();
    let mut next_span = 0;
    for pair in cuts.windows(2) {
        let (from, to) = (pair[0], pair[1]);
        while next_span < spans.len() && spans[next_span].end as usize <= from {
            next_span += 1;
        }
        let tok = spans.get(next_span).filter(|span| span.start as usize <= from).map_or(Tok::Plain, |span| span.tok);
        let mark = marks.iter().find(|(start, stop, _)| *start <= from && from < *stop);
        let (color, background) = match mark {
            Some((_, _, true)) => (p.on_selected, p.accent.gamma_multiply(0.85)),
            Some(_) => (tok_color(tok, plain, p), p.accent.gamma_multiply(0.3)),
            None => (tok_color(tok, plain, p), Color32::TRANSPARENT),
        };
        let piece = &line[from..to];
        let piece = if whitespace { show_whitespace(piece) } else { piece.to_owned() };
        job.append(&piece, 0.0, format(color, background));
    }
    if end < line.len() {
        job.append(" …", 0.0, format(p.faint, Color32::TRANSPARENT));
    }
    job
}

struct TextLook<'a> {
    lines: &'a [String],
    spans: Option<&'a [Vec<Span>]>,
    cut: bool,
    /// A line to mark and bring into view, such as where JSON stops making sense.
    error_line: Option<usize>,
}

fn text_view(ui: &mut Ui, look: &TextLook, inspector: &mut Inspector, size: f32, p: &Palette) {
    let font = FontId::monospace(size);
    let lines = look.lines;
    if look.cut {
        note(ui, &format!("Only the first {} of this file is shown.", fsops::format_size(MAX_TEXT_PREVIEW as u64)), p.faint);
    }
    let needle = inspector.filter.trim().to_lowercase();
    let shown: Vec<usize> = if needle.is_empty() {
        (0..lines.len()).collect()
    } else {
        lines.iter().enumerate().filter(|(_, line)| line.to_lowercase().contains(&needle)).map(|(at, _)| at).collect()
    };
    let digits = (lines.len().max(1).ilog10() + 1) as usize;
    let row_h = size * 1.35;
    let plain = if look.spans.is_some() { p.text } else { p.dim };
    let view = &mut inspector.view;
    let found: &[(u32, u32, u32)] = match &view.found {
        Some((text, false, found)) if inspector.find_open && !text.is_empty() => found,
        _ => &[],
    };
    let current = found.get(view.current.min(found.len().saturating_sub(1))).copied();
    let target = if std::mem::take(&mut view.scroll_to_match) { current.map(|(line, _, _)| line as usize).or(look.error_line) } else { None };
    let marks_for = |at: usize| -> Vec<(usize, usize, bool)> {
        let first = found.partition_point(|&(line, _, _)| (line as usize) < at);
        found[first..].iter().take_while(|&&(line, _, _)| line as usize == at).map(|&(line, start, end)| (start as usize, end as usize, current == Some((line, start, end)))).collect()
    };
    let job_for = |at: usize, wrap: Option<f32>| {
        let number = inspector.line_numbers.then(|| format!("{:>digits$}  ", at + 1));
        let spans = look.spans.and_then(|spans| spans.get(at)).map_or(&[][..], Vec::as_slice);
        line_job(&lines[at], spans, number, &font, plain, p, inspector.whitespace, &marks_for(at), wrap)
    };
    let error_fill = p.danger.gamma_multiply(0.25);
    Frame::NONE.show(ui, |ui| {
        if inspector.wrap {
            ScrollArea::vertical().id_salt("inspector-text").auto_shrink(false).show(ui, |ui| {
                let width = ui.available_width();
                for &at in shown.iter().take(5000) {
                    let response = ui.add(egui::Label::new(job_for(at, Some(width))).wrap_mode(TextWrapMode::Wrap));
                    if look.error_line == Some(at) {
                        ui.painter().rect_filled(response.rect, 0.0, error_fill);
                    }
                    if target == Some(at) {
                        response.scroll_to_me(Some(egui::Align::Center));
                    }
                }
            });
        } else {
            let mut area = ScrollArea::both().id_salt("inspector-text").auto_shrink(false);
            if let Some(line) = target {
                let index = shown.partition_point(|&at| at < line);
                area = area.vertical_scroll_offset((index as f32 * row_h - ui.available_height() / 3.0).max(0.0));
            }
            area.show_rows(ui, row_h, shown.len(), |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for index in range {
                    let at = shown[index];
                    let galley = ui.painter().layout_job(job_for(at, None));
                    let (rect, _) = ui.allocate_exact_size(vec2(galley.size().x + size, row_h), Sense::hover());
                    if look.error_line == Some(at) {
                        ui.painter().rect_filled(Rect::from_min_size(rect.min, vec2(rect.width().max(ui.clip_rect().width()), row_h)), 0.0, error_fill);
                    }
                    let y = rect.center().y - galley.size().y / 2.0;
                    ui.painter().galley(pos2(rect.left(), y), galley, plain);
                }
            });
        }
    });
}

fn children_view(ui: &mut Ui, details: &Details, inspector: &Inspector, p: &Palette) {
    let needle = inspector.filter.trim().to_lowercase();
    let shown: Vec<&(String, bool, u64)> = details
        .children
        .iter()
        .filter(|(name, _, _)| needle.is_empty() || fsops::fuzzy_score(&needle, &name.to_lowercase()).is_some())
        .collect();
    let area = ScrollArea::vertical().id_salt("inspector-children").auto_shrink(false);
    area.show_rows(ui, 22.0, shown.len(), |ui, range| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for index in range {
            let (name, is_dir, size) = shown[index];
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
            let icon = Rect::from_center_size(pos2(rect.left() + 9.0, rect.center().y), vec2(13.0, 13.0));
            if *is_dir {
                draw_folder(ui.painter(), icon, p.folder);
            } else {
                draw_file(ui.painter(), icon, p.dim, Color32::from_gray(if p.dark { 112 } else { 200 }));
            }
            let galley = text_galley(ui, name, 12.5, p.text, rect.width() - 90.0);
            paint_centered_y(ui, rect, rect.left() + 22.0, galley);
            if !is_dir {
                let text = fsops::format_size(*size);
                ui.painter().text(rect.right_center() - vec2(8.0, 0.0), Align2::RIGHT_CENTER, text, FontId::proportional(11.5), p.faint);
            }
        }
    });
}

/// A small triangle pointing right, or down when `open`.
fn disclosure(ui: &Ui, center: egui::Pos2, open: bool, color: Color32) {
    let points = if open {
        vec![center + vec2(-4.0, -2.0), center + vec2(4.0, -2.0), center + vec2(0.0, 3.0)]
    } else {
        vec![center + vec2(-2.0, -4.0), center + vec2(3.0, 0.0), center + vec2(-2.0, 4.0)]
    };
    ui.painter().add(egui::Shape::convex_polygon(points, color, Stroke::NONE));
}

/// JSON as a tree: objects and arrays open and close, values can be copied, and the find box
/// steps through names and values, opening whatever holds them.
fn json_view(ui: &mut Ui, sh: &mut Shared, inspector: &mut Inspector, doc: &jsontree::Doc, size: f32) {
    let p = sh.palette;
    note(ui, "Right-click a value to copy it or its path.", p.faint);
    let find_open = inspector.find_open;
    let view = &mut inspector.view;
    let collapsed = view.collapsed.get_or_insert_with(|| doc.starting_collapsed());
    // The tree's matches are nodes, kept in order in the first place of each.
    let found: &[(u32, u32, u32)] = match &view.found {
        Some((text, true, found)) if find_open && !text.is_empty() => found,
        _ => &[],
    };
    let current = found.get(view.current.min(found.len().saturating_sub(1))).map(|&(node, _, _)| node);
    let mut target = None;
    if std::mem::take(&mut view.scroll_to_match) {
        if let Some(node) = current {
            doc.reveal(node as usize, collapsed);
            view.json_rows = None;
            view.selected_node = Some(node);
            target = Some(node);
        }
    }
    let rows = view.json_rows.get_or_insert_with(|| doc.visible(collapsed));
    let row_h = size * 1.45;
    let font = FontId::monospace(size);
    let format = |color: Color32| TextFormat { font_id: font.clone(), color, ..Default::default() };
    let mut area = ScrollArea::both().id_salt("inspector-json").auto_shrink(false);
    if let Some(node) = target {
        let index = rows.partition_point(|&row| row < node);
        area = area.vertical_scroll_offset((index as f32 * row_h - ui.available_height() / 3.0).max(0.0));
    }
    let mut toggle = None;
    let mut select = None;
    let mut copy = None;
    area.show_rows(ui, row_h, rows.len(), |ui, range| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for index in range {
            let at = rows[index];
            let Some(node) = doc.nodes.get(at as usize) else { continue };
            let open = !collapsed.contains(&at);
            let mut job = LayoutJob::default();
            match &node.key {
                jsontree::Key::Name(name) => {
                    job.append(name, 0.0, format(tok_color(Tok::Key, p.text, &p)));
                    job.append(": ", 0.0, format(p.faint));
                }
                jsontree::Key::Index(number) => job.append(&format!("{number}: "), 0.0, format(p.faint)),
                jsontree::Key::Root => {}
            }
            let count = |noun: &str| format!("{} {noun}{}", node.children, if node.children == 1 { "" } else { "s" });
            match node.kind {
                jsontree::Kind::Object => job.append(&format!("{{{}}}  {}", if open { "" } else { "…" }, count("item")), 0.0, format(p.faint)),
                jsontree::Kind::Array => job.append(&format!("[{}]  {}", if open { "" } else { "…" }, count("item")), 0.0, format(p.faint)),
                jsontree::Kind::Str => job.append(&format!("\"{}\"", node.text), 0.0, format(tok_color(Tok::Str, p.text, &p))),
                jsontree::Kind::Num => job.append(&node.text, 0.0, format(tok_color(Tok::Num, p.text, &p))),
                jsontree::Kind::Bool | jsontree::Kind::Null => job.append(&node.text, 0.0, format(tok_color(Tok::Literal, p.text, &p))),
            }
            let galley = ui.painter().layout_job(job);
            let indent = f32::from(node.depth) * size * 1.3;
            let width = (indent + size * 1.4 + galley.size().x + 8.0).max(ui.available_width());
            let (rect, response) = ui.allocate_exact_size(vec2(width, row_h), Sense::click());
            let fill = if current == Some(at) {
                p.accent.gamma_multiply(0.55)
            } else if found.binary_search_by_key(&at, |&(node, _, _)| node).is_ok() {
                p.accent.gamma_multiply(0.22)
            } else if view.selected_node == Some(at) {
                p.selected.gamma_multiply(0.6)
            } else if response.hovered() {
                p.hover
            } else {
                Color32::TRANSPARENT
            };
            ui.painter().rect_filled(rect, 0.0, fill);
            let left = rect.left() + indent;
            if node.is_container() {
                disclosure(ui, pos2(left + size * 0.5, rect.center().y), open, p.dim);
                let arrow = Rect::from_min_size(pos2(left, rect.top()), vec2(size * 1.2, row_h));
                let on_arrow = response.interact_pointer_pos().is_some_and(|pointer| arrow.contains(pointer));
                if (response.clicked() && on_arrow) || response.double_clicked() {
                    toggle = Some(at);
                }
            }
            if response.clicked() || response.secondary_clicked() {
                select = Some(at);
            }
            ui.painter().galley(pos2(left + size * 1.4, rect.center().y - galley.size().y / 2.0), galley, p.text);
            response.context_menu(|ui| {
                if ui.button("Copy value").clicked() {
                    copy = Some(doc.copy_value(at as usize));
                    ui.close();
                }
                if ui.button("Copy path").clicked() {
                    copy = Some(doc.path(at as usize));
                    ui.close();
                }
                if let jsontree::Key::Name(name) = &node.key {
                    if ui.button("Copy name").clicked() {
                        copy = Some(name.clone());
                        ui.close();
                    }
                }
            });
        }
    });
    if let Some(at) = toggle {
        if !collapsed.remove(&at) {
            collapsed.insert(at);
        }
        view.json_rows = None;
    }
    if let Some(at) = select {
        view.selected_node = Some(at);
    }
    if let Some(text) = copy {
        ui.ctx().copy_text(text);
        sh.say("Copied", false);
    }
}

/// Column widths from the header and the first rows, so the table doesn't jump as it scrolls.
fn column_widths(table: &Table, size: f32) -> Vec<f32> {
    (0..table.headers.len())
        .map(|column| {
            let longest = std::iter::once(&table.headers[column])
                .chain(table.rows.iter().take(200).filter_map(|row| row.get(column)))
                .map(|cell| cell.chars().count().min(40))
                .max()
                .unwrap_or(0);
            (longest as f32 * size * 0.56 + 18.0).clamp(48.0, 280.0)
        })
        .collect()
}

/// CSV and TSV as a table: click a heading to sort by it (numbers as numbers), filter rows with
/// the filter box, and right-click to copy a cell or a row.
fn table_view(ui: &mut Ui, sh: &mut Shared, inspector: &mut Inspector, table: &Table, size: f32) {
    let p = sh.palette;
    let size = size * 0.92;
    match table.cut {
        Some(table::Cut::Rows) => note(ui, &format!("Only the first {} rows are shown.", table::MAX_ROWS), p.faint),
        Some(table::Cut::Bytes) => note(ui, &format!("Only the first {} of this file is read.", fsops::format_size(table::MAX_BYTES)), p.faint),
        None => {}
    }
    if table.ragged > 0 {
        let rows = if table.ragged == 1 { "1 row has".to_owned() } else { format!("{} rows have", table.ragged) };
        note(ui, &format!("{rows} more or fewer fields than the header."), p.faint);
    }
    if table.columns_cut {
        note(ui, &format!("Only the first {} columns are shown.", table::MAX_COLUMNS), p.faint);
    }
    if table.unclosed_quote {
        note(ui, "The file ends inside a quoted field.", p.danger);
    }
    if table.headers.is_empty() {
        note(ui, "There's nothing in this table.", p.faint);
        return;
    }
    let view = &mut inspector.view;
    if view.widths.as_ref().is_none_or(|widths| widths.len() != table.headers.len()) {
        view.widths = Some(column_widths(table, size));
    }
    let widths: &[f32] = view.widths.as_deref().unwrap_or_default();
    let width_of = |column: usize| widths.get(column).copied().unwrap_or(48.0);
    let numeric = |column: usize| table.numeric.get(column).copied().unwrap_or(false);
    let filter = inspector.filter.trim().to_owned();
    if !view.table_rows.as_ref().is_some_and(|(text, sort, _)| *text == filter && *sort == view.sort) {
        view.table_rows = Some((filter.clone(), view.sort, table::order(table, &filter, view.sort)));
    }
    let rows: &[u32] = view.table_rows.as_ref().map_or(&[], |(_, _, rows)| rows);
    let row_h = (size * 1.65).round();
    let total: f32 = widths.iter().sum();
    let cell_text = |ui: &Ui, text: &str, rect: Rect, numeric: bool, color: Color32| {
        let galley = text_galley(ui, text.lines().next().unwrap_or(""), size, color, rect.width() - 12.0);
        let x = if numeric { rect.right() - 6.0 - galley.size().x } else { rect.left() + 6.0 };
        paint_centered_y(ui, rect, x, galley);
    };
    let (header, _) = ui.allocate_exact_size(vec2(ui.available_width(), row_h), Sense::hover());
    let mut copy = None;
    let output = ScrollArea::both().id_salt("inspector-table").auto_shrink(false).show_rows(ui, row_h, rows.len(), |ui, range| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for index in range {
            let Some(row) = table.rows.get(rows[index] as usize) else { continue };
            let (rect, response) = ui.allocate_exact_size(vec2(total.max(ui.available_width()), row_h), Sense::click());
            if response.hovered() {
                ui.painter().rect_filled(rect, 0.0, p.hover);
            } else if index % 2 == 1 {
                ui.painter().rect_filled(rect, 0.0, p.alt_row);
            }
            let mut x = rect.left();
            let mut under_pointer = None;
            for (column, cell) in row.iter().enumerate() {
                let cell_rect = Rect::from_min_size(pos2(x, rect.top()), vec2(width_of(column), row_h));
                x += width_of(column);
                if !ui.clip_rect().intersects(cell_rect) {
                    continue;
                }
                if response.hovered() && ui.ctx().pointer_hover_pos().is_some_and(|pointer| cell_rect.contains(pointer)) {
                    under_pointer = Some(column);
                }
                cell_text(ui, cell, cell_rect, numeric(column), p.text);
            }
            let response = match under_pointer.and_then(|column| row.get(column)) {
                Some(cell) if cell.chars().count() > 30 || cell.contains('\n') => response.on_hover_text(cell.chars().take(2000).collect::<String>()),
                _ => response,
            };
            response.context_menu(|ui| {
                if let Some(cell) = under_pointer.and_then(|column| row.get(column)) {
                    if ui.button("Copy cell").clicked() {
                        copy = Some(cell.clone());
                        ui.close();
                    }
                }
                if ui.button("Copy row").clicked() {
                    copy = Some(row.join("\t"));
                    ui.close();
                }
            });
        }
    });
    // The heading stays put above the rows, and follows them sideways.
    let offset = output.state.clamped_offset().x;
    let painter = ui.painter_at(header);
    painter.rect_filled(header, 0.0, p.bar);
    let mut x = header.left() - offset;
    let mut clicked = None;
    for (column, name) in table.headers.iter().enumerate() {
        let cell = Rect::from_min_size(pos2(x, header.top()), vec2(width_of(column), row_h));
        x += width_of(column);
        let visible = cell.intersect(header);
        if visible.width() <= 0.0 {
            continue;
        }
        let response = ui.interact(visible, gid(("inspector-table-heading", column)), Sense::click());
        if response.hovered() {
            painter.rect_filled(visible, 0.0, p.hover);
        }
        if response.clicked() {
            clicked = Some(column);
        }
        let sorted = view.sort.filter(|(sorted, _)| *sorted == column);
        let mut label_rect = cell;
        label_rect.max.x -= if sorted.is_some() { 12.0 } else { 0.0 };
        let galley = text_galley(ui, name, size, p.text, label_rect.width() - 12.0);
        painter.galley(pos2(cell.left() + 6.0, cell.center().y - galley.size().y / 2.0), galley, p.text);
        if let Some((_, descending)) = sorted {
            let center = pos2(cell.right() - 10.0, cell.center().y);
            let points = if descending {
                vec![center + vec2(-3.5, -2.0), center + vec2(3.5, -2.0), center + vec2(0.0, 2.5)]
            } else {
                vec![center + vec2(-3.5, 2.0), center + vec2(3.5, 2.0), center + vec2(0.0, -2.5)]
            };
            painter.add(egui::Shape::convex_polygon(points, p.accent, Stroke::NONE));
        }
        painter.line_segment([pos2(cell.right(), cell.top() + 4.0), pos2(cell.right(), cell.bottom() - 4.0)], Stroke::new(1.0, p.border));
        let kind = if numeric(column) { "Numbers, so they sort by value" } else { "Text" };
        response.on_hover_text(format!("{name}\n{kind}. Click to sort."));
    }
    if let Some(column) = clicked {
        view.sort = match view.sort {
            Some((sorted, false)) if sorted == column => Some((column, true)),
            Some((sorted, true)) if sorted == column => None,
            _ => Some((column, false)),
        };
    }
    if let Some(text) = copy {
        ui.ctx().copy_text(text);
        sh.say("Copied", false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file that changes while shown is read again for the same path; what was remembered about
    /// the old contents mustn't be used to index the new.
    #[test]
    fn a_file_read_again_forgets_what_pointed_into_it() {
        let mut view = PreviewState { path: Some(PathBuf::from("data.json")), ..PreviewState::default() };
        view.follow(Some(1));
        view.found = Some(("x".to_owned(), true, vec![(40, 0, 0)]));
        view.current = 3;
        view.collapsed = Some(HashSet::from([7]));
        view.json_rows = Some(vec![0, 40]);
        view.selected_node = Some(40);
        view.sort = Some((5, true));
        view.table_rows = Some((String::new(), Some((5, true)), vec![9]));
        view.widths = Some(vec![60.0; 6]);
        view.page = 2;
        view.error_shown = true;

        // Still loading, or the same reading again: nothing changes.
        view.follow(None);
        view.follow(Some(1));
        assert!(view.found.is_some() && view.json_rows.is_some() && view.widths.is_some());

        view.follow(Some(2));
        assert_eq!(view.path, Some(PathBuf::from("data.json")));
        assert!(view.found.is_none() && view.collapsed.is_none() && view.json_rows.is_none());
        assert!(view.selected_node.is_none() && view.sort.is_none() && view.table_rows.is_none() && view.widths.is_none());
        assert_eq!((view.current, view.error_shown, view.page, view.generation), (0, false, 2, 2));
    }

    #[test]
    fn finding_stops_at_the_limit() {
        let lines = vec!["a".repeat(1000); MAX_MATCHES / 1000 + 50];
        let found = text_matches(&lines, "a");
        assert_eq!(found.len(), MAX_MATCHES);
        assert_eq!(found.last(), Some(&((MAX_MATCHES / 1000 - 1) as u32, 999, 1000)));
        assert_eq!(text_matches(&["Hello hello".to_owned()], "hello"), [(0, 0, 5), (0, 6, 11)]);
        assert!(text_matches(&lines, "").is_empty());
    }
}
