//! The tab strip and navigation bar of each panel, and the status bar.

use std::path::{Component, Path, PathBuf};
use std::sync::atomic::Ordering;

use eframe::egui::{
    self, pos2, vec2, Align, Color32, CornerRadius, Frame, Key, Layout, Modifiers, Popup, Rect, RichText, Sense, Stroke,
    StrokeKind, TextEdit, Ui, UiBuilder,
};

use super::{check_item, drop_target, gid, icon_button, menu_item, paint_centered_y, small_icon_button, text_galley, tip_for};
use crate::app::{Action, Modal, Panel, Request, Shared};
use crate::fsextra;
use crate::fsops::{self, FolderOrder, SortKey};
use crate::pane::SearchScope;
use crate::settings;
use crate::theme::{draw_file, draw_folder, draw_icon, Icon};
use crate::view::{GroupKey, ViewMode};

pub const TAB_BAR_H: f32 = 32.0;
pub const NAV_BAR_H: f32 = 40.0;
const NARROW_NAV: f32 = 400.0;

/// How tall the strip of tabs is. Carbon's fills its height with square tabs.
pub fn tab_bar_h(p: &crate::theme::Palette) -> f32 {
    if p.flat { 34.0 } else { TAB_BAR_H }
}

/// How tall the bar of buttons and the path is.
pub fn nav_bar_h(p: &crate::theme::Palette) -> f32 {
    if p.flat { 36.0 } else { NAV_BAR_H }
}
/// How far one click of a mouse wheel counts for on a device that reports points, such as a trackpad.
const WHEEL_NOTCH: f32 = 40.0;

#[derive(Clone, Copy)]
struct TabDrag {
    panel: u64,
    index: usize,
}

/// Beside the window's buttons: how narrow tabs may get, and the bare strip always left for
/// moving the window.
const NARROWEST_TAB: f32 = 30.0;
/// The room the button that brings the sidebar back takes at the start of the tabs.
const REOPEN_W: f32 = 30.0;
const DRAG_ROOM: f32 = 36.0;

/// The room above and below a tab in the Ledger style.
const LEDGER_TAB_GAP: f32 = 5.0;

pub fn tab_strip(ui: &mut Ui, panel: &mut Panel, sh: &mut Shared, full: Rect) {
    let p = sh.palette;
    ui.painter().rect_filled(full, 0.0, p.frosted(p.side, true));
    if p.flat {
        ui.painter().hline(full.x_range(), full.bottom() - 0.5, Stroke::new(1.0, p.border));
    }
    let count = panel.tabs.len();
    let room = full.width() - 44.0;
    let top = if p.flat { full.top() } else { full.top() + 4.0 };

    let mac = crate::theme::mac_window();
    // With no sidebar to hold them, the Mac's window buttons sit at the start of the tabs.
    let gap = if mac && !sh.show_sidebar && full.left() < 1.0 && full.top() < 1.0 { crate::theme::MAC_BUTTONS_W / ui.ctx().zoom_factor() } else { 0.0 };
    // Where the window has no title bar from the system, the tabs that reach its top right
    // corner end with its buttons.
    // With the sidebar hidden, the tabs in the window's top left corner start with the button
    // that brings it back, where the one that hid it was.
    let reopen = if !sh.show_sidebar && full.left() <= 12.0 && full.top() <= 12.0 { REOPEN_W } else { 0.0 };
    let own_bar = crate::theme::own_title_bar();
    let buttons = if own_bar && super::chrome::at_top_right(ui, full) { super::chrome::buttons_width() } else { 0.0 };
    // Beside the buttons the tabs narrow as far as they must to stay clear of them, and leave a
    // bare stretch to move the window by.
    let room = room - gap - reopen - buttons - if buttons > 0.0 { DRAG_ROOM } else { 0.0 };
    let narrowest = if buttons > 0.0 { NARROWEST_TAB } else { 70.0 };
    let tab_w = (room / count as f32).min(200.0).max(narrowest);
    let start = full.left() + if p.flat { 0.0 } else { 6.0 } + gap + reopen;
    let (lefts, widths, tabs_end) = tab_places(ui, panel, start, tab_w);
    // The bare part of the strip moves the window wherever it stands in for the title bar.
    let moves_window = mac || own_bar;
    let strip = ui.interact(full, gid(("tab-strip", panel.id)), if moves_window { Sense::click_and_drag() } else { Sense::click() });
    super::window_drag_area(ui, &strip);
    if strip.double_clicked() && !moves_window {
        sh.active_panel = panel.id;
        sh.pending.push(Action::NewTab);
    }
    if reopen > 0.0 {
        let spot = Rect::from_center_size(pos2(start - reopen / 2.0, full.center().y), vec2(24.0, 22.0));
        let tip = tip_for(sh, "Show the sidebar", Action::ToggleSidebar);
        let button = ui.interact(spot, gid("reopen-sidebar"), Sense::click()).on_hover_text(tip);
        let lit = ui.ctx().animate_bool(button.id.with("lit"), button.hovered());
        if lit > 0.0 {
            ui.painter().rect_filled(spot, p.radius, p.hover.gamma_multiply(lit));
        }
        draw_icon(ui.painter(), Rect::from_center_size(spot.center(), vec2(15.0, 15.0)), Icon::Preview, if button.hovered() { p.text } else { p.dim });
        if button.clicked() {
            sh.pending.push(Action::ToggleSidebar);
        }
    }
    if let Some(payload) = strip.dnd_release_payload::<TabDrag>() {
        sh.requests.push(Request::MoveTab(payload.panel, payload.index, panel.id));
    }
    if strip.dnd_hover_payload::<TabDrag>().is_some() {
        ui.painter().rect_stroke(full, 0.0, Stroke::new(1.5, p.accent), StrokeKind::Inside);
    }

    for index in 0..count {
        // In Ledger a tab is a card with the same room above and below, so what's in it sits in
        // the middle of the strip. The panel's edge takes a little off the top, hence the half.
        let (tab_top, tab_bottom) = if p.ledger { (full.top() + LEDGER_TAB_GAP + 0.5, full.bottom() - LEDGER_TAB_GAP + 0.5) } else { (top, full.bottom()) };
        let rect = Rect::from_min_max(pos2(lefts[index], tab_top), pos2(lefts[index] + widths[index], tab_bottom));
        let response = ui.interact(rect, gid(("tab", panel.id, index)), Sense::click_and_drag());
        response.dnd_set_drag_payload(TabDrag { panel: panel.id, index });
        let active = index == panel.active;
        // Tabs ease between their colours rather than snapping.
        let lit = ui.ctx().animate_bool(response.id.with("lit"), active || response.hovered());
        // Over the blur, tabs tint what's under them rather than covering it.
        let base = if p.frost { Color32::TRANSPARENT } else { p.side };
        let corner = p.radius as u8 + 1;
        if p.ledger {
            // The strip and the bar below share a colour here, so the tab in use is a raised card
            // with an edge, not a tab joined to the bar.
            let pill = rect.shrink2(vec2(1.0, 0.0));
            // On the dark side a card is barely lighter than the strip, so the selection grey is used.
            let fill = base.lerp_to_gamma(if !active { p.hover } else if p.dark { p.selected } else { p.card }, lit);
            ui.painter().rect_filled(pill, p.radius, fill);
            if active {
                ui.painter().rect_stroke(pill, p.radius, Stroke::new(1.0, p.border), StrokeKind::Inside);
            }
        } else if p.flat {
            // Square tabs the height of the strip, parted by hairlines. The one in use takes the
            // list's colour and a line of the accent along its top.
            let fill = if active { p.list } else { base.lerp_to_gamma(p.hover, lit) };
            ui.painter().rect_filled(rect, 0.0, fill);
            ui.painter().vline(rect.right() - 0.5, rect.y_range(), Stroke::new(1.0, p.border));
            if active {
                ui.painter().rect_filled(Rect::from_min_size(rect.min, vec2(rect.width() - 1.0, 2.0)), 0.0, p.accent);
            } else {
                ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, p.border));
            }
        } else {
            let fill = base.lerp_to_gamma(if active { p.frosted(p.bar, false) } else { p.hover }, lit);
            ui.painter().rect_filled(rect.shrink2(vec2(1.0, 0.0)), CornerRadius { nw: corner, ne: corner, sw: 0, se: 0 }, fill);
        }

        // A tab that's still growing in has no room yet for what goes in it.
        if widths[index] < tab_w * 0.6 {
            continue;
        }
        let label = panel.tabs[index].title();
        let color = if active { p.text } else { p.dim };
        let icon = Rect::from_center_size(pos2(rect.left() + 15.0, rect.center().y), vec2(13.0, 13.0));
        if panel.tabs[index].collection.is_some() {
            draw_icon(ui.painter(), icon, Icon::Layers, p.accent);
        } else if panel.tabs[index].is_virtual() {
            let which = if crate::github::is_github(&panel.tabs[index].dir) {
                Icon::Repo
            } else if crate::remote::is_remote(&panel.tabs[index].dir) {
                Icon::Network
            } else if fsextra::is_trash(&panel.tabs[index].dir) {
                Icon::Trash
            } else {
                Icon::Computer
            };
            draw_icon(ui.painter(), icon, which, p.dim);
        } else {
            draw_folder(ui.painter(), icon, p.folder);
        }
        let galley = text_galley(ui, &label, 12.5, color, rect.width() - 48.0);
        paint_centered_y(ui, rect, rect.left() + 26.0, galley);

        let pinned = panel.tabs[index].pinned;
        if pinned {
            // A pinned tab shows its pin where the close button would be.
            let pin = Rect::from_center_size(pos2(rect.right() - 13.0, rect.center().y), vec2(12.0, 12.0));
            draw_icon(ui.painter(), pin, Icon::Pin, if active { p.accent } else { p.dim });
        } else if active || ui.rect_contains_pointer(rect) {
            let close_rect = Rect::from_center_size(pos2(rect.right() - 13.0, rect.center().y), vec2(16.0, 16.0));
            let close_tip = tip_for(sh, "Close tab", Action::CloseTab);
            let close = ui.interact(close_rect, gid(("tab-close", panel.id, index)), Sense::click()).on_hover_text(close_tip);
            if close.hovered() {
                ui.painter().rect_filled(close_rect, p.radius, p.border);
            }
            draw_icon(ui.painter(), close_rect.shrink(3.5), Icon::Close, p.dim);
            if close.clicked() {
                sh.requests.push(Request::CloseTab(panel.id, index));
            }
        }
        if response.clicked() {
            sh.requests.push(Request::ActivateTab(panel.id, index));
        }
        if response.middle_clicked() {
            sh.requests.push(Request::CloseTab(panel.id, index));
        }
        let panel_id = panel.id;
        let tab_tip = if panel.tabs[index].is_virtual() { panel.tabs[index].title() } else { panel.tabs[index].dir.to_string_lossy().into_owned() };
        let tab_tip = if pinned { format!("{tab_tip}\nPinned: it stays first and isn't closed with other tabs") } else { tab_tip };
        let response = response.on_hover_text(tab_tip);
        response.context_menu(|ui| tab_menu(ui, sh, panel_id, index, pinned));
    }

    let plus_y = if p.ledger { full.center().y + 0.5 } else { (top + full.bottom()) / 2.0 };
    let plus = Rect::from_center_size(pos2(tabs_end + 16.0, plus_y), vec2(22.0, 22.0));
    let plus_tip = tip_for(sh, "New tab", Action::NewTab);
    let plus_response = ui.interact(plus, gid(("tab-new", panel.id)), Sense::click()).on_hover_text(plus_tip);
    if plus_response.hovered() {
        ui.painter().rect_filled(plus, p.radius, p.hover);
    }
    draw_icon(ui.painter(), plus.shrink(5.0), Icon::Plus, p.dim);
    if plus_response.clicked() {
        sh.active_panel = panel.id;
        sh.pending.push(Action::NewTab);
    }
    if buttons > 0.0 {
        super::chrome::window_buttons(ui.ctx(), &p, full);
    }
}

/// Where each tab starts and how wide it is, and where the row of them ends. `grown` is how far
/// each has grown in (0 to 1); `gaps` are tabs just closed, as the place they were at and how
/// many points of the room they took are still closing up.
fn lay_out_tabs(start: f32, tab_w: f32, grown: &[f32], gaps: &[(usize, f32)]) -> (Vec<f32>, Vec<f32>, f32) {
    let gap_before = |place: usize| gaps.iter().filter(|(at, _)| *at == place).map(|(_, left)| left.max(0.0)).sum::<f32>();
    let mut x = start;
    let (mut lefts, mut widths) = (Vec::with_capacity(grown.len()), Vec::with_capacity(grown.len()));
    for (index, part) in grown.iter().enumerate() {
        x += gap_before(index);
        let width = tab_w * part.clamp(0.0, 1.0);
        lefts.push(x);
        widths.push(width);
        x += width;
    }
    // Tabs closed from the end, and any whose place is past the end by now.
    x += gaps.iter().filter(|(at, _)| *at >= grown.len()).map(|(_, left)| left.max(0.0)).sum::<f32>();
    (lefts, widths, x)
}

/// A tab that was here a moment ago: where it was, which it was, and how wide. Closing most
/// of a crowded row leaves the rest much wider, and the room that closes up is the old tab's.
#[derive(Clone)]
struct ClosedTab {
    place: usize,
    uid: u64,
    width: f32,
}

/// Lays the tabs out, growing new ones in and closing up the room that closed ones leave, so
/// the rest slide over rather than jump. With motion off or reduced, tabs are simply in place.
fn tab_places(ui: &Ui, panel: &Panel, start: f32, tab_w: f32) -> (Vec<f32>, Vec<f32>, f32) {
    let ctx = ui.ctx().clone();
    let memory = gid(("tab-places", panel.id));
    let now: Vec<u64> = panel.tabs.iter().map(|tab| tab.uid).collect();
    // The tabs there when the window opens are just there; only later ones grow in.
    let before: Option<Vec<u64>> = ctx.data(|data| data.get_temp(memory));
    let grown: Vec<f32> = now
        .iter()
        .map(|uid| {
            let id = gid(("tab-grown", panel.id, *uid));
            if before.is_some() { crate::motion::grow(&ctx, id, 0.0, 1.0) } else { crate::motion::toward(&ctx, id, 1.0) }
        })
        .collect();
    let mut closed: Vec<ClosedTab> = ctx.data(|data| data.get_temp(memory.with("closed"))).unwrap_or_default();
    let was_wide: f32 = ctx.data(|data| data.get_temp(memory.with("width"))).unwrap_or(tab_w);
    if crate::motion::moves() {
        for (place, uid) in before.iter().flatten().enumerate() {
            if !now.contains(uid) && !closed.iter().any(|tab| tab.uid == *uid) {
                // Its place among the tabs still here.
                let place = before.iter().flatten().take(place).filter(|other| now.contains(other)).count();
                closed.push(ClosedTab { place, uid: *uid, width: was_wide });
            }
        }
    } else {
        closed.clear();
    }
    let mut gaps = Vec::new();
    closed.retain(|tab| {
        let left = crate::motion::grow(&ctx, gid(("tab-closing", panel.id, tab.uid)), 1.0, 0.0);
        gaps.push((tab.place, left.clamp(0.0, 1.0) * tab.width));
        left > 0.001
    });
    ctx.data_mut(|data| {
        data.insert_temp(memory, now);
        data.insert_temp(memory.with("closed"), closed);
        data.insert_temp(memory.with("width"), tab_w);
    });
    lay_out_tabs(start, tab_w, &grown, &gaps)
}

fn tab_menu(ui: &mut Ui, sh: &mut Shared, panel: u64, index: usize, pinned: bool) {
    let pin = egui::Button::new(if pinned { "Unpin tab" } else { "Pin tab" }).shortcut_text(sh.keymap.label_for(Action::TogglePinTab));
    if ui.add(pin).clicked() {
        sh.requests.push(Request::TabAction(panel, index, Action::TogglePinTab));
    }
    ui.separator();
    let items: &[(&str, Action)] = &[
        ("Duplicate tab", Action::DuplicateTab),
        ("Duplicate to a new window", Action::TabToWindow),
        ("Move tab left", Action::TabLeft),
        ("Move tab right", Action::TabRight),
        ("Close tab", Action::CloseTab),
        ("Close other tabs", Action::CloseOtherTabs),
        ("Close tabs to the left", Action::CloseLeftTabs),
        ("Close tabs to the right", Action::CloseRightTabs),
        ("Close panel and all its tabs", Action::CloseAllTabs),
        ("Reopen closed tab", Action::ReopenTab),
        ("Search tabs", Action::SearchTabs),
    ];
    for (label, action) in items {
        let button = egui::Button::new(*label).shortcut_text(sh.keymap.label_for(*action));
        if ui.add(button).clicked() {
            sh.requests.push(Request::TabAction(panel, index, *action));
        }
    }
}

pub fn nav_bar(ui: &mut Ui, panel: &mut Panel, sh: &mut Shared, full: Rect) {
    let p = sh.palette;
    // In the Ledger style this bar belongs to the list under it, below the grey strip of tabs.
    ui.painter().rect_filled(full, 0.0, if p.ledger || p.flat { p.list } else { p.frosted(p.bar, false) });
    if p.flat {
        ui.painter().hline(full.x_range(), full.bottom() - 0.5, Stroke::new(1.0, p.border));
    }
    let inner = full.shrink2(vec2(6.0, if p.flat { 4.0 } else { 6.0 }));
    let mut bar = ui.new_child(UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center)));
    bar.spacing_mut().item_spacing = vec2(1.0, 0.0);
    let is_active = sh.active_panel == panel.id;

    let (can_back, can_forward, can_up) = {
        let pane = panel.pane();
        (!pane.back.is_empty(), !pane.forward.is_empty(), pane.can_go_up())
    };
    let buttons = [
        (Icon::Back, "Back", Action::Back, can_back),
        (Icon::Forward, "Forward", Action::Forward, can_forward),
        (Icon::Up, "Parent folder", Action::Up, can_up),
        (Icon::Reload, "Refresh", Action::Reload, true),
    ];
    let wide = full.width() > 760.0;
    let very_wide = full.width() > 980.0;
    for (icon, tip, action, enabled) in buttons {
        if !wide && action == Action::Forward {
            continue;
        }
        if icon_button(&mut bar, &p, icon, &tip_for(sh, tip, action), enabled, false).clicked() {
            sh.active_panel = panel.id;
            sh.pending.push(action);
        }
    }
    let bookmarked = sh.bookmarks.contains(&panel.pane().dir);
    let label = if bookmarked { "Remove this folder's bookmark" } else { "Bookmark this folder" };
    let tip = tip_for(sh, label, Action::ToggleBookmark);
    if icon_button(&mut bar, &p, Icon::Star, &tip, !panel.pane().is_virtual(), bookmarked).clicked() {
        sh.active_panel = panel.id;
        sh.pending.push(Action::ToggleBookmark);
    }
    // Inside a GitHub repository: which branch, and a way to change it.
    if let Some((_, _, branch)) = crate::github::repo_of(&panel.pane().dir) {
        let label = format!("Branch: {}", branch.as_deref().unwrap_or("default"));
        let tip = tip_for(sh, "Choose another branch", Action::GitHubBranch);
        if bar.add(egui::Button::new(RichText::new(label).size(12.0)).frame(false)).on_hover_text(tip).clicked() {
            sh.active_panel = panel.id;
            sh.pending.push(Action::GitHubBranch);
        }
    }
    bar.add_space(4.0);

    // Right-hand controls are placed first so the path bar can take whatever is left.
    bar.with_layout(Layout::right_to_left(Align::Center), |bar| {
        bar.spacing_mut().item_spacing = vec2(1.0, 0.0);
        let menu_tip = tip_for(sh, "Menu, and all commands", Action::Commands);
        let menu = icon_button(bar, &p, Icon::Menu, &menu_tip, true, false);
        Popup::menu(&menu).show(|ui| main_menu(ui, sh));

        let inspecting = panel.inspector.open;
        let tip = tip_for(sh, "Inspector", Action::ToggleInspector);
        if icon_button(bar, &p, Icon::Preview, &tip, true, inspecting).clicked() {
            sh.active_panel = panel.id;
            sh.pending.push(Action::ToggleInspector);
        }
        let view_icon = match panel.pane().view_settings.mode {
            ViewMode::Details => Icon::List,
            ViewMode::Tree => Icon::Tree,
            ViewMode::List => Icon::Sort,
            _ => Icon::Grid,
        };
        let view_button = icon_button(bar, &p, view_icon, "View, sorting and groups", true, false);
        if view_button.clicked() {
            sh.active_panel = panel.id;
        }
        Popup::menu(&view_button).show(|ui| view_menu(ui, panel, sh));

        if wide {
            let tip = tip_for(sh, "Split right", Action::SplitRight);
            if icon_button(bar, &p, Icon::Split, &tip, true, false).clicked() {
                sh.active_panel = panel.id;
                sh.pending.push(Action::SplitRight);
            }
        }
        if very_wide {
            let tip = tip_for(sh, "Split below", Action::SplitBottom);
            if icon_button(bar, &p, Icon::SplitDown, &tip, true, false).clicked() {
                sh.active_panel = panel.id;
                sh.pending.push(Action::SplitBottom);
            }
        }
        // This stays until the window is very narrow, unlike the splits.
        if full.width() > NARROW_NAV {
            view_state_button(bar, panel, sh);
        }
        bar.add_space(3.0);
        if wide {
            let types_on = !panel.pane().hidden_types.is_empty();
            let tip = tip_for(sh, "Show or hide file types", Action::TypesPopup);
            if icon_button(bar, &p, Icon::Funnel, &tip, true, types_on).clicked() {
                sh.active_panel = panel.id;
                sh.pending.push(Action::TypesPopup);
            }
            let pane = panel.pane();
            let deep = pane.deep;
            // Says how much is listed, as the original's button does, and shows a tree once it's everything.
            let listed = if pane.indexed && deep {
                "The search index is being searched."
            } else if pane.everywhere {
                "Whole drives are being searched."
            } else if deep {
                "Everything in this folder and its subfolders is listed."
            } else if pane.view_settings.mode == ViewMode::Tree && !pane.expanded.is_empty() {
                "This folder and the subfolders opened in the tree are listed."
            } else {
                "Only this folder is listed."
            };
            let tip = format!("{}\n{listed}", tip_for(sh, "Include all subfolders", Action::ToggleSubfolders));
            let icon = if deep { Icon::Tree } else { Icon::Layers };
            if icon_button(bar, &p, icon, &tip, !pane.is_virtual(), deep).clicked() {
                sh.active_panel = panel.id;
                sh.pending.push(Action::ToggleSubfolders);
            }
        }
        filter_box(bar, panel, sh);
        bar.add_space(4.0);
        let width = bar.available_width();
        bar.with_layout(Layout::left_to_right(Align::Center), |bar| {
            bar.set_width(width);
            path_bar(bar, panel, sh, is_active);
        });
    });
}

/// Shows whether this folder's view is saved, and offers to change that.
fn view_state_button(ui: &mut Ui, panel: &mut Panel, sh: &mut Shared) {
    let p = sh.palette;
    let dir = panel.pane().dir.clone();
    let state = settings::view_for(&sh.folder_views, &dir).map(|(saved, inherited)| (saved.view == panel.pane().view_settings, saved.subfolders, inherited));
    let using_default = panel.pane().use_default_view;
    let tip = match state {
        None => "No saved view for this folder. Click to save this view for it".to_owned(),
        Some(_) if using_default => "Using the default view. Click to use this folder's saved view".to_owned(),
        Some((true, false, _)) => "Using the view saved for this folder. Click to use the default view".to_owned(),
        Some((true, true, false)) => "Using the view saved for this folder and subfolders. Click to use the default view".to_owned(),
        Some((true, _, true)) => "Using a view from a parent folder. Click to use the default view".to_owned(),
        Some((false, _, _)) => "Changed since it was saved. Click to use the default view, or right-click to save again".to_owned(),
    };
    let hover = format!("{}\nRight-click for more", tip_for(sh, &tip, Action::ToggleFolderView));
    let button = icon_button(ui, &p, Icon::Save, &hover, !panel.pane().is_virtual(), state.is_some() && !using_default);
    if button.clicked() && !super::menu_click(ui, &button) {
        sh.active_panel = panel.id;
        sh.pending.push(Action::ToggleFolderView);
    }
    button.context_menu(|ui| {
        let own = sh.folder_views.get(&dir).map(|saved| saved.subfolders);
        ui.label(RichText::new(tip).color(p.dim).size(12.0));
        ui.separator();
        if ui.add(egui::Button::new("Don't save").selected(own.is_none())).clicked() {
            sh.requests.push(Request::ForgetViewForFolder);
        }
        if ui.add(egui::Button::new("This folder").selected(own == Some(false))).clicked() {
            sh.requests.push(Request::SaveViewFor(false));
        }
        if ui.add(egui::Button::new("This folder and subfolders").selected(own == Some(true))).clicked() {
            sh.requests.push(Request::SaveViewFor(true));
        }
        ui.separator();
        menu_item(ui, sh, "Restore the saved view", Action::RestoreView);
        menu_item(ui, sh, "Switch to the other view", Action::ToggleFolderView);
        menu_item(ui, sh, "Make this view the default", Action::SetDefaultView);
    });
}

fn view_menu(ui: &mut Ui, panel: &mut Panel, sh: &mut Shared) {
    let view = panel.pane().view_settings.clone();
    ui.set_min_width(220.0);
    for (mode, action) in [
        (ViewMode::Details, Action::ViewDetails),
        (ViewMode::Tree, Action::ViewTree),
        (ViewMode::List, Action::ViewList),
        (ViewMode::Medium, Action::ViewMedium),
        (ViewMode::Large, Action::ViewLarge),
        (ViewMode::Huge, Action::ViewHuge),
    ] {
        check_item(ui, sh, mode.label(), action, view.mode == mode);
    }
    ui.separator();
    ui.menu_button("Sort by", |ui| {
        let sorts = [
            ("Name", SortKey::Name, Action::SortName),
            ("Date modified", SortKey::Modified, Action::SortModified),
            ("Date created", SortKey::Created, Action::SortCreated),
            ("Date accessed", SortKey::Accessed, Action::SortAccessed),
            ("Type", SortKey::Kind, Action::SortType),
            ("Extension", SortKey::Extension, Action::SortExtension),
            ("Size", SortKey::Size, Action::SortSize),
            ("Number of items", SortKey::Items, Action::SortItems),
        ];
        for (label, key, action) in sorts {
            check_item(ui, sh, label, action, view.sort == key);
        }
        if fsextra::is_trash(&panel.pane().dir) {
            check_item(ui, sh, "Date deleted", Action::SortDeleted, view.sort == SortKey::Deleted);
            check_item(ui, sh, "Original location", Action::SortOriginal, view.sort == SortKey::Original);
        }
        if fsextra::is_computer(&panel.pane().dir) {
            check_item(ui, sh, "Free space", Action::SortFree, view.sort == SortKey::FreeSpace);
            check_item(ui, sh, "File system", Action::SortFileSystem, view.sort == SortKey::FileSystem);
            check_item(ui, sh, "How full", Action::SortPercent, view.sort == SortKey::PercentFull);
        }
        ui.separator();
        let order = view.folder_order;
        let label = match order {
            FolderOrder::First => "Folders first",
            FolderOrder::Last => "Files first",
            FolderOrder::Mixed => "Folders and files mixed",
        };
        menu_item(ui, sh, label, Action::CycleFolderOrder);
    });
    ui.menu_button("Group by", |ui| {
        let groups = [
            ("None", GroupKey::None, Action::GroupNone),
            ("Name", GroupKey::Name, Action::GroupName),
            ("Size", GroupKey::Size, Action::GroupSize),
            ("Date modified", GroupKey::Modified, Action::GroupModified),
            ("Date created", GroupKey::Created, Action::GroupCreated),
            ("Date accessed", GroupKey::Accessed, Action::GroupAccessed),
            ("Type", GroupKey::Kind, Action::GroupType),
            ("Number of items", GroupKey::Items, Action::GroupItems),
        ];
        for (label, key, action) in groups {
            check_item(ui, sh, label, action, view.group == key);
        }
        if fsextra::is_trash(&panel.pane().dir) {
            check_item(ui, sh, "Date deleted", Action::GroupDeleted, view.group == GroupKey::Deleted);
            check_item(ui, sh, "Original location", Action::GroupOriginal, view.group == GroupKey::Original);
        }
        if fsextra::is_computer(&panel.pane().dir) {
            check_item(ui, sh, "Free space", Action::GroupFree, view.group == GroupKey::FreeSpace);
            check_item(ui, sh, "File system", Action::GroupFileSystem, view.group == GroupKey::FileSystem);
            check_item(ui, sh, "How full", Action::GroupPercent, view.group == GroupKey::PercentFull);
        }
        ui.separator();
        menu_item(ui, sh, "Close all groups", Action::CollapseGroups);
        menu_item(ui, sh, "Open all groups", Action::ExpandGroups);
    });
    ui.separator();
    check_item(ui, sh, "Folders", Action::ToggleFolders, view.show_folders);
    check_item(ui, sh, "Files", Action::ToggleFiles, view.show_files);
    let settings = sh.settings.clone();
    check_item(ui, sh, "Hidden files", Action::ToggleHidden, settings.show_hidden);
    check_item(ui, sh, "System files", Action::ToggleSystem, settings.show_system);
    check_item(ui, sh, "File extensions", Action::ToggleExtension, settings.show_extension);
    ui.separator();
    menu_item(ui, sh, "Bigger icons", Action::ZoomIn);
    menu_item(ui, sh, "Smaller icons", Action::ZoomOut);
    let pinned = panel.pane().pin_filter;
    check_item(ui, sh, "Keep filter when changing folder", Action::TogglePinFilter, pinned);
}

pub(super) fn main_menu(ui: &mut Ui, sh: &mut Shared) {
    ui.set_min_width(240.0);
    menu_item(ui, sh, "All commands", Action::Commands);
    menu_item(ui, sh, "Quick commands", Action::QuickCommands);
    menu_item(ui, sh, "Go to a folder", Action::GoTo);
    menu_item(ui, sh, "Settings", Action::Options);
    menu_item(ui, sh, "Connect to a shared folder", Action::ConnectShare);
    menu_item(ui, sh, "Transfers", Action::ShowTransfers);
    menu_item(ui, sh, "Compare and sync with the next panel", Action::SyncPanels);
    menu_item(ui, sh, "Checksums", Action::Checksums);
    menu_item(ui, sh, "Find duplicates", Action::FindDuplicates);
    menu_item(ui, sh, "Organize files by rules", Action::Organize);
    menu_item(ui, sh, "What's using space", Action::DiskUsage);
    menu_item(ui, sh, "Search index", Action::IndexSettings);
    ui.separator();
    menu_item(ui, sh, "New folder", Action::NewFolder);
    menu_item(ui, sh, "New file", Action::NewFile);
    menu_item(ui, sh, "Include all subfolders", Action::ToggleSubfolders);
    menu_item(ui, sh, "Search whole drives", Action::SearchDrives);
    menu_item(ui, sh, "Search the index", Action::SearchIndex);
    menu_item(ui, sh, "Show or hide file types", Action::TypesPopup);
    ui.separator();
    menu_item(ui, sh, "Split right", Action::SplitRight);
    menu_item(ui, sh, "Split below", Action::SplitBottom);
    menu_item(ui, sh, "Make all panels equal", Action::EvenPanels);
    menu_item(ui, sh, "Save this workspace", Action::SaveLayout);
    menu_item(ui, sh, "Switch workspace", Action::LoadLayout);
    ui.separator();
    menu_item(ui, sh, "Bookmark this folder", Action::ToggleBookmark);
    menu_item(ui, sh, "Remember this view for this folder", Action::CycleFolderView);
    menu_item(ui, sh, "Open terminal here", Action::OpenTerminal);
    menu_item(ui, sh, "Show in system file manager", Action::Reveal);
    ui.separator();
    menu_item(ui, sh, "Show all drives", Action::OpenComputer);
    menu_item(ui, sh, "Show the trash", Action::OpenTrash);
}

fn filter_box(ui: &mut Ui, panel: &mut Panel, sh: &mut Shared) {
    let p = sh.palette;
    let ctx = ui.ctx().clone();
    let id = gid(("filter", panel.id));
    let panel_id = panel.id;
    if sh.focus_filter == Some(panel.id) {
        sh.focus_filter = None;
        ctx.memory_mut(|m| m.request_focus(id));
        // The cursor starts after what's already typed, ready for more.
        let end = panel.pane().filter.chars().count();
        let mut state = TextEdit::load_state(&ctx, id).unwrap_or_default();
        state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(end))));
        state.store(&ctx, id);
    }
    let pane = panel.pane_mut();
    let count = pane.view.len();
    let drives = pane.search_roots.len();
    let hint = match pane.search_scope() {
        SearchScope::Drives if drives == 0 => "Choose drives to search…".to_owned(),
        SearchScope::Drives => format!("Search {drives} drive{}…", if drives == 1 { "" } else { "s" }),
        SearchScope::Subfolders => "Search below here…".to_owned(),
        SearchScope::Index => "Search the index…  ext:pdf  size:>10mb".to_owned(),
        SearchScope::Folder => format!("Filter {count} items…"),
    };
    let size = vec2((ui.available_width() * 0.36).clamp(90.0, 230.0), 28.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let mut child = ui.new_child(UiBuilder::new().max_rect(rect).layout(Layout::left_to_right(Align::Center)));
    let active = pane.deep || !pane.filter.is_empty() || ctx.memory(|m| m.has_focus(id));
    let stroke = if active { p.accent } else { p.border };
    child.painter().rect(rect, p.radius, p.field, Stroke::new(1.0, stroke), StrokeKind::Inside);
    let icon = Rect::from_center_size(pos2(rect.left() + 14.0, rect.center().y), vec2(13.0, 13.0));
    draw_icon(child.painter(), icon, Icon::Search, p.dim);
    // Once searching has begun, a button at the end chooses where.
    let scope_popup = gid(("search-scope", panel_id));
    let scoped = active || Popup::is_id_open(&ctx, scope_popup);
    let edit_right = rect.right() - if scoped { 56.0 } else { 6.0 };
    let edit_rect = Rect::from_min_max(pos2(rect.left() + 25.0, rect.top() + 4.0), pos2(edit_right, rect.bottom() - 4.0));
    // The arrows move through the matches while the cursor stays in the box. They're taken before
    // the box sees them, or it would move its own cursor as well.
    if ctx.memory(|m| m.has_focus(id)) {
        let columns = pane.columns.max(1) as isize;
        let row = super::row_height(&sh.settings, pane.view_settings.mode, pane.view_settings.content_zoom);
        let page = ((pane.viewport_h / row) as isize - 1).max(1) * columns;
        let (down, up, page_down, page_up) = ctx.input_mut(|i| {
            (i.consume_key(Modifiers::NONE, Key::ArrowDown), i.consume_key(Modifiers::NONE, Key::ArrowUp), i.consume_key(Modifiers::NONE, Key::PageDown), i.consume_key(Modifiers::NONE, Key::PageUp))
        });
        let step = match (down, up, page_down, page_up) {
            (true, ..) => columns,
            (_, true, ..) => -columns,
            (_, _, true, _) => page,
            (_, _, _, true) => -page,
            _ => 0,
        };
        if step != 0 {
            pane.move_cursor(step, false);
        }
    }
    let response = child.put(
        edit_rect,
        TextEdit::singleline(&mut pane.filter).id(id).hint_text(hint).frame(Frame::NONE).desired_width(edit_rect.width()),
    );
    if response.changed() {
        pane.filter_changed(&ctx);
    }
    if response.gained_focus() && pane.filter_start.is_none() {
        pane.filter_start = Some(pane.filter.clone());
    }
    let filter_tip = format!(
        "{}\n{}\nEnter opens the highlighted match, Shift+Enter keeps the filter, Esc undoes the typing",
        tip_for(sh, "Filter this folder", Action::FocusFilter),
        tip_for(sh, "Search in subfolders", Action::ToggleSubfolders)
    );
    let response = response.on_hover_text(filter_tip);
    // These keys are used up here, or the list would act on them as well once the box lets go.
    if response.lost_focus() && ctx.input(|i| i.key_pressed(Key::Escape)) {
        sh.filter_keys_frame = Some(ctx.cumulative_frame_nr());
        pane.revert_filter(&ctx);
    }
    if response.lost_focus() && ctx.input(|i| i.key_pressed(Key::Enter)) {
        sh.filter_keys_frame = Some(ctx.cumulative_frame_nr());
        let shift = ctx.input(|i| i.modifiers.shift);
        pane.filter_start = None;
        if shift {
            pane.filter_kept = true;
        } else {
            sh.pending.push(Action::Open);
        }
    }
    if sh.active_panel == panel_id {
        sh.filter_box_focused = ctx.memory(|m| m.has_focus(id));
    }
    if scoped {
        search_scope_button(&mut child, rect, panel, sh, scope_popup);
        pin_filter_button(&mut child, rect, panel, sh);
    }

}

fn search_scope_button(ui: &mut Ui, field: Rect, panel: &mut Panel, sh: &mut Shared, popup: egui::Id) {
    let p = sh.palette;
    let spot = Rect::from_center_size(pos2(field.right() - 41.0, field.center().y), vec2(24.0, 22.0));
    let response = ui.interact(spot, popup.with("button"), Sense::click());
    let lit = ui.ctx().animate_bool(response.id.with("lit"), response.hovered() || Popup::is_id_open(ui.ctx(), popup));
    if lit > 0.0 {
        ui.painter().rect_filled(spot.shrink(1.0), p.radius, p.hover.gamma_multiply(lit));
    }
    let (icon, color, tip) = match panel.pane().search_scope() {
        SearchScope::Folder => (Icon::Funnel, p.dim, "Filtering this folder. Click to search subfolders or whole drives"),
        SearchScope::Subfolders => (Icon::Layers, p.accent, "Searching this folder and its subfolders. Click to change"),
        SearchScope::Drives => (Icon::Drive, p.accent, "Searching whole drives. Click to change, or to choose the drives"),
        SearchScope::Index => (Icon::Search, p.accent, "Searching the index. Click to change, or to choose the order"),
    };
    draw_icon(ui.painter(), Rect::from_center_size(spot.center(), vec2(13.0, 13.0)), icon, color);
    let response = response.on_hover_text(tip);
    Popup::menu(&response)
        .id(popup)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| search_scope_menu(ui, panel, sh));
}

/// Keeps the filter when changing folder, as the original's pin beside its filter does.
fn pin_filter_button(ui: &mut Ui, field: Rect, panel: &mut Panel, sh: &mut Shared) {
    let p = sh.palette;
    let spot = Rect::from_center_size(pos2(field.right() - 15.0, field.center().y), vec2(24.0, 22.0));
    let response = ui.interact(spot, gid(("pin-filter", panel.id)), Sense::click());
    let lit = ui.ctx().animate_bool(response.id.with("lit"), response.hovered());
    if lit > 0.0 {
        ui.painter().rect_filled(spot.shrink(1.0), p.radius, p.hover.gamma_multiply(lit));
    }
    let pinned = panel.pane().pin_filter;
    draw_icon(ui.painter(), Rect::from_center_size(spot.center(), vec2(13.0, 13.0)), Icon::Pin, if pinned { p.accent } else { p.dim });
    let label = if pinned { "The filter stays when you change folder. Click to clear it instead" } else { "The filter is cleared when you change folder. Click to keep it" };
    if response.on_hover_text(tip_for(sh, label, Action::TogglePinFilter)).clicked() {
        sh.active_panel = panel.id;
        sh.pending.push(Action::TogglePinFilter);
    }
}

fn search_scope_menu(ui: &mut Ui, panel: &mut Panel, sh: &mut Shared) {
    ui.set_min_width(260.0);
    let ctx = ui.ctx().clone();
    let faint = sh.palette.faint;
    let current = panel.pane().search_scope();
    let mut chosen = None;
    ui.label(RichText::new("Search in").size(11.5).color(faint));
    ui.add_enabled_ui(!panel.pane().is_virtual(), |ui| {
        for (scope, label, action) in [
            (SearchScope::Folder, "This folder only", Action::FocusFilter),
            (SearchScope::Subfolders, "This folder and subfolders", Action::ToggleSubfolders),
            (SearchScope::Drives, "Whole drives", Action::SearchDrives),
        ] {
            let keys = sh.keymap.label_for(action);
            let text = if keys.is_empty() { label.to_owned() } else { format!("{label}    {keys}") };
            if ui.radio(current == scope, text).clicked() {
                chosen = Some(scope);
            }
        }
    });
    // The index doesn't depend on the folder that's open, so it can be searched from anywhere.
    if let Some(index) = &sh.index {
        let keys = sh.keymap.label_for(Action::SearchIndex);
        let text = if keys.is_empty() { "The search index".to_owned() } else { format!("The search index    {keys}") };
        let status = index.status().summary();
        if ui.radio(current == SearchScope::Index, text).on_hover_text(status).clicked() {
            let handle = index.handle();
            panel.pane_mut().search_index(handle, sh.settings.index.sort, &ctx);
            sh.focus_filter = Some(panel.id);
        }
        if current == SearchScope::Index {
            ui.separator();
            ui.label(RichText::new("Order results by").size(11.5).color(faint));
            for (sort, label) in crate::index::RESULT_SORTS {
                if ui.radio(sh.settings.index.sort == *sort && !panel.pane().index_by_column, *label).clicked() {
                    sh.settings.index.sort = *sort;
                    let handle = index.handle();
                    panel.pane_mut().search_index(handle, *sort, &ctx);
                }
            }
            ui.add_space(2.0);
            ui.label(RichText::new("Filters: ext:pdf  type:image  size:>10mb  modified:<7d  in:folder  content:word  -word").size(11.0).color(faint));
            if ui.button("Index settings…").clicked() {
                sh.pending.push(Action::IndexSettings);
                ui.close();
            }
        }
    } else if ui.button("Turn on the search index…").on_hover_text("Finds files by name instantly, across the folders you choose").clicked() {
        sh.pending.push(Action::IndexSettings);
        ui.close();
    }
    if current != SearchScope::Index {
        drives_to_search(ui, sh, current, &mut chosen);
    }
    ui.separator();
    let can_save = !panel.pane().filter.trim().is_empty() || (!panel.pane().hidden_types.is_empty() && current != SearchScope::Index);
    if ui.add_enabled(can_save, egui::Button::new("Save this search…")).on_hover_text("Keeps it in the sidebar, to run again with a click").clicked() {
        sh.active_panel = panel.id;
        sh.pending.push(Action::SaveSearch);
        ui.close();
    }
    if current == SearchScope::Index && ui.add_enabled(can_save, egui::Button::new("Make a smart collection…")).on_hover_text("A folder in the sidebar whose contents are this search, kept up to date by the index").clicked() {
        sh.active_panel = panel.id;
        sh.pending.push(Action::SaveCollection);
        ui.close();
    }
    if let Some(scope) = chosen {
        let roots = sh.search_roots();
        panel.pane_mut().set_search_scope(scope, &roots, &ctx);
        sh.focus_filter = Some(panel.id);
    }
}

/// The drives a search of whole drives covers, each with a tick box.
fn drives_to_search(ui: &mut Ui, sh: &mut Shared, current: SearchScope, chosen: &mut Option<SearchScope>) {
    let faint = sh.palette.faint;
    ui.separator();
    ui.label(RichText::new("Drives to search").size(11.5).color(faint));
    if sh.volumes.is_empty() {
        ui.label("No drives found yet.");
    }
    let mut picked = sh.search_roots();
    let mut changed = false;
    for volume in &sh.volumes {
        let mut on = picked.contains(&volume.place.path);
        if ui.checkbox(&mut on, format!("{}   ·   {}", volume.place.label, volume.kind_label())).changed() {
            if on {
                picked.push(volume.place.path.clone());
            } else {
                picked.retain(|path| *path != volume.place.path);
            }
            changed = true;
        }
    }
    if changed {
        sh.settings.search_drives = Some(picked);
    }
    if sh.settings.search_drives.is_some() && ui.button("Back to SSDs only").clicked() {
        sh.settings.search_drives = None;
        changed = true;
    }
    if changed && current == SearchScope::Drives {
        *chosen = Some(SearchScope::Drives);
    }
}

/// `C:\Users\me` becomes clickable pieces `C:`, `Users`, `me`.
fn crumbs_of(dir: &Path) -> Vec<(String, PathBuf)> {
    if fsextra::is_computer(dir) {
        return vec![("Computer".to_owned(), dir.to_path_buf())];
    }
    if fsextra::is_trash(dir) {
        return vec![("Trash".to_owned(), dir.to_path_buf())];
    }
    if crate::github::is_github(dir) {
        return crate::github::crumbs(dir);
    }
    if crate::remote::is_remote(dir) {
        return crate::remote::crumbs(dir);
    }
    let mut crumbs: Vec<(String, PathBuf)> = Vec::new();
    let mut so_far = PathBuf::new();
    let mut pending_prefix = None;
    for component in dir.components() {
        so_far.push(component);
        match component {
            Component::Prefix(prefix) => {
                pending_prefix = Some(prefix.as_os_str().to_string_lossy().into_owned());
            }
            Component::RootDir => {
                let label = pending_prefix.take().unwrap_or_else(|| {
                    if cfg!(target_os = "macos") { "Macintosh HD".to_owned() } else { "/".to_owned() }
                });
                crumbs.push((label, so_far.clone()));
            }
            other => crumbs.push((other.as_os_str().to_string_lossy().into_owned(), so_far.clone())),
        }
    }
    crumbs
}

/// With compact paths on, a path inside the home folder starts from there.
fn trim_to_home(crumbs: Vec<(String, PathBuf)>) -> Vec<(String, PathBuf)> {
    let Some(home) = dirs::home_dir() else { return crumbs };
    match crumbs.iter().position(|(_, path)| *path == home) {
        Some(at) => crumbs.into_iter().skip(at).collect(),
        None => crumbs,
    }
}

fn path_bar(ui: &mut Ui, panel: &mut Panel, sh: &mut Shared, is_active: bool) {
    let p = sh.palette;
    let ctx = ui.ctx().clone();
    let panel_id = panel.id;
    let rect = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), 28.0));
    let rect = Rect::from_center_size(pos2(rect.center().x, ui.max_rect().center().y), rect.size());
    ui.allocate_rect(rect, Sense::hover());
    let border = if is_active { p.border } else { p.border.gamma_multiply(0.6) };
    ui.painter().rect(rect, p.radius, p.field, Stroke::new(1.0, border), StrokeKind::Inside);

    if sh.path_edit.as_ref().is_some_and(|(id, _)| *id == panel_id) {
        let Some((_, mut text)) = sh.path_edit.take() else { return };
        let inner = rect.shrink2(vec2(9.0, 4.0));
        let edit_id = gid(("path-edit", panel_id));
        let edit = TextEdit::singleline(&mut text).id(edit_id).frame(Frame::NONE).desired_width(inner.width());
        let response = ui.put(inner, edit);
        if !response.has_focus() && !response.lost_focus() {
            response.request_focus();
            // Everything starts selected, so typing or pasting a new path replaces the old one.
            let all = egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(text.chars().count()));
            let mut state = TextEdit::load_state(&ctx, edit_id).unwrap_or_default();
            state.cursor.set_char_range(Some(all));
            state.store(&ctx, edit_id);
        }
        if response.lost_focus() {
            if ctx.input(|i| i.key_pressed(Key::Enter)) {
                sh.active_panel = panel_id;
                sh.requests.push(Request::OpenPathText(text));
            }
            return; // Closes the box.
        }
        sh.path_edit = Some((panel_id, text));
        return;
    }

    // Clicking the empty part of the bar switches to typing a path.
    let path_tip = tip_for(sh, "Click to type a path", Action::FocusPath);
    let background = ui.interact(rect, gid(("path-background", panel_id)), Sense::click()).on_hover_text(path_tip);
    if background.clicked() {
        sh.active_panel = panel_id;
        sh.pending.push(Action::FocusPath);
    }

    let dir = panel.pane().dir.clone();
    let mut crumbs = crumbs_of(&dir);
    if sh.settings.compact_paths {
        crumbs = trim_to_home(crumbs);
    }
    let current_count = crumbs.len();
    // Folders below this one that were visited, faintly, so stepping back in is one click.
    if sh.settings.breadcrumb_trail {
        if let Some(rest) = panel.pane().trail.as_deref().and_then(|trail| trail.strip_prefix(&dir).ok()) {
            let mut path = dir.clone();
            for part in rest.components() {
                path.push(part);
                crumbs.push((part.as_os_str().to_string_lossy().into_owned(), path.clone()));
            }
        }
    }

    let galleys: Vec<_> = crumbs
        .iter()
        .enumerate()
        .map(|(index, (label, _))| text_galley(ui, label, 13.0, if index < current_count { p.text } else { p.faint }, 240.0))
        .collect();
    const CHEVRON: f32 = 13.0;
    const PAD: f32 = 6.0;
    // When the path is too long, the end of it is what matters.
    let available = rect.width() - 22.0;
    let widths: Vec<f32> = galleys.iter().map(|galley| galley.size().x + PAD * 2.0 + CHEVRON).collect();
    let shown_end = current_count.min(widths.len());
    let mut used: f32 = widths[..shown_end].iter().sum();
    let mut first = 0;
    while used > available && first + 1 < shown_end {
        used -= widths[first];
        first += 1;
    }
    let last = (shown_end..widths.len()).fold(shown_end, |end, index| {
        used += widths[index];
        if used <= available { index + 1 } else { end }
    });

    let mut x = rect.left() + 3.0;
    let center = rect.center().y;
    if first > 0 {
        let dots = text_galley(ui, "…", 13.0, p.dim, 30.0);
        x += 5.0;
        ui.painter().galley(pos2(x, center - dots.size().y / 2.0), dots, Color32::PLACEHOLDER);
        x += 13.0;
    }
    for index in first..last {
        let (_, path) = &crumbs[index];
        let galley = galleys[index].clone();
        let width = (galley.size().x + PAD * 2.0).min((rect.right() - x - 3.0).max(1.0));
        let crumb = Rect::from_min_size(pos2(x, center - 11.0), vec2(width, 22.0));
        let response = ui.interact(crumb, gid(("crumb", panel_id, index)), Sense::click());
        let lit = ctx.animate_bool(response.id.with("lit"), response.hovered());
        if lit > 0.0 {
            ui.painter().rect_filled(crumb, p.radius, p.hover.gamma_multiply(lit));
        }
        let response = if index + 1 == current_count { response } else { response.on_hover_text(format!("Go to {}", path.to_string_lossy())) };
        drop_target(ui, &response, path, sh, crumb);
        ui.painter().galley(pos2(x + PAD, center - galley.size().y / 2.0), galley, Color32::PLACEHOLDER);
        if response.clicked() && index + 1 != current_count {
            sh.active_panel = panel_id;
            sh.requests.push(Request::Navigate(path.clone()));
        }
        x += width;
        // The arrow after each piece lists what's inside it.
        if !fsextra::is_virtual(path) && x + CHEVRON < rect.right() {
            let arrow = Rect::from_min_size(pos2(x, center - 9.0), vec2(CHEVRON, 18.0));
            let arrow_tip = tip_for(sh, "Show the folders inside", Action::FolderDropdown);
            let arrow_response = ui.interact(arrow, gid(("crumb-arrow", panel_id, index)), Sense::click()).on_hover_text(arrow_tip);
            let color = if arrow_response.hovered() { p.text } else { p.faint };
            if arrow_response.hovered() {
                ui.painter().rect_filled(arrow, p.radius, p.hover);
            }
            draw_icon(ui.painter(), Rect::from_center_size(arrow.center(), vec2(10.0, 10.0)), Icon::Forward, color);
            if arrow_response.clicked() {
                let at = pos2(arrow.left(), rect.bottom() + 2.0);
                let (tx, rx) = std::sync::mpsc::channel();
                let list_dir = path.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(super::subfolders_of(&list_dir));
                });
                sh.active_panel = panel_id;
                sh.modal = Some(Modal::FolderDropdown { dir: path.clone(), children: None, rx: Some(rx), query: String::new(), selected: 0, fresh: true, at });
            }
            x += CHEVRON;
        } else if crate::github::is_github(path) && index + 1 < last && x + CHEVRON < rect.right() {
            // Nothing to list without asking GitHub, so here it only separates the pieces.
            let arrow = Rect::from_min_size(pos2(x, center - 9.0), vec2(CHEVRON, 18.0));
            draw_icon(ui.painter(), Rect::from_center_size(arrow.center(), vec2(10.0, 10.0)), Icon::Forward, p.faint);
            x += CHEVRON;
        }
    }
}

/// The view's name and the zoom slider, at the right of the status bar.
fn zoom_controls(ui: &mut Ui, app: &mut crate::app::App) {
    let view = &app.pane().view_settings;
    let (mode, mut zoom) = (view.mode, view.content_zoom);
    ui.add_space(8.0);
    let typed = ui.add(super::settings_page::percent_value(&mut zoom)).on_hover_text("Zoom. Click to type a value, or drag");
    ui.spacing_mut().slider_width = 90.0;
    let zoom_tip = format!("{}. Or pinch, or Cmd or Ctrl with the scroll wheel", tip_for(&app.sh, "Bigger icons", Action::ZoomIn));
    let slid = ui.add(egui::Slider::new(&mut zoom, 0.0..=1.0).show_value(false)).on_hover_text(zoom_tip);
    if slid.changed() {
        zoom = crate::view::snap_zoom(zoom);
    }
    // The wheel moves it one zoom step at a time, unless Shift or Alt is held.
    let (wheel, plain) = ui.input(|i| {
        let clicks: f32 = i.events.iter().map(|event| match event {
            egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta, .. } => delta.y,
            egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta, .. } => delta.y / WHEEL_NOTCH,
            _ => 0.0,
        }).sum();
        (clicks, !i.modifiers.shift && !i.modifiers.alt)
    });
    let scrolled = slid.hovered() && plain && wheel != 0.0;
    if scrolled {
        zoom = (zoom + wheel * crate::view::ZOOM_STEP).clamp(0.0, 1.0);
    }
    if typed.changed() || slid.changed() || scrolled {
        app.sh.requests.push(Request::ContentZoom(zoom));
    }
    ui.add_space(4.0);
    let button = ui.add(egui::Button::new(RichText::new(super::settings_page::view_name(mode)).size(12.0)).frame(false));
    let button = button.on_hover_text(format!("Change the view  ({} to {})", app.sh.keymap.label_for(Action::ViewDetails), app.sh.keymap.label_for(Action::ViewHuge)));
    let sh = &mut app.sh;
    Popup::menu(&button).show(|ui| {
        for (choice, action) in [
            (ViewMode::Details, Action::ViewDetails),
            (ViewMode::Tree, Action::ViewTree),
            (ViewMode::List, Action::ViewList),
            (ViewMode::Medium, Action::ViewMedium),
            (ViewMode::Large, Action::ViewLarge),
            (ViewMode::Huge, Action::ViewHuge),
        ] {
            check_item(ui, sh, choice.label(), action, mode == choice);
        }
    });
    ui.add_space(8.0);
}

#[derive(Clone, Copy)]
enum CountKind {
    Folders,
    Files,
}

/// A count that doubles as a switch: click to hide or show what it counts.
fn count_button(ui: &mut Ui, p: &crate::theme::Palette, kind: CountKind, count: usize, on: bool, tip: &str) -> egui::Response {
    let color = if on { p.dim } else { p.faint };
    let galley = text_galley(ui, &fsops::format_count(count as u64), 12.0, color, 70.0);
    let (rect, response) = ui.allocate_exact_size(vec2(galley.size().x + 28.0, 22.0), Sense::click());
    let lit = ui.ctx().animate_bool(response.id.with("lit"), response.hovered());
    if lit > 0.0 {
        ui.painter().rect_filled(rect, p.radius, p.hover.gamma_multiply(lit));
    }
    let icon = Rect::from_center_size(pos2(rect.left() + 11.0, rect.center().y), vec2(13.0, 13.0));
    match kind {
        CountKind::Folders => draw_folder(ui.painter(), icon, if on { p.folder } else { p.faint }),
        CountKind::Files => draw_file(ui.painter(), icon, color, Color32::from_gray(if p.dark { 112 } else { 200 })),
    }
    if !on {
        ui.painter().line_segment([icon.left_bottom(), icon.right_top()], Stroke::new(1.4, p.dim));
    }
    paint_centered_y(ui, rect, rect.left() + 21.0, galley);
    response.on_hover_text(tip)
}

/// One button for the order: a little folder and file in the order they're listed, and its name.
fn order_button(ui: &mut Ui, p: &crate::theme::Palette, order: FolderOrder, tip: &str) -> egui::Response {
    let name = match order {
        FolderOrder::First => "Folders first",
        FolderOrder::Last => "Files first",
        FolderOrder::Mixed => "Mixed",
    };
    let galley = text_galley(ui, name, 12.0, p.dim, 100.0);
    let (rect, response) = ui.allocate_exact_size(vec2(galley.size().x + 34.0, 22.0), Sense::click());
    let lit = ui.ctx().animate_bool(response.id.with("lit"), response.hovered());
    if lit > 0.0 {
        ui.painter().rect_filled(rect, p.radius, p.hover.gamma_multiply(lit));
    }
    paint_centered_y(ui, rect, rect.left() + 28.0, galley);
    let center = pos2(rect.left() + 14.0, rect.center().y);
    let page = Color32::from_gray(if p.dark { 112 } else { 200 });
    let (folder, file) = match order {
        FolderOrder::First => (center + vec2(0.0, -4.0), center + vec2(0.0, 4.0)),
        FolderOrder::Last => (center + vec2(0.0, 4.0), center + vec2(0.0, -4.0)),
        FolderOrder::Mixed => (center + vec2(-4.0, 0.0), center + vec2(4.0, 0.0)),
    };
    draw_folder(ui.painter(), Rect::from_center_size(folder, vec2(9.0, 8.0)), p.folder);
    draw_file(ui.painter(), Rect::from_center_size(file, vec2(8.0, 8.0)), p.dim, page);
    response.on_hover_text(tip)
}

pub fn status_bar(app: &mut crate::app::App, ui: &mut Ui) {
    let p = app.sh.palette;
    ui.spacing_mut().item_spacing = vec2(10.0, 0.0);
    ui.horizontal_centered(|ui| {
        if !fsextra::is_computer(&app.pane().dir) {
            ui.spacing_mut().item_spacing.x = 2.0;
            let pane = app.pane();
            let (folders, files) = (pane.listed_folders, pane.listed_files);
            let (folders_on, files_on) = (pane.view_settings.show_folders, pane.view_settings.show_files);
            let label = if folders_on { format!("{folders} folders listed. Click to hide folders and show only files") } else { "Folders are hidden. Click to show them".to_owned() };
            let tip = tip_for(&app.sh, &label, Action::ToggleFolders);
            if count_button(ui, &p, CountKind::Folders, folders, folders_on, &tip).clicked() {
                app.sh.pending.push(Action::ToggleFolders);
            }
            let label = if files_on { format!("{files} files listed. Click to hide files and show only folders") } else { "Files are hidden. Click to show them".to_owned() };
            let tip = tip_for(&app.sh, &label, Action::ToggleFiles);
            if count_button(ui, &p, CountKind::Files, files, files_on, &tip).clicked() {
                app.sh.pending.push(Action::ToggleFiles);
            }
            ui.spacing_mut().item_spacing.x = 10.0;
        }
        let pane = app.pane();
        let mut text = if pane.loading && pane.deep {
            format!("Searching… {} found", pane.view.len())
        } else if let Some(note) = pane.search_note.as_ref().filter(|_| pane.deep) {
            note.clone()
        } else if pane.loading {
            format!("Loading… {}", pane.view.len())
        } else {
            let noun = if pane.view.len() == 1 { "item" } else { "items" };
            format!("{} {noun}", pane.view.len())
        };
        if pane.selected_count > 0 {
            text.push_str(&format!("   ·   {} selected", pane.selected_count));
            if pane.selected_size > 0 {
                text.push_str(&format!(", {}", fsops::format_size(pane.selected_size)));
            }
        }
        if pane.hidden_count > 0 {
            text.push_str(&format!("   ·   {} hidden", pane.hidden_count));
        }
        let leftovers = pane.leftovers;
        ui.label(RichText::new(text).size(12.0).color(p.dim));
        if leftovers > 0 {
            let label = format!("{leftovers} unfinished {}", if leftovers == 1 { "copy" } else { "copies" });
            let tip = tip_for(&app.sh, "Left by a copy that was stopped or cut off. Click to clean them up", Action::CleanLeftovers);
            if ui.add(egui::Button::new(RichText::new(label).size(12.0).color(p.danger)).frame(false)).on_hover_text(tip).clicked() {
                app.sh.pending.push(Action::CleanLeftovers);
            }
        }

        let busy = app.sh.is_transferring();
        if let Some(note) = crate::update::note(busy).filter(|_| app.sh.settings.check_updates) {
            let label = RichText::new(note.text).size(12.0).color(if note.is_error { p.danger } else { p.accent });
            // A long reason for a failure is cut short, leaving room for the buttons at the end; the
            // rest is there on pointing at it.
            let room = (ui.available_width() - 330.0).max(80.0);
            let button = ui.scope(|ui| {
                ui.set_max_width(room);
                ui.add(egui::Button::new(label).frame(false).truncate())
            });
            if button.inner.on_hover_text(note.hint).clicked() {
                crate::update::click(busy, ui.ctx());
            }
        }

        let (running, done, total, label) = {
            let state = app.sh.worker.progress.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            (state.running, state.done, state.total, state.label.clone())
        };
        if running {
            let fraction = if total > 0 { (done as f32 / total as f32).clamp(0.0, 1.0) } else { 0.0 };
            let bar = ui.add(egui::ProgressBar::new(fraction).desired_width(140.0).desired_height(6.0)).interact(Sense::click());
            let paused = app.sh.worker.is_paused();
            let waiting = app.sh.worker.transfers.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter().filter(|t| t.state == fsops::TransferState::Queued).count();
            let mut text = if paused { format!("Paused · {label}") } else { label };
            if waiting > 0 {
                text.push_str(&format!("   ·   {waiting} waiting"));
            }
            let words = ui.add(egui::Label::new(RichText::new(text).size(12.0).color(p.dim)).sense(Sense::click()));
            let tip = tip_for(&app.sh, "Show the transfers", Action::ShowTransfers);
            if bar.on_hover_text(&tip).clicked() || words.on_hover_text(&tip).clicked() {
                app.sh.show_transfers = true;
            }
            if ui.small_button(if paused { "Resume" } else { "Pause" }).clicked() {
                app.sh.worker.set_paused(!paused);
            }
            if ui.small_button("Stop").clicked() {
                app.sh.worker.cancel.store(true, Ordering::Relaxed);
            }
        } else if let Some(toast) = &app.sh.toast {
            let color = if toast.is_error { p.danger } else { p.dim };
            ui.add(egui::Label::new(RichText::new(&toast.text).size(12.0).color(color)).truncate());
        }

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing = vec2(2.0, 0.0);
            let tip = tip_for(&app.sh, "Settings", Action::Options);
            if small_icon_button(ui, &p, Icon::Gear, &tip, false).clicked() {
                app.sh.pending.push(Action::Options);
            }
            let (icon, tip) = if p.dark { (Icon::Sun, "Switch to light") } else { (Icon::Moon, "Switch to dark") };
            let tip = tip_for(&app.sh, tip, Action::ToggleTheme);
            if small_icon_button(ui, &p, icon, &tip, false).clicked() {
                app.sh.pending.push(Action::ToggleTheme);
            }
            let tip = tip_for(&app.sh, "Show hidden files", Action::ToggleHidden);
            let hidden_on = app.sh.settings.show_hidden;
            if small_icon_button(ui, &p, Icon::Hidden, &tip, hidden_on).clicked() {
                app.sh.pending.push(Action::ToggleHidden);
            }
            let tip = tip_for(&app.sh, "Sidebar", Action::ToggleSidebar);
            let sidebar_on = app.sh.show_sidebar;
            if small_icon_button(ui, &p, Icon::List, &tip, sidebar_on).clicked() {
                app.sh.pending.push(Action::ToggleSidebar);
            }
            if !fsextra::is_computer(&app.pane().dir) && ui.available_width() > 200.0 {
                let order = app.pane().view_settings.folder_order;
                let label = match order {
                    FolderOrder::First => "Folders first. Click for files first",
                    FolderOrder::Last => "Files first. Click to mix them",
                    FolderOrder::Mixed => "Folders and files mixed. Click for folders first",
                };
                let tip = tip_for(&app.sh, label, Action::CycleFolderOrder);
                if order_button(ui, &p, order, &tip).clicked() {
                    app.sh.pending.push(Action::CycleFolderOrder);
                }
            }
            if ui.available_width() > 320.0 {
                zoom_controls(ui, app);
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_sit_side_by_side_and_make_room_for_ones_growing_and_closing() {
        // Three settled tabs.
        let (lefts, widths, end) = lay_out_tabs(10.0, 100.0, &[1.0, 1.0, 1.0], &[]);
        assert_eq!(lefts, vec![10.0, 110.0, 210.0]);
        assert_eq!(widths, vec![100.0, 100.0, 100.0]);
        assert_eq!(end, 310.0);
        // The middle one half grown: the last starts where it ends.
        let (lefts, widths, end) = lay_out_tabs(10.0, 100.0, &[1.0, 0.5, 1.0], &[]);
        assert_eq!((lefts[2], widths[1], end), (160.0, 50.0, 260.0));
        // One just closed between the two left, a quarter of it still to close up.
        let (lefts, _, end) = lay_out_tabs(0.0, 100.0, &[1.0, 1.0], &[(1, 25.0)]);
        assert_eq!((lefts[1], end), (125.0, 225.0));
        // The last tab closed: the row's end, where the new-tab button sits, eases back.
        let (_, _, end) = lay_out_tabs(0.0, 100.0, &[1.0], &[(1, 50.0)]);
        assert_eq!(end, 150.0);
        // Nine narrow tabs closed at once beside one that's now wide: the room closing up is
        // theirs, 30 points each, not nine times the survivor's new width.
        let gaps: Vec<(usize, f32)> = (0..9).map(|_| (1, 30.0)).collect();
        assert_eq!(lay_out_tabs(0.0, 200.0, &[1.0], &gaps).2, 470.0);
        // Nothing open at all is no trouble.
        assert_eq!(lay_out_tabs(5.0, 100.0, &[], &[]).2, 5.0);
    }
}
