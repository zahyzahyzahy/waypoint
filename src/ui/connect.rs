//! The window for connecting to a shared folder on another computer.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};

use eframe::egui::{self, Align, Button, Context, Frame, Key, Layout, Margin, Modifiers, RichText, Spinner, TextEdit, Ui};

use super::gid;
use crate::app::{App, Modal, Request};
use crate::network::{self, ShareAddress};
use crate::settings::SavedShare;

pub enum ConnectOutcome {
    Connected(PathBuf),
    Shares(Vec<String>),
    Failed(String),
}

pub struct ConnectState {
    pub address: String,
    pub user: String,
    pub password: String,
    pub error: Option<String>,
    pub shares: Vec<String>,
    pub working: Option<(ShareAddress, Receiver<ConnectOutcome>)>,
    pub fresh: bool,
    /// On a Mac, listing failed and the person chose to let the Mac ask which share they want.
    pub let_system_pick: bool,
}

impl ConnectState {
    pub fn new(address: String, user: String) -> ConnectState {
        ConnectState { address, user, password: String::new(), error: None, shares: Vec::new(), working: None, fresh: true, let_system_pick: false }
    }

    /// Starts connecting in the background, since an unreachable computer can take a while to fail.
    pub fn start(&mut self, ctx: &Context) {
        self.error = None;
        let address = match network::parse_address(&self.address) {
            Ok(address) => address,
            Err(message) => {
                self.error = Some(message);
                return;
            }
        };
        let list_first = address.share.is_empty() && !self.let_system_pick;
        self.let_system_pick = false;
        if list_first {
            self.shares.clear();
        }
        let user = if self.user.trim().is_empty() { address.user.clone() } else { self.user.trim().to_owned() };
        let password = self.password.clone();
        let (tx, rx) = mpsc::channel();
        let wake = ctx.clone();
        let target = address.clone();
        std::thread::spawn(move || {
            let outcome = if list_first {
                // Development builds can test this window without a computer sharing folders.
                #[cfg(debug_assertions)]
                let listed = match std::env::var("WAYPOINT_FAKE_SHARES") {
                    Ok(names) => Ok(names.split(',').map(str::to_owned).collect()),
                    Err(_) => network::list_shares(&target.server, &user, &password),
                };
                #[cfg(not(debug_assertions))]
                let listed = network::list_shares(&target.server, &user, &password);
                match listed {
                    Ok(shares) if shares.is_empty() => ConnectOutcome::Failed("That computer isn't offering any shared folders you can see.".to_owned()),
                    Ok(shares) => ConnectOutcome::Shares(shares),
                    Err(message) => ConnectOutcome::Failed(message),
                }
            } else {
                match network::mount(&target, &user, &password) {
                    Ok(path) => ConnectOutcome::Connected(path),
                    Err(message) => ConnectOutcome::Failed(message),
                }
            };
            let _ = tx.send(outcome);
            wake.request_repaint();
        });
        self.working = Some((address, rx));
    }
}

pub fn connect_window(app: &mut App, ui: &mut Ui, mut state: ConnectState) -> Option<Modal> {
    let ctx = ui.ctx().clone();
    let p = app.sh.palette;
    let mut close = false;
    let mut connect = false;
    let mut picked: Option<String> = None;
    let mut add_all = false;
    let mut system_pick = false;

    if let Some((address, rx)) = &state.working {
        if let Ok(outcome) = rx.try_recv() {
            let address = address.clone();
            state.working = None;
            match outcome {
                ConnectOutcome::Connected(path) => {
                    app.finish_connecting(&address, state.user.trim(), path);
                    return None;
                }
                ConnectOutcome::Shares(shares) => state.shares = shares,
                ConnectOutcome::Failed(message) => state.error = (!message.is_empty()).then_some(message),
            }
        }
    }
    let busy = state.working.is_some();
    let address_id = gid("connect-address");

    egui::Modal::new(gid("connect-window")).frame(Frame::popup(&ctx.global_style()).fill(p.bar).inner_margin(Margin::same(16))).show(&ctx, |ui| {
        ui.set_width(420.0_f32.min(ctx.content_rect().width() - 80.0));
        ui.spacing_mut().item_spacing = egui::vec2(6.0, 8.0);
        ui.label(RichText::new("Connect to a shared folder").size(16.0).strong());
        ui.label(RichText::new("Address").color(p.dim));
        let response = ui.add_enabled(!busy, TextEdit::singleline(&mut state.address).id(address_id).hint_text("server/share").desired_width(f32::INFINITY));
        if state.fresh {
            state.fresh = false;
            response.request_focus();
        }
        ui.label(RichText::new("Also works as smb://server/share or \\\\server\\share. Just the computer's name lists all its folders.").size(11.5).color(p.faint));
        ui.horizontal(|ui| {
            let half = (ui.available_width() - 6.0) / 2.0;
            ui.vertical(|ui| {
                ui.set_width(half);
                ui.label(RichText::new("Name (optional)").color(p.dim));
                ui.add_enabled(!busy, TextEdit::singleline(&mut state.user).desired_width(f32::INFINITY));
            });
            ui.vertical(|ui| {
                ui.set_width(half);
                ui.label(RichText::new("Password (optional)").color(p.dim));
                ui.add_enabled(!busy, TextEdit::singleline(&mut state.password).password(true).desired_width(f32::INFINITY));
            });
        });
        let hint = if network::SYSTEM_ASKS_FOR_PASSWORD {
            "Leave these blank and your Mac will ask, and can keep the password in its Keychain. Waypoint never saves it."
        } else {
            "Leave these blank to use the name you signed in with. Waypoint never saves the password."
        };
        ui.label(RichText::new(hint).size(11.5).color(p.faint));
        if !state.shares.is_empty() {
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{} shared folders", state.shares.len())).color(p.dim));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let tip = "Lists them all under Network in the sidebar, ready to click";
                    add_all |= ui.add_enabled(!busy, Button::new("Add all to Network")).on_hover_text(tip).clicked();
                });
            });
            egui::ScrollArea::vertical().max_height(170.0).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                for share in &state.shares {
                    ui.horizontal(|ui| {
                        ui.label(share.as_str());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add_enabled(!busy, Button::new("Connect")).clicked() {
                                picked = Some(share.clone());
                            }
                        });
                    });
                }
            });
        }
        if let Some(error) = &state.error {
            ui.label(RichText::new(error).color(p.danger));
            if network::SYSTEM_PICKS_SHARE && network::parse_address(&state.address).is_ok_and(|address| address.share.is_empty()) {
                system_pick = ui.add_enabled(!busy, Button::new("Let the Mac ask")).clicked();
            }
        }
        ui.separator();
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            connect |= ui.add_enabled(!busy && !state.address.trim().is_empty(), Button::new("Connect")).clicked();
            close |= ui.button(if busy { "Stop waiting" } else { "Cancel" }).clicked();
            if busy {
                ui.add(Spinner::new().size(14.0));
                ui.label(RichText::new("Connecting…").color(p.dim));
            }
        });
    });

    if add_all {
        if let Ok(address) = network::parse_address(&state.address) {
            app.add_all_shares(&address.server, state.user.trim(), &state.shares);
        }
        return None;
    }
    if system_pick {
        state.let_system_pick = true;
        connect = true;
    }
    if let Some(share) = picked {
        if let Ok(address) = network::parse_address(&state.address) {
            state.address = format!("{}/{share}", address.server);
        }
        connect = true;
    }
    let (enter, escape) = ctx.input_mut(|i| (i.key_pressed(Key::Enter), i.consume_key(Modifiers::NONE, Key::Escape)));
    if escape || close {
        return None;
    }
    if (connect || enter) && !busy && !state.address.trim().is_empty() {
        state.start(&ctx);
    }
    Some(Modal::Connect(state))
}

impl App {
    /// Lists every share under Network, without connecting to any until it's clicked.
    fn add_all_shares(&mut self, server: &str, user: &str, shares: &[String]) {
        let mut added = 0;
        for share in shares {
            let address = format!("{server}/{share}");
            let key = address.to_lowercase();
            if !self.sh.shares.iter().any(|known| known.address.to_lowercase() == key) {
                self.sh.shares.push(SavedShare { address, user: user.to_owned() });
                added += 1;
            }
        }
        self.sh.say(format!("Added {added} shared folders from {server} to Network"), false);
    }

    fn finish_connecting(&mut self, address: &ShareAddress, user: &str, path: PathBuf) {
        // Connecting from just a computer's name: the Mac picked the share, so use where it landed.
        let plain = if address.share.is_empty() {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            format!("{}/{name}", address.server)
        } else {
            address.plain()
        };
        let key = plain.to_lowercase();
        if !self.sh.shares.iter().any(|share| share.address.to_lowercase() == key) {
            self.sh.shares.push(SavedShare { address: plain.clone(), user: user.to_owned() });
        }
        self.sh.mounted.insert(key, path.clone());
        self.sh.say(format!("Connected to {plain}"), false);
        self.sh.requests.push(Request::Navigate(path));
        self.sh.requests.push(Request::RefreshVolumes);
    }
}
