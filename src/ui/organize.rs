//! The Organize window: the rules, a form for editing one, and a preview of exactly what they
//! would do to a folder. Nothing is touched until Apply.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use eframe::egui::{self, Align, Button, ComboBox, Frame, Key, Layout, Margin, Modifiers, RichText, ScrollArea, TextEdit, Ui};

use super::gid;
use crate::app::{App, Modal};
use crate::organize::{self, FileKind, Plan, Rule, RuleAction, Scanned};

/// The most rows the preview lists; the summary still counts them all.
const SHOWN_ROWS: usize = 2000;

/// How long typing has to pause before the folder is read again.
const SETTLE: Duration = Duration::from_millis(300);

/// What the preview was worked out for, so it's done again whenever any of it changes.
type PlanKey = (Vec<Rule>, String, bool, bool);

/// What a scan was for: the folder, subfolders too, and hidden files too.
type ScanKey = (String, bool, bool);

fn scan_key(key: &PlanKey) -> ScanKey {
    (key.1.trim().to_owned(), key.2, key.3)
}

/// What the preview's thread sends back: the plan, and the files it read, if it read them.
struct Worked {
    scanned: Option<(ScanKey, Arc<Scanned>)>,
    plan: Result<Plan, String>,
}

/// A preview being worked out, and the flag that tells it to give up once it's out of date.
struct Running {
    key: PlanKey,
    rx: Receiver<Worked>,
    stop: Arc<AtomicBool>,
}

pub struct OrganizeState {
    pub folder: String,
    pub subfolders: bool,
    /// A rule being edited: its place in the list, or None for a new one, and the changes so far.
    editing: Option<(Option<usize>, Rule)>,
    plan: Option<(PlanKey, Result<Plan, String>)>,
    running: Option<Running>,
    /// The files last read, so changing a rule only plans again without reading the folder.
    scanned: Option<(ScanKey, Arc<Scanned>)>,
    /// What the window last asked for and since when, so a preview starts once typing pauses.
    changed: Option<(PlanKey, Instant)>,
    fresh: bool,
}

impl OrganizeState {
    pub fn new(folder: &Path) -> OrganizeState {
        OrganizeState { folder: folder.to_string_lossy().into_owned(), subfolders: false, editing: None, plan: None, running: None, scanned: None, changed: None, fresh: true }
    }
}

impl Drop for OrganizeState {
    /// A closed window's preview is no use to anyone, so its thread stops reading.
    fn drop(&mut self) {
        if let Some(running) = &self.running {
            running.stop.store(true, Ordering::Relaxed);
        }
    }
}

/// Works out the preview on its own thread, since it reads the whole folder, unless the files it
/// needs were read already.
fn start_plan(key: PlanKey, scanned: Option<Arc<Scanned>>, ctx: &egui::Context) -> Running {
    let (tx, rx) = std::sync::mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let wake = ctx.clone();
    let (thread_key, thread_stop) = (key.clone(), stop.clone());
    std::thread::spawn(move || {
        let read_for = scan_key(&thread_key);
        let (rules, folder, subfolders, hidden) = thread_key;
        let folder = PathBuf::from(folder.trim());
        let mut fresh = None;
        let plan = if folder.as_os_str().is_empty() || crate::fsextra::is_virtual(&folder) || !folder.is_dir() {
            Err("Choose a folder on this computer to organize.".to_owned())
        } else {
            let reused = scanned.is_some();
            let files = match scanned {
                Some(files) => Ok(files),
                None => organize::scan_until(&folder, subfolders, hidden, &thread_stop).map(Arc::new),
            };
            files.and_then(|files| {
                if !reused {
                    fresh = Some((read_for, files.clone()));
                }
                organize::plan_until(&rules, &files.files, &folder, SystemTime::now(), &thread_stop).map(|plan| Plan { partial: files.cut, ..plan })
            })
        };
        if !thread_stop.load(Ordering::Relaxed) {
            let _ = tx.send(Worked { scanned: fresh, plan });
            wake.request_repaint();
        }
    });
    Running { key, rx, stop }
}

pub fn organize_window(app: &mut App, ui: &mut Ui, mut state: Box<OrganizeState>) -> Option<Modal> {
    let ctx = ui.ctx().clone();
    let p = app.sh.palette;
    let key: PlanKey = (app.sh.settings.organize_rules.clone(), state.folder.clone(), state.subfolders, app.sh.settings.show_hidden);

    if let Some(running) = &state.running {
        if let Ok(worked) = running.rx.try_recv() {
            if worked.scanned.is_some() {
                state.scanned = worked.scanned;
            }
            state.plan = Some((running.key.clone(), worked.plan));
            state.running = None;
        }
    }
    let current = state.plan.as_ref().is_some_and(|(planned_for, _)| *planned_for == key);
    let waiting = state.running.as_ref().is_some_and(|running| running.key == key);
    if !current && !waiting && state.editing.is_none() {
        let since = match &state.changed {
            Some((asked, since)) if *asked == key => *since,
            _ => {
                let now = Instant::now();
                state.changed = Some((key.clone(), now));
                now
            }
        };
        // The first preview starts at once; later ones wait for typing to pause.
        let first = state.plan.is_none() && state.running.is_none();
        let wait = SETTLE.saturating_sub(since.elapsed());
        if first || wait.is_zero() {
            if let Some(old) = state.running.take() {
                old.stop.store(true, Ordering::Relaxed);
            }
            let read = state.scanned.as_ref().filter(|(read_for, _)| *read_for == scan_key(&key)).map(|(_, files)| files.clone());
            state.running = Some(start_plan(key.clone(), read, &ctx));
        } else {
            ctx.request_repaint_after(wait);
        }
    }
    if state.running.is_some() {
        ctx.request_repaint_after(Duration::from_millis(100));
    }

    let (mut close, mut apply) = (false, false);
    let width = 760.0_f32.min(ctx.content_rect().width() - 60.0);
    let height = (ctx.content_rect().height() - 120.0).max(300.0);
    egui::Modal::new(gid("organize")).frame(Frame::popup(&ctx.global_style()).fill(p.bar).inner_margin(Margin::same(16))).show(&ctx, |ui| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
        ui.label(RichText::new("Organize files").size(16.0).strong());
        ui.label(RichText::new("Rules move, copy or rename files. Nothing changes until you press Apply, and every change can be undone from Transfers.").size(12.0).color(p.dim));
        if let Some((at, rule)) = &mut state.editing {
            let (save, cancel) = rule_form(ui, &p, rule, &mut state.fresh);
            if save {
                let rules = &mut app.sh.settings.organize_rules;
                match *at {
                    Some(index) if index < rules.len() => rules[index] = rule.clone(),
                    _ => rules.push(rule.clone()),
                }
                state.editing = None;
            } else if cancel {
                state.editing = None;
            }
            return;
        }
        ui.horizontal(|ui| {
            ui.label("Folder");
            let field = ui.add(TextEdit::singleline(&mut state.folder).desired_width(ui.available_width() - 190.0));
            if std::mem::take(&mut state.fresh) && state.folder.is_empty() {
                field.request_focus();
            }
            if ui.button("This folder").on_hover_text("The folder open in the panel").clicked() {
                state.folder = app.pane().dir.to_string_lossy().into_owned();
            }
            ui.checkbox(&mut state.subfolders, "Subfolders too");
        });
        ui.separator();
        rule_list(ui, app, &mut state);
        ui.separator();
        let ready = preview(ui, &p, &state, &key, height);
        ui.separator();
        ui.horizontal(|ui| ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let label = match ready {
                Some(count) => format!("Apply to {count} {}", if count == 1 { "file" } else { "files" }),
                None => "Apply".to_owned(),
            };
            // Only the button applies (clicked, or Enter while it has the focus): a plan can move
            // thousands of files, so a stray Enter after saving a rule mustn't set it off.
            apply |= ui.add_enabled(ready.is_some(), Button::new(label)).on_hover_text("Sends the moves, copies and renames to Transfers").clicked();
            close |= ui.button("Close").clicked();
        }));
    });

    let escape = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
    if escape {
        if state.editing.is_some() {
            state.editing = None;
            return Some(Modal::Organize(state));
        }
        return None;
    }
    if close {
        return None;
    }
    let ready = state.editing.is_none() && state.plan.as_ref().is_some_and(|(planned_for, plan)| *planned_for == key && plan.as_ref().is_ok_and(|plan| !plan.items.is_empty()));
    if apply && ready {
        if let Some((_, Ok(plan))) = state.plan.take() {
            app.apply_organize(&plan, &ctx);
        }
        return None;
    }
    Some(Modal::Organize(state))
}

fn rule_list(ui: &mut Ui, app: &mut App, state: &mut OrganizeState) {
    let p = app.sh.palette;
    let rules = &mut app.sh.settings.organize_rules;
    ui.label(RichText::new("Rules, checked in order. The first that matches a file decides.").size(12.0).color(p.dim));
    if rules.is_empty() {
        ui.label(RichText::new("No rules yet. Add one, or start from a ready-made one.").color(p.faint));
    }
    let count = rules.len();
    let now = SystemTime::now();
    let mut change: Option<(usize, &str)> = None;
    ScrollArea::vertical().id_salt("organize-rules").max_height(150.0).auto_shrink([false, true]).show(ui, |ui| {
        for (index, rule) in rules.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.checkbox(&mut rule.enabled, "").on_hover_text("Use this rule");
                let what = match rule.action {
                    RuleAction::Rename => format!("Rename to {}", rule.rename),
                    action if rule.rename.trim().is_empty() => format!("{} to {}", action.label(), rule.folder),
                    action => format!("{} to {}, named {}", action.label(), rule.folder, rule.rename),
                };
                let color = if rule.enabled { p.text } else { p.faint };
                ui.add(egui::Label::new(RichText::new(&rule.name).strong().color(color)).truncate()).on_hover_text(conditions_text(rule));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.small_button("Delete").clicked() {
                        change = Some((index, "delete"));
                    }
                    if ui.add_enabled(index + 1 < count, Button::new("Down").small()).on_hover_text("Check later").clicked() {
                        change = Some((index, "down"));
                    }
                    if ui.add_enabled(index > 0, Button::new("Up").small()).on_hover_text("Check sooner").clicked() {
                        change = Some((index, "up"));
                    }
                    if ui.small_button("Edit").clicked() {
                        change = Some((index, "edit"));
                    }
                    if let Some(problem) = rule.problem(now).filter(|_| rule.enabled) {
                        ui.label(RichText::new("Needs a fix").size(12.0).color(p.danger)).on_hover_text(problem);
                    }
                    ui.add(egui::Label::new(RichText::new(what).size(12.0).color(p.dim)).truncate());
                });
            });
        }
    });
    match change {
        Some((index, "delete")) => {
            rules.remove(index);
        }
        Some((index, "up")) if index > 0 => rules.swap(index, index - 1),
        Some((index, "down")) if index + 1 < rules.len() => rules.swap(index, index + 1),
        Some((index, "edit")) => {
            state.editing = Some((Some(index), rules[index].clone()));
            state.fresh = true;
        }
        _ => {}
    }
    ui.horizontal(|ui| {
        if ui.button("Add a rule").clicked() {
            state.editing = Some((None, Rule::default()));
            state.fresh = true;
        }
        ui.menu_button("Add a ready-made rule", |ui| {
            for preset in organize::presets() {
                if ui.button(&preset.name).on_hover_text(conditions_text(&preset)).clicked() {
                    state.editing = Some((None, preset));
                    state.fresh = true;
                    ui.close();
                }
            }
        });
    });
}

/// What a rule looks for, in a line.
fn conditions_text(rule: &Rule) -> String {
    let mut parts = Vec::new();
    let mut add = |label: &str, value: &str| {
        if !value.trim().is_empty() {
            parts.push(format!("{label} {}", value.trim()));
        }
    };
    add("named", &rule.pattern);
    add("ending in", &rule.extensions);
    add("at least", &rule.min_size);
    add("at most", &rule.max_size);
    add("modified from", &rule.modified_after);
    add("modified before", &rule.modified_before);
    add("created from", &rule.created_after);
    add("created before", &rule.created_before);
    add("in", &rule.source);
    if let Some(kind) = rule.kind {
        parts.insert(0, kind.label().to_lowercase());
    }
    if parts.is_empty() {
        "Every file".to_owned()
    } else {
        format!("Files: {}", parts.join(", "))
    }
}

/// The form for one rule. Gives back whether to save it, and whether to give up.
fn rule_form(ui: &mut Ui, p: &crate::theme::Palette, rule: &mut Rule, fresh: &mut bool) -> (bool, bool) {
    let field = |ui: &mut Ui, label: &str, text: &mut String, hint: &str| {
        ui.label(label);
        ui.add(TextEdit::singleline(text).hint_text(hint).desired_width(f32::INFINITY))
    };
    egui::Grid::new("organize-rule-form").num_columns(2).spacing([10.0, 6.0]).min_col_width(120.0).show(ui, |ui| {
        let name = field(ui, "Rule name", &mut rule.name, "Pictures by month");
        if std::mem::take(fresh) {
            name.request_focus();
        }
        ui.end_row();
        ui.label(RichText::new("Files it's for").strong());
        ui.label(RichText::new("Leave a box empty to ignore it").size(12.0).color(p.faint));
        ui.end_row();
        field(ui, "Name matches", &mut rule.pattern, "*.jpg; IMG_*");
        ui.end_row();
        field(ui, "Extensions", &mut rule.extensions, "jpg, png, heic");
        ui.end_row();
        ui.label("Kind");
        ComboBox::from_id_salt("organize-kind").selected_text(rule.kind.map_or("Any kind", FileKind::label)).show_ui(ui, |ui| {
            ui.selectable_value(&mut rule.kind, None, "Any kind");
            for kind in FileKind::ALL {
                ui.selectable_value(&mut rule.kind, Some(kind), kind.label());
            }
        });
        ui.end_row();
        ui.label("Size");
        ui.horizontal(|ui| {
            ui.add(TextEdit::singleline(&mut rule.min_size).hint_text("1 MB").desired_width(140.0));
            ui.label("to");
            ui.add(TextEdit::singleline(&mut rule.max_size).hint_text("2 GB").desired_width(140.0));
        });
        ui.end_row();
        ui.label("Modified");
        ui.horizontal(|ui| {
            ui.add(TextEdit::singleline(&mut rule.modified_after).hint_text("from 2026-01-01").desired_width(140.0));
            ui.label("until before");
            ui.add(TextEdit::singleline(&mut rule.modified_before).hint_text("30d").desired_width(140.0));
        });
        ui.end_row();
        ui.label("Created");
        ui.horizontal(|ui| {
            ui.add(TextEdit::singleline(&mut rule.created_after).hint_text("from 2026-01-01").desired_width(140.0));
            ui.label("until before");
            ui.add(TextEdit::singleline(&mut rule.created_before).hint_text("2026-07-01").desired_width(140.0));
        });
        ui.end_row();
        field(ui, "Only in folder", &mut rule.source, "Any folder");
        ui.end_row();
        ui.label(RichText::new("What happens").strong());
        ui.horizontal(|ui| {
            for action in [RuleAction::Move, RuleAction::Copy, RuleAction::Rename] {
                ui.selectable_value(&mut rule.action, action, action.label());
            }
        });
        ui.end_row();
        if rule.action != RuleAction::Rename {
            field(ui, "To folder", &mut rule.folder, "Pictures/{year}/{month}");
            ui.end_row();
        }
        field(ui, "New name", &mut rule.rename, if rule.action == RuleAction::Rename { "{name} {date:yyyy-MM-dd}.{ext}" } else { "Keep the name" });
        ui.end_row();
    });
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Add to the name:").size(12.0).color(p.dim));
        for token in ["{name}", "{ext}", "{kind}", "{year}", "{month}", "{day}", "{date:yyyy-MM-dd}", "{created:yyyy}", "{parent}"] {
            if ui.small_button(token).clicked() {
                rule.rename.push_str(token);
            }
        }
    });
    if rule.action != RuleAction::Rename {
        ui.checkbox(&mut rule.create_folders, "Make folders that don't exist yet");
    }
    ui.label(RichText::new("Folders can use the same pieces as names. A relative folder is inside the one being organized. Dates come from when a file was last modified, unless {created} is used.").size(11.5).color(p.faint));
    let problem = rule.problem(SystemTime::now());
    if let Some(problem) = &problem {
        ui.label(RichText::new(problem).color(p.danger));
    }
    let (mut save, mut cancel) = (false, false);
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        save = ui.add_enabled(problem.is_none(), Button::new("Save rule")).clicked();
        cancel = ui.button("Cancel").clicked();
    });
    (save, cancel)
}

/// Shows the plan. Gives back how many files Apply would act on, once it's ready.
fn preview(ui: &mut Ui, p: &crate::theme::Palette, state: &OrganizeState, key: &PlanKey, height: f32) -> Option<usize> {
    let current = state.plan.as_ref().filter(|(planned_for, _)| planned_for == key);
    let Some((_, outcome)) = current else {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Working out what would happen…");
        });
        return None;
    };
    let plan = match outcome {
        Ok(plan) => plan,
        Err(problem) => {
            ui.label(RichText::new(problem).color(p.danger));
            return None;
        }
    };
    let base = PathBuf::from(state.folder.trim());
    let shown = |path: &Path| path.strip_prefix(&base).map_or_else(|_| path.to_string_lossy().into_owned(), |rest| rest.to_string_lossy().into_owned());
    ui.label(RichText::new(format!("{} of {} files", plan.summary(), plan.files)).strong());
    if plan.partial {
        ui.label(RichText::new(format!("The folder holds more than {} files, so only the first {} were looked at. Organize again afterwards for the rest.", organize::MOST_FILES, organize::MOST_FILES)).size(12.0).color(p.danger));
    }
    let mut notes = Vec::new();
    if plan.collisions() > 0 {
        notes.push(format!("{} would land on a name that's taken, so they get a copy name. Nothing is replaced.", plan.collisions()));
    }
    if plan.conflicts() > 0 {
        notes.push(format!("{} match more than one rule; the first rule wins.", plan.conflicts()));
    }
    if plan.in_place > 0 {
        notes.push(format!("{} are already where their rule puts them.", plan.in_place));
    }
    if plan.unmatched > 0 {
        notes.push(format!("{} match no rule and stay as they are.", plan.unmatched));
    }
    for note in notes {
        ui.label(RichText::new(note).size(12.0).color(p.dim));
    }
    for (name, problem) in &plan.broken {
        ui.label(RichText::new(format!("\"{name}\" is skipped: {problem}")).size(12.0).color(p.danger));
    }
    let rows_height = (height - 420.0).max(120.0);
    ScrollArea::vertical().id_salt("organize-preview").max_height(rows_height).auto_shrink([false, true]).show(ui, |ui| {
        for item in plan.items.iter().take(SHOWN_ROWS) {
            ui.horizontal(|ui| {
                let verb = match item.action {
                    RuleAction::Move => "moves to",
                    RuleAction::Copy => "is copied to",
                    RuleAction::Rename => "becomes",
                };
                ui.add(egui::Label::new(RichText::new(shown(&item.source)).size(12.5)).truncate());
                ui.label(RichText::new(verb).color(p.faint));
                ui.add(egui::Label::new(RichText::new(shown(&item.target)).size(12.5).color(p.accent)).truncate());
                let mut tags = vec![item.rule.clone()];
                if item.collision {
                    tags.push("copy name".into());
                }
                if item.new_folder {
                    tags.push("new folder".into());
                }
                let tip = if item.also.is_empty() { format!("By \"{}\"", item.rule) } else { format!("By \"{}\". Also matches {}, which come later", item.rule, item.also.join(", ")) };
                let color = if item.also.is_empty() { p.faint } else { p.danger };
                ui.label(RichText::new(format!("[{}]", tags.join(", "))).size(11.5).color(color)).on_hover_text(tip);
            });
        }
        if plan.items.len() > SHOWN_ROWS {
            ui.label(RichText::new(format!("and {} more", plan.items.len() - SHOWN_ROWS)).color(p.dim));
        }
        for skipped in plan.skipped.iter().take(200) {
            ui.horizontal(|ui| {
                ui.add(egui::Label::new(RichText::new(shown(&skipped.source)).size(12.5).color(p.faint)).truncate());
                ui.label(RichText::new(format!("left alone: {}", skipped.why)).size(11.5).color(p.danger)).on_hover_text(format!("By \"{}\"", skipped.rule));
            });
        }
    });
    (!plan.items.is_empty()).then_some(plan.items.len())
}

impl App {
    /// Carries out a plan: makes the folders it needs, then hands it to the transfer queue as
    /// ordinary jobs, which can be watched, stopped and undone in Transfers.
    pub fn apply_organize(&mut self, plan: &Plan, ctx: &egui::Context) {
        let mut made = 0;
        for folder in organize::folders_to_make(plan) {
            let new = !folder.exists();
            if let Err(error) = std::fs::create_dir_all(&folder) {
                let why = crate::fsops::describe_error(&error);
                // Folders made before it stay, empty, so the message can't say nothing changed.
                let message = match made {
                    0 => format!("No files were moved or copied: {} couldn't be made. {why}", folder.display()),
                    1 => format!("No files were moved or copied: {} couldn't be made. {why} The one new folder made before it is still there, empty.", folder.display()),
                    n => format!("No files were moved or copied: {} couldn't be made. {why} The {n} new folders made before it are still there, empty.", folder.display()),
                };
                self.sh.say(message, true);
                self.refresh_visible(ctx);
                return;
            }
            made += usize::from(new);
        }
        let jobs = organize::jobs(plan);
        let count = plan.items.len();
        for job in jobs {
            self.sh.worker.submit(job);
        }
        self.sh.say(format!("Organizing {count} {} — follow it in Transfers", if count == 1 { "file" } else { "files" }), false);
        self.refresh_visible(ctx);
    }
}
