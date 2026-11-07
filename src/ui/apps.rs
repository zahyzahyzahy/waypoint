//! The Remove apps window: installed apps, and for one of them everything it keeps elsewhere,
//! each with why it's thought to belong to it. Only what's certain is ticked to begin with, and
//! nothing goes until it's confirmed; then it goes to the trash through the transfer list.

use std::sync::mpsc::{self, Receiver};

use eframe::egui::{self, Align, Button, Color32, Context, Layout, RichText, ScrollArea, Spinner, TextEdit, Ui};

use super::gid;

const TRASH: &str = if cfg!(windows) { "Recycle Bin" } else { "Trash" };
use crate::app::App;
use crate::apps::{self, Certainty, Leftover, Removal};
use crate::fsops::{self, Job, JobKind};

pub struct AppsState {
    apps: Vec<apps::App>,
    loading: Option<Receiver<Vec<apps::App>>>,
    search: String,
    /// The chosen app, by its place in `apps`; None while looking at what removed apps left.
    chosen: Option<usize>,
    found: Vec<(Leftover, bool)>,
    looking: Option<Receiver<Vec<Leftover>>>,
    /// Looking at what apps removed earlier left behind (Macs).
    orphans: bool,
    confirm: bool,
    note: Option<(String, bool)>,
    /// An uninstaller or Flatpak running in the background, to say how it went.
    removing: Option<Receiver<Result<String, String>>>,
}

impl AppsState {
    pub fn new(ctx: &Context) -> AppsState {
        let (tx, rx) = mpsc::channel();
        let wake = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(std::panic::catch_unwind(apps::installed).unwrap_or_default());
            wake.request_repaint();
        });
        AppsState { apps: Vec::new(), loading: Some(rx), search: String::new(), chosen: None, found: Vec::new(), looking: None, orphans: false, confirm: false, note: None, removing: None }
    }

    fn look(&mut self, ctx: &Context) {
        let (tx, rx) = mpsc::channel();
        let wake = ctx.clone();
        let work: Box<dyn FnOnce() -> Vec<Leftover> + Send> = if self.orphans {
            let apps = self.apps.clone();
            Box::new(move || apps::orphans(&apps))
        } else {
            let Some(app) = self.chosen.and_then(|at| self.apps.get(at)).cloned() else { return };
            let others = self.apps.clone();
            Box::new(move || apps::leftovers(&app, &others))
        };
        std::thread::spawn(move || {
            // Something odd on the disk that a reader can't handle shows as nothing found, not a
            // window waiting for ever.
            let _ = tx.send(std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).unwrap_or_default());
            wake.request_repaint();
        });
        self.found.clear();
        self.looking = Some(rx);
        self.confirm = false;
    }
}

pub fn window(app: &mut App, ctx: &Context) {
    let Some(mut state) = app.sh.apps.take() else { return };
    let p = app.sh.palette;
    if let Some(rx) = &state.loading {
        if let Ok(apps) = rx.try_recv() {
            state.apps = apps;
            state.loading = None;
        }
    }
    if let Some(rx) = &state.removing {
        if let Ok(outcome) = rx.try_recv() {
            state.removing = None;
            state.note = Some(match outcome {
                Ok(said) => (said, false),
                Err(why) => (why, true),
            });
        }
    }
    if let Some(rx) = &state.looking {
        if let Ok(found) = rx.try_recv() {
            state.found = found.into_iter().map(|item| {
                let ticked = item.ticked_at_first();
                (item, ticked)
            }).collect();
            state.looking = None;
        }
    }
    let mut open = true;
    let mut trash: Option<Vec<std::path::PathBuf>> = None;
    egui::Window::new("Remove apps")
        .id(gid("remove-apps"))
        .default_size([820.0, 520.0])
        .min_width(640.0)
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(ctx.content_rect().center())
        .collapsible(false)
        .open(&mut open)
        .show(ctx, |ui| {
            ui.columns(2, |columns| {
                list(&mut columns[0], &mut state, &p, ctx);
                details(&mut columns[1], &mut state, &p, ctx, &mut trash);
            });
        });
    if let Some(paths) = trash {
        let count = paths.len();
        app.sh.worker.submit(Job::new(JobKind::Trash, paths, None));
        state.note = Some((format!("{count} {} going to the {}. They can be put back from there; see Transfers.", if count == 1 { "item is" } else { "items are" }, TRASH), false));
        state.found.retain(|(_, ticked)| !ticked);
        state.confirm = false;
    }
    if open {
        app.sh.apps = Some(state);
    }
}

fn list(ui: &mut Ui, state: &mut AppsState, p: &crate::theme::Palette, ctx: &Context) {
    ui.add(TextEdit::singleline(&mut state.search).hint_text("Search apps").desired_width(f32::INFINITY));
    if cfg!(target_os = "macos") {
        let label = "What removed apps left behind";
        if ui.selectable_label(state.orphans, label).on_hover_text("Files in your Library named for apps that aren't installed any more").clicked() {
            state.orphans = !state.orphans;
            state.chosen = None;
            if state.orphans {
                state.look(ctx);
            } else {
                state.found.clear();
            }
        }
    }
    if state.loading.is_some() {
        ui.horizontal(|ui| {
            ui.add(Spinner::new());
            ui.label("Finding installed apps…");
        });
        return;
    }
    let words = state.search.to_lowercase();
    let mut picked = None;
    ScrollArea::vertical().id_salt("apps-list").auto_shrink([false, false]).show(ui, |ui| {
        for (at, app) in state.apps.iter().enumerate() {
            if !words.is_empty() && !app.name.to_lowercase().contains(&words) && !app.publisher.to_lowercase().contains(&words) {
                continue;
            }
            // Some names already end with their version.
            let text = if app.version.is_empty() || app.name.contains(&app.version) { app.name.clone() } else { format!("{}  {}", app.name, app.version) };
            let mut label = RichText::new(text);
            if app.is_protected() {
                label = label.color(p.faint);
            }
            if ui.selectable_label(state.chosen == Some(at), label).clicked() && state.chosen != Some(at) {
                picked = Some(at);
            }
        }
    });
    if let Some(at) = picked {
        state.chosen = Some(at);
        state.orphans = false;
        state.note = None;
        state.look(ctx);
    }
}

fn details(ui: &mut Ui, state: &mut AppsState, p: &crate::theme::Palette, ctx: &Context, trash: &mut Option<Vec<std::path::PathBuf>>) {
    let chosen = state.chosen.and_then(|at| state.apps.get(at)).cloned();
    if chosen.is_none() && !state.orphans {
        ui.label(RichText::new("Choose an app to see everything it keeps on this computer. Nothing is removed until you confirm, and then it goes to the trash, so it can be put back.").color(p.dim));
        return;
    }
    if let Some(app) = &chosen {
        ui.label(RichText::new(&app.name).size(16.0).strong());
        let mut facts = Vec::new();
        if !app.version.is_empty() {
            facts.push(format!("Version {}", app.version));
        }
        if !app.publisher.is_empty() {
            facts.push(app.publisher.clone());
        }
        if let Some(size) = app.size {
            facts.push(format!("about {}", fsops::format_size(size)));
        }
        if !facts.is_empty() {
            ui.label(RichText::new(facts.join(" · ")).color(p.dim));
        }
        if let Some(location) = &app.location {
            ui.add(egui::Label::new(RichText::new(location.display().to_string()).size(11.5).color(p.faint)).truncate());
        }
        match &app.removal {
            Removal::Protected(why) | Removal::PackageManager(why) => {
                ui.label(RichText::new(why).color(p.dim));
            }
            Removal::Uninstaller { .. } | Removal::Flatpak { .. } => {
                let word = if matches!(app.removal, Removal::Flatpak { .. }) { "Uninstall with Flatpak" } else { "Run its uninstaller" };
                ui.horizontal(|ui| {
                    let busy = state.removing.is_some();
                    if ui.add_enabled(!busy, Button::new(word)).on_hover_text("Removes the app the way the system expects. Then look for what it left.").clicked() {
                        let (tx, rx) = mpsc::channel();
                        let (app, wake) = (app.clone(), ctx.clone());
                        std::thread::spawn(move || {
                            let _ = tx.send(apps::run_removal(&app));
                            wake.request_repaint();
                        });
                        state.removing = Some(rx);
                        state.note = Some(("Removing…".into(), false));
                    }
                    if ui.button("Look again").on_hover_text("Looks for what it left, as after its uninstaller has run").clicked() {
                        state.look(ctx);
                    }
                });
            }
            Removal::Trash(_) => {}
        }
    } else {
        ui.label(RichText::new("What removed apps left behind").size(16.0).strong());
        ui.label(RichText::new("Named for apps that aren't installed now. Nothing here is ticked by itself: check each before removing it.").color(p.dim));
    }
    ui.separator();
    if state.looking.is_some() {
        ui.horizontal(|ui| {
            ui.add(Spinner::new());
            ui.label("Looking for its files…");
        });
        return;
    }
    if chosen.as_ref().is_some_and(apps::App::is_protected) {
        return;
    }
    if state.found.is_empty() {
        ui.label(RichText::new("Nothing found.").color(p.dim));
    }
    ScrollArea::vertical().id_salt("apps-found").max_height(ui.available_height() - 70.0).auto_shrink([false, true]).show(ui, |ui| {
        for (item, ticked) in &mut state.found {
            ui.horizontal(|ui| {
                ui.checkbox(ticked, "");
                let name = item.path.file_name().map_or_else(|| item.path.display().to_string(), |name| name.to_string_lossy().into_owned());
                ui.label(RichText::new(name).strong());
                let (badge, color) = match (item.certainty, item.shared) {
                    (_, true) => ("shared", p.danger),
                    (Certainty::Certain, false) => ("its own", p.accent),
                    (Certainty::Likely, false) => ("probably", p.dim),
                };
                ui.label(RichText::new(badge).size(11.0).color(color));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(fsops::format_size(item.size)).size(12.0).color(p.dim));
                });
            });
            ui.add(egui::Label::new(RichText::new(format!("{} — {}", item.why, item.path.display())).size(11.0).color(p.faint)).truncate());
        }
    });
    let chosen_items: Vec<&Leftover> = state.found.iter().filter(|(_, ticked)| *ticked).map(|(item, _)| item).collect();
    let total: u64 = chosen_items.iter().map(|item| item.size).sum();
    let uncertain = chosen_items.iter().filter(|item| item.certainty != Certainty::Certain || item.shared).count();
    ui.separator();
    if state.confirm {
        ui.label(RichText::new(format!("Move {} {} ({}) to the {}?", chosen_items.len(), if chosen_items.len() == 1 { "item" } else { "items" }, fsops::format_size(total), TRASH)).strong());
        if uncertain > 0 {
            ui.label(RichText::new(format!("{uncertain} of them {} only thought to belong to it. Make sure they're not something you still need.", if uncertain == 1 { "is" } else { "are" })).color(p.danger));
        }
        ui.horizontal(|ui| {
            if ui.add(Button::new(RichText::new(format!("Move to the {}", TRASH)).color(Color32::WHITE)).fill(p.danger)).clicked() {
                *trash = Some(chosen_items.iter().map(|item| item.path.clone()).collect());
            }
            if ui.button("Cancel").clicked() {
                state.confirm = false;
            }
        });
    } else {
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{} chosen, {} can be freed", chosen_items.len(), fsops::format_size(total))).color(p.dim));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add_enabled(!chosen_items.is_empty(), Button::new(format!("Move chosen to the {}…", TRASH))).clicked() {
                    state.confirm = true;
                }
            });
        });
    }
    if let Some((note, bad)) = &state.note {
        ui.label(RichText::new(note).color(if *bad { p.danger } else { p.dim }));
    }
}
