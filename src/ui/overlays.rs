//! Things that float above the window: the command palette, go-to, tab search and dropdowns.

use std::path::{Path, PathBuf};

use eframe::egui::{self, pos2, vec2, Color32, Event, FontId, Frame, Key, Margin, Modifiers, Rect, RichText, ScrollArea, Sense, Stroke, StrokeKind, TextEdit, Ui};

use super::{gid, paint_centered_y, paint_right_y, subfolders_of, text_galley, DragPaths};
use crate::app::{Action, App, DropHow, Modal, PaletteMode, PaletteState, Request};
use crate::commands::{Binding, COMMANDS};
use crate::fsextra;
use crate::fsops;
use crate::theme::Palette;

pub fn drag_ghost(app: &App, ui: &mut Ui) {
    let ctx = ui.ctx();
    let Some(payload) = egui::DragAndDrop::payload::<DragPaths>(ctx) else { return };
    let Some(pointer) = ctx.pointer_latest_pos() else { return };
    let p = app.sh.palette;
    let verb = match super::drop_how(ui) {
        DropHow::Copy => "Copy",
        DropHow::Move => "Move",
        DropHow::Link => "Make shortcut to",
    };
    let text = match payload.0.as_slice() {
        [one] => format!("{verb} {}", one.file_name().unwrap_or_default().to_string_lossy()),
        many => format!("{verb} {} items", many.len()),
    };
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, gid("drag-ghost")));
    let galley = painter.layout_no_wrap(text, FontId::proportional(12.5), p.text);
    let rect = Rect::from_min_size(pointer + vec2(14.0, 10.0), galley.size() + vec2(16.0, 10.0));
    painter.rect(rect, p.radius, p.bar, Stroke::new(1.0, p.accent), StrokeKind::Inside);
    painter.galley(rect.min + vec2(8.0, 5.0), galley, Color32::PLACEHOLDER);
}

/// The Show timings panel: a few lines in the bottom right corner, above the status bar.
/// Clicks pass through it.
pub(crate) fn timings_panel(ctx: &egui::Context, p: &Palette, lines: &[String]) {
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, gid("timings")));
    let galley = painter.layout_no_wrap(lines.join("\n"), FontId::monospace(11.5), p.text);
    let size = galley.size() + vec2(20.0, 14.0);
    let corner = ctx.content_rect().max - vec2(14.0, 40.0);
    let rect = Rect::from_min_size(corner - size, size);
    painter.rect(rect, p.radius, p.bar, Stroke::new(1.0, p.border), StrokeKind::Inside);
    painter.galley(rect.min + vec2(10.0, 7.0), galley, Color32::PLACEHOLDER);
}

/// Draws whichever pop-up is open. Each one says whether it stays open.
pub fn modal(app: &mut App, ui: &mut Ui) {
    let Some(modal) = app.sh.modal.take() else { return };
    let kept = match modal {
        Modal::Palette(state) => command_palette(app, ui, state).map(Modal::Palette),
        Modal::SearchTabs { query, selected, fresh } => search_tabs(app, ui, query, selected, fresh),
        Modal::Types { query, fresh } => types_popup(app, ui, query, fresh),
        Modal::FolderDropdown { dir, children, rx, query, selected, fresh, at } => folder_dropdown(app, ui, dir, children, rx, query, selected, fresh, at),
        Modal::SaveLayout { name, fresh } => super::options::save_layout(app, ui, name, fresh),
        Modal::Options(state) => super::settings_page::settings_window(app, ui, *state),
        Modal::BatchRename(state) => super::options::batch_rename(app, ui, state),
        Modal::FindReplace(state) => super::options::find_replace(app, ui, state),
        Modal::ResizeCustom { width, height } => super::options::resize_custom(app, ui, width, height),
        Modal::ConfirmDelete(paths) => super::options::confirm_delete(app, ui, paths),
        Modal::ConfirmEmptyTrash => super::options::confirm_empty_trash(app, ui),
        Modal::ForgetPlace(path, state) => super::options::forget_place(app, ui, path, state),
        Modal::ContextMenu(state) => super::context_menu::context_menu(app, ui, state),
        Modal::Connect(state) => super::connect::connect_window(app, ui, state),
        Modal::Organize(state) => super::organize::organize_window(app, ui, state),
        Modal::ConfirmClosePinned { panel, uid } => super::options::confirm_close_pinned(app, ui, panel, uid),
        Modal::NameSearch { at, name, collection, fresh } => super::options::name_search(app, ui, at, name, collection, fresh),
        Modal::SelectPattern { text, add, fresh } => super::options::select_pattern(app, ui, text, add, fresh),
    };
    // Something inside may have opened a different pop-up, which then takes over.
    if app.sh.modal.is_none() {
        app.sh.modal = kept;
    }
}

/// Up, down, enter and escape, taken before the text box can use them.
pub(super) fn list_keys(ctx: &egui::Context) -> (bool, bool, bool, bool, bool) {
    ctx.input_mut(|i| {
        let none = Modifiers::NONE;
        (
            i.consume_key(none, Key::ArrowDown),
            i.consume_key(none, Key::ArrowUp),
            i.consume_key(none, Key::Enter),
            i.consume_key(none, Key::Escape),
            i.consume_key(none, Key::Tab),
        )
    })
}

pub(super) fn clicked_outside(ctx: &egui::Context, rect: Rect) -> bool {
    ctx.input(|i| i.pointer.any_pressed()) && !ctx.pointer_latest_pos().is_some_and(|pointer| rect.contains(pointer))
}

pub(super) fn step(selected: &mut usize, count: usize, down: bool, up: bool) {
    if count == 0 {
        *selected = 0;
        return;
    }
    *selected = (*selected).min(count - 1);
    if down {
        *selected = (*selected + 1) % count;
    }
    if up {
        *selected = (*selected + count - 1) % count;
    }
}

/// A floating list with a text box on top. Returns the row clicked, if any, and the frame's rect.
#[allow(clippy::too_many_arguments)]
fn floating_list(ctx: &egui::Context, p: &Palette, id: &str, at: egui::Pos2, width: f32, query: &mut String, hint: &str, fresh: &mut bool, selected: &mut usize, scroll_to_selected: bool, rows: &[Row], footer: impl FnOnce(&mut Ui)) -> (Option<usize>, Rect) {
    let row_w = width - 16.0;
    let mut clicked = None;
    let area = egui::Area::new(gid(id)).order(egui::Order::Foreground).fixed_pos(at);
    let shown = area.show(ctx, |ui| {
        Frame::popup(ui.style()).fill(p.bar).corner_radius(p.radius + 4.0).inner_margin(Margin::same(8)).show(ui, |ui| {
            ui.set_width(row_w);
            ui.spacing_mut().item_spacing = vec2(0.0, 1.0);
            let input = ui.add(TextEdit::singleline(query).hint_text(hint).desired_width(row_w).margin(Margin::symmetric(6, 5)));
            if *fresh {
                input.request_focus();
                *fresh = false;
                if let Some(mut state) = egui::text_edit::TextEditState::load(ctx, input.id) {
                    let end = egui::text::CCursor::new(query.chars().count());
                    state.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
                    state.store(ctx, input.id);
                }
            } else if !input.has_focus() {
                input.request_focus();
            }
            if input.changed() {
                *selected = 0;
            }
            ui.add_space(5.0);
            let list = ScrollArea::vertical().id_salt((id, "list")).max_height(360.0).auto_shrink([false, true]);
            list.show_rows(ui, 27.0, rows.len(), |ui, range| {
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                for at in range {
                    let row = &rows[at];
                    let (rect, response) = ui.allocate_exact_size(vec2(row_w, 27.0), Sense::click());
                    if at == *selected {
                        ui.painter().rect_filled(rect, p.radius, p.selected);
                        if scroll_to_selected {
                            ui.scroll_to_rect(rect, None);
                        }
                    } else if response.hovered() {
                        ui.painter().rect_filled(rect, p.radius, p.hover);
                    }
                    let right_room = if row.right.is_empty() { 18.0 } else { 150.0 };
                    let left = rect.left() + 9.0;
                    let mut x = left;
                    if row.marked {
                        ui.painter().circle_filled(pos2(x + 3.0, rect.center().y), 2.5, p.accent);
                        x += 12.0;
                    }
                    if !row.tag.is_empty() {
                        let tag = text_galley(ui, &row.tag, 11.5, p.faint, 70.0);
                        let tag_w = tag.size().x;
                        paint_centered_y(ui, rect, x, tag);
                        x += tag_w + 8.0;
                    }
                    let galley = text_galley(ui, &row.label, 13.0, p.text, rect.right() - x - right_room);
                    paint_centered_y(ui, rect, x, galley);
                    if !row.right.is_empty() {
                        let galley = text_galley(ui, &row.right, 12.0, p.dim, 140.0);
                        paint_right_y(ui, rect, rect.right() - 9.0, galley);
                    }
                    if response.clicked() {
                        clicked = Some(at);
                    }
                }
            });
            if rows.is_empty() {
                ui.label(RichText::new("  Nothing matches").color(p.faint));
            }
            footer(ui);
        });
    });
    (clicked, shown.response.rect)
}

#[derive(Default)]
struct Row {
    label: String,
    tag: String,
    right: String,
    marked: bool,
}

fn top_center(ctx: &egui::Context, width: f32) -> egui::Pos2 {
    let screen = ctx.content_rect();
    pos2(screen.center().x - width / 2.0, screen.top() + 60.0)
}

// ------------------------------------------------------------------------------------------------
// Command palette and go-to

enum Item {
    Command(Action),
    Place(PathBuf),
    Layout(String),
}

/// Text that looks like a path rather than a word to search for.
fn looks_like_path(query: &str) -> bool {
    query.contains('/') || query.contains('\\') || query.starts_with('~') || Path::new(query).is_absolute()
}

fn expand_home(query: &str) -> PathBuf {
    if let Some(rest) = query.strip_prefix('~') {
        let rest = rest.trim_start_matches(['/', '\\']);
        return dirs::home_dir().unwrap_or_default().join(rest);
    }
    PathBuf::from(query)
}

/// Splits what's typed into the folder to list and the start of the next name.
fn split_typed_path(query: &str) -> (PathBuf, String) {
    if query.ends_with('/') || query.ends_with('\\') {
        return (expand_home(query), String::new());
    }
    let path = expand_home(query);
    let partial = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    (path.parent().map_or_else(|| path.clone(), Path::to_path_buf), partial)
}

fn poll_completions(state: &mut PaletteState, ctx: &egui::Context) {
    if let Some((dir, rx)) = &state.completions_rx {
        if let Ok(names) = rx.try_recv() {
            state.completions = Some((dir.clone(), names));
            state.completions_rx = None;
        }
    }
    if !looks_like_path(&state.query) {
        return;
    }
    let (dir, _) = split_typed_path(&state.query);
    let known = state.completions.as_ref().is_some_and(|(d, _)| *d == dir) || state.completions_rx.as_ref().is_some_and(|(d, _)| *d == dir);
    if !known {
        let (tx, rx) = std::sync::mpsc::channel();
        let list_dir = dir.clone();
        let wake = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(subfolders_of(&list_dir));
            wake.request_repaint();
        });
        state.completions_rx = Some((dir, rx));
    }
}

fn goto_items(app: &App, state: &PaletteState) -> Vec<(i32, Row, Item)> {
    let query = state.query.trim();
    let mut out: Vec<(i32, Row, Item)> = Vec::new();
    if looks_like_path(query) {
        let (dir, partial) = split_typed_path(query);
        let typed = expand_home(query);
        out.push((i32::MAX, Row { label: typed.to_string_lossy().into_owned(), tag: "Open".to_owned(), ..Row::default() }, Item::Place(typed)));
        if let Some((known, names)) = &state.completions {
            if *known == dir {
                let needle = partial.to_lowercase();
                for name in names {
                    if let Some(score) = fsops::fuzzy_score(&needle, &name.to_lowercase()) {
                        let path = dir.join(name);
                        out.push((score, Row { label: path.to_string_lossy().into_owned(), ..Row::default() }, Item::Place(path)));
                    }
                }
            }
        }
        out.sort_by_key(|item| std::cmp::Reverse(item.0));
        return out;
    }

    let needle = query.to_lowercase();
    let mut add = |tag: &str, label: String, path: PathBuf, bonus: i32| {
        if let Some(score) = fsops::fuzzy_score(&needle, &label.to_lowercase()) {
            out.push((score + bonus, Row { label, tag: tag.to_owned(), ..Row::default() }, Item::Place(path)));
        }
    };
    let name_of = |path: &Path| path.file_name().map_or_else(|| path.to_string_lossy().into_owned(), |n| n.to_string_lossy().into_owned());
    for path in &app.sh.bookmarks {
        add("Bookmark", name_of(path), path.clone(), 40);
    }
    for place in &app.sh.places {
        add("Place", place.label.clone(), place.path.clone(), 30);
    }
    add("Place", "Computer".to_owned(), PathBuf::from(fsextra::COMPUTER), 20);
    add("Place", "GitHub".to_owned(), PathBuf::from(crate::github::ROOT), 20);
    add("Place", if cfg!(windows) { "Recycle Bin" } else { "Trash" }.to_owned(), PathBuf::from(fsextra::TRASH), 20);
    for volume in &app.sh.volumes {
        add("Drive", volume.place.label.clone(), volume.place.path.clone(), 20);
    }
    for (rank, path) in app.sh.recents.iter().enumerate() {
        add("Recent", name_of(path), path.clone(), 10 - (rank as i32).min(10));
    }
    if !needle.is_empty() {
        out.sort_by_key(|item| std::cmp::Reverse(item.0));
    }
    out
}

fn command_items(app: &App, state: &PaletteState, only_quick: bool) -> Vec<(i32, Row, Item)> {
    let needle = state.query.trim().to_lowercase();
    let mut out = Vec::new();
    for (order, command) in COMMANDS.iter().enumerate() {
        let name = format!("{:?}", command.action);
        let quick = app.sh.quick_commands.contains(&name);
        if only_quick && !quick {
            continue;
        }
        let by_label = fsops::fuzzy_score(&needle, &command.label.to_lowercase());
        let by_word = (!needle.is_empty() && command.keywords.contains(&needle)).then_some(1);
        let Some(score) = by_label.or(by_word) else { continue };
        let row = Row {
            label: command.label.to_owned(),
            tag: command.group.to_owned(),
            right: app.sh.keymap.label_for(command.action),
            marked: quick,
        };
        // Keeps the list in its usual order until something is typed.
        let rank = if needle.is_empty() { -(order as i32) } else { score };
        out.push((rank, row, Item::Command(command.action)));
    }
    out.sort_by_key(|item| std::cmp::Reverse(item.0));
    out
}

/// Waits for the next key pressed and gives it to the command.
fn capture_key(app: &mut App, state: &mut PaletteState, ctx: &egui::Context) {
    let Some(action) = state.capture else { return };
    let pressed = ctx.input_mut(|i| {
        let mut found = None;
        i.events.retain(|event| match event {
            Event::Key { key, pressed: true, modifiers, .. } if found.is_none() => {
                found = Some((*key, *modifiers));
                false
            }
            Event::Text(_) => false,
            _ => true,
        });
        found
    });
    let Some((key, modifiers)) = pressed else { return };
    state.capture = None;
    match key {
        Key::Escape => {}
        Key::Delete | Key::Backspace if modifiers.is_none() => app.sh.keymap.assign(action, None),
        _ => {
            let binding = Binding { modifiers, key };
            let clashes = app.sh.keymap.conflicts(binding, action);
            app.sh.keymap.assign(action, Some(binding));
            if clashes.is_empty() {
                app.sh.say(format!("Key set to {}", binding.label()), false);
            } else {
                app.sh.say(format!("Key set to {}, also used by: {}", binding.label(), clashes.join(", ")), true);
            }
        }
    }
}

fn command_palette(app: &mut App, ui: &mut Ui, mut state: PaletteState) -> Option<PaletteState> {
    let ctx = ui.ctx().clone();
    let p = app.sh.palette;
    capture_key(app, &mut state, &ctx);
    poll_completions(&mut state, &ctx);

    let items: Vec<(i32, Row, Item)> = match state.mode {
        PaletteMode::Commands => command_items(app, &state, false),
        PaletteMode::Quick => command_items(app, &state, true),
        PaletteMode::GoTo => goto_items(app, &state),
        PaletteMode::Layouts => {
            let needle = state.query.trim().to_lowercase();
            app.sh
                .layouts
                .iter()
                .filter(|(name, _)| fsops::fuzzy_score(&needle, &name.to_lowercase()).is_some())
                .map(|(name, _)| {
                    let current = app.sh.workspace.as_deref() == Some(name.as_str());
                    (0, Row { label: name.clone(), tag: "Workspace".to_owned(), right: if current { "in use".to_owned() } else { String::new() }, marked: current }, Item::Layout(name.clone()))
                })
                .collect()
        }
    };

    let waiting = state.capture.is_some();
    let (down, up, enter, escape, tab) = if waiting { (false, false, false, false, false) } else { list_keys(&ctx) };
    step(&mut state.selected, items.len(), down, up);
    let chosen_action = match items.get(state.selected) {
        Some((_, _, Item::Command(action))) => Some(*action),
        _ => None,
    };
    if !waiting {
        let (assign, star) = ctx.input_mut(|i| (i.consume_key(Modifiers::COMMAND, Key::K), i.consume_key(Modifiers::COMMAND, Key::J)));
        if assign {
            state.capture = chosen_action;
        }
        if star {
            if let Some(action) = chosen_action {
                toggle_quick(app, action);
            }
        }
    }
    // Tab fills in the highlighted path, ready to go deeper.
    if tab {
        if let Some((_, _, Item::Place(path))) = items.get(state.selected) {
            let separator = std::path::MAIN_SEPARATOR;
            state.query = format!("{}{separator}", path.to_string_lossy().trim_end_matches(separator));
            state.selected = 0;
            state.fresh = true;
        }
    }

    let width = 620.0_f32.min(ctx.content_rect().width() - 40.0);
    let hint = match state.mode {
        PaletteMode::Commands => "Type a command…",
        PaletteMode::Quick => "Your quick commands…",
        PaletteMode::GoTo => "Type a place, or a path (Tab fills it in)…",
        PaletteMode::Layouts => "Switch to a workspace…",
    };
    let rows: Vec<Row> = items.iter().map(|(_, row, _)| Row { label: row.label.clone(), tag: row.tag.clone(), right: row.right.clone(), marked: row.marked }).collect();
    let is_commands = matches!(state.mode, PaletteMode::Commands | PaletteMode::Quick);
    let capture_name = state.capture.and_then(crate::commands::command_of).map(|c| c.label);
    let is_workspaces = state.mode == PaletteMode::Layouts;
    let no_workspaces = is_workspaces && app.sh.layouts.is_empty();
    let mut keep_changes = app.sh.settings.keep_workspace_changes;
    let mut save_clicked = false;
    let mut assign_clicked = false;
    let mut star_clicked = false;
    let mut restore_clicked = false;
    let mut query = std::mem::take(&mut state.query);
    let mut fresh = state.fresh;
    let (clicked, rect) = floating_list(&ctx, &p, "palette", top_center(&ctx, width), width, &mut query, hint, &mut fresh, &mut state.selected, down || up, &rows, |ui| {
        if is_workspaces {
            ui.add_space(4.0);
            if no_workspaces {
                ui.label(RichText::new("No workspaces yet. Save this one to come back to it.").size(12.5).color(p.dim));
            }
            ui.horizontal(|ui| {
                save_clicked = ui.small_button("Save this workspace…").clicked();
                ui.checkbox(&mut keep_changes, "Keep changes when switching away").on_hover_text("The workspace you leave keeps its panels, tabs and views as they are, and so does the one in use when Waypoint closes");
            });
        } else if let Some(name) = capture_name {
            ui.add_space(4.0);
            ui.label(RichText::new(format!("Press the new key for \"{name}\". Delete removes it, Esc cancels.")).color(p.accent).size(12.5));
        } else if is_commands {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                assign_clicked = ui.small_button("Assign key").clicked();
                star_clicked = ui.small_button("Add to quick commands").clicked();
                restore_clicked = ui.small_button("Restore default keys").clicked();
                ui.label(RichText::new("Ctrl+K assign · Ctrl+J quick").size(11.5).color(p.faint));
            });
        }
    });
    state.query = query;
    state.fresh = fresh;
    app.sh.settings.keep_workspace_changes = keep_changes;
    if save_clicked {
        app.sh.pending.push(Action::SaveLayout);
        return None;
    }
    if assign_clicked {
        state.capture = chosen_action;
    }
    if star_clicked {
        if let Some(action) = chosen_action {
            toggle_quick(app, action);
        }
    }
    if restore_clicked {
        app.sh.keymap.restore_defaults();
        app.sh.say("Keys restored to their defaults", false);
    }

    let picked = clicked.or(enter.then_some(state.selected));
    if let Some((_, _, item)) = picked.and_then(|at| items.get(at)) {
        match item {
            Item::Command(action) => app.sh.pending.push(*action),
            Item::Place(path) => {
                let in_tab = ctx.input(|i| i.modifiers.command);
                app.sh.requests.push(if in_tab { Request::OpenTab(path.clone()) } else { Request::OpenPathText(path.to_string_lossy().into_owned()) });
            }
            Item::Layout(name) => app.sh.requests.push(Request::LoadLayout(name.clone())),
        }
        return None;
    }
    if escape || (clicked_outside(&ctx, rect) && !waiting) {
        return None;
    }
    Some(state)
}

fn toggle_quick(app: &mut App, action: Action) {
    let name = format!("{action:?}");
    let quick = &mut app.sh.quick_commands;
    if let Some(at) = quick.iter().position(|q| *q == name) {
        quick.remove(at);
    } else {
        quick.push(name);
    }
}

// ------------------------------------------------------------------------------------------------
// Tab search

fn search_tabs(app: &mut App, ui: &mut Ui, mut query: String, mut selected: usize, mut fresh: bool) -> Option<Modal> {
    let ctx = ui.ctx().clone();
    let p = app.sh.palette;
    enum Target {
        Open(u64, usize),
        Closed(usize),
    }
    let needle = query.trim().to_lowercase();
    let mut rows = Vec::new();
    let mut targets = Vec::new();
    for panel in &app.panels {
        for (index, tab) in panel.tabs.iter().enumerate() {
            let label = tab.title();
            let path = tab.dir.to_string_lossy().to_lowercase();
            if fsops::fuzzy_score(&needle, &label.to_lowercase()).is_some() || path.contains(&needle) {
                rows.push(Row { label, tag: "Open".to_owned(), right: String::new(), marked: panel.id == app.sh.active_panel && index == panel.active });
                targets.push(Target::Open(panel.id, index));
            }
        }
    }
    for (index, closed) in app.sh.closed_tabs.iter().enumerate().rev() {
        let label = closed.path.file_name().map_or_else(|| closed.path.to_string_lossy().into_owned(), |n| n.to_string_lossy().into_owned());
        if fsops::fuzzy_score(&needle, &label.to_lowercase()).is_some() {
            rows.push(Row { label, tag: "Closed".to_owned(), right: closed_ago(closed.at), marked: false });
            targets.push(Target::Closed(index));
        }
    }

    let (down, up, enter, escape, _) = list_keys(&ctx);
    step(&mut selected, rows.len(), down, up);
    let width = 520.0_f32.min(ctx.content_rect().width() - 40.0);
    let hint = format!("Search {} tabs…", rows.len());
    let (clicked, rect) = floating_list(&ctx, &p, "search-tabs", top_center(&ctx, width), width, &mut query, &hint, &mut fresh, &mut selected, down || up, &rows, |_| {});
    let picked = clicked.or(enter.then_some(selected));
    if let Some(target) = picked.and_then(|at| targets.get(at)) {
        app.sh.requests.push(match target {
            Target::Open(panel, index) => Request::ActivateTab(*panel, *index),
            Target::Closed(index) => Request::ReopenClosedTab(*index),
        });
        return None;
    }
    if escape || clicked_outside(&ctx, rect) {
        return None;
    }
    Some(Modal::SearchTabs { query, selected, fresh })
}

fn closed_ago(at: std::time::Instant) -> String {
    let seconds = at.elapsed().as_secs();
    let (amount, unit) = match seconds {
        0..=59 => (seconds, "second"),
        60..=3599 => (seconds / 60, "minute"),
        3600..=86_399 => (seconds / 3600, "hour"),
        _ => (seconds / 86_400, "day"),
    };
    format!("{amount} {unit}{} ago", if amount == 1 { "" } else { "s" })
}

// ------------------------------------------------------------------------------------------------
// Types and folder dropdowns

fn types_popup(app: &mut App, ui: &mut Ui, mut query: String, mut fresh: bool) -> Option<Modal> {
    let ctx = ui.ctx().clone();
    let p = app.sh.palette;
    let counts = app.pane().type_counts();
    let needle = query.trim().to_lowercase();
    let shown: Vec<(String, usize)> = counts.into_iter().filter(|(ext, _)| fsops::fuzzy_score(&needle, ext).is_some()).collect();
    let escape = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));

    let width = 320.0_f32.min(ctx.content_rect().width() - 40.0);
    let pane = app.pane_mut();
    let area = egui::Area::new(gid("types")).order(egui::Order::Foreground).fixed_pos(top_center(&ctx, width));
    let response = area.show(&ctx, |ui| {
        Frame::popup(ui.style()).fill(p.bar).inner_margin(Margin::same(8)).show(ui, |ui| {
            ui.set_width(width - 16.0);
            let input = ui.add(TextEdit::singleline(&mut query).hint_text("Filter types…").desired_width(width - 16.0));
            if fresh {
                input.request_focus();
                fresh = false;
            }
            ui.horizontal(|ui| {
                if ui.small_button("Show all").clicked() {
                    pane.hidden_types.clear();
                    pane.mark_view_dirty();
                }
                if ui.small_button("Hide all").clicked() {
                    pane.hidden_types = shown.iter().map(|(ext, _)| ext.clone()).collect();
                    pane.mark_view_dirty();
                }
            });
            ScrollArea::vertical().id_salt("types-list").max_height(320.0).show(ui, |ui| {
                for (ext, count) in &shown {
                    let mut on = !pane.hidden_types.contains(ext);
                    let label = if ext.is_empty() { "No extension".to_owned() } else { format!(".{ext}") };
                    if ui.checkbox(&mut on, format!("{label}  ({count})")).changed() {
                        if on {
                            pane.hidden_types.remove(ext);
                        } else {
                            pane.hidden_types.insert(ext.clone());
                        }
                        pane.mark_view_dirty();
                    }
                }
                if shown.is_empty() {
                    ui.label(RichText::new("No files here").color(p.faint));
                }
            });
        });
    });
    if escape || clicked_outside(&ctx, response.response.rect) {
        return None;
    }
    Some(Modal::Types { query, fresh })
}

#[allow(clippy::too_many_arguments)]
fn folder_dropdown(app: &mut App, ui: &mut Ui, dir: PathBuf, mut children: Option<Vec<String>>, rx: Option<std::sync::mpsc::Receiver<Vec<String>>>, mut query: String, mut selected: usize, mut fresh: bool, at: egui::Pos2) -> Option<Modal> {
    let ctx = ui.ctx().clone();
    let p = app.sh.palette;
    let mut rx = rx;
    if let Some(receiver) = &rx {
        if let Ok(names) = receiver.try_recv() {
            children = Some(names);
            rx = None;
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(30));
        }
    }
    let needle = query.trim().to_lowercase();
    let names: Vec<&String> = children.iter().flatten().filter(|name| fsops::fuzzy_score(&needle, &name.to_lowercase()).is_some()).collect();
    let rows: Vec<Row> = names.iter().map(|name| Row { label: (*name).clone(), ..Row::default() }).collect();

    let (down, up, enter, escape, _) = list_keys(&ctx);
    step(&mut selected, rows.len(), down, up);
    let width = 300.0_f32.min(ctx.content_rect().width() - 20.0);
    let position = pos2(at.x.min(ctx.content_rect().right() - width - 6.0), at.y);
    let (clicked, rect) = floating_list(&ctx, &p, "folder-dropdown", position, width, &mut query, "Filter folders…", &mut fresh, &mut selected, down || up, &rows, |_| {});
    let picked = clicked.or(enter.then_some(selected));
    if let Some(name) = picked.and_then(|index| names.get(index)) {
        app.sh.requests.push(Request::Navigate(dir.join(name)));
        return None;
    }
    if escape || clicked_outside(&ctx, rect) {
        return None;
    }
    Some(Modal::FolderDropdown { dir, children, rx, query, selected, fresh, at })
}
