//! The Remote storage window: saved connections to SFTP, FTP, WebDAV and S3 servers, set up,
//! tested and opened from here. Passwords are kept in the system's password store when asked
//! (Windows Credential Manager, the Mac's Keychain), or only until Waypoint closes.

use std::sync::mpsc::{self, Receiver};

use eframe::egui::{self, Align, Button, Color32, Context, Layout, RichText, ScrollArea, Spinner, TextEdit, Ui};

use super::gid;
use crate::app::App;
use crate::remote::{self, Kind, Profile};

/// A connection being added or changed.
pub struct Editing {
    /// Which saved one it changes; None for a new one.
    pub of: Option<String>,
    pub profile: Profile,
    pub secret: String,
    pub port_text: String,
}

pub struct ManagerState {
    pub selected: Option<String>,
    pub editing: Option<Editing>,
    /// Asking for the password of a connection before opening it.
    pub asking: Option<(String, String, bool)>,
    pub note: Option<(String, bool)>,
    pub testing: Option<Receiver<Result<usize, String>>>,
    /// Opening a connection: checked in the background, then opened in a tab.
    pub opening: Option<(String, Receiver<Result<usize, String>>)>,
}

impl ManagerState {
    pub fn new() -> ManagerState {
        ManagerState { selected: None, editing: None, asking: None, note: None, testing: None, opening: None }
    }

    /// Opens on a new connection's form.
    pub fn adding() -> ManagerState {
        let mut state = ManagerState::new();
        state.editing = Some(Editing { of: None, profile: Profile::new(Kind::Sftp), secret: String::new(), port_text: String::new() });
        state
    }
}

/// Opens a saved connection in the active panel, asking for its password first if none is known.
pub fn open_connection(app: &mut App, name: &str, ctx: &Context) {
    let Some(profile) = app.sh.settings.remotes.iter().find(|profile| profile.name == name).cloned() else { return };
    // SFTP can sign in with keys or the agent alone, so it's tried without a password.
    if remote::secret(name).is_some() || profile.kind == Kind::Sftp {
        app.go(profile.place(), ctx);
        return;
    }
    let mut state = app.sh.remote_manager.take().unwrap_or_else(ManagerState::new);
    state.selected = Some(name.to_owned());
    state.asking = Some((name.to_owned(), String::new(), profile.remember && remote::can_remember()));
    app.sh.remote_manager = Some(state);
}

pub fn window(app: &mut App, ctx: &Context) {
    let Some(mut state) = app.sh.remote_manager.take() else { return };
    let p = app.sh.palette;
    let mut open = true;
    let mut go_to: Option<String> = None;

    if let Some(rx) = &state.testing {
        if let Ok(outcome) = rx.try_recv() {
            state.testing = None;
            state.note = Some(match outcome {
                Ok(count) => (format!("Connected. {count} {} at the top.", if count == 1 { "item" } else { "items" }), false),
                Err(why) => (why, true),
            });
        }
    }
    if let Some((name, rx)) = &state.opening {
        if let Ok(outcome) = rx.try_recv() {
            let name = name.clone();
            state.opening = None;
            match outcome {
                Ok(_) => go_to = Some(name),
                Err(why) => {
                    // A refused sign-in isn't kept, so the next try asks again.
                    if why.contains("refused the sign-in") || why.contains("secret key") {
                        remote::forget_secret(&name);
                    }
                    state.note = Some((why, true));
                }
            }
        }
    }

    egui::Window::new("Remote storage")
        .id(gid("remote-storage"))
        .default_size([640.0, 440.0])
        .min_width(520.0)
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(ctx.content_rect().center())
        .collapsible(false)
        .open(&mut open)
        .show(ctx, |ui| {
            if state.editing.is_some() {
                editor(app, ui, &mut state, &p);
            } else if state.asking.is_some() {
                ask_password(ui, &mut state, &p, &app.sh.settings.remotes, ctx);
            } else {
                list(app, ui, &mut state, &p, ctx);
            }
            if let Some((note, bad)) = &state.note {
                ui.separator();
                ui.label(RichText::new(note).color(if *bad { p.danger } else { p.dim }));
            }
        });
    if let Some(name) = go_to {
        if let Some(profile) = app.sh.settings.remotes.iter().find(|profile| profile.name == name).cloned() {
            app.go(profile.place(), ctx);
            open = false;
        }
    }
    if open {
        app.sh.remote_manager = Some(state);
    }
}

fn list(app: &mut App, ui: &mut Ui, state: &mut ManagerState, p: &crate::theme::Palette, ctx: &Context) {
    ui.label(RichText::new("Browse files on servers like folders here: copy to and from them, rename, make folders and delete. Copies go through Transfers, as local ones do.").size(12.0).color(p.dim));
    ui.add_space(4.0);
    let remotes = app.sh.settings.remotes.clone();
    if remotes.is_empty() {
        ui.label("No connections yet.");
    }
    ScrollArea::vertical().max_height(220.0).auto_shrink([false, true]).show(ui, |ui| {
        for profile in &remotes {
            let chosen = state.selected.as_deref() == Some(profile.name.as_str());
            let response = ui.selectable_label(chosen, RichText::new(format!("{}    {}", profile.name, profile.summary())));
            if response.clicked() {
                state.selected = Some(profile.name.clone());
                state.note = None;
            }
            if response.double_clicked() {
                start_opening(state, profile, ctx);
            }
            if let Some(warning) = profile.warning() {
                if chosen {
                    ui.label(RichText::new(warning).size(11.5).color(p.danger));
                }
            }
        }
    });
    ui.add_space(6.0);
    let chosen = state.selected.clone().and_then(|name| remotes.iter().find(|profile| profile.name == name).cloned());
    let busy = state.opening.is_some();
    ui.horizontal(|ui| {
        if ui.button("Add…").clicked() {
            *state = ManagerState { note: None, ..ManagerState::adding() };
        }
        ui.add_enabled_ui(chosen.is_some() && !busy, |ui| {
            if ui.button("Open").on_hover_text("Opens it in the active panel").clicked() {
                if let Some(profile) = &chosen {
                    start_opening(state, profile, ctx);
                }
            }
            if ui.button("Edit…").clicked() {
                if let Some(profile) = &chosen {
                    state.editing = Some(Editing { of: Some(profile.name.clone()), profile: profile.clone(), secret: String::new(), port_text: if profile.port == 0 { String::new() } else { profile.port.to_string() } });
                    state.note = None;
                }
            }
            if ui.button("Forget password").on_hover_text("Removes it from this computer; it's asked for next time").clicked() {
                if let Some(profile) = &chosen {
                    remote::forget_secret(&profile.name);
                    state.note = Some(("Forgotten. It'll be asked for next time.".into(), false));
                }
            }
            if ui.button(RichText::new("Remove").color(p.danger)).clicked() {
                if let Some(profile) = &chosen {
                    remote::forget_secret(&profile.name);
                    app.sh.settings.remotes.retain(|other| other.name != profile.name);
                    state.selected = None;
                    state.note = Some((format!("Removed \"{}\". Nothing on the server was touched.", profile.name), false));
                }
            }
        });
        if busy {
            ui.add(Spinner::new());
            ui.label("Connecting…");
        }
    });
}

/// Checks a connection in the background before opening it, so a wrong password or an
/// unreachable server is said here rather than as an empty folder.
fn start_opening(state: &mut ManagerState, profile: &Profile, ctx: &Context) {
    let secret = remote::secret(&profile.name);
    if secret.is_none() && profile.kind != Kind::Sftp {
        state.asking = Some((profile.name.clone(), String::new(), profile.remember && remote::can_remember()));
        return;
    }
    let (tx, rx) = mpsc::channel();
    let (profile, wake) = (profile.clone(), ctx.clone());
    std::thread::spawn(move || {
        let _ = tx.send(remote::test(&profile, secret));
        wake.request_repaint();
    });
    state.note = None;
    state.opening = Some((profile_name(state), rx));
}

fn profile_name(state: &ManagerState) -> String {
    state.selected.clone().or_else(|| state.asking.as_ref().map(|(name, _, _)| name.clone())).unwrap_or_default()
}

fn ask_password(ui: &mut Ui, state: &mut ManagerState, p: &crate::theme::Palette, remotes: &[Profile], ctx: &Context) {
    let Some((name, mut secret, mut remember)) = state.asking.take() else { return };
    let Some(profile) = remotes.iter().find(|profile| profile.name == name).cloned() else { return };
    let what = if profile.kind == Kind::S3 { "secret key" } else { "password" };
    ui.label(RichText::new(format!("Connect to {}", profile.name)).size(15.0).strong());
    ui.label(RichText::new(profile.summary()).color(p.dim));
    let field = ui.add(TextEdit::singleline(&mut secret).password(true).hint_text(format!("The {what}")).desired_width(f32::INFINITY));
    if !field.has_focus() && secret.is_empty() {
        field.request_focus();
    }
    let can = remote::can_remember();
    ui.add_enabled(can, egui::Checkbox::new(&mut remember, if cfg!(windows) { "Remember it in Windows Credential Manager" } else { "Remember it in the Keychain" }));
    if !can {
        ui.label(RichText::new("It's kept only until Waypoint closes: there's no password store Waypoint can use here.").size(11.5).color(p.faint));
    }
    let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    let mut cancel = false;
    let mut connect = enter;
    ui.horizontal(|ui| {
        connect |= ui.add_enabled(!secret.is_empty(), Button::new("Connect")).clicked();
        cancel = ui.button("Cancel").clicked();
    });
    if cancel {
        return;
    }
    if connect && !secret.is_empty() {
        let profile = Profile { remember, ..profile };
        match remote::set_secret(&profile, &secret) {
            Ok(()) => {
                state.selected = Some(profile.name.clone());
                start_opening(state, &profile, ctx);
            }
            Err(why) => state.note = Some((why, true)),
        }
        return;
    }
    state.asking = Some((name, secret, remember));
}

fn editor(app: &mut App, ui: &mut Ui, state: &mut ManagerState, p: &crate::theme::Palette) {
    let Some(mut editing) = state.editing.take() else { return };
    let creating = editing.of.is_none();
    ui.label(RichText::new(if creating { "Add a connection" } else { "Change a connection" }).size(15.0).strong());
    let profile = &mut editing.profile;
    egui::Grid::new(gid("remote-form")).num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
        ui.label("Kind");
        egui::ComboBox::from_id_salt(gid("remote-kind")).selected_text(profile.kind.label()).show_ui(ui, |ui| {
            for kind in Kind::ALL {
                ui.selectable_value(&mut profile.kind, kind, kind.label());
            }
        });
        ui.end_row();
        ui.label("Name");
        ui.add(TextEdit::singleline(&mut profile.name).hint_text("Work files").desired_width(260.0));
        ui.end_row();
        ui.label(if profile.kind == Kind::S3 { "Endpoint" } else { "Server" });
        ui.add(TextEdit::singleline(&mut profile.host).hint_text(if profile.kind == Kind::S3 { "s3.eu-west-1.amazonaws.com" } else { "files.example.com" }).desired_width(260.0));
        ui.end_row();
        ui.label("Port");
        ui.add(TextEdit::singleline(&mut editing.port_text).hint_text(format!("{} (the usual)", Profile { port: 0, ..profile.clone() }.port_or_default())).desired_width(120.0));
        ui.end_row();
        ui.label(if profile.kind == Kind::S3 { "Access key" } else { "User name" });
        ui.add(TextEdit::singleline(&mut profile.user).desired_width(260.0));
        ui.end_row();
        ui.label(match profile.kind {
            Kind::S3 => "Secret key",
            Kind::Sftp if !profile.key_file.trim().is_empty() => "Key passphrase",
            _ => "Password",
        });
        let hint = if creating { "" } else { "Leave empty to keep the saved one" };
        ui.add(TextEdit::singleline(&mut editing.secret).password(true).hint_text(hint).desired_width(260.0));
        ui.end_row();
        if profile.kind == Kind::Sftp {
            ui.label("Key file");
            ui.add(TextEdit::singleline(&mut profile.key_file).hint_text("Optional, such as ~/.ssh/id_ed25519").desired_width(260.0));
            ui.end_row();
        }
        ui.label(if profile.kind == Kind::S3 { "Bucket" } else { "Start in" });
        ui.add(TextEdit::singleline(&mut profile.start).hint_text(if profile.kind == Kind::S3 { "my-bucket, or my-bucket/folder" } else { "Optional folder, such as /home/sam" }).desired_width(260.0));
        ui.end_row();
        if profile.kind == Kind::S3 {
            ui.label("Region");
            ui.add(TextEdit::singleline(&mut profile.region).hint_text("us-east-1").desired_width(160.0));
            ui.end_row();
        }
        if profile.kind != Kind::Sftp {
            ui.label("Security");
            ui.checkbox(&mut profile.secure, if profile.kind == Kind::Ftp { "Use FTPS (TLS)" } else { "Use HTTPS" });
            ui.end_row();
        }
        ui.label("");
        let can = remote::can_remember();
        ui.add_enabled(can, egui::Checkbox::new(&mut profile.remember, "Remember the password on this computer"));
        ui.end_row();
    });
    editing.profile.port = editing.port_text.trim().parse().unwrap_or(0);
    if let Some(warning) = editing.profile.warning() {
        ui.label(RichText::new(warning).size(12.0).color(p.danger));
    }
    if editing.profile.kind == Kind::Sftp {
        ui.label(RichText::new("Uses your computer's own SSH: its keys, agent and known servers. A server is trusted the first time; one whose identity changes later is refused.").size(11.5).color(p.faint));
    }
    if !remote::can_remember() {
        ui.label(RichText::new("Passwords are kept only until Waypoint closes here, as there's no password store it can use.").size(11.5).color(p.faint));
    }
    ui.add_space(4.0);
    let mut done = false;
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let save = ui.add(Button::new(RichText::new("Save").color(Color32::WHITE)).fill(p.accent));
        if ui.button("Cancel").clicked() {
            done = true;
        }
        let testing = state.testing.is_some();
        if ui.add_enabled(!testing, Button::new("Test")).clicked() {
            let secret = if editing.secret.is_empty() { editing.of.as_deref().and_then(remote::secret) } else { Some(editing.secret.clone()) };
            let (tx, rx) = mpsc::channel();
            let (profile, wake) = (editing.profile.clone(), ui.ctx().clone());
            std::thread::spawn(move || {
                let _ = tx.send(remote::test(&profile, secret));
                wake.request_repaint();
            });
            state.testing = Some(rx);
            state.note = None;
        }
        if testing {
            ui.add(Spinner::new());
        }
        if save.clicked() {
            match save_profile(app, &editing) {
                Ok(()) => {
                    state.selected = Some(editing.profile.name.clone());
                    state.note = Some((format!("Saved \"{}\".", editing.profile.name), false));
                    done = true;
                }
                Err(why) => state.note = Some((why, true)),
            }
        }
    });
    if !done {
        state.editing = Some(editing);
    }
}

fn save_profile(app: &mut App, editing: &Editing) -> Result<(), String> {
    let mut profile = editing.profile.clone();
    profile.name = profile.name.trim().to_owned();
    profile.host = profile.host.trim().to_owned();
    if let Some(problem) = profile.problem() {
        return Err(problem.to_owned());
    }
    let taken = app.sh.settings.remotes.iter().any(|other| other.name == profile.name && Some(&other.name) != editing.of.as_ref());
    if taken {
        return Err("There's already a connection with that name.".into());
    }
    if !remote::can_remember() {
        profile.remember = false;
    }
    if let Some(old) = &editing.of {
        if *old != profile.name || !profile.remember {
            // Renamed, or not to be remembered any more: the old saved password goes.
            let kept = remote::secret(old);
            remote::forget_secret(old);
            if let (Some(kept), true) = (kept, editing.secret.is_empty()) {
                remote::set_secret(&Profile { remember: profile.remember, ..profile.clone() }, &kept)?;
            }
        }
    }
    if !editing.secret.is_empty() {
        remote::set_secret(&profile, &editing.secret)?;
    }
    match &editing.of {
        Some(old) => {
            if let Some(slot) = app.sh.settings.remotes.iter_mut().find(|other| other.name == *old) {
                *slot = profile;
            }
        }
        None => app.sh.settings.remotes.push(profile),
    }
    Ok(())
}
