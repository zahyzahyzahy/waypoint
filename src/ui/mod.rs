//! Everything drawn on screen, one file per part of the window.

mod bars;
mod chrome;
pub mod connect;
pub mod settings_page;
mod context_menu;
mod files;
pub mod inspector;
mod options;
pub(crate) mod overlays;
mod sidebar;
pub mod transfers;
pub mod sync;
pub mod tools;
pub mod organize;
pub mod space;
pub mod remote;
pub mod apps;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use eframe::egui::{
    pos2, text::LayoutJob, text::TextWrapping, vec2, AsIdSalt, Button, CentralPanel, Color32, CursorIcon, FontId, Frame,
    Galley, Id, Margin, Panel as EguiPanel, Pos2, Rect, Response, Sense, Stroke, StrokeKind, TextFormat, Ui, UiBuilder,
};
use eframe::egui::Layout;

use crate::app::{Action, App, DropHow, Node, Panel, Request, Shared};
use crate::settings::{InspectorSide, Settings};
use crate::theme::{draw_icon, Icon, Palette};
use crate::view::ViewMode;

/// The height of a line of text in a row, before spacing.
pub const ROW_LINE_H: f32 = 20.0;
pub const GROUP_H: f32 = 30.0;
const STATUS_H: f32 = 28.0;
/// Carbon's is a little shorter, with a hairline above it.
const FLAT_STATUS_H: f32 = 26.0;
/// How much shorter Carbon's rows are than the spacing setting alone would make them.
const FLAT_ROW_TRIM: f32 = 3.0;
const SPLITTER: f32 = 5.0;
/// In the Ledger style, how far each panel sits in from the space it's given, and how far the
/// panels together sit in from the window.
const FLOAT_INSET: f32 = 3.0;
const FLOAT_MARGIN: f32 = 5.0;

#[derive(Clone)]
pub(crate) struct DragPaths(pub Vec<PathBuf>);

/// An id that means the same thing wherever it's used.
pub fn gid(salt: impl AsIdSalt) -> Id {
    Id::NULL.with(salt)
}

/// How tall one line of the list is in this view.
pub fn row_height(settings: &Settings, mode: ViewMode, zoom: f32) -> f32 {
    match mode {
        ViewMode::Details | ViewMode::Tree | ViewMode::List => {
            let trim = if crate::theme::scheme_in_use_is_flat() { FLAT_ROW_TRIM } else { 0.0 };
            (ROW_LINE_H + 2.0 * settings.spacing - trim).max(ROW_LINE_H)
        }
        ViewMode::Medium | ViewMode::Large | ViewMode::Huge => {
            // Older saves can hold a zoom from outside this view's stretch of the scale.
            let zoom = if ViewMode::at_zoom(zoom) == mode { zoom } else { mode.zoom() };
            match mode {
                ViewMode::Medium => 118.0 + (zoom - 0.3) / 0.35 * (170.0 - 118.0),
                ViewMode::Large => 170.0 + (zoom - 0.65) / 0.35 * (240.0 - 170.0),
                _ => 240.0,
            }
        }
    }
}

/// The folders directly inside a folder, sorted, for dropdowns and path completion.
pub fn subfolders_of(dir: &Path) -> Vec<String> {
    let Ok(read) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut names: Vec<String> = read
        .flatten()
        .filter(|item| item.path().is_dir())
        .map(|item| item.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort_by(|a, b| crate::fsops::natural_cmp(&a.to_lowercase(), &b.to_lowercase()));
    names
}

pub fn draw(app: &mut App, ui: &mut Ui) {
    let p = app.sh.palette;

    EguiPanel::bottom("status")
        .exact_size(if p.flat { FLAT_STATUS_H } else { STATUS_H })
        .show_separator_line(p.flat)
        .frame(Frame::NONE.fill(if p.ledger { p.ground } else if p.flat { p.side } else { p.frosted(p.bar, false) }).inner_margin(Margin::symmetric(10, 0)))
        .show(ui, |ui| bars::status_bar(app, ui));
    let mut show_sidebar = app.sh.show_sidebar;
    let side_panel = EguiPanel::left("sidebar")
        .default_size(210.0)
        .size_range(140.0..=420.0)
        .show_separator_line(!p.ledger)
        .frame(if p.ledger {
            Frame::NONE.fill(p.ground).inner_margin(Margin { left: 8, right: 0, top: 8, bottom: 0 })
        } else if p.flat {
            // Rows run the sidebar's whole width, so it has no margin of its own.
            Frame::NONE.fill(p.side)
        } else {
            Frame::NONE.fill(p.frosted(p.side, true)).inner_margin(Margin::symmetric(6, 8))
        });
    // Where things aren't to move, the sidebar opens and shuts at once: the panel is told there's
    // no time to take, and what's inside it gets its fades back.
    let fade = ui.style().animation_time;
    let still = !crate::motion::moves() && fade > 0.0;
    if still {
        ui.ctx().all_styles_mut(|style| style.animation_time = 0.0);
    }
    let contents = |ui: &mut Ui| {
            if still {
                ui.ctx().all_styles_mut(|style| style.animation_time = fade);
                ui.style_mut().animation_time = fade;
            }
            if p.ledger {
                // The sidebar is a panel of its own, floating on the ground.
                Frame::NONE
                    .fill(p.side)
                    .stroke(Stroke::new(1.0, p.border))
                    .corner_radius(p.panel_radius())
                    .inner_margin(Margin::symmetric(6, 8))
                    .show(ui, |ui| sidebar::sidebar(app, ui));
            } else {
                sidebar::sidebar(app, ui);
            }
    };
    side_panel.show_collapsible(ui, &mut show_sidebar, contents);
    if still {
        // A hidden sidebar draws nothing, so nothing inside it put the time back.
        ui.ctx().all_styles_mut(|style| style.animation_time = fade);
    }
    app.sh.show_sidebar = show_sidebar;
    CentralPanel::no_frame().show(ui, |ui| {
        let mut rect = ui.max_rect();
        if p.ledger {
            ui.painter().rect_filled(rect, 0.0, p.ground);
            rect = Rect::from_min_max(rect.min + vec2(FLOAT_MARGIN, FLOAT_MARGIN), rect.max - vec2(FLOAT_MARGIN, 0.0));
        }
        let App { panels, layout, sh, .. } = app;
        sh.panel_rects.clear();
        draw_node(ui, layout, panels, sh, rect);
    });

    overlays::drag_ghost(app, ui);
    transfers::window(app, &ui.ctx().clone());
    sync::window(app, &ui.ctx().clone());
    tools::checksum_window(app, &ui.ctx().clone());
    tools::duplicate_window(app, &ui.ctx().clone());
    tools::branch_window(app, &ui.ctx().clone());
    space::window(app, &ui.ctx().clone());
    tools::leftover_window(app, &ui.ctx().clone());
    remote::window(app, &ui.ctx().clone());
    apps::window(app, &ui.ctx().clone());
    overlays::modal(app, ui);
    if crate::theme::own_title_bar() {
        chrome::resize_bands(ui.ctx());
    }
}

fn draw_node(ui: &mut Ui, node: &mut Node, panels: &mut [Panel], sh: &mut Shared, rect: Rect) {
    match node {
        Node::Leaf(id) => {
            let id = *id;
            let floating = sh.palette.ledger;
            let rect = if floating { rect.shrink(FLOAT_INSET) } else { rect };
            if let Some(panel) = panels.iter_mut().find(|panel| panel.id == id) {
                sh.panel_rects.insert(id, rect);
                let mut child = ui.new_child(UiBuilder::new().max_rect(rect).id_salt(("panel", id)).layout(Layout::top_down(eframe::egui::Align::LEFT)));
                child.set_clip_rect(rect.intersect(ui.clip_rect()));
                draw_panel(&mut child, panel, sh, rect);
                if floating {
                    round_off_panel(ui, rect, &sh.palette);
                }
            }
        }
        Node::Split { below, ratio, first, second } => {
            let (a, bar, b) = if *below {
                let middle = rect.top() + rect.height() * *ratio;
                (
                    Rect::from_min_max(rect.min, pos2(rect.right(), middle - SPLITTER / 2.0)),
                    Rect::from_min_max(pos2(rect.left(), middle - SPLITTER / 2.0), pos2(rect.right(), middle + SPLITTER / 2.0)),
                    Rect::from_min_max(pos2(rect.left(), middle + SPLITTER / 2.0), rect.max),
                )
            } else {
                let middle = rect.left() + rect.width() * *ratio;
                (
                    Rect::from_min_max(rect.min, pos2(middle - SPLITTER / 2.0, rect.bottom())),
                    Rect::from_min_max(pos2(middle - SPLITTER / 2.0, rect.top()), pos2(middle + SPLITTER / 2.0, rect.bottom())),
                    Rect::from_min_max(pos2(middle + SPLITTER / 2.0, rect.top()), rect.max),
                )
            };
            draw_node(ui, first, panels, sh, a);
            draw_node(ui, second, panels, sh, b);

            let between = if sh.palette.ledger { sh.palette.ground } else { sh.palette.frosted(sh.palette.side, true) };
            ui.painter().rect_filled(bar, 0.0, between);
            let handle = ui.interact(bar, gid(("splitter", rect.min.x.to_bits(), rect.min.y.to_bits(), *below)), Sense::drag());
            if handle.hovered() || handle.dragged() {
                ui.ctx().set_cursor_icon(if *below { CursorIcon::ResizeVertical } else { CursorIcon::ResizeHorizontal });
                ui.painter().rect_filled(bar, 0.0, sh.palette.accent.gamma_multiply(0.5));
            }
            if handle.dragged() {
                if let Some(pointer) = ui.ctx().pointer_latest_pos() {
                    let wanted = if *below { (pointer.y - rect.top()) / rect.height() } else { (pointer.x - rect.left()) / rect.width() };
                    *ratio = wanted.clamp(0.1, 0.9);
                }
            }
        }
    }
}

/// Rounds a panel that has already been drawn square, by painting the ground back over its
/// corners, then outlines it. The ring is just wide enough to reach each corner's tip.
fn round_off_panel(ui: &Ui, rect: Rect, p: &Palette) {
    let radius = p.panel_radius();
    if radius > 0.0 {
        ui.painter().rect_stroke(rect, radius, Stroke::new(radius * 0.45, p.ground), StrokeKind::Outside);
    }
    ui.painter().rect_stroke(rect, radius, Stroke::new(1.0, p.border), StrokeKind::Inside);
}

/// Lets the bare parts of the top of the window move it, since a Mac's title bar is hidden behind them.
pub(crate) fn window_drag_area(ui: &Ui, response: &Response) {
    if !crate::theme::mac_window() && !crate::theme::own_title_bar() {
        return;
    }
    if response.drag_started_by(eframe::egui::PointerButton::Primary) {
        ui.ctx().send_viewport_cmd(eframe::egui::ViewportCommand::StartDrag);
    }
    if response.double_clicked() {
        let zoomed = ui.input(|i| i.viewport().maximized.unwrap_or(false));
        ui.ctx().send_viewport_cmd(eframe::egui::ViewportCommand::Maximized(!zoomed));
    }
}

fn draw_panel(ui: &mut Ui, panel: &mut Panel, sh: &mut Shared, rect: Rect) {
    let p = sh.palette;
    let is_active = sh.active_panel == panel.id;
    if ui.input(|i| i.pointer.any_pressed()) && ui.rect_contains_pointer(rect) && sh.modal.is_none() {
        sh.active_panel = panel.id;
    }

    let tabs_rect = Rect::from_min_size(rect.min, vec2(rect.width(), bars::tab_bar_h(&p)));
    let nav_rect = Rect::from_min_size(tabs_rect.left_bottom(), vec2(rect.width(), bars::nav_bar_h(&p)));
    let body = Rect::from_min_max(nav_rect.left_bottom(), rect.max);
    let (list_rect, inspector_rect) = split_for_inspector(ui, panel, sh, body);
    bars::tab_strip(ui, panel, sh, tabs_rect);
    bars::nav_bar(ui, panel, sh, nav_rect);
    let mut list_ui = ui.new_child(UiBuilder::new().max_rect(list_rect).id_salt(("pane", panel.pane().uid)).layout(Layout::top_down(eframe::egui::Align::LEFT)));
    list_ui.set_clip_rect(list_rect.intersect(ui.clip_rect()));
    // A folder eases in when you arrive, rather than snapping into place.
    let fade_time = crate::motion::arrive();
    if fade_time > 0.0 {
        let arrived = panel.pane().shown_at.elapsed().as_secs_f32() / fade_time;
        if arrived < 1.0 {
            list_ui.set_opacity(crate::theme::ease(arrived).min(1.0));
            ui.ctx().request_repaint();
        }
    }
    files::draw_pane(&mut list_ui, panel.pane_mut(), sh, is_active);

    if let Some(area) = inspector_rect {
        let mut inspector_ui = ui.new_child(UiBuilder::new().max_rect(area).id_salt(("inspector", panel.id)).layout(Layout::top_down(eframe::egui::Align::LEFT)));
        inspector_ui.set_clip_rect(area.intersect(ui.clip_rect()));
        inspector::draw(&mut inspector_ui, panel, sh, area);
    }

    // With several panels, the one in use stands out.
    if !is_active && sh.panel_rects.len() > 1 && sh.settings.inactive_opacity < 100.0 {
        let veil = p.list.gamma_multiply(1.0 - sh.settings.inactive_opacity / 100.0);
        ui.painter().rect_filled(list_rect, 0.0, veil);
    }
    if is_active && sh.panel_rects.len() > 1 {
        let line = Rect::from_min_size(rect.min, vec2(rect.width(), 2.0));
        ui.painter().rect_filled(line, 0.0, p.accent);
    }
}

/// Divides the panel's body between the list and the inspector, which can be dragged to resize.
fn split_for_inspector(ui: &mut Ui, panel: &mut Panel, sh: &Shared, body: Rect) -> (Rect, Option<Rect>) {
    // It slides in and out rather than appearing all at once.
    // Where things aren't to move, it's simply open or shut.
    let opened = if crate::motion::moves() {
        ui.ctx().animate_bool_with_time(gid(("inspector-open", panel.id)), panel.inspector.open, crate::motion::slide())
    } else if panel.inspector.open {
        1.0
    } else {
        0.0
    };
    if opened <= 0.0 {
        return (body, None);
    }
    let side = panel.inspector.side.unwrap_or(sh.settings.inspector_side);
    let to_right = match side {
        InspectorSide::Right => true,
        InspectorSide::Below => false,
        InspectorSide::Auto => body.width() > body.height() * 1.15,
    };
    let limit = if to_right { body.width() } else { body.height() };
    let size = panel.inspector.size.clamp(120.0, (limit - 120.0).max(120.0)) * crate::theme::ease(opened);
    let (list, inspector, bar) = if to_right {
        let edge = body.right() - size;
        (
            Rect::from_min_max(body.min, pos2(edge, body.bottom())),
            Rect::from_min_max(pos2(edge, body.top()), body.max),
            Rect::from_min_max(pos2(edge - SPLITTER / 2.0, body.top()), pos2(edge + SPLITTER / 2.0, body.bottom())),
        )
    } else {
        let edge = body.bottom() - size;
        (
            Rect::from_min_max(body.min, pos2(body.right(), edge)),
            Rect::from_min_max(pos2(body.left(), edge), body.max),
            Rect::from_min_max(pos2(body.left(), edge - SPLITTER / 2.0), pos2(body.right(), edge + SPLITTER / 2.0)),
        )
    };
    let handle = ui.interact(bar, gid(("inspector-edge", panel.id)), Sense::drag());
    if handle.hovered() || handle.dragged() {
        ui.ctx().set_cursor_icon(if to_right { CursorIcon::ResizeHorizontal } else { CursorIcon::ResizeVertical });
    }
    if handle.dragged() {
        panel.inspector.size -= if to_right { handle.drag_delta().x } else { handle.drag_delta().y };
    }
    (list, Some(inspector))
}

// ------------------------------------------------------------------------------------------------
// Small building blocks shared by every part

pub(crate) fn icon_button(ui: &mut Ui, p: &Palette, icon: Icon, tip: &str, enabled: bool, active: bool) -> Response {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(vec2(28.0, 28.0), sense);
    let lit = ui.ctx().animate_bool(response.id.with("lit"), enabled && response.hovered());
    if active {
        ui.painter().rect_filled(rect, p.radius, p.selected);
    } else if lit > 0.0 {
        ui.painter().rect_filled(rect, p.radius, p.hover.gamma_multiply(lit));
    }
    let color = if !enabled {
        p.faint
    } else if active {
        p.accent
    } else if response.hovered() {
        p.text
    } else {
        p.dim
    };
    draw_icon(ui.painter(), Rect::from_center_size(rect.center(), vec2(16.0, 16.0)), icon, color);
    response.on_hover_text(tip)
}

pub(crate) fn small_icon_button(ui: &mut Ui, p: &Palette, icon: Icon, tip: &str, active: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(24.0, 22.0), Sense::click());
    let lit = ui.ctx().animate_bool(response.id.with("lit"), response.hovered());
    if lit > 0.0 {
        ui.painter().rect_filled(rect, p.radius, p.hover.gamma_multiply(lit));
    }
    let color = if active { p.accent } else { p.dim };
    draw_icon(ui.painter(), Rect::from_center_size(rect.center(), vec2(14.0, 14.0)), icon, color);
    response.on_hover_text(tip)
}

pub(crate) fn tip_for(sh: &Shared, label: &str, action: Action) -> String {
    let keys = sh.keymap.labels_for(action);
    if keys.is_empty() {
        label.to_owned()
    } else {
        format!("{label}  ({})", keys.join(" or "))
    }
}

pub(crate) fn text_galley(ui: &Ui, text: &str, size: f32, color: Color32, width: f32) -> Arc<Galley> {
    let mut job = LayoutJob::single_section(
        text.to_owned(),
        TextFormat { font_id: FontId::proportional(size), color, ..Default::default() },
    );
    job.wrap = TextWrapping::truncate_at_width(width.max(1.0));
    ui.painter().layout_job(job)
}

/// A heading for a section or a column. In the Ledger style it's small capitals in the
/// fixed-width font; otherwise plain text at `size`.
pub(crate) fn label_galley(ui: &Ui, p: &Palette, text: &str, size: f32, color: Color32, width: f32) -> Arc<Galley> {
    if !p.ledger {
        return text_galley(ui, text, size, color, width);
    }
    let format = TextFormat { font_id: FontId::monospace(10.5), color, extra_letter_spacing: 0.6, ..Default::default() };
    let mut job = LayoutJob::single_section(text.to_uppercase(), format);
    job.wrap = TextWrapping::truncate_at_width(width.max(1.0));
    ui.painter().layout_job(job)
}

/// How full something is. In the Ledger style a row of thin cells, otherwise a solid bar.
pub(crate) fn meter(ui: &Ui, bar: Rect, fraction: f32, p: &Palette, radius: f32) {
    let fraction = fraction.clamp(0.0, 1.0);
    let color = if fraction > 0.9 { p.danger } else { p.accent };
    meter_in(ui, bar, fraction, color, p, radius);
}

/// As `meter`, in a colour chosen by the caller: a bar that's still filling says how full the
/// thing is, not how far the bar has got.
pub(crate) fn meter_in(ui: &Ui, bar: Rect, fraction: f32, color: Color32, p: &Palette, radius: f32) {
    let fraction = fraction.clamp(0.0, 1.0);
    if !p.ledger {
        let radius = if p.flat { 0.0 } else { radius };
        ui.painter().rect_filled(bar, radius, p.border);
        ui.painter().rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * fraction, bar.height())), radius, color);
        return;
    }
    const CELL: f32 = 3.0;
    const GAP: f32 = 2.0;
    let cells = ((bar.width() + GAP) / (CELL + GAP)).floor().max(1.0) as usize;
    // Anything that takes up room at all shows at least one cell.
    let filled = if fraction > 0.0 { ((cells as f32 * fraction).round() as usize).max(1) } else { 0 };
    for cell in 0..cells {
        let left = bar.left() + cell as f32 * (CELL + GAP);
        let rect = Rect::from_min_size(pos2(left, bar.top()), vec2(CELL, bar.height()));
        ui.painter().rect_filled(rect, 1.0, if cell < filled { color } else { p.border });
    }
}

pub(crate) fn paint_centered_y(ui: &Ui, rect: Rect, x: f32, galley: Arc<Galley>) {
    let y = rect.center().y - galley.size().y / 2.0;
    ui.painter().galley(pos2(x, y), galley, Color32::PLACEHOLDER);
}

pub(crate) fn paint_right_y(ui: &Ui, rect: Rect, right: f32, galley: Arc<Galley>) {
    let y = rect.center().y - galley.size().y / 2.0;
    ui.painter().galley(pos2(right - galley.size().x, y), galley, Color32::PLACEHOLDER);
}

pub(crate) fn divider(ui: &Ui, from: Pos2, to: Pos2, p: &Palette) {
    ui.painter().line_segment([from, to], Stroke::new(1.0, p.border));
}

/// A menu line that runs a command, showing its current key.
/// A right-click, or Control and click on a Mac.
pub(crate) fn menu_click(ui: &Ui, response: &Response) -> bool {
    response.secondary_clicked() || (cfg!(target_os = "macos") && response.clicked() && ui.input(|i| i.modifiers.ctrl))
}

pub(crate) fn menu_item(ui: &mut Ui, sh: &mut Shared, label: &str, action: Action) {
    let button = Button::new(label).shortcut_text(sh.keymap.label_for(action));
    if ui.add(button).clicked() {
        sh.pending.push(action);
    }
}

pub(crate) fn check_item(ui: &mut Ui, sh: &mut Shared, label: &str, action: Action, on: bool) {
    let button = Button::new(label).selected(on).shortcut_text(sh.keymap.label_for(action));
    if ui.add(button).clicked() {
        sh.pending.push(action);
    }
}

/// Ctrl (Cmd on a Mac) copies; Alt makes a shortcut (on a Mac, Option copies and Cmd+Option links).
pub(crate) fn drop_how(ui: &Ui) -> DropHow {
    ui.input(|i| {
        let m = i.modifiers;
        if cfg!(target_os = "macos") {
            if m.command && m.alt {
                DropHow::Link
            } else if m.alt {
                DropHow::Copy
            } else {
                DropHow::Move
            }
        } else if m.alt {
            DropHow::Link
        } else if m.command {
            DropHow::Copy
        } else {
            DropHow::Move
        }
    })
}

/// Highlights a spot when files are dragged over it, and accepts them when released.
pub(crate) fn drop_target(ui: &Ui, response: &Response, dest: &Path, sh: &mut Shared, rect: Rect) {
    if response.dnd_hover_payload::<DragPaths>().is_some() {
        ui.painter().rect_stroke(rect, sh.palette.radius, Stroke::new(1.5, sh.palette.accent), StrokeKind::Inside);
    }
    if let Some(payload) = response.dnd_release_payload::<DragPaths>() {
        sh.requests.push(Request::Drop { paths: payload.0.clone(), dest: dest.to_path_buf(), how: drop_how(ui) });
    }
}
