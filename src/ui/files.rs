//! The file list in all its views: the main part of the window.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{
    self, pos2, text::{CCursor, CCursorRange, LayoutJob, TextWrapping}, vec2, Align, Color32, CursorIcon, FontId,
    Frame, Galley, Layout, Pos2, Rect, Response, RichText, ScrollArea, Sense, Stroke, StrokeKind, TextEdit, TextFormat, TextureHandle,
    Ui, UiBuilder,
};

use crate::menu::MenuTarget;
use super::{divider, drop_how, drop_target, gid, label_galley, menu_item, meter, paint_centered_y, paint_right_y, row_height, text_galley, DragPaths, GROUP_H};
use crate::app::{Action, Request, Shared};
use crate::fsextra;
use crate::fsops::{self, Entry, Kind};
use crate::pane::{Pane, RowKind, ViewMode};
use crate::animation;
use crate::preview::THUMBNAIL_SIZE;
use crate::theme::{draw_icon, Icon, Palette};
use crate::view::{self, Column, ColumnKind};

const HEADER_H: f32 = 26.0;
const ICON_SIZE: f32 = 16.0;
/// Extra room before the icon when selection boxes are shown, so the box has a column of its own
/// as in the original (`0x140129c7d`, "BorderBlock" then "CheckOverlay" before the icon) and never
/// touches the icon.
/// The selection checkbox: its size, and how far it sits in from the item's edge.
const BOX_SIZE: f32 = 13.0;
const BOX_INSET: f32 = 8.0;
/// The room a checkbox takes before the icon, with a gap after it.
const SELECTION_ROOM: f32 = BOX_INSET + BOX_SIZE + 3.0;
const MIN_NAME_W: f32 = 140.0;
const LIST_CELL_W: f32 = 260.0;
const TREE_INDENT: f32 = 16.0;
const ROW_ICON_PIXELS: u32 = 64;
const GRID_ICON_PIXELS: u32 = 256;

/// What happened to an item this frame, applied once drawing no longer borrows it.

#[derive(Default)]
struct RowInput {
    /// A right-click landed on the picture or name rather than elsewhere in the row.
    on_name: bool,
    clicked: Option<usize>,
    right_clicked: Option<usize>,
    double_clicked: Option<usize>,
    drag_started: Option<(usize, bool)>,
    toggled: Option<usize>,
    hovered_moved: Option<usize>,
    expand: Option<(PathBuf, u16, bool)>,
    group: Option<String>,
}

pub fn draw_pane(ui: &mut Ui, pane: &mut Pane, sh: &mut Shared, is_active: bool) {
    let p = sh.palette;
    let rect = ui.max_rect();
    ui.painter().rect_filled(rect, 0.0, p.frosted(p.list, false));

    // Sits under the rows, so it only gets clicks on the empty space around them.
    let background = ui.interact(rect, ui.scope_id().with("background"), Sense::click_and_drag());
    if background.clicked() {
        pane.select_none();
    }
    if background.double_clicked() && sh.settings.double_click_parent {
        sh.pending.push(Action::Up);
    }

    let mode = pane.view_settings.mode;
    let body = if mode.has_columns() {
        let header = Rect::from_min_size(rect.min, vec2(rect.width(), HEADER_H));
        column_header(ui, header, pane, sh);
        Rect::from_min_max(pos2(rect.left(), header.bottom()), rect.max)
    } else {
        rect
    };

    // Icons ease to their new size when zooming.
    let zoom_time = (ui.style().animation_time * 1.4).max(0.001);
    let shown_zoom = ui.ctx().animate_value_with_time(gid(("content-zoom", pane.uid)), pane.view_settings.content_zoom, zoom_time);
    let row_h = row_height(&sh.settings, mode, shown_zoom);
    let columns = match mode {
        ViewMode::Details | ViewMode::Tree => 1,
        ViewMode::List => ((body.width() - 12.0) / LIST_CELL_W).floor().max(1.0) as usize,
        _ => ((body.width() - 12.0) / (row_h * 0.98)).floor().max(1.0) as usize,
    };
    pane.columns = columns;
    pane.layout_rows(columns, row_h, GROUP_H);
    scroll_for_cursor(pane);

    let mut body_ui = ui.new_child(UiBuilder::new().max_rect(body).layout(Layout::top_down(Align::LEFT)));
    body_ui.set_clip_rect(body.intersect(ui.clip_rect()));
    let input = list_body(&mut body_ui, pane, sh, body, is_active, row_h);

    if pane.view.is_empty() && pane.groups.is_empty() && !pane.loading {
        empty_message(ui, body, pane, &p);
    }
    apply_row_input(ui, pane, sh, input);
    marquee(ui, &background, pane, body);

    // Dropped on the empty space, or on anything in this pane that isn't a folder.
    if let Some(payload) = background.dnd_release_payload::<DragPaths>() {
        let already_here = payload.0.iter().all(|path| path.parent() == Some(pane.dir.as_path()));
        if !already_here && !pane.is_virtual() {
            sh.requests.push(Request::Drop { paths: payload.0.clone(), dest: pane.dir.clone(), how: drop_how(ui) });
        }
    }
    // Pinching, or Cmd or Ctrl with the scroll wheel, zooms the list.
    let pinch = ui.input(|i| i.zoom_delta());
    if pinch != 1.0 && ui.rect_contains_pointer(rect) && sh.modal.is_none() {
        sh.requests.push(Request::ContentZoom(pane.view_settings.content_zoom + (pinch - 1.0) * 0.5));
    }
    if super::menu_click(ui, &background) {
        request_menu(ui, sh, MenuTarget::Background);
    }
}

fn apply_row_input(ui: &Ui, pane: &mut Pane, sh: &mut Shared, input: RowInput) {
    let modifiers = ui.input(|i| i.modifiers);
    if let Some(at) = input.right_clicked {
        // In views with columns, only the picture and name stand for the item.
        if input.on_name || !pane.view_settings.mode.has_columns() {
            let already = pane.view.get(at).is_some_and(|&i| pane.entries[i as usize].selected);
            if already {
                pane.cursor = Some(at);
            } else {
                pane.select_only(at);
            }
            request_menu(ui, sh, MenuTarget::Selection);
        } else {
            request_menu(ui, sh, MenuTarget::Background);
        }
    }
    if let Some(at) = input.toggled {
        pane.toggle(at);
    } else if let Some(at) = input.clicked {
        if modifiers.shift {
            pane.select_range_to(at);
        } else if modifiers.command {
            pane.toggle(at);
        } else {
            pane.select_only(at);
            let settings = &sh.settings;
            if settings.single_click {
                let entry = pane.view.get(at).map(|&i| &pane.entries[i as usize]);
                if let Some(entry) = entry.filter(|e| e.is_dir || !settings.single_click_folders_only) {
                    sh.requests.push(Request::Open(entry.path.clone()));
                }
            }
        }
    }
    if let Some(at) = input.hovered_moved {
        pane.select_only(at);
    }
    if let Some((at, was_selected)) = input.drag_started {
        if !was_selected {
            pane.select_only(at);
        }
        egui::DragAndDrop::set_payload(ui.ctx(), DragPaths(pane.selected_paths()));
    }
    if let Some(at) = input.double_clicked {
        if let Some(&index) = pane.view.get(at) {
            let entry = &pane.entries[index as usize];
            if fsextra::is_trash(&pane.dir) {
                sh.say("Restore it from the trash to open it", false);
            } else {
                sh.requests.push(Request::Open(entry.path.clone()));
            }
        }
    }
    if let Some((path, depth, open)) = input.expand {
        if open {
            pane.expand(path, depth, ui.ctx());
        } else {
            pane.collapse(&path);
        }
    }
    if let Some(label) = input.group {
        pane.toggle_group(&label);
    }
}

/// Dragging from the empty space draws a rectangle that selects what it touches.
fn marquee(ui: &Ui, background: &Response, pane: &mut Pane, body: Rect) {
    if background.drag_started() {
        if let Some(pointer) = background.interact_pointer_pos() {
            pane.marquee_start = Some(pos2(pointer.x, pointer.y + pane.scroll_y));
        }
    }
    if !background.dragged() {
        pane.marquee_start = None;
        return;
    }
    let (Some(start), Some(pointer)) = (pane.marquee_start, ui.ctx().pointer_latest_pos()) else { return };
    let current = pos2(pointer.x, pointer.y + pane.scroll_y);
    let band = Rect::from_two_pos(start, current);
    let on_screen = band.translate(vec2(0.0, -pane.scroll_y));
    let accent = ui.visuals().selection.stroke.color;
    ui.painter().rect(on_screen, 2.0, accent.gamma_multiply(0.15), Stroke::new(1.0, accent), StrokeKind::Inside);

    let top = band.top() - body.top();
    let bottom = band.bottom() - body.top();
    let columns = pane.columns.max(1);
    let cell_w = (body.width() - 12.0) / columns as f32;
    let mut picked = Vec::new();
    for row in &pane.rows {
        if row.top + row.height < top || row.top > bottom {
            continue;
        }
        if let RowKind::Items { start: first, len } = row.kind {
            for column in 0..len {
                let left = body.left() + 6.0 + column as f32 * cell_w;
                if columns == 1 || (left + cell_w > band.left() && left < band.right()) {
                    picked.push(first + column);
                }
            }
        }
    }
    let keep = ui.input(|i| i.modifiers.command);
    pane.select_positions(picked.into_iter(), keep);
}

fn request_menu(ui: &Ui, sh: &mut Shared, target: MenuTarget) {
    let (at, extended) = ui.input(|i| (i.pointer.latest_pos().unwrap_or_default(), i.modifiers.shift));
    sh.requests.push(Request::ContextMenu { target, at, extended });
}

fn empty_message(ui: &Ui, body: Rect, pane: &Pane, p: &Palette) {
    let message = if let Some(error) = &pane.error {
        error.clone()
    } else if pane.indexed && pane.deep && pane.filter.trim().is_empty() {
        "Type what to look for in the index. Every word has to be in the name or the folders above it. Narrow it down with ext:pdf, type:image, size:>10mb, modified:<7d, in:folder or content:word.".to_owned()
    } else if pane.indexed && pane.deep {
        "Nothing in the index matches.".to_owned()
    } else if pane.everywhere && pane.search_roots.is_empty() {
        "No drives are chosen. Choose them with the button at the end of the search box.".to_owned()
    } else if pane.everywhere && pane.filter.trim().is_empty() {
        "Type what to look for on the chosen drives.".to_owned()
    } else if pane.deep {
        "Nothing found.".to_owned()
    } else if !pane.filter.is_empty() {
        "No matches in this folder.".to_owned()
    } else if pane.hidden_count > 0 {
        format!("Everything here is hidden by the view settings ({}).", pane.hidden_count)
    } else if fsextra::is_trash(&pane.dir) {
        "The trash is empty.".to_owned()
    } else {
        "This folder is empty.".to_owned()
    };
    // Being kept out is shown calmly under a lock, as the original does (`0x140121a80`, icon
    // `0xe001`); anything that actually went wrong stays in the warning colour.
    let locked = pane.error.as_deref().is_some_and(fsops::is_permission_problem);
    let color = if pane.error.is_some() && !locked { p.danger } else { p.faint };
    // A long message wraps rather than running off both sides.
    let galley = ui.painter().layout(message, FontId::proportional(13.5), color, (body.width() - 48.0).max(80.0));
    let mut at = body.center() - galley.size() / 2.0;
    if locked {
        // The lock, a gap, then the words, centred together.
        const LOCK: f32 = 28.0;
        const GAP: f32 = 10.0;
        let top = body.center().y - (LOCK + GAP + galley.size().y) / 2.0;
        draw_icon(ui.painter(), Rect::from_min_size(pos2(body.center().x - LOCK / 2.0, top), vec2(LOCK, LOCK)), Icon::Lock, p.faint);
        at.y = top + LOCK + GAP;
    }
    ui.painter().galley(at, galley, color);
}

/// Where each column falls. Name takes the spare room; columns that don't fit are left off.
fn lay_out_columns(rect: Rect, columns: &[Column], deep: bool) -> Vec<(usize, ColumnKind, f32, f32)> {
    let mut wanted: Vec<(usize, Column)> = columns.iter().copied().enumerate().collect();
    if deep {
        let location = Column { kind: ColumnKind::Location, width: ColumnKind::Location.default_width() };
        let at = wanted.iter().position(|(_, c)| c.kind == ColumnKind::Name).map_or(0, |i| i + 1);
        wanted.insert(at, (usize::MAX, location));
    }
    let room = rect.width() - 22.0;
    let gap = 10.0;
    let points = |column: &Column| if column.width <= 1.0 { column.width * room } else { column.width };
    let mut fixed: f32 = wanted.iter().filter(|(_, c)| c.kind != ColumnKind::Name).map(|(_, c)| points(c) + gap).sum();
    while fixed + MIN_NAME_W > room {
        let Some(last) = wanted.iter().rposition(|(_, c)| c.kind != ColumnKind::Name) else { break };
        fixed -= points(&wanted[last].1) + gap;
        wanted.remove(last);
    }
    let name_w = (room - fixed).max(MIN_NAME_W);
    let mut x = rect.left() + 10.0;
    wanted
        .into_iter()
        .map(|(index, column)| {
            let width = if column.kind == ColumnKind::Name { name_w } else { points(&column) };
            let placed = (index, column.kind, x, x + width);
            x += width + gap;
            placed
        })
        .collect()
}

fn column_header(ui: &mut Ui, rect: Rect, pane: &mut Pane, sh: &mut Shared) {
    let p = sh.palette;
    divider(ui, rect.left_bottom(), rect.right_bottom(), &p);
    let placed = lay_out_columns(rect, &pane.view_settings.columns, pane.deep);
    let view = pane.view_settings.clone();
    for (index, kind, left, right) in placed {
        let cell = Rect::from_min_max(pos2(left - 3.0, rect.top()), pos2(right + 3.0, rect.bottom() - 1.0));
        let header_tip = format!("Sort by {}. Right-click to change the columns", kind.label().to_lowercase());
        let response = ui.interact(cell, ui.scope_id().with(("column", kind.label())), Sense::click()).on_hover_text(header_tip);
        if response.hovered() {
            ui.painter().rect_filled(cell, 3.0, p.hover);
        }
        let sorted = view.sort == kind.sort_key() && kind != ColumnKind::Location;
        let color = if sorted { p.text } else if p.ledger { p.group } else { p.dim };
        let galley = label_galley(ui, &p, kind.label(), 12.0, color, right - left - 12.0);
        let text_width = galley.size().x;
        let text_left = if kind.right_aligned() { right - text_width } else { left + if kind == ColumnKind::Name { 24.0 } else { 0.0 } };
        paint_centered_y(ui, cell, text_left, galley);
        if sorted {
            let arrow_x = if kind.right_aligned() { text_left - 10.0 } else { text_left + text_width + 8.0 };
            let y = rect.center().y;
            let (tip, wing) = if view.ascending { (-2.5, 2.5) } else { (2.5, -2.5) };
            let stroke = Stroke::new(1.2, p.dim);
            ui.painter().line_segment([pos2(arrow_x - 3.5, y + wing), pos2(arrow_x, y + tip)], stroke);
            ui.painter().line_segment([pos2(arrow_x + 3.5, y + wing), pos2(arrow_x, y + tip)], stroke);
        }
        if response.clicked() {
            sh.pending.push(sort_action(kind));
        }
        response.context_menu(|ui| column_menu(ui, pane, sh, index));

        // Drag the right edge to resize.
        if kind != ColumnKind::Name && index != usize::MAX {
            let edge = Rect::from_min_max(pos2(left - 7.0, rect.top()), pos2(left - 2.0, rect.bottom()));
            let handle = ui.interact(edge, ui.scope_id().with(("column-edge", kind.label())), Sense::drag());
            if handle.hovered() || handle.dragged() {
                ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
            }
            if handle.dragged() {
                if let Some(column) = pane.view_settings.columns.get_mut(index) {
                    let room = (rect.width() - 22.0).max(1.0);
                    let current = if column.width <= 1.0 { column.width * room } else { column.width };
                    column.width = ((current - handle.drag_delta().x) / room).clamp(0.02, 0.9);
                }
            }
        }
    }
}

fn sort_action(kind: ColumnKind) -> Action {
    match kind {
        ColumnKind::Name | ColumnKind::Location => Action::SortName,
        ColumnKind::Modified => Action::SortModified,
        ColumnKind::Created => Action::SortCreated,
        ColumnKind::Accessed => Action::SortAccessed,
        ColumnKind::Kind => Action::SortType,
        ColumnKind::Size | ColumnKind::VolumeUsage | ColumnKind::FolderUsage => Action::SortSize,
        ColumnKind::Folders | ColumnKind::Files | ColumnKind::Items => Action::SortItems,
        ColumnKind::Deleted => Action::SortDeleted,
        ColumnKind::Original => Action::SortOriginal,
        ColumnKind::FreeSpace => Action::SortFree,
        ColumnKind::FileSystem => Action::SortFileSystem,
        ColumnKind::PercentFull => Action::SortPercent,
    }
}

fn column_menu(ui: &mut Ui, pane: &mut Pane, sh: &mut Shared, index: usize) {
    let columns = &mut pane.view_settings.columns;
    let count = columns.len();
    if index < count {
        if ui.add_enabled(index > 0, egui::Button::new("Move column left")).clicked() {
            columns.swap(index, index - 1);
        }
        if ui.add_enabled(index + 1 < count, egui::Button::new("Move column right")).clicked() {
            columns.swap(index, index + 1);
        }
        if ui.button("Size column to fit").clicked() {
            columns[index].width = columns[index].kind.default_width();
        }
        if ui.add_enabled(columns[index].kind != ColumnKind::Name, egui::Button::new("Close column")).clicked() {
            columns.remove(index);
        }
        ui.separator();
    }
    let columns = &mut pane.view_settings.columns;
    for kind in view::OPTIONAL_COLUMNS {
        let mut on = columns.iter().any(|column| column.kind == *kind);
        if ui.checkbox(&mut on, kind.label()).changed() {
            if on {
                columns.push(Column { kind: *kind, width: kind.default_width() });
            } else {
                columns.retain(|column| column.kind != *kind);
            }
        }
    }
    ui.separator();
    menu_item(ui, sh, "Size all columns to fit", Action::SizeColumnsToFit);
    menu_item(ui, sh, "Restore default columns", Action::RestoreColumns);
}

fn scroll_for_cursor(pane: &mut Pane) {
    if let Some(at) = pane.center_on.take() {
        if let Some(row) = pane.row_of(at).copied() {
            pane.set_scroll = Some((row.top + row.height / 2.0 - pane.viewport_h / 2.0).max(0.0));
        }
    }
    if let Some(at) = pane.scroll_to.take() {
        if let Some(row) = pane.row_of(at).copied() {
            if row.top < pane.scroll_y {
                pane.set_scroll = Some(row.top);
            } else if row.top + row.height > pane.scroll_y + pane.viewport_h {
                pane.set_scroll = Some(row.top + row.height - pane.viewport_h);
            }
        }
    }
}

fn list_body(ui: &mut Ui, pane: &mut Pane, sh: &mut Shared, body: Rect, is_active: bool, row_h: f32) -> RowInput {
    let mode = pane.view_settings.mode;
    let mut area = ScrollArea::vertical().id_salt("rows").auto_shrink(false);
    if let Some(offset) = pane.set_scroll.take() {
        area = area.vertical_scroll_offset(offset);
    }
    let mut input = RowInput::default();
    let placed = lay_out_columns(body, &pane.view_settings.columns, pane.deep);
    let needle = pane.filter.trim().to_lowercase();
    let cell_w = (body.width() - 12.0) / pane.columns.max(1) as f32;
    let extra = if sh.settings.scroll_past_end { body.height() * 0.5 } else { 0.0 };
    let total_h = pane.content_height() + extra;
    let pointer_moved = ui.input(|i| i.pointer.is_moving());

    let output = area.show_viewport(ui, |ui, viewport| {
        ui.set_min_size(vec2(body.width(), total_h));
        let origin = ui.min_rect().min;
        let first = pane.rows.partition_point(|row| row.top + row.height <= viewport.top());
        for row in pane.rows[first..].iter().take_while(|row| row.top < viewport.bottom()) {
            let row_rect = Rect::from_min_size(origin + vec2(0.0, row.top), vec2(body.width(), row.height));
            match row.kind {
                RowKind::Group(index) => {
                    let group = &pane.groups[index];
                    let collapsed = pane.collapsed.contains(&group.label);
                    if group_row(ui, row_rect, &group.label, group.total, collapsed, &sh.palette) {
                        input.group = Some(group.label.clone());
                    }
                }
                RowKind::Items { start, len } => {
                    for offset in 0..len {
                        let at = start + offset;
                        let entry = &pane.entries[pane.view[at] as usize];
                        let cell = if pane.columns == 1 {
                            row_rect
                        } else {
                            Rect::from_min_size(row_rect.min + vec2(6.0 + offset as f32 * cell_w, 0.0), vec2(cell_w, row_h)).shrink(if mode.is_grid() { 3.0 } else { 0.0 })
                        };
                        let response = ui.interact(cell, ui.scope_id().with(("item", &entry.path)), Sense::click_and_drag());
                        let highlighted = pane.cursor == Some(at) && is_active;
                        let dimmed = entry.hidden || entry.system || (sh.clip.cut && sh.clip.paths.contains(&entry.path));
                        let is_virtual = pane.is_virtual();
                        let calculating = entry.is_dir && entry.stats.is_none() && pane.is_calculating(&entry.path);
                        let cx = ItemCx { at, highlighted, dimmed, needle: &needle, calculating, is_virtual };
                        match mode {
                            ViewMode::Details | ViewMode::Tree => {
                                let open = pane.expanded.contains(&entry.path);
                                draw_row(ui, cell, &response, entry, &cx, &placed, pane.total_size, sh, mode, open, &mut input);
                            }
                            ViewMode::List => draw_compact(ui, cell, &response, entry, &cx, sh),
                            _ => draw_cell(ui, cell, &response, entry, &cx, sh),
                        }
                        if sh.settings.selection_boxes {
                            selection_box(ui, cell, &response, entry, at, sh, &mut input);
                        }
                        collect_row_input(&response, super::menu_click(ui, &response), at, entry, &mut input, sh.settings.hover_select && pointer_moved);
                        item_tooltip(ui, &response, entry, sh);
                        if entry.is_dir && !entry.selected && !fsextra::is_virtual(&pane.dir) {
                            drop_target(ui, &response, &entry.path, sh, cell);
                        }
                    }
                }
            }
        }
    });
    pane.scroll_y = output.state.clamped_offset().y;
    pane.viewport_h = output.inner_rect.height();
    input
}

fn group_row(ui: &Ui, rect: Rect, label: &str, total: usize, collapsed: bool, p: &Palette) -> bool {
    let response = ui.interact(rect, ui.scope_id().with(("group", label)), Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, 0.0, p.hover);
    }
    let arrow = Rect::from_center_size(pos2(rect.left() + 16.0, rect.center().y), vec2(10.0, 10.0));
    draw_icon(ui.painter(), arrow, if collapsed { Icon::Expand } else { Icon::Collapse }, p.dim);
    let galley = text_galley(ui, &format!("{label}  ({total})"), 12.5, p.group, rect.width() - 40.0);
    let text_right = rect.left() + 28.0 + galley.size().x;
    paint_centered_y(ui, rect, rect.left() + 28.0, galley);
    let y = rect.center().y;
    divider(ui, pos2(text_right + 10.0, y), pos2(rect.right() - 12.0, y), p);
    response.clicked()
}

/// The box eases in as the item is hovered or selected and out again after, as the original's
/// animates in with the selection (`0x1401cb360`, from 0 to 1.0).
fn selection_box(ui: &Ui, cell: Rect, response: &Response, entry: &Entry, at: usize, sh: &Shared, input: &mut RowInput) {
    let shown = ui.ctx().animate_bool(ui.scope_id().with(("box-shown", &entry.path)), response.hovered() || entry.selected);
    if shown <= 0.0 {
        return;
    }
    let p = sh.palette;
    // Clear of the edge, and centred on a row; in the corner of a tile.
    let side = BOX_SIZE / 2.0;
    let y = if cell.height() < 40.0 { cell.center().y } else { cell.top() + BOX_INSET + side };
    let boxed = Rect::from_center_size(pos2(cell.left() + BOX_INSET + side, y), vec2(BOX_SIZE, BOX_SIZE));
    let click = ui.interact(boxed, ui.scope_id().with(("box", at)), Sense::click());
    let fill = if entry.selected { p.accent } else { p.field };
    ui.painter().rect(boxed, 3.5, fill.gamma_multiply(shown), Stroke::new(1.0, p.dim.gamma_multiply(shown)), StrokeKind::Inside);
    if entry.selected {
        draw_icon(ui.painter(), boxed.shrink(1.5), Icon::Check, p.list.gamma_multiply(shown));
    }
    if click.clicked() {
        input.toggled = Some(at);
    }
}

/// After the pointer has rested on an item for a moment, says what it is.
fn item_tooltip(ui: &Ui, response: &Response, entry: &Entry, sh: &Shared) {
    if !response.hovered() || !sh.settings.tooltips || ui.ctx().dragged_id().is_some() {
        return;
    }
    let still = ui.input(|i| i.pointer.time_since_last_movement());
    if still < crate::theme::TOOLTIP_DELAY {
        ui.ctx().request_repaint_after_secs(crate::theme::TOOLTIP_DELAY - still + 0.02);
        return;
    }
    let p = sh.palette;
    response.clone().on_hover_ui_at_pointer(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.label(RichText::new(&entry.name).strong());
        let line = |ui: &mut Ui, name: &str, value: String| {
            if !value.is_empty() {
                ui.label(RichText::new(format!("{name}: {value}")).size(12.0).color(p.dim));
            }
        };
        line(ui, "Type", entry.kind_label());
        if !entry.is_dir || entry.effective_size() > 0 {
            line(ui, "Size", fsops::format_size(entry.effective_size()));
        }
        if let Some(stats) = entry.stats {
            line(ui, "Contains", format!("{} folders, {} files", fsops::format_count(stats.folders), fsops::format_count(stats.files)));
            if stats.unreadable > 0 {
                let note = if stats.denied > 0 && cfg!(windows) {
                    "some folders were closed to Waypoint, so this may be too low. Running it as administrator may let it in"
                } else if stats.denied > 0 {
                    "some folders were closed to Waypoint, so this may be too low"
                } else {
                    "some folders couldn't be read, so this may be too low"
                };
                line(ui, "Note", note.to_owned());
            }
            if stats.took_ms > 0 {
                line(ui, "Time", stats.time_text());
            }
        }
        line(ui, "Modified", fsops::format_date(entry.modified));
        line(ui, "Created", fsops::format_date(entry.created));
        if let Some(location) = entry.location.as_ref().filter(|location| !location.is_empty()) {
            line(ui, "In", location.clone());
        }
        if let Some(original) = &entry.original {
            line(ui, "Original location", original.clone());
        }
        if let Some(drive) = &entry.drive {
            line(ui, "Free space", fsops::format_size(drive.free));
        }
        let keys = sh.keymap.labels_for(Action::OpenInTab);
        if !keys.is_empty() {
            ui.add_space(3.0);
            line(ui, "Open in a new tab", keys.join(" or "));
        }
    });
}

fn collect_row_input(response: &Response, menu_click: bool, at: usize, entry: &Entry, input: &mut RowInput, hover_select: bool) {
    if response.clicked() {
        input.clicked = Some(at);
    }
    if menu_click {
        input.right_clicked = Some(at);
    }
    if response.double_clicked() {
        input.double_clicked = Some(at);
    }
    if response.drag_started_by(egui::PointerButton::Primary) {
        input.drag_started = Some((at, entry.selected));
    }
    if hover_select && response.hovered() && !entry.selected {
        input.hovered_moved = Some(at);
    }
}

/// On a Mac: an app's own icon, and the system's icon for each kind of file. Files share one per
/// extension, so a huge folder asks for very few. False means there isn't one, or not yet.
fn paint_system_icon(ui: &Ui, rect: Rect, entry: &Entry, sh: &mut Shared, dimmed: bool, pixels: u32) -> bool {
    if !cfg!(target_os = "macos") || !sh.settings.system_icons || entry.drive.is_some() || entry.trash.is_some() || crate::github::is_github(&entry.path) {
        return false;
    }
    let key = if fsops::is_package(&entry.path) {
        format!("{}path:{}", crate::preview::SYSTEM_ICON, entry.path.display())
    } else if entry.is_dir {
        return false;
    } else {
        format!("{}type:{}", crate::preview::SYSTEM_ICON, entry.extension())
    };
    let Some(texture) = sh.loader.image(std::path::Path::new(&key), pixels, None) else { return false };
    let tint = if dimmed { Color32::from_white_alpha(115) } else { Color32::WHITE };
    ui.painter().image(texture.id(), rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), tint);
    true
}

pub(crate) fn draw_entry_icon(ui: &Ui, rect: Rect, entry: &Entry, p: &Palette, dimmed: bool) {
    if entry.drive.is_some() {
        draw_icon(ui.painter(), rect, Icon::Drive, p.dim);
        return;
    }
    let mut color = p.kind_color(entry.kind);
    if dimmed {
        color = color.gamma_multiply(0.45);
    }
    let page = if p.dark {
        Color32::from_gray(if dimmed { 70 } else { 112 })
    } else {
        Color32::from_gray(if dimmed { 225 } else { 200 })
    };
    // A package (an app, say) is a folder that shows as a file.
    let kind = if entry.kind == Kind::Folder && fsops::is_package(&entry.path) { Kind::App } else { entry.kind };
    crate::theme::draw_kind(ui.painter(), rect, kind, color, page);
    if entry.is_link {
        let badge = Rect::from_min_size(rect.left_bottom() - vec2(1.0, rect.height() * 0.42), rect.size() * 0.42);
        ui.painter().rect_filled(badge, 1.5, p.list);
        draw_icon(ui.painter(), badge, Icon::Forward, p.text);
    }
}

struct ItemCx<'a> {
    at: usize,
    highlighted: bool,
    dimmed: bool,
    needle: &'a str,
    calculating: bool,
    is_virtual: bool,
}

#[allow(clippy::too_many_arguments)]
fn paint_item_background(ui: &Ui, area: Rect, response: &Response, entry: &Entry, cx: &ItemCx, p: &Palette, radius: f32, alternate: bool) {
    if alternate {
        ui.painter().rect_filled(area, 0.0, p.alt_row);
    }
    // Selection and pointing ease in and out, drawn over each other.
    let lit = ui.ctx().animate_bool(response.id.with("lit"), response.hovered());
    if lit > 0.0 {
        ui.painter().rect_filled(area, radius, p.hover.gamma_multiply(lit));
    }
    let chosen = ui.ctx().animate_bool(response.id.with("chosen"), entry.selected);
    if chosen > 0.0 {
        ui.painter().rect_filled(area, radius, p.selected.gamma_multiply(chosen));
        if p.flat {
            // Carbon's selection is a quiet tint, so an outline in the accent says it plainly.
            ui.painter().rect_stroke(area, 0.0, Stroke::new(1.0, p.accent.gamma_multiply(chosen)), StrokeKind::Inside);
        }
    }
    if cx.highlighted {
        let strength = if entry.selected { 0.9 } else { 0.55 };
        ui.painter().rect_stroke(area, radius, Stroke::new(1.0, p.accent.gamma_multiply(strength)), StrokeKind::Inside);
    }
}

fn recent_mark(ui: &Ui, center: Pos2, entry: &Entry, sh: &Shared) {
    if sh.settings.highlight_recents && entry.recent {
        ui.painter().circle_filled(center, 2.5, sh.palette.accent);
    }
}

fn usage_bar(ui: &Ui, rect: Rect, left: f32, right: f32, fraction: f32, p: &Palette) {
    let bar = Rect::from_min_max(pos2(left, rect.center().y - 4.0), pos2(right, rect.center().y + 4.0));
    meter(ui, bar, fraction, p, 2.0);
}

#[allow(clippy::too_many_arguments)]
fn draw_row(ui: &mut Ui, rect: Rect, response: &Response, entry: &Entry, cx: &ItemCx, placed: &[(usize, ColumnKind, f32, f32)], folder_total: u64, sh: &mut Shared, mode: ViewMode, open: bool, input: &mut RowInput) {
    let p = sh.palette;
    let alternate = sh.settings.alternating_rows && cx.at % 2 == 1;
    // In the Ledger style the chosen row is a rounded pill, set in from the panel's edge.
    let (inset, radius) = if p.ledger { (6.0, p.radius) } else if p.flat { (0.0, 0.0) } else { (4.0, p.radius.min(4.0)) };
    paint_item_background(ui, rect.shrink2(vec2(inset, if p.flat { 0.0 } else { 1.0 })), response, entry, cx, &p, radius, alternate);

    for &(_, kind, left, right) in placed {
        match kind {
            ColumnKind::Name => {
                let indent = f32::from(entry.depth) * TREE_INDENT;
                let mut x = left + 2.0 + indent;
                if sh.settings.selection_boxes {
                    x += SELECTION_ROOM;
                }
                if mode == ViewMode::Tree {
                    // Room between the arrows and the checkboxes in the row's margin.
                    if sh.settings.selection_boxes {
                        x += sh.settings.tree_gap;
                    }
                    if entry.is_dir && !entry.is_link {
                        let arrow = Rect::from_center_size(pos2(x + 6.0, rect.center().y), vec2(14.0, 14.0));
                        let click = ui.interact(arrow, ui.scope_id().with(("expand", &entry.path)), Sense::click());
                        draw_icon(ui.painter(), arrow.shrink(2.0), if open { Icon::Collapse } else { Icon::Expand }, if click.hovered() { p.text } else { p.dim });
                        if click.clicked() {
                            input.expand = Some((entry.path.clone(), entry.depth, !open));
                        }
                    }
                    x += 14.0;
                }
                recent_mark(ui, pos2(x - 1.0, rect.center().y), entry, sh);
                let icon = Rect::from_center_size(pos2(x + 10.0, rect.center().y), vec2(ICON_SIZE, ICON_SIZE));
                if !paint_system_icon(ui, icon, entry, sh, cx.dimmed, ROW_ICON_PIXELS) {
                    draw_entry_icon(ui, icon, entry, &p, cx.dimmed);
                }
                let name_left = x + 24.0;
                if sh.rename.as_ref().is_some_and(|r| r.path == entry.path) {
                    let area = Rect::from_min_max(pos2(name_left - 4.0, rect.top() + 2.0), pos2(right, rect.bottom() - 2.0));
                    rename_box(ui, area, sh);
                } else {
                    let color = if entry.selected { p.on_selected } else if cx.dimmed { p.dim } else { p.text };
                    let underline = sh.settings.underline_hover && response.hovered();
                    let galley = name_galley(ui, entry, cx.needle, right - name_left, color, p.accent, sh.settings.show_extension, underline);
                    if super::menu_click(ui, response) {
                        let name_right = name_left + galley.size().x + 4.0;
                        input.on_name = ui.input(|i| i.pointer.latest_pos()).is_some_and(|pointer| pointer.x <= name_right);
                    }
                    paint_centered_y(ui, rect, name_left, galley);
                }
            }
            ColumnKind::PercentFull => {
                if let Some(drive) = &entry.drive {
                    usage_bar(ui, rect, left, right - 34.0, drive.percent_full() as f32 / 100.0, &p);
                    let galley = text_galley(ui, &format!("{}%", drive.percent_full()), 12.0, p.dim, 32.0);
                    paint_right_y(ui, rect, right, galley);
                }
            }
            ColumnKind::FolderUsage => {
                if folder_total > 0 && (entry.stats.is_some() || !entry.is_dir) {
                    usage_bar(ui, rect, left, right, entry.effective_size() as f32 / folder_total as f32, &p);
                }
            }
            ColumnKind::VolumeUsage => {
                let drive = sh.volumes.iter().filter(|v| entry.path.starts_with(&v.place.path)).max_by_key(|v| v.place.path.as_os_str().len());
                if let Some(drive) = drive.filter(|d| d.info.total > 0) {
                    if entry.stats.is_some() || !entry.is_dir {
                        usage_bar(ui, rect, left, right, entry.effective_size() as f32 / drive.info.total as f32, &p);
                    }
                }
            }
            _ => {
                // A folder with no size yet: click to work it out, even on a network or hard drive.
                let sizable = entry.is_dir && entry.stats.is_none() && entry.drive.is_none() && !cx.is_virtual && matches!(kind, ColumnKind::Size | ColumnKind::Folders | ColumnKind::Files | ColumnKind::Items);
                if sizable {
                    let spot = Rect::from_min_max(pos2(left, rect.top()), pos2(right, rect.bottom()));
                    let click = ui.interact(spot, ui.scope_id().with(("size-cell", &entry.path, kind.label())), Sense::click()).on_hover_text("Click to work out this folder's size").on_hover_cursor(CursorIcon::PointingHand);
                    if click.clicked() {
                        sh.requests.push(Request::CalculateFolder(entry.path.clone()));
                    }
                }
                let text = if sizable && cx.calculating { "…".to_owned() } else { view::cell_text(entry, kind) };
                if !text.is_empty() {
                    let galley = text_galley(ui, &text, 12.5, p.dim, right - left);
                    if kind.right_aligned() {
                        paint_right_y(ui, rect, right, galley);
                    } else {
                        paint_centered_y(ui, rect, left, galley);
                    }
                }
            }
        }
    }
}

fn draw_compact(ui: &mut Ui, cell: Rect, response: &Response, entry: &Entry, cx: &ItemCx, sh: &mut Shared) {
    let p = sh.palette;
    paint_item_background(ui, cell.shrink2(vec2(3.0, 1.0)), response, entry, cx, &p, p.radius.min(4.0), false);
    let room = if sh.settings.selection_boxes { SELECTION_ROOM } else { 0.0 };
    recent_mark(ui, pos2(cell.left() + 6.0 + room, cell.center().y), entry, sh);
    let icon = Rect::from_center_size(pos2(cell.left() + 19.0 + room, cell.center().y), vec2(ICON_SIZE, ICON_SIZE));
    if !paint_system_icon(ui, icon, entry, sh, cx.dimmed, ROW_ICON_PIXELS) {
        draw_entry_icon(ui, icon, entry, &p, cx.dimmed);
    }
    let left = cell.left() + 33.0 + room;
    if sh.rename.as_ref().is_some_and(|r| r.path == entry.path) {
        rename_box(ui, Rect::from_min_max(pos2(left - 4.0, cell.top() + 2.0), pos2(cell.right() - 6.0, cell.bottom() - 2.0)), sh);
    } else {
        let color = if entry.selected { p.on_selected } else if cx.dimmed { p.dim } else { p.text };
        let underline = sh.settings.underline_hover && response.hovered();
        let galley = name_galley(ui, entry, cx.needle, cell.right() - left - 6.0, color, p.accent, sh.settings.show_extension, underline);
        paint_centered_y(ui, cell, left, galley);
    }
}

/// Pictures on network drives are slow to fetch, so they only get thumbnails if that's turned on.
fn thumbnails_allowed(sh: &Shared, entry: &Entry) -> bool {
    if crate::github::is_github(&entry.path) {
        return false;
    }
    sh.settings.thumbnails_network || fsextra::disk_class(&entry.path) != fsextra::DiskClass::Network
}

/// The frame to draw on the tile under the pointer, if its picture moves.
fn playing_tile(ui: &Ui, response: &Response, entry: &Entry, sh: &mut Shared) -> Option<egui::TextureHandle> {
    if !sh.settings.play_animations || !animation::may_animate(&entry.name.to_lowercase()) {
        return None;
    }
    let (frames, plays) = sh.loader.clip(&entry.path, THUMBNAIL_SIZE, entry.modified)?;
    // Only one tile is under the pointer, so one place remembers where it has got to.
    let place = egui::Id::unique("tile-clip");
    let frame = ui.ctx().cumulative_frame_nr();
    let mut playback = animation::resumed(ui.data(|data| data.get_temp(place)), response.id, frame);
    let delays: Vec<_> = frames.iter().map(|(_, delay)| *delay).collect();
    let at = animation::showing(ui.ctx(), &mut playback, &delays, plays, ui.is_rect_visible(response.rect));
    ui.data_mut(|data| data.insert_temp(place, (response.id, frame, playback)));
    Some(frames[at].0.clone())
}

fn draw_cell(ui: &mut Ui, cell: Rect, response: &Response, entry: &Entry, cx: &ItemCx, sh: &mut Shared) {
    let p = sh.palette;
    // In the new styles a tile rises a little toward the pointer, on a soft shadow.
    let cell = if p.lift > 0.0 {
        let rise = ui.ctx().animate_bool_with_time_and_easing(response.id.with("rise"), response.hovered(), ui.style().animation_time * 1.6, crate::theme::ease);
        if rise > 0.0 {
            let raised = cell.translate(vec2(0.0, -3.0 * rise));
            p.paint_shadow(ui.painter(), raised, p.radius + 1.0, rise);
            ui.painter().rect_filled(raised, p.radius + 1.0, p.frosted(p.list, false).gamma_multiply(rise));
            raised
        } else {
            cell
        }
    } else {
        cell
    };
    paint_item_background(ui, cell, response, entry, cx, &p, p.radius + 1.0, false);
    let name_room = 34.0;
    let picture_area = Rect::from_min_max(cell.min + vec2(6.0, 6.0), cell.max - vec2(6.0, name_room + 2.0));
    let side = picture_area.width().min(picture_area.height());
    let picture = Rect::from_center_size(picture_area.center(), vec2(side, side));
    let pictured = sh.settings.thumbnails && (entry.kind == Kind::Image || entry.is_pdf()) && entry.is_file && thumbnails_allowed(sh, entry);
    let mut texture = pictured.then(|| sh.loader.image(&entry.path, THUMBNAIL_SIZE, entry.modified)).flatten();
    if pictured && response.contains_pointer() {
        texture = playing_tile(ui, response, entry, sh).or(texture);
    }
    if let Some(texture) = texture {
        paint_fitted(ui, picture, &texture);
    } else if !paint_system_icon(ui, picture.shrink(side * 0.08), entry, sh, cx.dimmed, GRID_ICON_PIXELS) {
        draw_entry_icon(ui, picture.shrink(side * 0.08), entry, &p, cx.dimmed);
    }
    recent_mark(ui, cell.min + vec2(8.0, 8.0), entry, sh);

    if sh.rename.as_ref().is_some_and(|r| r.path == entry.path) {
        rename_box(ui, Rect::from_min_size(pos2(cell.left() + 3.0, cell.bottom() - 30.0), vec2(cell.width() - 6.0, 24.0)), sh);
        return;
    }
    let mut job = LayoutJob::single_section(
        entry.shown_name(sh.settings.show_extension).to_owned(),
        TextFormat { font_id: FontId::proportional(12.5), color: if entry.selected { p.on_selected } else if cx.dimmed { p.dim } else { p.text }, ..Default::default() },
    );
    job.wrap = TextWrapping { max_width: cell.width() - 10.0, max_rows: 2, break_anywhere: true, ..Default::default() };
    job.halign = Align::Center;
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(pos2(cell.center().x, cell.bottom() - name_room), galley, Color32::PLACEHOLDER);
}

/// The name with the letters matching the filter picked out.
#[allow(clippy::too_many_arguments)]
fn name_galley(ui: &Ui, entry: &Entry, needle: &str, width: f32, color: Color32, accent: Color32, show_extension: bool, underline: bool) -> Arc<Galley> {
    let name = entry.shown_name(show_extension);
    let underline = if underline { Stroke::new(1.0, color) } else { Stroke::NONE };
    let plain = TextFormat { font_id: FontId::proportional(13.5), color, underline, ..Default::default() };
    let mut job = LayoutJob::default();
    if needle.is_empty() {
        job.append(name, 0.0, plain);
    } else {
        let hits: HashSet<usize> = fsops::fuzzy_positions(needle, &entry.name).into_iter().collect();
        let strong = TextFormat { color: accent, ..plain.clone() };
        let mut buffer = [0u8; 4];
        for (position, character) in name.chars().enumerate() {
            let format = if hits.contains(&position) { strong.clone() } else { plain.clone() };
            job.append(character.encode_utf8(&mut buffer), 0.0, format);
        }
    }
    job.wrap = TextWrapping::truncate_at_width(width.max(1.0));
    ui.painter().layout_job(job)
}

fn rename_box(ui: &mut Ui, rect: Rect, sh: &mut Shared) {
    let p = sh.palette;
    let Some(state) = sh.rename.as_mut() else { return };
    state.drawn = true;
    let id = gid("rename-box");
    ui.painter().rect(rect, 3.0, p.field, Stroke::new(1.0, p.accent), StrokeKind::Inside);
    let inner = rect.shrink2(vec2(4.0, 2.0));
    let edit = TextEdit::singleline(&mut state.text).id(id).frame(Frame::NONE).desired_width(inner.width());
    let response = ui.put(inner, edit);
    if !state.focused {
        response.request_focus();
        state.focused = true;
        // The name is selected without its extension, ready to type over.
        let stem_chars = state.text.rsplit_once('.').filter(|(stem, _)| !stem.is_empty()).map_or_else(|| state.text.chars().count(), |(stem, _)| stem.chars().count());
        if let Some(mut edit_state) = egui::text_edit::TextEditState::load(ui.ctx(), id) {
            edit_state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(stem_chars))));
            edit_state.store(ui.ctx(), id);
        }
        return;
    }
    if response.lost_focus() {
        // Enter or clicking away keeps the new name; Esc cancels; Tab carries on to the next item.
        let (cancelled, tab, shift) = ui.input(|i| (i.key_pressed(egui::Key::Escape), i.key_pressed(egui::Key::Tab), i.modifiers.shift));
        state.commit = Some(!cancelled);
        if tab {
            state.advance = if shift { -1 } else { 1 };
        }
    }
}

pub(crate) fn paint_fitted(ui: &Ui, area: Rect, texture: &TextureHandle) {
    let size = texture.size_vec2();
    let scale = (area.width() / size.x).min(area.height() / size.y).min(1.0);
    let rect = Rect::from_center_size(area.center(), size * scale);
    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    ui.painter().image(texture.id(), rect, uv, Color32::WHITE);
}
