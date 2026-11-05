//! The transfer window: every copy, move and other job, running, waiting or done.

use std::sync::atomic::Ordering;
use std::time::Duration;

use eframe::egui::{self, Align, Layout, ProgressBar, RichText, ScrollArea, Ui};

use super::gid;
use crate::app::App;
use crate::fsops::{self, JobKind, TransferState};

pub fn window(app: &mut App, ctx: &egui::Context) {
    if !app.sh.show_transfers {
        return;
    }
    let mut open = true;
    egui::Window::new("Transfers")
        .id(gid("transfers"))
        .open(&mut open)
        .default_size([480.0, 340.0])
        .min_width(460.0)
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(ctx.content_rect().center())
        .collapsible(false)
        .show(ctx, |ui| contents(app, ui));
    if !open {
        app.sh.show_transfers = false;
    }
}

struct Row {
    id: u64,
    title: String,
    kind: JobKind,
    state: TransferState,
    message: String,
    can_retry: bool,
    took: Option<Duration>,
    failures: Vec<String>,
}

/// Bytes a second, smoothed over the last few seconds so the figure doesn't jump about. Nothing
/// while paused, or before there's been time to tell.
fn speed(ctx: &egui::Context, id: u64, done: u64, paused: bool) -> Option<f64> {
    let key = gid(("transfer-speed", id));
    let now = ctx.input(|i| i.time);
    let sample = ctx.data(|d| d.get_temp::<(f64, u64, f64)>(key));
    let Some((at, then, rate)) = sample.filter(|_| !paused) else {
        ctx.data_mut(|d| d.insert_temp(key, (now, done, 0.0)));
        return None;
    };
    let gap = now - at;
    if gap < 0.5 {
        return (rate > 1.0).then_some(rate);
    }
    let recent = done.saturating_sub(then) as f64 / gap;
    let rate = if rate > 0.0 { rate * 0.7 + recent * 0.3 } else { recent };
    ctx.data_mut(|d| d.insert_temp(key, (now, done, rate)));
    (rate > 1.0).then_some(rate)
}

fn time_left(seconds: f64) -> String {
    match seconds {
        s if s < 60.0 => format!("about {} s left", s.ceil().max(1.0) as u64),
        s if s < 3600.0 => format!("about {} min left", (s / 60.0).ceil() as u64),
        s => format!("about {:.1} h left", s / 3600.0),
    }
}

/// Bytes for copies and moves, items for the rest.
fn amount(kind: JobKind, value: u64) -> String {
    match kind {
        JobKind::Copy | JobKind::Move | JobKind::Duplicate => fsops::format_size(value),
        _ => fsops::format_count(value),
    }
}

fn contents(app: &mut App, ui: &mut Ui) {
    let p = app.sh.palette;
    let worker = &app.sh.worker;
    let (done, total, label) = {
        let state = worker.progress.lock().unwrap();
        (state.done, state.total, state.label.clone())
    };
    let paused = worker.is_paused();
    let running_id = worker.running_id.load(Ordering::Relaxed);
    let rows: Vec<Row> = worker
        .transfers
        .lock()
        .unwrap()
        .iter()
        .rev()
        .map(|transfer| Row {
            id: transfer.id,
            title: transfer.title.clone(),
            kind: transfer.kind,
            state: transfer.state,
            message: transfer.message.clone(),
            can_retry: transfer.retry.is_some(),
            took: transfer.took,
            failures: transfer.failures.clone(),
        })
        .collect();
    if rows.is_empty() {
        ui.label(RichText::new("Nothing has been copied, moved or deleted yet.").color(p.dim));
        return;
    }

    let (mut stop, mut retry, mut pause) = (None, None, None);
    ScrollArea::vertical().auto_shrink([false, true]).max_height(ui.available_height() - 34.0).show(ui, |ui| {
        for row in &rows {
            ui.horizontal(|ui| {
                ui.label(RichText::new(&row.title).strong());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (word, color) = match row.state {
                        TransferState::Queued => ("Waiting", p.dim),
                        TransferState::Running if paused => ("Paused", p.dim),
                        TransferState::Running => ("Running", p.accent),
                        TransferState::Done => ("Done", p.dim),
                        TransferState::Failed => ("Failed", p.danger),
                        TransferState::Stopped => ("Stopped", p.dim),
                    };
                    ui.label(RichText::new(word).size(12.0).color(color));
                });
            });
            match row.state {
                TransferState::Running if row.id == running_id => {
                    let fraction = if total > 0 { (done as f32 / total as f32).clamp(0.0, 1.0) } else { 0.0 };
                    let mut text = format!("{} of {}", amount(row.kind, done), amount(row.kind, total));
                    let moves_bytes = matches!(row.kind, JobKind::Copy | JobKind::Move | JobKind::Duplicate | JobKind::Sync);
                    if let Some(rate) = speed(ui.ctx(), row.id, done, paused).filter(|_| moves_bytes) {
                        text.push_str(&format!(", {}/s, {}", fsops::format_size(rate as u64), time_left(total.saturating_sub(done) as f64 / rate)));
                    }
                    ui.add(ProgressBar::new(fraction).text(text).desired_height(16.0));
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&label).size(12.0).color(p.dim));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button("Stop").on_hover_text("Stops it. Nothing is left half-copied, and what's left can be retried").clicked() {
                                stop = Some(row.id);
                            }
                            let (word, tip) = if paused { ("Resume", "Carries on where it stopped") } else { ("Pause", "Holds it where it is") };
                            if ui.button(word).on_hover_text(tip).clicked() {
                                pause = Some(!paused);
                            }
                        });
                    });
                }
                TransferState::Queued | TransferState::Running => {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Waits for the job before it to finish.").size(12.0).color(p.dim));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button("Stop").clicked() {
                                stop = Some(row.id);
                            }
                        });
                    });
                }
                _ => {
                    let color = if row.state == TransferState::Failed { p.danger } else { p.dim };
                    let mut text = row.message.clone();
                    if let Some(took) = row.took.filter(|took| took.as_secs_f32() >= 1.0) {
                        text.push_str(&format!(". Took {:.1} s", took.as_secs_f32()));
                    }
                    ui.horizontal(|ui| {
                        ui.add(egui::Label::new(RichText::new(text).size(12.0).color(color)).wrap());
                    });
                    ui.horizontal(|ui| {
                        if row.failures.len() > 1 {
                            egui::CollapsingHeader::new(RichText::new(format!("Show all {} problems", row.failures.len())).size(12.0)).id_salt(("transfer-failures", row.id)).show(ui, |ui| {
                                for failure in &row.failures {
                                    ui.label(RichText::new(failure).size(12.0).color(p.danger));
                                }
                            });
                        }
                        if row.can_retry {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let tip = "Runs again what failed or wasn't reached";
                                if ui.button("Retry").on_hover_text(tip).clicked() {
                                    retry = Some(row.id);
                                }
                            });
                        }
                    });
                }
            }
            ui.separator();
        }
    });
    ui.horizontal(|ui| {
        if ui.button("Clear finished").clicked() {
            app.sh.worker.clear_finished();
        }
    });

    let worker = &app.sh.worker;
    if let Some(id) = stop {
        worker.stop(id);
    }
    if let Some(on) = pause {
        worker.set_paused(on);
    }
    if let Some(id) = retry {
        worker.retry(id);
    }
    if running_id != 0 {
        ui.ctx().request_repaint_after(Duration::from_millis(250));
    }
}
