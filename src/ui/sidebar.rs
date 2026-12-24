//! The Quick Access sidebar: bookmarks, drives, standard places, recent paths and open tabs.

use std::path::{Path, PathBuf};

use eframe::egui::{epaint::RectShape, pos2, vec2, Rect, Response, ScrollArea, Sense, Shape, Stroke, StrokeKind, TextEdit, Ui};

use super::{drop_target, gid, menu_item, paint_centered_y, text_galley};
use crate::app::{Action, App, Request, Shared};
use crate::fsextra;
use crate::fsops;
use crate::menu::{MenuTarget, PlaceKind};
use crate::network;
use crate::theme::{draw_folder, draw_icon, Icon};

const RECENTS_SHOWN: usize = 8;

pub fn sidebar(app: &mut App, ui: &mut Ui) {
    let p = app.sh.palette;
    ui.spacing_mut().item_spacing = vec2(0.0, if p.flat { 0.0 } else { 1.0 });
    let current = app.pane().dir.clone();
    let tabs: Vec<(u64, usize, String, PathBuf)> = app
        .panels
        .iter()
        .flat_map(|panel| panel.tabs.iter().enumerate().map(move |(index, tab)| (panel.id, index, tab.title(), tab.dir.clone())))
        .collect();
    let many_panels = app.panels.len() > 1;
    let active_collection = app.pane().collection.clone();
    let sh = &mut app.sh;

    corner(ui, sh);
    let id = gid("sidebar-filter");
    if sh.focus_sidebar_filter {
        sh.focus_sidebar_filter = false;
        ui.ctx().memory_mut(|m| m.request_focus(id));
    }
    let tip = super::tip_for(sh, "Filter this list", Action::FilterSidebar);
    // Carbon's sidebar has no margin of its own, so the box keeps a little room each side.
    let side = if p.flat { FLAT_PAD } else { 0.0 };
    if p.flat {
        ui.add_space(6.0);
    }
    ui.horizontal(|ui| {
        ui.add_space(side);
        let width = ui.available_width() - side;
        ui.add(TextEdit::singleline(&mut sh.sidebar_filter).id(id).hint_text("Filter this list…").desired_width(width).margin(vec2(6.0, 3.0))).on_hover_text(tip);
    });
    ui.add_space(4.0);
    let needle = sh.sidebar_filter.trim().to_lowercase();

    ScrollArea::vertical().id_salt("sidebar-scroll").auto_shrink(false).show(ui, |ui| {
        let matches = |label: &str, keywords: &str| {
            needle.is_empty() || fsops::fuzzy_score(&needle, &label.to_lowercase()).is_some() || keywords.contains(&needle)
        };

        section(ui, sh, "Bookmarks", |ui, sh| {
            if sh.bookmarks.is_empty() && needle.is_empty() {
                let hint = text_galley(ui, "Right-click a folder to bookmark it", 12.0, p.faint, ui.available_width() - 16.0);
                let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
                paint_centered_y(ui, rect, rect.left() + 8.0 + row_pad(&p), hint);
            }
            for path in sh.bookmarks.clone() {
                let label = name_of(&path);
                if !matches(&label, "") {
                    continue;
                }
                let state = sh.place_states.get(&path).copied().unwrap_or(fsextra::PlaceState::Here);
                let response = place_row(ui, sh, state, "Bookmarks", &label, &path, Some(Icon::Star), path == current);
                place_menu(ui, &response, sh, &path, PlaceKind::Bookmark);
            }
        });

        saved_searches(ui, sh, &matches, &active_collection);

        ui.add_space(6.0);
        section(ui, sh, "Storage", |ui, sh| {
            let computer = PathBuf::from(fsextra::COMPUTER);
            if matches("Computer", "root drives this pc") {
                let response = place_row(ui, sh, fsextra::PlaceState::Here, "Storage", "Computer", &computer, Some(Icon::Computer), computer == current);
                place_menu(ui, &response, sh, &computer, PlaceKind::Plain);
            }
            for volume in sh.volumes.clone() {
                if !matches(&volume.place.label, "drive disk") {
                    continue;
                }
                let path = volume.place.path.clone();
                let icon = if volume.info.removable || volume.info.ejectable { Icon::Usb } else { Icon::Drive };
                // In the Ledger style each drive is a card. Its background is painted last, once
                // its size is known, into a place kept for it under the row.
                let card = p.ledger.then(|| ui.painter().add(Shape::Noop));
                let response = place_row(ui, sh, fsextra::PlaceState::Here, "Storage", &volume.place.label, &path, Some(icon), path == current);
                let used = volume.info.percent_full() as f32 / 100.0;
                if let Some(card) = card {
                    let (below, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
                    let whole = response.rect.union(below);
                    ui.painter().set(card, RectShape::new(whole, (p.radius + 2.0) as u8, p.card, Stroke::new(1.0, p.border), StrokeKind::Inside));
                    let bar = Rect::from_min_max(pos2(below.left() + 9.0, below.top() + 1.0), pos2(below.right() - 9.0, below.bottom() - 8.0));
                    super::meter(ui, bar, used, &p, 1.0);
                    ui.add_space(4.0);
                } else {
                    storage_bar(ui, &response, &p, used);
                }
                let response = storage_tip(response, &p, &volume.place.label, &path.to_string_lossy(), &volume.info);
                place_menu(ui, &response, sh, &path, PlaceKind::Plain);
                if volume.info.ejectable {
                    let spot = Rect::from_center_size(pos2(response.rect.right() - 13.0, response.rect.center().y - 1.0), vec2(18.0, 18.0));
                    let tip = super::tip_for(sh, "Eject", Action::EjectDrive);
                    let eject = ui.interact(spot, gid(("eject", &path)), Sense::click()).on_hover_text(tip);
                    let lit = ui.ctx().animate_bool(eject.id.with("lit"), eject.hovered());
                    if lit > 0.0 {
                        ui.painter().rect_filled(spot, p.radius, p.border.gamma_multiply(lit));
                    }
                    draw_icon(ui.painter(), spot.shrink(3.0), Icon::Eject, if eject.hovered() { p.text } else { p.dim });
                    if eject.clicked() {
                        sh.requests.push(Request::Eject(path.clone()));
                    }
                }
            }
        });

        ui.add_space(6.0);
        section(ui, sh, "Network", |ui, sh| {
            for share in sh.shares.clone() {
                let key = share.address.to_lowercase();
                let label = network::parse_address(&share.address).map_or_else(|_| share.address.clone(), |address| address.label());
                if !matches(&label, "smb network share") {
                    continue;
                }
                let mounted = sh.mounted.get(&key).cloned();
                let response = command_row(ui, sh, &key, &label, Icon::Network, mounted.is_some());
                // A connected share shows how full it is, once that has been read.
                let space = mounted.as_ref().and_then(|_| sh.share_space.lock().ok()?.get(&key).cloned());
                let response = match &space {
                    Some(info) => {
                        storage_bar(ui, &response, &p, info.percent_full() as f32 / 100.0);
                        storage_tip(response, &p, &label, &share.address, info)
                    }
                    None => response.on_hover_text(if mounted.is_some() { "Connected" } else { "Click to connect" }),
                };
                if response.clicked() {
                    sh.requests.push(match &mounted {
                        Some(path) => Request::Open(path.clone()),
                        None => Request::ConnectShare(share.address.clone(), share.user.clone()),
                    });
                }
                response.context_menu(|ui| {
                    if let Some(path) = &mounted {
                        if ui.button("Open in new tab").clicked() {
                            sh.requests.push(Request::OpenTab(path.clone()));
                        }
                        if ui.button("Disconnect").clicked() {
                            sh.requests.push(Request::DisconnectShare(share.address.clone()));
                        }
                    }
                    if let Ok(address) = network::parse_address(&share.address) {
                        if ui.button(format!("Add all folders on {}…", address.server)).clicked() {
                            sh.requests.push(Request::ConnectShare(address.server.clone(), share.user.clone()));
                        }
                    }
                    if ui.button("Remove from this list").clicked() {
                        sh.requests.push(Request::ForgetShare(share.address.clone()));
                    }
                });
            }
            if matches("Connect to a shared folder", "smb network server share mount") {
                let tip = super::tip_for(sh, "Connect to a shared folder", Action::ConnectShare);
                let response = command_row(ui, sh, "connect", "Connect to a shared folder…", Icon::Plus, false).on_hover_text(tip);
                if response.clicked() {
                    sh.pending.push(Action::ConnectShare);
                }
            }
        });

        ui.add_space(6.0);
        section(ui, sh, "Remote", |ui, sh| {
            for profile in sh.settings.remotes.clone() {
                if !matches(&profile.name, "remote server sftp ftp webdav s3 cloud") {
                    continue;
                }
                let place = profile.place();
                let here = crate::remote::split(&current).is_some_and(|(name, _)| name == profile.name);
                let response = command_row(ui, sh, &format!("remote-{}", profile.name), &profile.name, Icon::Network, here).on_hover_text(profile.summary());
                if response.clicked() {
                    sh.requests.push(Request::OpenRemote(profile.name.clone()));
                }
                response.context_menu(|ui| {
                    if ui.button("Open in new tab").clicked() {
                        sh.requests.push(Request::OpenTab(place.clone()));
                    }
                    if ui.button("Remote storage…").clicked() {
                        sh.pending.push(Action::RemoteStorage);
                    }
                });
            }
            if matches("Remote storage", "sftp ftp ftps webdav s3 server cloud bucket ssh connect remote") {
                let tip = super::tip_for(sh, "Add or manage connections to SFTP, FTP, WebDAV and S3 servers", Action::RemoteStorage);
                let label = if sh.settings.remotes.is_empty() { "Connect to a server…" } else { "Remote storage…" };
                let response = command_row(ui, sh, "remote-storage", label, Icon::Plus, false).on_hover_text(tip);
                if response.clicked() {
                    sh.pending.push(Action::RemoteStorage);
                }
            }
        });

        ui.add_space(6.0);
        section(ui, sh, "GitHub", |ui, sh| {
            let repositories = PathBuf::from(crate::github::ROOT);
            if matches("My repositories", "github git repo code") {
                let response = place_row(ui, sh, fsextra::PlaceState::Here, "GitHub", "My repositories", &repositories, Some(Icon::Repo), current == repositories);
                place_menu(ui, &response, sh, &repositories, PlaceKind::Plain);
            }
        });

        ui.add_space(6.0);
        section(ui, sh, "Places", |ui, sh| {
            for place in sh.places.clone() {
                if !matches(&place.label, "") {
                    continue;
                }
                let icon = (place.label == "Home").then_some(Icon::Home);
                let response = place_row(ui, sh, fsextra::PlaceState::Here, "Places", &place.label, &place.path, icon, place.path == current);
                place_menu(ui, &response, sh, &place.path, PlaceKind::Plain);
            }
            let trash = PathBuf::from(fsextra::TRASH);
            let trash_name = if cfg!(windows) { "Recycle Bin" } else { "Trash" };
            if matches(trash_name, "deleted") {
                let response = place_row(ui, sh, fsextra::PlaceState::Here, "Places", trash_name, &trash, Some(Icon::Trash), trash == current);
                response.context_menu(|ui| {
                    menu_item(ui, sh, "Open", Action::OpenTrash);
                    menu_item(ui, sh, "Restore everything", Action::RestoreAll);
                    menu_item(ui, sh, "Empty the trash…", Action::EmptyTrash);
                });
            }
        });

        ui.add_space(6.0);
        section(ui, sh, "Recent", |ui, sh| {
            let limit = if needle.is_empty() { RECENTS_SHOWN } else { usize::MAX };
            let recents: Vec<PathBuf> = sh.recents.iter().filter(|path| matches(&name_of(path), "")).take(limit).cloned().collect();
            for path in recents {
                let label = name_of(&path);
                let response = place_row(ui, sh, fsextra::PlaceState::Here, "Recent", &label, &path, Some(Icon::Clock), path == current);
                place_menu(ui, &response, sh, &path, PlaceKind::Recent);
            }
        });

        if tabs.len() > 1 || many_panels {
            ui.add_space(6.0);
            section(ui, sh, "Open tabs", |ui, sh| {
                for (panel, index, title, _) in &tabs {
                    if !matches(title, "") {
                        continue;
                    }
                    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
                    let response = ui.interact(rect, gid(("sidebar-tab", *panel, *index)), Sense::click());
                    if response.hovered() {
                        ui.painter().rect_filled(rect, p.radius, p.hover);
                    }
                    let icon = Rect::from_center_size(pos2(rect.left() + row_pad(&p) + 15.0, rect.center().y), vec2(14.0, 14.0));
                    draw_icon(ui.painter(), icon, Icon::Layers, p.dim);
                    let galley = text_galley(ui, title, 12.5, p.dim, rect.width() - 38.0);
                    paint_centered_y(ui, rect, rect.left() + row_pad(&p) + 30.0, galley);
                    if response.clicked() {
                        sh.requests.push(Request::ActivateTab(*panel, *index));
                    }
                }
            });
        }
    });
}

/// Saved searches, and smart collections, each in its own section once there are any. A click
/// runs one in the active panel; right-click to rename or remove it.
fn saved_searches(ui: &mut Ui, sh: &mut Shared, matches: &dyn Fn(&str, &str) -> bool, active_collection: &Option<String>) {
    let p = sh.palette;
    for (title, collections) in [("Saved searches", false), ("Collections", true)] {
        let listed: Vec<(usize, crate::settings::SavedSearch)> = sh.saved_searches.iter().cloned().enumerate().filter(|(_, search)| search.collection == collections).collect();
        if listed.is_empty() {
            continue;
        }
        ui.add_space(6.0);
        section(ui, sh, title, |ui, sh| {
        if collections && sh.index.is_none() {
            let tip = "Collections come from the search index. Click to turn it on";
            let response = command_row(ui, sh, "index-off", "The search index is off", Icon::Hidden, false).on_hover_text(tip);
            if response.clicked() {
                sh.pending.push(Action::IndexSettings);
            }
        }
        for (at, search) in listed {
            if !matches(&search.name, "search saved collection") {
                continue;
            }
            let icon = if collections { Icon::Layers } else { Icon::Search };
            let lit = collections && active_collection.as_deref() == Some(search.name.as_str());
            let off = search.scope == crate::pane::SearchScope::Index && sh.index.is_none();
            let response = command_row(ui, sh, &format!("search-{at}-{}", search.name), &search.name, icon, lit);
            if off {
                ui.painter().rect_filled(response.rect, p.radius, p.side.gamma_multiply(0.5));
            }
            let tip = if off { format!("{}\nThe search index is off, so this can't be shown", search.describe()) } else { search.describe() };
            let response = response.on_hover_text(tip);
            if response.clicked() {
                sh.requests.push(Request::RunSearch(at));
            }
            response.context_menu(|ui| {
                if ui.button("Run").clicked() {
                    sh.requests.push(Request::RunSearch(at));
                }
                if ui.button("Rename…").clicked() {
                    sh.modal = Some(crate::app::Modal::NameSearch { at: Some(at), name: search.name.clone(), collection: search.collection, fresh: true });
                }
                if ui.button("Remove from the sidebar").clicked() {
                    sh.requests.push(Request::ForgetSearch(at));
                }
            });
        }
        });
    }
}

fn name_of(path: &Path) -> String {
    path.file_name().map_or_else(|| path.to_string_lossy().into_owned(), |n| n.to_string_lossy().into_owned())
}

fn place_menu(ui: &Ui, response: &Response, sh: &mut Shared, path: &Path, kind: PlaceKind) {
    if super::menu_click(ui, response) {
        let (at, extended) = ui.input(|i| (i.pointer.latest_pos().unwrap_or_default(), i.modifiers.shift));
        sh.requests.push(Request::ContextMenu { target: MenuTarget::Place(path.to_path_buf(), kind), at, extended });
    }
}

/// A sidebar row that does something other than opening a folder.
fn command_row(ui: &mut Ui, sh: &Shared, salt: &str, label: &str, icon: Icon, lit: bool) -> Response {
    let p = sh.palette;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), row_h(&p)), Sense::hover());
    let response = ui.interact(rect, gid(("command-row", salt)), Sense::click());
    let glow = ui.ctx().animate_bool(response.id.with("lit"), response.hovered());
    if glow > 0.0 {
        ui.painter().rect_filled(rect, p.radius, p.hover.gamma_multiply(glow));
    }
    let pad = row_pad(&p);
    let icon_rect = Rect::from_center_size(pos2(rect.left() + pad + 15.0, rect.center().y), vec2(15.0, 15.0));
    draw_icon(ui.painter(), icon_rect, icon, if lit { p.accent } else { p.dim });
    let galley = text_galley(ui, label, 13.0, p.text, rect.width() - pad - 38.0);
    paint_centered_y(ui, rect, rect.left() + pad + 30.0, galley);
    response
}

/// The sidebar's top corner, where it stands in for part of the title bar: level with the tabs,
/// it moves the window. A Mac's three window buttons sit over its left end. Carbon gives it the
/// main menu (not on a Mac, which has its menu bar) and the button that hides the sidebar.
fn corner(ui: &mut Ui, sh: &mut Shared) {
    let p = sh.palette;
    let (mac, own_bar) = (crate::theme::mac_window(), crate::theme::own_title_bar());
    if !mac && !own_bar && !p.flat {
        return;
    }
    // The other looks pad the sidebar's top, so the strip is that much shorter there.
    let height = if p.flat { super::bars::tab_bar_h(&p) } else if mac { crate::theme::MAC_TITLE_H / ui.ctx().zoom_factor() - 6.0 } else { super::bars::tab_bar_h(&p) - 8.0 };
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click_and_drag());
    super::window_drag_area(ui, &response);
    if !p.flat && !own_bar {
        return;
    }
    if p.flat {
        ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, p.border));
    }
    let mut strip = ui.new_child(eframe::egui::UiBuilder::new().max_rect(rect.shrink2(vec2(4.0, 0.0))).layout(eframe::egui::Layout::right_to_left(eframe::egui::Align::Center)));
    let tip = super::tip_for(sh, "Hide the sidebar", Action::ToggleSidebar);
    if super::small_icon_button(&mut strip, &p, Icon::Preview, &tip, false).clicked() {
        sh.pending.push(Action::ToggleSidebar);
    }
    if !mac {
        let mut left = ui.new_child(eframe::egui::UiBuilder::new().max_rect(rect.shrink2(vec2(4.0, 0.0))).layout(eframe::egui::Layout::left_to_right(eframe::egui::Align::Center)));
        let menu = super::small_icon_button(&mut left, &p, Icon::Menu, "Menu", false);
        eframe::egui::Popup::menu(&menu).show(|ui| super::bars::main_menu(ui, sh));
    }
}

/// The thin bar saying how full a drive or share is: along the bottom of its row, or in Carbon,
/// whose rows are tighter, on a sliver of its own just under it.
fn storage_bar(ui: &mut Ui, response: &Response, p: &crate::theme::Palette, used: f32) {
    let row = response.rect;
    let left = row.left() + row_pad(p) + 30.0;
    let width = (row.right() - if p.flat { 12.0 } else { 8.0 } - left).max(1.0);
    let bar = if p.flat {
        let (below, _) = ui.allocate_exact_size(vec2(ui.available_width(), 5.0), Sense::hover());
        Rect::from_min_size(pos2(left, below.top() - 1.0), vec2(width, 3.0))
    } else {
        Rect::from_min_size(pos2(left, row.bottom() - 4.0), vec2(width, 2.5))
    };
    // A bar fills from empty when it first shows, and eases over when the figure changes.
    let color = if used > 0.9 { p.danger } else { p.accent };
    let shown = crate::motion::grow(ui.ctx(), response.id.with("fill"), 0.0, used);
    super::meter_in(ui, bar, shown, color, p, 1.0);
}

/// What a drive or share says about itself when pointed at: its name and where it is, then what
/// it's formatted as, how much is free and how big it is.
fn storage_tip(response: Response, p: &crate::theme::Palette, name: &str, address: &str, info: &fsextra::DriveInfo) -> Response {
    response.on_hover_ui(|ui| {
        ui.spacing_mut().item_spacing = vec2(14.0, 3.0);
        ui.horizontal(|ui| {
            ui.label(name);
            if address != name {
                ui.label(eframe::egui::RichText::new(address).color(p.faint).small());
            }
        });
        ui.add_space(2.0);
        eframe::egui::Grid::new("storage-tip").num_columns(2).spacing(vec2(14.0, 3.0)).show(ui, |ui| {
            let mut line = |what: &str, value: String| {
                ui.label(eframe::egui::RichText::new(what).color(p.dim));
                ui.label(value);
                ui.end_row();
            };
            if !info.file_system.is_empty() {
                line("File system", info.file_system.clone());
            }
            line("Free space", fsops::format_size(info.free));
            line("Size", fsops::format_size(info.total));
        });
    })
}

/// How far Carbon's sidebar keeps things from its edges, since the panel itself has no margin.
const FLAT_PAD: f32 = 8.0;

fn row_h(p: &crate::theme::Palette) -> f32 {
    if p.flat { 25.0 } else { 26.0 }
}

/// How far a row's icon and name sit in from where they do in the other looks.
fn row_pad(p: &crate::theme::Palette) -> f32 {
    if p.flat { FLAT_PAD + 6.0 } else { 0.0 }
}

/// A heading that opens and closes its section. Returns whether it's open.
fn section(ui: &mut Ui, sh: &mut Shared, title: &str, body: impl FnOnce(&mut Ui, &mut Shared)) {
    if sh.settings.hidden_sections.iter().any(|name| name == title) {
        return;
    }
    let p = sh.palette;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), if p.flat { 26.0 } else { 22.0 }), Sense::hover());
    let response = ui.interact(rect, gid(("section", title)), Sense::click()).on_hover_text("Click to show or hide this section");
    let open = !sh.collapsed_sections.contains(title);
    // Carbon's headings start at the edge, with the arrow out at the right.
    let arrow_x = if p.flat { rect.right() - 13.0 } else { rect.left() + 8.0 };
    let arrow = Rect::from_center_size(pos2(arrow_x, rect.center().y), vec2(9.0, 9.0));
    draw_icon(ui.painter(), arrow, if open { Icon::Collapse } else { Icon::Expand }, p.faint);
    let color = if p.ledger || p.flat { if response.hovered() { p.text } else { p.group } } else if response.hovered() { p.dim } else { p.faint };
    let (size, text_left) = if p.flat { (12.0, rect.left() + FLAT_PAD) } else { (11.5, rect.left() + 16.0) };
    let galley = super::label_galley(ui, &p, title, size, color, rect.width() - 26.0);
    paint_centered_y(ui, rect, text_left, galley);
    if response.clicked() {
        if open {
            sh.collapsed_sections.insert(title.to_owned());
        } else {
            sh.collapsed_sections.remove(title);
        }
    }

    // The rows slide open and closed under the heading. While they do, they're drawn whole and
    // shown through a window as tall as the part that's open so far.
    let id = response.id.with("open");
    let openness = crate::motion::toward(ui.ctx(), id, if open { 1.0 } else { 0.0 });
    if openness <= 0.0 {
        return;
    }
    let top = ui.cursor().min;
    let width = ui.available_width();
    if openness >= 1.0 {
        body(ui, sh);
        let height = ui.cursor().top() - top.y;
        ui.data_mut(|data| data.insert_temp(id, height));
        return;
    }
    let whole: f32 = ui.data(|data| data.get_temp(id)).unwrap_or(0.0);
    let shown = Rect::from_min_size(top, vec2(width, whole * openness.min(1.0)));
    let room = Rect::from_min_size(top, vec2(width, whole.max(1.0) + 2000.0));
    let mut child = ui.new_child(eframe::egui::UiBuilder::new().max_rect(room).layout(eframe::egui::Layout::top_down(eframe::egui::Align::LEFT)));
    child.set_clip_rect(shown.intersect(ui.clip_rect()));
    child.set_opacity(openness.clamp(0.0, 1.0));
    body(&mut child, sh);
    let height = child.cursor().top() - top.y;
    ui.data_mut(|data| data.insert_temp(id, height));
    ui.allocate_rect(shown, Sense::hover());
}

/// One sidebar row. With no icon given, it shows a folder.
#[allow(clippy::too_many_arguments)]
fn place_row(ui: &mut Ui, sh: &mut Shared, state: fsextra::PlaceState, section: &str, label: &str, path: &Path, icon: Option<Icon>, current: bool) -> Response {
    let away = state != fsextra::PlaceState::Here;
    let p = sh.palette;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), row_h(&p)), Sense::hover());
    let pad = row_pad(&p);
    // The same folder can be in several sections, and each row needs an id of its own.
    let response = ui.interact(rect, gid(("place", section, path, label)), Sense::click());
    let lit = ui.ctx().animate_bool(response.id.with("lit"), response.hovered());
    if current {
        ui.painter().rect_filled(rect, p.radius, p.selected);
    } else if lit > 0.0 {
        ui.painter().rect_filled(rect, p.radius, p.hover.gamma_multiply(lit));
    }
    if !fsextra::is_virtual(path) {
        drop_target(ui, &response, path, sh, rect);
    }
    let icon_rect = Rect::from_center_size(pos2(rect.left() + pad + 15.0, rect.center().y), vec2(15.0, 15.0));
    match icon {
        Some(icon) => draw_icon(ui.painter(), icon_rect, icon, if current { p.accent } else if away { p.faint } else { p.dim }),
        None => draw_folder(ui.painter(), icon_rect, p.folder),
    }
    let galley = text_galley(ui, label, 13.0, if away { p.faint } else if current { p.on_selected } else { p.text }, rect.width() - pad - 38.0);
    paint_centered_y(ui, rect, rect.left() + pad + 30.0, galley);
    if response.clicked() && away {
        sh.modal = Some(crate::app::Modal::ForgetPlace(path.to_path_buf(), state));
    } else if response.clicked() {
        sh.requests.push(Request::Open(path.to_path_buf()));
    }
    if away {
        let why = if state == fsextra::PlaceState::Offline { "Its drive isn't connected right now" } else { "It isn't where it was saved any more" };
        return response.on_hover_text(format!("{why}\n{}", path.to_string_lossy()));
    }
    if response.middle_clicked() {
        sh.requests.push(Request::OpenTab(path.to_path_buf()));
    }
    if crate::github::is_github(path) {
        response.on_hover_text("Browse your repositories")
    } else if fsextra::is_virtual(path) {
        response
    } else {
        response.on_hover_text(path.to_string_lossy())
    }
}
