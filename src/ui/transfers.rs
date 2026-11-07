//! The transfer window: every copy, move, rename and other job, running, waiting or done, kept
//! between runs as a history that can be searched, retried and undone.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Duration;

use eframe::egui::{self, Align, Button, Layout, ProgressBar, RichText, ScrollArea, TextEdit, Ui};

use super::gid;
use crate::app::App;
use crate::fsops::{self, JobKind, Transfer, TransferState};

const TRASH: &str = if cfg!(windows) { "Recycle Bin" } else { "Trash" };
/// The most rows drawn at once; searching finds the rest.
const MOST_ROWS: usize = 300;
/// Items listed under Details.
const MOST_DETAIL_ITEMS: usize = 20;

/// Which jobs the window shows, by how they ended.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum StateFilter {
    #[default]
    All,
    Active,
    Done,
    Problems,
    Stopped,
    Undone,
}

impl StateFilter {
    const ALL: [StateFilter; 6] = [StateFilter::All, StateFilter::Active, StateFilter::Done, StateFilter::Problems, StateFilter::Stopped, StateFilter::Undone];

    fn label(self) -> &'static str {
        match self {
            StateFilter::All => "Any result",
            StateFilter::Active => "Running or waiting",
            StateFilter::Done => "Done",
            StateFilter::Problems => "Failed or interrupted",
            StateFilter::Stopped => "Stopped",
            StateFilter::Undone => "Undone",
        }
    }

    fn admits(self, transfer: &Transfer) -> bool {
        match self {
            StateFilter::All => true,
            StateFilter::Active => transfer.state.is_active(),
            StateFilter::Done => transfer.state == TransferState::Done && !transfer.undone,
            StateFilter::Problems => matches!(transfer.state, TransferState::Failed | TransferState::Interrupted),
            StateFilter::Stopped => transfer.state == TransferState::Stopped,
            StateFilter::Undone => transfer.undone,
        }
    }
}

/// Which jobs the window shows, by what they did.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum KindFilter {
    #[default]
    All,
    Copies,
    Moves,
    Renames,
    Deletes,
    Extracting,
    Syncs,
    Undos,
    Restores,
}

impl KindFilter {
    const ALL: [KindFilter; 9] = [
        KindFilter::All,
        KindFilter::Copies,
        KindFilter::Moves,
        KindFilter::Renames,
        KindFilter::Deletes,
        KindFilter::Extracting,
        KindFilter::Syncs,
        KindFilter::Undos,
        KindFilter::Restores,
    ];

    fn label(self) -> &'static str {
        match self {
            KindFilter::All => "Any kind",
            KindFilter::Copies => "Copies",
            KindFilter::Moves => "Moves",
            KindFilter::Renames => "Renames",
            KindFilter::Deletes => "Deleting and binning",
            KindFilter::Extracting => "Extracting",
            KindFilter::Syncs => "Syncs",
            KindFilter::Undos => "Undos",
            KindFilter::Restores => "Restoring",
        }
    }

    fn admits(self, kind: JobKind) -> bool {
        match self {
            KindFilter::All => true,
            KindFilter::Copies => matches!(kind, JobKind::Copy | JobKind::Duplicate | JobKind::Link | JobKind::Resize),
            KindFilter::Moves => kind == JobKind::Move,
            KindFilter::Renames => kind == JobKind::Rename,
            KindFilter::Deletes => matches!(kind, JobKind::Trash | JobKind::Delete | JobKind::Purge),
            KindFilter::Extracting => kind == JobKind::Extract,
            KindFilter::Syncs => kind == JobKind::Sync,
            KindFilter::Undos => kind == JobKind::Undo,
            KindFilter::Restores => kind == JobKind::Restore,
        }
    }
}

/// The window's search, filters, and any question it's waiting on.
#[derive(Default)]
pub struct HistoryView {
    pub search: String,
    pub state: StateFilter,
    pub kind: KindFilter,
    confirm_clear: bool,
    /// A delete or binning to run again, once it's confirmed.
    confirm_retry: Option<u64>,
}

/// Every word of the search is somewhere in the title, the message or a path.
fn matches_search(transfer: &Transfer, words: &[String]) -> bool {
    if words.is_empty() {
        return true;
    }
    let mut text = format!("{}\n{}", transfer.title, transfer.message).to_lowercase();
    for path in transfer.sources.iter().chain(transfer.dest.iter()) {
        text.push('\n');
        text.push_str(&path.to_string_lossy().to_lowercase());
    }
    words.iter().all(|word| text.contains(word.as_str()))
}

pub fn window(app: &mut App, ctx: &egui::Context) {
    if !app.sh.show_transfers {
        return;
    }
    let mut open = true;
    egui::Window::new("Transfers")
        .id(gid("transfers"))
        .open(&mut open)
        .default_size([560.0, 420.0])
        .min_width(500.0)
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
    can_undo: bool,
    undone: bool,
    took: Option<Duration>,
    failures: Vec<String>,
    when: i64,
    sources: Vec<PathBuf>,
    source_count: usize,
    dest: Option<PathBuf>,
    checked: Vec<(PathBuf, bool)>,
    leftovers_in: Option<PathBuf>,
    note: Option<String>,
}

impl Row {
    fn of(transfer: &Transfer) -> Row {
        Row {
            id: transfer.id,
            title: transfer.title.clone(),
            kind: transfer.kind,
            state: transfer.state,
            message: transfer.message.clone(),
            can_retry: transfer.retry.is_some(),
            can_undo: transfer.can_undo(),
            undone: transfer.undone,
            took: transfer.took,
            failures: transfer.failures.clone(),
            when: transfer.queued_at,
            sources: transfer.sources.iter().take(MOST_DETAIL_ITEMS).cloned().collect(),
            source_count: transfer.source_count,
            dest: transfer.dest.clone(),
            checked: transfer.checked.iter().take(MOST_DETAIL_ITEMS).cloned().collect(),
            leftovers_in: transfer.leftovers_in.clone(),
            note: transfer.note.clone(),
        }
    }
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

/// The running job's progress beyond its bytes, read from the worker.
struct Live {
    files_done: u64,
    files_total: u64,
    file_done: u64,
    file_total: u64,
    skipped: u64,
    errors: u64,
    doing: String,
}

/// Speeds over the last minute, one a second, for the graph.
fn speed_history(ctx: &egui::Context, id: u64, rate: Option<f64>) -> Vec<f32> {
    let key = gid(("transfer-speeds", id));
    let now = ctx.input(|i| i.time);
    let (mut at, mut samples) = ctx.data(|d| d.get_temp::<(f64, Vec<f32>)>(key)).unwrap_or((now - 1.0, Vec::new()));
    if now - at >= 1.0 {
        samples.push(rate.unwrap_or(0.0) as f32);
        if samples.len() > 60 {
            samples.remove(0);
        }
        at = now;
        ctx.data_mut(|d| d.insert_temp(key, (at, samples.clone())));
    }
    samples
}

/// Where it's from and going, the file now, how many files, what was skipped or failed, the
/// bytes and the speed over the last minute.
#[allow(clippy::too_many_arguments)]
fn details(ui: &mut Ui, row: &Row, live: &Live, label: &str, rate: Option<f64>, done: u64, total: u64, paused: bool, p: crate::theme::Palette) {
    let small = |text: String| RichText::new(text).size(12.0).color(p.dim);
    let from = match (row.sources.first(), row.source_count) {
        (Some(first), 1) => shown(first),
        (Some(first), count) => format!("{} and {} more", shown(first), count - 1),
        (None, _) => String::new(),
    };
    if let Some(dest) = &row.dest {
        ui.add(egui::Label::new(small(format!("From {from} to {}", dest.display()))).truncate());
    }
    // The file now, with its own bar when it's big enough to take a while.
    let verb = if live.doing.is_empty() { "Copying" } else { live.doing.as_str() };
    if live.file_total > 8 << 20 {
        let fraction = (live.file_done as f32 / live.file_total as f32).clamp(0.0, 1.0);
        ui.add(ProgressBar::new(fraction).text(format!("{verb} {label}: {} of {}", fsops::format_size(live.file_done.min(live.file_total)), fsops::format_size(live.file_total))).desired_height(12.0));
    } else if !label.is_empty() {
        ui.add(egui::Label::new(small(format!("{verb} {label}"))).truncate());
    }
    let mut parts = Vec::new();
    if live.files_total > 0 {
        parts.push(format!("{} of {} files", fsops::format_count(live.files_done), fsops::format_count(live.files_total)));
    }
    parts.push(format!("{} left", fsops::format_size(total.saturating_sub(done))));
    if live.skipped > 0 {
        parts.push(format!("{} skipped (name taken)", live.skipped));
    }
    if live.errors > 0 {
        parts.push(format!("{} {}", live.errors, if live.errors == 1 { "problem so far" } else { "problems so far" }));
    }
    if paused {
        parts.push("paused".to_owned());
    }
    ui.label(small(parts.join(" · ")));
    // The last minute's speed, drawn small.
    let samples = speed_history(ui.ctx(), row.id, rate);
    if samples.len() >= 2 {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 36.0), egui::Sense::hover());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 3.0, p.border.gamma_multiply(0.25));
        let most = samples.iter().copied().fold(1.0_f32, f32::max);
        let step = rect.width() / 59.0;
        let offset = (60 - samples.len()) as f32 * step;
        let points: Vec<egui::Pos2> = samples.iter().enumerate().map(|(at, value)| egui::pos2(rect.left() + offset + at as f32 * step, rect.bottom() - 2.0 - (value / most) * (rect.height() - 6.0))).collect();
        painter.add(egui::Shape::line(points, egui::Stroke::new(1.5, p.accent)));
        painter.text(rect.right_top() + egui::vec2(-4.0, 2.0), egui::Align2::RIGHT_TOP, format!("top {}/s", fsops::format_size(most as u64)), egui::FontId::proportional(10.5), p.faint);
    }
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

/// "Today 14:02", "Yesterday 09:15" or "3 Nov 2026 18:40".
pub fn when(ms: i64) -> String {
    let Some(time) = chrono::DateTime::from_timestamp_millis(ms) else { return String::new() };
    let local = time.with_timezone(&chrono::Local);
    let today = chrono::Local::now().date_naive();
    if local.date_naive() == today {
        local.format("Today %H:%M").to_string()
    } else if today.pred_opt() == Some(local.date_naive()) {
        local.format("Yesterday %H:%M").to_string()
    } else {
        local.format("%-d %b %Y %H:%M").to_string()
    }
}

/// A question to ask before running a delete or binning again.
fn retry_question(kind: JobKind) -> Option<String> {
    match kind {
        JobKind::Delete | JobKind::Purge => Some("Delete what's left for good? This can't be undone.".to_owned()),
        JobKind::Trash => Some(format!("Move what's left to the {TRASH} again?")),
        _ => None,
    }
}

fn shown(path: &std::path::Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

/// What a row's buttons asked for.
#[derive(Default)]
struct Asked {
    stop: Option<u64>,
    pause: Option<bool>,
    retry: Option<u64>,
    undo: Option<u64>,
    leftovers: Option<PathBuf>,
    clear: bool,
    /// A waiting job to move: its id, earlier or not, to the front or not.
    reorder: Option<(u64, bool, bool)>,
}

fn contents(app: &mut App, ui: &mut Ui) {
    let p = app.sh.palette;
    let sh = &mut app.sh;
    let view = &mut sh.history_view;
    let worker = &sh.worker;
    let (done, total, label, live) = {
        let state = worker.progress.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let live = Live { files_done: state.files_done, files_total: state.files_total, file_done: state.file_done, file_total: state.file_total, skipped: state.skipped, errors: state.errors, doing: state.doing.clone() };
        (state.done, state.total, state.label.clone(), live)
    };
    let paused = worker.is_paused();
    let running_id = worker.running_id.load(Ordering::Relaxed);

    ui.horizontal(|ui| {
        ui.add(TextEdit::singleline(&mut view.search).hint_text("Search names and folders").desired_width(200.0));
        egui::ComboBox::from_id_salt(gid("history-state")).selected_text(view.state.label()).show_ui(ui, |ui| {
            for filter in StateFilter::ALL {
                ui.selectable_value(&mut view.state, filter, filter.label());
            }
        });
        egui::ComboBox::from_id_salt(gid("history-kind")).selected_text(view.kind.label()).show_ui(ui, |ui| {
            for filter in KindFilter::ALL {
                ui.selectable_value(&mut view.kind, filter, filter.label());
            }
        });
    });
    if let Some(problem) = worker.history_problem() {
        ui.label(RichText::new(problem).size(12.0).color(p.danger));
    } else if let Some(note) = &worker.history_note {
        ui.label(RichText::new(note).size(12.0).color(p.dim));
    }

    let words: Vec<String> = view.search.to_lowercase().split_whitespace().map(str::to_owned).collect();
    let (rows, matching, everything, finished) = {
        let list = worker.transfers.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let wanted = |transfer: &&Transfer| view.state.admits(transfer) && view.kind.admits(transfer.kind) && matches_search(transfer, &words);
        let matching = list.iter().filter(wanted).count();
        let rows: Vec<Row> = list.iter().rev().filter(wanted).take(MOST_ROWS).map(Row::of).collect();
        (rows, matching, list.len(), list.iter().filter(|transfer| !transfer.state.is_active()).count())
    };
    ui.separator();
    if everything == 0 {
        ui.label(RichText::new("Nothing has been copied, moved, renamed or deleted yet.").color(p.dim));
        return;
    }

    let mut asked = Asked::default();
    ScrollArea::vertical().auto_shrink([false, true]).max_height(ui.available_height() - 34.0).show(ui, |ui| {
        if rows.is_empty() {
            ui.label(RichText::new("Nothing in the history matches.").color(p.dim));
        }
        for row in &rows {
            ui.horizontal(|ui| {
                ui.add(egui::Label::new(RichText::new(&row.title).strong()).truncate());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (word, color) = match row.state {
                        TransferState::Queued => ("Waiting", p.dim),
                        TransferState::Running if paused => ("Paused", p.dim),
                        TransferState::Running => ("Running", p.accent),
                        _ if row.undone => ("Undone", p.dim),
                        TransferState::Done => ("Done", p.dim),
                        TransferState::Failed => ("Failed", p.danger),
                        TransferState::Stopped => ("Stopped", p.dim),
                        TransferState::Interrupted => ("Interrupted", p.danger),
                    };
                    ui.label(RichText::new(word).size(12.0).color(color));
                    ui.label(RichText::new(when(row.when)).size(11.5).color(p.faint));
                });
            });
            match row.state {
                TransferState::Running if row.id == running_id => {
                    let fraction = if total > 0 { (done as f32 / total as f32).clamp(0.0, 1.0) } else { 0.0 };
                    let mut text = format!("{} of {}", amount(row.kind, done), amount(row.kind, total));
                    let moves_bytes = matches!(row.kind, JobKind::Copy | JobKind::Move | JobKind::Duplicate | JobKind::Sync);
                    let rate = speed(ui.ctx(), row.id, done, paused).filter(|_| moves_bytes);
                    if let Some(rate) = rate {
                        text.push_str(&format!(", {}/s, {}", fsops::format_size(rate as u64), time_left(total.saturating_sub(done) as f64 / rate)));
                    }
                    ui.add(ProgressBar::new(fraction).text(text).desired_height(16.0));
                    if moves_bytes {
                        details(ui, row, &live, &label, rate, done, total, paused, p);
                    }
                    ui.horizontal(|ui| {
                        if !moves_bytes {
                            ui.label(RichText::new(&label).size(12.0).color(p.dim));
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button("Stop").on_hover_text("Stops it. Nothing is left half-copied, and what's left can be retried").clicked() {
                                asked.stop = Some(row.id);
                            }
                            let (word, tip) = if paused { ("Resume", "Carries on where it stopped") } else { ("Pause", "Holds it where it is") };
                            if ui.button(word).on_hover_text(tip).clicked() {
                                asked.pause = Some(!paused);
                            }
                        });
                    });
                }
                TransferState::Queued | TransferState::Running => {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Waits for the job before it to finish.").size(12.0).color(p.dim));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button("Stop").clicked() {
                                asked.stop = Some(row.id);
                            }
                            if row.state == TransferState::Queued {
                                if ui.small_button("Run next").on_hover_text("Moves it to the front of the queue").clicked() {
                                    asked.reorder = Some((row.id, true, true));
                                }
                                if ui.small_button("↓").on_hover_text("Later").clicked() {
                                    asked.reorder = Some((row.id, false, false));
                                }
                                if ui.small_button("↑").on_hover_text("Earlier").clicked() {
                                    asked.reorder = Some((row.id, true, false));
                                }
                            }
                        });
                    });
                }
                _ => finished_row(ui, row, view, &mut asked, p),
            }
            ui.separator();
        }
        if matching > rows.len() {
            ui.label(RichText::new(format!("Showing the newest {} of {matching}. Search to find older ones.", rows.len())).size(12.0).color(p.dim));
        }
    });

    ui.horizontal(|ui| {
        if view.confirm_clear {
            ui.label("Forget every finished job? No files are touched.");
            if ui.button("Clear history").clicked() {
                asked.clear = true;
                view.confirm_clear = false;
            }
            if ui.button("Keep it").clicked() {
                view.confirm_clear = false;
            }
        } else {
            let tip = "Forgets finished jobs, after asking. Files aren't touched";
            if ui.add_enabled(finished > 0, Button::new("Clear historyâ¦")).on_hover_text(tip).clicked() {
                view.confirm_clear = true;
            }
            let kept = if worker.keeps_history() {
                format!("Kept between runs: up to {} jobs, for {} days", crate::history::MOST_ENTRIES, crate::history::KEPT_DAYS)
            } else {
                "Kept until Waypoint closes".to_owned()
            };
            ui.label(RichText::new(kept).size(11.5).color(p.faint));
        }
    });

    if let Some(id) = asked.stop {
        worker.stop(id);
    }
    if let Some(on) = asked.pause {
        worker.set_paused(on);
    }
    if let Some((id, earlier, to_front)) = asked.reorder {
        worker.move_waiting(id, earlier, to_front);
    }
    // A refused retry or undo keeps its reason on the row, so there's nothing more to say here.
    if let Some(id) = asked.retry {
        let _ = worker.retry(id);
    }
    if let Some(id) = asked.undo {
        let _ = worker.undo(id);
    }
    if asked.clear {
        worker.clear_finished();
        sh.undo.clear();
    }
    if let Some(dir) = asked.leftovers {
        if dir.is_dir() {
            sh.leftovers = Some(crate::ui::tools::LeftoverState::new(dir));
        } else {
            sh.say(format!("{} isn't there any more", dir.display()), true);
        }
    }
    if running_id != 0 {
        ui.ctx().request_repaint_after(Duration::from_millis(250));
    }
}

/// A finished, failed, stopped or interrupted job: what happened, and what can be done about it.
fn finished_row(ui: &mut Ui, row: &Row, view: &mut HistoryView, asked: &mut Asked, p: crate::theme::Palette) {
    let color = if matches!(row.state, TransferState::Failed | TransferState::Interrupted) { p.danger } else { p.dim };
    let mut text = row.message.clone();
    if let Some(took) = row.took.filter(|took| took.as_secs_f32() >= 1.0) {
        text.push_str(&format!(". Took {:.1} s", took.as_secs_f32()));
    }
    ui.add(egui::Label::new(RichText::new(text).size(12.0).color(color)).wrap());
    if let Some(note) = &row.note {
        ui.add(egui::Label::new(RichText::new(note).size(12.0).color(p.danger)).wrap());
    }

    let details_key = gid(("transfer-details", row.id));
    let problems_key = gid(("transfer-problems", row.id));
    let (mut details, mut problems) = ui.data(|d| (d.get_temp::<bool>(details_key).unwrap_or(false), d.get_temp::<bool>(problems_key).unwrap_or(false)));
    ui.horizontal(|ui| {
        let has_details = !row.sources.is_empty() || row.dest.is_some() || !row.checked.is_empty();
        if has_details && ui.selectable_label(details, RichText::new("Details").size(12.0)).clicked() {
            details = !details;
        }
        if row.failures.len() > 1 && ui.selectable_label(problems, RichText::new(format!("All {} problems", row.failures.len())).size(12.0)).clicked() {
            problems = !problems;
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if row.can_undo && ui.button("Undo").on_hover_text("Takes it back, only if nothing it made or moved has changed since. Nothing is ever replaced").clicked() {
                asked.undo = Some(row.id);
            }
            if row.can_retry {
                let tip = "Runs again what failed or wasn't reached, leaving out anything that's gone";
                if ui.button("Retry").on_hover_text(tip).clicked() {
                    if retry_question(row.kind).is_some() {
                        view.confirm_retry = Some(row.id);
                    } else {
                        asked.retry = Some(row.id);
                    }
                }
            }
            if row.leftovers_in.is_some() && ui.button("Clean up unfinished copies").on_hover_text("Looks for partly copied files it may have left in the destination").clicked() {
                asked.leftovers = row.leftovers_in.clone();
            }
        });
    });
    ui.data_mut(|d| {
        d.insert_temp(details_key, details);
        d.insert_temp(problems_key, problems);
    });

    if view.confirm_retry == Some(row.id) {
        ui.horizontal(|ui| {
            ui.label(RichText::new(retry_question(row.kind).unwrap_or_default()).size(12.0));
            if ui.button("Yes, again").clicked() {
                asked.retry = Some(row.id);
                view.confirm_retry = None;
            }
            if ui.button("Cancel").clicked() {
                view.confirm_retry = None;
            }
        });
    }
    if problems {
        for failure in &row.failures {
            ui.add(egui::Label::new(RichText::new(failure).size(12.0).color(p.danger)).wrap());
        }
    }
    if details {
        let small = |text: String| RichText::new(text).size(12.0).color(p.dim);
        if !row.checked.is_empty() {
            ui.label(small("When Waypoint started again:".to_owned()));
            for (path, done) in &row.checked {
                let word = if *done { "looks done" } else { "not finished" };
                ui.add(egui::Label::new(small(format!("    {}: {word}", shown(path)))).truncate());
            }
        } else if !row.sources.is_empty() {
            let from = row.sources[0].parent().map(|parent| parent.display().to_string()).unwrap_or_default();
            ui.add(egui::Label::new(small(format!("From {from}"))).truncate());
            for path in &row.sources {
                ui.add(egui::Label::new(small(format!("    {}", shown(path)))).truncate());
            }
        }
        let shown_count = if row.checked.is_empty() { row.sources.len() } else { row.checked.len() };
        if row.source_count > shown_count {
            ui.label(small(format!("    and {} more", row.source_count - shown_count)));
        }
        if let Some(dest) = &row.dest {
            ui.add(egui::Label::new(small(format!("To {}", dest.display()))).truncate());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_search_and_filters_find_jobs_by_name_place_and_result() {
        let mut copy = Transfer::new(1, "Copying \"Budget.xlsx\" to Reports".into(), JobKind::Copy);
        copy.sources = vec![PathBuf::from("/home/me/Work/Budget.xlsx")];
        copy.dest = Some(PathBuf::from("/home/me/Reports"));
        copy.state = TransferState::Done;
        assert!(matches_search(&copy, &["budget".into()]));
        assert!(matches_search(&copy, &["work".into(), "reports".into()]), "folders count, every word must be there");
        assert!(!matches_search(&copy, &["holiday".into()]));
        assert!(StateFilter::Done.admits(&copy) && !StateFilter::Problems.admits(&copy));
        copy.undone = true;
        assert!(StateFilter::Undone.admits(&copy) && !StateFilter::Done.admits(&copy));
        copy.state = TransferState::Interrupted;
        assert!(StateFilter::Problems.admits(&copy));
        assert!(KindFilter::Copies.admits(JobKind::Duplicate) && !KindFilter::Copies.admits(JobKind::Move));
        assert!(KindFilter::Deletes.admits(JobKind::Trash) && KindFilter::Renames.admits(JobKind::Rename));
    }
}
