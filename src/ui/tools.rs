//! Windows for checksums and for finding duplicate files. The work runs in the background.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{self, Align, FontId, Layout, RichText, ScrollArea, TextEdit};

use super::gid;
use crate::app::App;
use crate::fsops::{self, Job, JobKind};
use crate::hashing::{self, Counter, DupRun, Group};

const TRASH: &str = if cfg!(windows) { "Recycle Bin" } else { "Trash" };

fn tool_window<'a>(title: &'a str, id: &'a str, ctx: &egui::Context) -> egui::Window<'a> {
    egui::Window::new(title)
        .id(gid(id))
        .default_size([680.0, 460.0])
        .min_width(560.0)
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(ctx.content_rect().center())
        .collapsible(false)
}

// ------------------------------------------------------------------------------------------------
// Checksums

struct ChecksumRow {
    path: PathBuf,
    shown: String,
    hash: Option<Result<String, String>>,
    /// From a checksum file being checked.
    expected: Option<String>,
}

pub struct ChecksumState {
    folder: PathBuf,
    rows: Vec<ChecksumRow>,
    rx: Receiver<(usize, Result<String, String>)>,
    stop: Arc<AtomicBool>,
    counter: Arc<Counter>,
    pasted: String,
    checking_file: bool,
    saved: Option<String>,
}

impl Drop for ChecksumState {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl ChecksumState {
    /// Checksums of the chosen files, or, for one checksum file, a check of what it lists.
    pub fn new(folder: PathBuf, chosen: &[PathBuf], ctx: &egui::Context) -> Result<ChecksumState, String> {
        let mut checking_file = false;
        let rows: Vec<ChecksumRow> = match chosen {
            [one] if hashing::is_checksum_file(one) => {
                checking_file = true;
                let text = std::fs::read_to_string(one).map_err(|e| fsops::describe_error(&e))?;
                let base = one.parent().unwrap_or(&folder).to_path_buf();
                let listed = hashing::parse_checksum_file(&text);
                if listed.is_empty() {
                    return Err("That checksum file doesn't list any SHA-256 checksums.".into());
                }
                listed.into_iter().map(|(hash, name)| ChecksumRow { path: base.join(&name), shown: name, hash: None, expected: Some(hash) }).collect()
            }
            _ => chosen
                .iter()
                .filter(|path| path.is_file())
                .map(|path| ChecksumRow {
                    path: path.clone(),
                    shown: path.strip_prefix(&folder).unwrap_or(path).to_string_lossy().into_owned(),
                    hash: None,
                    expected: None,
                })
                .collect(),
        };
        if rows.is_empty() {
            return Err("Choose one or more files, or a .sha256 file to check.".into());
        }
        let (rx, stop, counter) = hashing::spawn_checksums(rows.iter().map(|row| row.path.clone()).collect(), ctx.clone());
        Ok(ChecksumState { folder, rows, rx, stop, counter, pasted: String::new(), checking_file, saved: None })
    }
}

pub fn checksum_window(app: &mut App, ctx: &egui::Context) {
    let p = app.sh.palette;
    let Some(state) = app.sh.checksums.as_mut() else { return };
    while let Ok((index, outcome)) = state.rx.try_recv() {
        if let Some(row) = state.rows.get_mut(index) {
            row.hash = Some(outcome);
        }
    }
    let mut open = true;
    tool_window("Checksums", "checksums-window", ctx).open(&mut open).show(ctx, |ui| {
        let done = state.rows.iter().filter(|row| row.hash.is_some()).count();
        if done < state.rows.len() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(format!("Working out SHA-256… {done} of {}, {} read", state.rows.len(), fsops::format_size(state.counter.bytes.load(Ordering::Relaxed))));
            });
            ctx.request_repaint_after(Duration::from_millis(100));
        } else if state.checking_file {
            let bad = state.rows.iter().filter(|row| !matches!((&row.hash, &row.expected), (Some(Ok(hash)), Some(expected)) if hash == expected)).count();
            let (text, color) = if bad == 0 { (format!("All {} files match.", state.rows.len()), p.accent) } else { (format!("{bad} of {} don't match or can't be read.", state.rows.len()), p.danger) };
            ui.label(RichText::new(text).strong().color(color));
        } else {
            ui.label(RichText::new("SHA-256 checksums").strong());
        }
        if !state.checking_file {
            ui.horizontal(|ui| {
                ui.label("Compare with:");
                ui.add(TextEdit::singleline(&mut state.pasted).hint_text("Paste a checksum").desired_width(f32::INFINITY));
            });
        }
        ui.separator();
        let mono = FontId::monospace(12.0);
        let mut copy = None;
        ScrollArea::vertical().auto_shrink([false, false]).max_height((ui.available_height() - 40.0).max(100.0)).show(ui, |ui| {
            for row in &state.rows {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&row.shown).strong());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let verdict = match (&row.hash, &row.expected) {
                            (Some(Ok(hash)), Some(expected)) => Some(hash == expected),
                            (Some(Ok(hash)), None) if !state.pasted.trim().is_empty() => Some(hashing::same_checksum(&state.pasted, hash)),
                            _ => None,
                        };
                        match verdict {
                            Some(true) => {
                                ui.label(RichText::new("Matches").color(p.accent));
                            }
                            Some(false) => {
                                ui.label(RichText::new("Doesn't match").color(p.danger));
                            }
                            None => {}
                        }
                        if let Some(Ok(hash)) = &row.hash {
                            if ui.small_button("Copy").clicked() {
                                copy = Some(hash.clone());
                            }
                        }
                    });
                });
                match &row.hash {
                    Some(Ok(hash)) => {
                        ui.label(RichText::new(hash).font(mono.clone()).color(p.dim));
                    }
                    Some(Err(error)) => {
                        ui.label(RichText::new(error).size(12.0).color(p.danger));
                    }
                    None => {
                        ui.label(RichText::new("…").color(p.dim));
                    }
                }
                ui.add_space(4.0);
            }
        });
        ui.separator();
        ui.horizontal(|ui| {
            let all_done = state.rows.iter().all(|row| matches!(row.hash, Some(Ok(_))));
            if !state.checking_file && ui.add_enabled(all_done, egui::Button::new("Save as checksum file")).on_hover_text("Writes a .sha256 file beside them, for checking later").clicked() {
                let lines: Vec<String> = state.rows.iter().filter_map(|row| Some(hashing::checksum_line(row.hash.as_ref()?.as_ref().ok()?, &row.shown.replace('\\', "/")))).collect();
                let target = fsops::unique_path(&state.folder, std::ffi::OsStr::new("checksums.sha256"));
                state.saved = Some(match std::fs::write(&target, lines.join("\n") + "\n") {
                    Ok(()) => format!("Saved {}", target.file_name().unwrap_or_default().to_string_lossy()),
                    Err(error) => fsops::describe_error(&error),
                });
            }
            if let Some(saved) = &state.saved {
                ui.label(RichText::new(saved).size(12.0).color(p.dim));
            }
        });
        if let Some(text) = copy {
            ui.ctx().copy_text(text);
        }
    });
    if !open {
        app.sh.checksums = None;
    }
}

// ------------------------------------------------------------------------------------------------
// Duplicates

/// The most groups listed at once, biggest savings first, to keep the window quick.
const SHOWN_GROUPS: usize = 500;

pub struct DuplicateState {
    root: PathBuf,
    run: Option<DupRun>,
    groups: Vec<Group>,
    ticked: HashSet<PathBuf>,
    error: Option<String>,
    confirming: bool,
    note: Option<String>,
    /// Files handed to the trash job, by its id, until it reports back.
    pending: Option<(u64, Vec<PathBuf>)>,
}

impl DuplicateState {
    /// Once the trash job is done: what's gone leaves the list, and what failed stays, ticked,
    /// with the reason.
    fn settle(&mut self, paths: &[PathBuf], outcome: &str) {
        let (gone, kept): (Vec<&PathBuf>, Vec<&PathBuf>) = paths.iter().partition(|path| std::fs::symlink_metadata(path).is_err());
        let gone: HashSet<&PathBuf> = gone.into_iter().collect();
        for group in &mut self.groups {
            group.files.retain(|file| !gone.contains(&file.path));
        }
        self.groups.retain(|group| group.files.len() > 1);
        self.ticked.retain(|path| !gone.contains(path));
        let mut note = format!("{} {} went to the {TRASH}.", gone.len(), if gone.len() == 1 { "file" } else { "files" });
        if !kept.is_empty() {
            note.push_str(&format!(" {} couldn't be moved and are still listed and ticked: {outcome}", kept.len()));
        }
        self.note = Some(note);
    }
    pub fn new(root: PathBuf, ctx: &egui::Context) -> DuplicateState {
        let run = Some(hashing::spawn_duplicates(vec![root.clone()], ctx.clone()));
        DuplicateState { root, run, groups: Vec::new(), ticked: HashSet::new(), error: None, confirming: false, note: None, pending: None }
    }

    fn restart(&mut self, ctx: &egui::Context) {
        *self = DuplicateState::new(self.root.clone(), ctx);
    }

    /// Ticks every copy but one in each group, keeping the oldest or the newest.
    fn tick_all_but(&mut self, keep_newest: bool) {
        self.ticked.clear();
        for group in &self.groups {
            let keep = if keep_newest { group.files.iter().max_by_key(|file| file.modified) } else { group.files.iter().min_by_key(|file| file.modified) };
            let keep = keep.map(|file| file.path.clone());
            self.ticked.extend(group.files.iter().filter(|file| Some(&file.path) != keep.as_ref()).map(|file| file.path.clone()));
        }
        self.confirming = false;
    }

    /// Never every copy of something: one is always kept.
    fn keeps_one_of_each(&self) -> bool {
        self.groups.iter().all(|group| group.files.iter().any(|file| !self.ticked.contains(&file.path)))
    }
}

pub fn duplicate_window(app: &mut App, ctx: &egui::Context) {
    let p = app.sh.palette;
    let sh = &mut app.sh;
    let Some(state) = sh.duplicates.as_mut() else { return };
    if let Some(outcome) = state.run.as_ref().and_then(|run| run.rx.try_recv().ok()) {
        state.run = None;
        match outcome {
            Ok(groups) => state.groups = groups,
            Err(error) => state.error = Some(error),
        }
    }
    if let Some((id, paths)) = state.pending.clone() {
        let ended = sh.worker.transfers.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter().find(|t| t.id == id).and_then(|t| (!matches!(t.state, fsops::TransferState::Queued | fsops::TransferState::Running)).then(|| t.message.clone()));
        if let Some(message) = ended {
            state.pending = None;
            state.settle(&paths, &message);
        } else {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
    }
    let mut open = true;
    let mut trash = None;
    tool_window("Find duplicates", "duplicates-window", ctx).open(&mut open).show(ctx, |ui| {
        ui.label(RichText::new(format!("In {}", state.root.display())).size(12.5));
        ui.separator();
        if let Some(run) = &state.run {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(format!(
                    "Looking for files with the same contents… {} files, {} read",
                    fsops::format_count(run.counter.files.load(Ordering::Relaxed)),
                    fsops::format_size(run.counter.bytes.load(Ordering::Relaxed))
                ));
                if ui.button("Stop").clicked() {
                    run.stop.store(true, Ordering::Relaxed);
                }
            });
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        }
        if let Some(error) = state.error.clone() {
            ui.label(RichText::new(error).color(p.danger));
            if ui.button("Look again").clicked() {
                state.restart(ctx);
            }
            return;
        }
        if let Some(note) = &state.note {
            ui.label(RichText::new(note).color(p.dim));
        }
        if state.groups.is_empty() {
            ui.label("No two files here have the same contents.");
            if ui.button("Look again").clicked() {
                state.restart(ctx);
            }
            return;
        }
        let spare: u64 = state.groups.iter().map(Group::spare).sum();
        ui.label(RichText::new(format!("{} sets of duplicates; {} could be freed", fsops::format_count(state.groups.len() as u64), fsops::format_size(spare))).strong());
        ui.horizontal(|ui| {
            if ui.button("Tick all but the oldest").clicked() {
                state.tick_all_but(false);
            }
            if ui.button("Tick all but the newest").clicked() {
                state.tick_all_but(true);
            }
            if ui.button("Untick all").clicked() {
                state.ticked.clear();
                state.confirming = false;
            }
        });
        ui.separator();
        let root = state.root.clone();
        let shown = |path: &Path| path.strip_prefix(&root).unwrap_or(path).to_string_lossy().into_owned();
        ScrollArea::vertical().auto_shrink([false, false]).max_height((ui.available_height() - 56.0).max(100.0)).show(ui, |ui| {
            for group in state.groups.iter().take(SHOWN_GROUPS) {
                ui.label(RichText::new(format!("{} copies of {} each", group.files.len(), fsops::format_size(group.size))).size(12.0).color(p.dim));
                for file in &group.files {
                    let mut on = state.ticked.contains(&file.path);
                    ui.horizontal(|ui| {
                        if ui.checkbox(&mut on, shown(&file.path)).changed() {
                            if on {
                                state.ticked.insert(file.path.clone());
                            } else {
                                state.ticked.remove(&file.path);
                            }
                            state.confirming = false;
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(RichText::new(fsops::format_date(file.modified)).size(12.0).color(p.dim));
                        });
                    });
                }
                ui.add_space(6.0);
            }
            if state.groups.len() > SHOWN_GROUPS {
                ui.label(RichText::new(format!("Showing the {SHOWN_GROUPS} biggest.")).color(p.dim));
            }
        });
        ui.separator();
        let count = state.ticked.len();
        let size: u64 = state.groups.iter().map(|group| group.size * group.files.iter().filter(|file| state.ticked.contains(&file.path)).count() as u64).sum();
        if !state.keeps_one_of_each() {
            ui.label(RichText::new("Every copy of something is ticked. Untick one in each set, so one is kept.").color(p.danger));
        } else if state.confirming {
            ui.label(format!("Move {count} files ({}) to the {TRASH}? They can be put back from there.", fsops::format_size(size)));
            ui.horizontal(|ui| {
                if ui.button("Back").clicked() {
                    state.confirming = false;
                }
                if ui.button(RichText::new(format!("Move to the {TRASH}")).strong()).clicked() {
                    trash = Some(state.ticked.iter().cloned().collect::<Vec<_>>());
                    state.confirming = false;
                }
            });
        } else {
            ui.horizontal(|ui| {
                if ui.button("Look again").clicked() {
                    state.restart(ctx);
                }
                if state.pending.is_some() {
                    ui.spinner();
                    ui.label(format!("Moving them to the {TRASH}…"));
                } else if ui.add_enabled(count > 0, egui::Button::new(format!("Move {count} ticked to the {TRASH}"))).clicked() {
                    state.confirming = true;
                }
            });
        }
    });
    if let Some(paths) = trash {
        // The list only changes once the trash job says what happened.
        let id = sh.worker.queue(Job::new(JobKind::Trash, paths.clone(), None));
        state.pending = Some((id, paths));
        state.note = None;
    }
    if !open {
        sh.duplicates = None;
    }
}

// ------------------------------------------------------------------------------------------------
// Unfinished copies left behind

pub struct LeftoverState {
    dir: PathBuf,
    found: Vec<(PathBuf, u64, Option<std::time::SystemTime>)>,
    note: Option<String>,
}

impl LeftoverState {
    pub fn new(dir: PathBuf) -> LeftoverState {
        let mut state = LeftoverState { dir, found: Vec::new(), note: None };
        state.look();
        state
    }

    /// Only what no running copy is using, here and in the folders inside, where a folder copy
    /// leaves them.
    fn look(&mut self) {
        self.found = fsops::find_leftovers(&self.dir)
            .into_iter()
            .map(|path| {
                let meta = std::fs::symlink_metadata(&path).ok();
                let size = meta.as_ref().map_or(0, |meta| meta.len());
                (path, size, meta.and_then(|meta| meta.modified().ok()))
            })
            .collect();
    }
}

/// A whole file or folder left under a temporary name by a batch rename that was cut off.
fn is_cut_off_rename(path: &std::path::Path) -> bool {
    path.file_name().is_some_and(|name| name.to_string_lossy().ends_with(".waypoint-renaming"))
}

pub fn leftover_window(app: &mut App, ctx: &egui::Context) {
    let p = app.sh.palette;
    let Some(state) = app.sh.leftovers.as_mut() else { return };
    let mut open = true;
    let mut trash = None;
    let mut changed = false;
    tool_window("Unfinished copies", "leftovers-window", ctx).default_size([560.0, 320.0]).open(&mut open).show(ctx, |ui| {
        ui.label(format!("In {}", state.dir.display()));
        ui.label(RichText::new("These were being copied when a copy was stopped or Waypoint closed. Each holds only part of a file, except any marked as from a rename that was cut off: those are whole, and get their old names back. Copies still running are never listed.").size(12.0).color(p.dim));
        ui.separator();
        if let Some(note) = &state.note {
            ui.label(RichText::new(note).color(p.dim));
        }
        if state.found.is_empty() {
            ui.label("Nothing unfinished is left here.");
            return;
        }
        ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
            for (path, size, modified) in &state.found {
                ui.horizontal(|ui| {
                    let original = fsops::leftover_original_name(&path.file_name().unwrap_or_default().to_string_lossy());
                    ui.label(RichText::new(original).strong());
                    if is_cut_off_rename(path) {
                        ui.label(RichText::new("whole, from a rename that was cut off").size(12.0).color(p.dim));
                    }
                    // One found deeper down says which folder it's in.
                    if let Some(within) = path.parent().and_then(|parent| parent.strip_prefix(&state.dir).ok()).filter(|within| !within.as_os_str().is_empty()) {
                        ui.label(RichText::new(format!("in {}", within.display())).size(12.0).color(p.dim));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(format!("{}, {}", fsops::format_size(*size), fsops::format_date(*modified))).size(12.0).color(p.dim));
                    });
                });
            }
        });
        ui.separator();
        ui.horizontal(|ui| {
            if ui.button(format!("Move them to the {TRASH}")).on_hover_text("They can still be brought back from there").clicked() {
                // Checked again now, in case a copy has started using one.
                state.look();
                // Whole items from a cut-off rename are never binned as if they were scraps.
                trash = Some(state.found.iter().map(|(path, _, _)| path.clone()).filter(|path| !is_cut_off_rename(path)).collect::<Vec<_>>());
            }
            if ui.button("Keep them, renamed").on_hover_text("Gives each a plain name ending in (unfinished), so it's easy to see and open. Items from a cut-off rename get their old names back.").clicked() {
                state.look();
                let mut kept = 0;
                for (path, _, _) in &state.found {
                    let original = fsops::leftover_original_name(&path.file_name().unwrap_or_default().to_string_lossy());
                    let name = if is_cut_off_rename(path) { original } else { format!("{original} (unfinished)") };
                    let target = fsops::unique_path(path.parent().unwrap_or(&state.dir), std::ffi::OsStr::new(&name));
                    if crate::fsguard::place_new(path, &target).is_ok() {
                        kept += 1;
                    }
                }
                state.note = Some(format!("Renamed {kept}."));
                changed = true;
            }
        });
    });
    if let Some(paths) = trash {
        if !paths.is_empty() {
            state.note = Some(format!("{} sent to the {TRASH}.", paths.len()));
            app.sh.worker.submit(Job::new(JobKind::Trash, paths, None));
        }
        state.found.clear();
    }
    if changed {
        state.look();
        app.refresh_visible(ctx);
    }
    if !open {
        app.sh.leftovers = None;
    }
}


// ------------------------------------------------------------------------------------------------
// GitHub branches

type BranchList = Result<(String, Vec<String>), String>;

pub struct BranchPicker {
    panel: u64,
    place: PathBuf,
    current: Option<String>,
    rx: Receiver<BranchList>,
    found: Option<BranchList>,
    query: String,
}

impl BranchPicker {
    pub fn new(panel: u64, place: PathBuf, ctx: &egui::Context) -> Option<BranchPicker> {
        let (owner, repo, current) = crate::github::repo_of(&place)?;
        let (tx, rx) = std::sync::mpsc::channel();
        let wake = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(crate::github::branches(&owner, &repo));
            wake.request_repaint();
        });
        Some(BranchPicker { panel, place, current, rx, found: None, query: String::new() })
    }
}

pub fn branch_window(app: &mut App, ctx: &egui::Context) {
    let p = app.sh.palette;
    let sh = &mut app.sh;
    let Some(picker) = sh.branches.as_mut() else { return };
    if let Ok(found) = picker.rx.try_recv() {
        picker.found = Some(found);
    }
    let mut open = true;
    let mut chosen: Option<Option<String>> = None;
    egui::Window::new("Branches")
        .id(gid("branches-window"))
        .open(&mut open)
        .default_size([320.0, 380.0])
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(ctx.content_rect().center())
        .collapsible(false)
        .show(ctx, |ui| match &picker.found {
            None => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Asking GitHub for the branches…");
                });
            }
            Some(Err(error)) => {
                ui.label(RichText::new(error).color(p.danger));
            }
            Some(Ok((default, names))) => {
                ui.add(TextEdit::singleline(&mut picker.query).hint_text(format!("Filter {} branches…", names.len())).desired_width(f32::INFINITY));
                let needle = picker.query.trim().to_lowercase();
                let current = picker.current.clone().unwrap_or_else(|| default.clone());
                ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    for name in names.iter().filter(|name| needle.is_empty() || name.to_lowercase().contains(&needle)) {
                        let label = if name == default { format!("{name}  (default)") } else { name.clone() };
                        if ui.selectable_label(*name == current, label).clicked() {
                            chosen = Some((name != default).then(|| name.clone()));
                        }
                    }
                });
            }
        });
    if let Some(branch) = chosen {
        let place = crate::github::on_branch(&picker.place, branch.as_deref());
        sh.active_panel = picker.panel;
        sh.requests.push(crate::app::Request::Navigate(place));
        open = false;
    }
    if !open {
        sh.branches = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicates_that_failed_to_move_stay_listed() {
        let root = std::env::temp_dir().join(format!("waypoint-settle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let file = |name: &str| {
            let path = root.join(name);
            std::fs::write(&path, "same").unwrap();
            hashing::DupFile { path, modified: None }
        };
        let (a, b, c) = (file("a"), file("b"), file("c"));
        let mut state = DuplicateState { root: root.clone(), run: None, groups: vec![Group { size: 4, files: vec![a.clone(), b.clone(), c.clone()] }], ticked: HashSet::new(), error: None, confirming: false, note: None, pending: None };
        state.ticked.extend([b.path.clone(), c.path.clone()]);
        // The trash job moved b but not c.
        std::fs::remove_file(&b.path).unwrap();
        state.settle(&[b.path.clone(), c.path.clone()], "c: it's in use");
        assert_eq!(state.groups[0].files.len(), 2, "c is still listed beside a");
        assert!(state.ticked.contains(&c.path) && !state.ticked.contains(&b.path));
        let note = state.note.unwrap();
        assert!(note.starts_with("1 file went") && note.contains("1 couldn't be moved") && note.contains("in use"), "{note}");
        let _ = std::fs::remove_dir_all(&root);
    }
}
