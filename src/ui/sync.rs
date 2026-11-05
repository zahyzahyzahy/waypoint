//! The window that compares two panels' folders and brings them into line, after a preview.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Duration;

use eframe::egui::{self, Align, ComboBox, Layout, RichText, ScrollArea, Ui};

use super::gid;
use crate::app::App;
use crate::fsops::{self, Job};
use crate::sync::{choices_for, default_choice, spawn_compare, steps, Choice, CompareRun, Difference, Direction, Item};
use crate::theme::Palette;

pub struct SyncState {
    pub left: PathBuf,
    pub right: PathBuf,
    pub direction: Direction,
    pub remove_extra: bool,
    pub items: Vec<(Item, Choice)>,
    run: Option<CompareRun>,
    error: Option<String>,
    confirming: bool,
    submitted: bool,
}

impl SyncState {
    pub fn new(left: PathBuf, right: PathBuf, ctx: &egui::Context) -> SyncState {
        let mut state = SyncState {
            left,
            right,
            direction: Direction::LeftToRight,
            remove_extra: false,
            items: Vec::new(),
            run: None,
            error: None,
            confirming: false,
            submitted: false,
        };
        state.compare(ctx);
        state
    }

    fn compare(&mut self, ctx: &egui::Context) {
        self.items.clear();
        self.error = None;
        self.confirming = false;
        self.submitted = false;
        self.run = Some(spawn_compare(self.left.clone(), self.right.clone(), ctx.clone()));
    }

    fn choose_defaults(&mut self) {
        for (item, choice) in &mut self.items {
            *choice = default_choice(item, self.direction, self.remove_extra);
        }
        self.confirming = false;
    }
}

#[derive(Default)]
struct Tally {
    copies: usize,
    replaces: usize,
    trashes: usize,
}

fn tally(items: &[(Item, Choice)]) -> Tally {
    let mut tally = Tally::default();
    for (item, choice) in items {
        let both = !matches!(item.difference, Difference::OnlyLeft | Difference::OnlyRight);
        match choice {
            Choice::ToRight | Choice::ToLeft if both => tally.replaces += 1,
            Choice::ToRight | Choice::ToLeft => tally.copies += 1,
            Choice::TrashLeft | Choice::TrashRight => tally.trashes += 1,
            Choice::Skip => {}
        }
    }
    tally
}

const TRASH: &str = if cfg!(windows) { "Recycle Bin" } else { "Trash" };

pub fn window(app: &mut App, ctx: &egui::Context) {
    let p = app.sh.palette;
    let sh = &mut app.sh;
    let Some(state) = sh.sync.as_mut() else { return };
    if let Some(outcome) = state.run.as_ref().and_then(|run| run.rx.try_recv().ok()) {
        state.run = None;
        match outcome {
            Ok(items) => {
                state.items = items.into_iter().map(|item| (item, Choice::Skip)).collect();
                state.choose_defaults();
            }
            Err(error) => state.error = Some(error),
        }
    }
    let mut open = true;
    let mut submit = None;
    let mut show_transfers = false;
    egui::Window::new("Compare and sync")
        .id(gid("sync-window"))
        .open(&mut open)
        .default_size([680.0, 480.0])
        .min_width(580.0)
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(ctx.content_rect().center())
        .collapsible(false)
        .show(ctx, |ui| contents(state, ui, &p, &mut submit, &mut show_transfers));
    if let Some(steps) = submit {
        sh.worker.submit(Job::sync(steps));
    }
    if show_transfers {
        sh.show_transfers = true;
    }
    if !open {
        sh.sync = None;
    }
}

fn contents(state: &mut SyncState, ui: &mut Ui, p: &Palette, submit: &mut Option<Vec<fsops::SyncStep>>, show_transfers: &mut bool) {
    let ctx = ui.ctx().clone();
    ui.label(RichText::new(format!("Left: {}", state.left.display())).size(12.5));
    ui.label(RichText::new(format!("Right: {}", state.right.display())).size(12.5));
    ui.add_space(4.0);
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label("Direction:");
        for (direction, label, tip) in [
            (Direction::LeftToRight, "Left to right →", "Makes the right like the left"),
            (Direction::RightToLeft, "← Right to left", "Makes the left like the right"),
            (Direction::Both, "← Both ways →", "Each side gets what's new or newer on the other"),
        ] {
            if ui.selectable_label(state.direction == direction, label).on_hover_text(tip).clicked() && state.direction != direction {
                state.direction = direction;
                changed = true;
            }
        }
    });
    if state.direction != Direction::Both {
        let other = if state.direction == Direction::LeftToRight { "right" } else { "left" };
        changed |= ui.checkbox(&mut state.remove_extra, format!("Also move what's only on the {other} to the {TRASH}")).changed();
    }
    if changed {
        state.choose_defaults();
    }
    ui.separator();

    if let Some(run) = &state.run {
        ui.horizontal(|ui| {
            ui.spinner();
            let items = run.counter.items.load(Ordering::Relaxed);
            let bytes = run.counter.bytes.load(Ordering::Relaxed);
            ui.label(format!("Comparing… {} checked, {} read", fsops::format_count(items), fsops::format_size(bytes)));
            if ui.button("Stop").clicked() {
                run.stop.store(true, Ordering::Relaxed);
            }
        });
        ctx.request_repaint_after(Duration::from_millis(100));
        return;
    }
    if let Some(error) = state.error.clone() {
        ui.label(RichText::new(error).color(p.danger));
        if ui.button("Compare again").clicked() {
            state.compare(&ctx);
        }
        return;
    }
    if state.submitted {
        ui.label("Syncing. Its progress is in Transfers; compare again once it's done to check.");
        ui.horizontal(|ui| {
            if ui.button("Open transfers").clicked() {
                *show_transfers = true;
            }
            if ui.button("Compare again").clicked() {
                state.compare(&ctx);
            }
        });
        return;
    }
    if state.items.is_empty() {
        ui.label("Both folders have the same files, with the same contents.");
        if ui.button("Compare again").clicked() {
            state.compare(&ctx);
        }
        return;
    }

    let conflicts = state.items.iter().filter(|(item, _)| item.difference == Difference::Conflict).count();
    let mut summary = format!("{} differences", fsops::format_count(state.items.len() as u64));
    if conflicts > 0 {
        summary.push_str(&format!(", {conflicts} of them conflicts to decide"));
    }
    ui.label(RichText::new(summary).strong());
    let row_height = 26.0;
    let count = state.items.len();
    ScrollArea::vertical().auto_shrink([false, false]).max_height((ui.available_height() - 72.0).max(120.0)).show_rows(ui, row_height, count, |ui, range| {
        for index in range {
            let (item, choice) = &mut state.items[index];
            ui.horizontal(|ui| {
                ui.set_min_height(row_height - 4.0);
                let mut name = item.relative.to_string_lossy().into_owned();
                if item.is_dir {
                    name.push(std::path::MAIN_SEPARATOR);
                }
                let color = if item.difference == Difference::Conflict { p.danger } else { p.text };
                ui.label(RichText::new(name).color(color));
                ui.label(RichText::new(item.why).size(12.0).color(p.dim));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let before = *choice;
                    ComboBox::from_id_salt(("sync-choice", index)).selected_text(choice.label()).width(150.0).show_ui(ui, |ui| {
                        for option in choices_for(item) {
                            ui.selectable_value(choice, *option, option.label());
                        }
                    });
                    if *choice != before {
                        state.confirming = false;
                    }
                });
            });
        }
    });
    ui.separator();
    let tally = tally(&state.items);
    let doing = tally.copies + tally.replaces + tally.trashes;
    if state.confirming {
        let items = |count: usize| if count == 1 { "1 item".to_owned() } else { format!("{count} items") };
        let mut parts = Vec::new();
        if tally.copies > 0 {
            parts.push(format!("copies {} across", items(tally.copies)));
        }
        if tally.replaces > 0 {
            parts.push(format!("replaces {}, putting the old versions in the {TRASH}", items(tally.replaces)));
        }
        if tally.trashes > 0 {
            parts.push(format!("moves {} to the {TRASH}", items(tally.trashes)));
        }
        let text = match parts.split_last() {
            Some((last, [])) => last.clone(),
            Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
            None => String::new(),
        };
        ui.label(RichText::new(format!("This {text}. Go ahead?")).color(p.text));
        ui.horizontal(|ui| {
            if ui.button("Back").clicked() {
                state.confirming = false;
            }
            if ui.button(RichText::new("Sync now").strong()).clicked() {
                *submit = Some(steps(&state.items, &state.left, &state.right));
                state.confirming = false;
                state.submitted = true;
            }
        });
    } else {
        ui.horizontal(|ui| {
            if ui.button("Compare again").clicked() {
                state.compare(&ctx);
            }
            let label = format!("Sync {doing} {}", if doing == 1 { "item" } else { "items" });
            if ui.add_enabled(doing > 0, egui::Button::new(label)).clicked() {
                state.confirming = true;
            }
        });
    }
}
