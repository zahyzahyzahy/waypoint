//! Renaming many files, saving layouts and confirmations.

use std::path::PathBuf;

use eframe::egui::{self, Align, Button, Color32, Frame, Key, Layout, Margin, Modifiers, RichText, ScrollArea, TextEdit, Ui};

use super::gid;
use crate::app::{App, BatchRename, FindReplaceState, Modal};
use crate::rename::{self, NameScope, TextFormat};
use crate::resize::ResizePreset;
use crate::fsextra::{self, LetterCase};
use crate::fsops::{Job, JobKind};

pub fn batch_rename(app: &mut App, ui: &mut Ui, mut state: BatchRename) -> Option<Modal> {
    let ctx = ui.ctx().clone();
    let p = app.sh.palette;
    let plan = fsextra::plan_batch(&state.sources, &state.pattern, state.start, state.case);
    let mut close = false;
    let mut apply = false;
    let edit_id = gid("batch-pattern");

    egui::Modal::new(gid("batch-rename")).frame(Frame::popup(&ctx.global_style()).fill(p.bar).inner_margin(Margin::same(16))).show(&ctx, |ui| {
        ui.set_width(520.0_f32.min(ctx.content_rect().width() - 80.0));
        ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
        ui.label(RichText::new(format!("Rename {} items", state.sources.len())).size(16.0).strong());
        let response = ui.add(TextEdit::singleline(&mut state.pattern).id(edit_id).desired_width(f32::INFINITY));
        if !response.has_focus() && !response.lost_focus() {
            response.request_focus();
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Add:").color(p.dim));
            for (label, token) in [("Name", "{name}"), ("Extension", "{ext}"), ("Number", "{n}"), ("001", "{n:3}"), ("Today", "{date}"), ("Created", "{created}"), ("Modified", "{modified}")] {
                if ui.small_button(label).clicked() {
                    state.pattern.push_str(token);
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label("Start at");
            ui.add(egui::DragValue::new(&mut state.start).range(0..=1_000_000));
            ui.add_space(10.0);
            ui.selectable_value(&mut state.case, LetterCase::Keep, "Keep case");
            ui.selectable_value(&mut state.case, LetterCase::Upper, "UPPER");
            ui.selectable_value(&mut state.case, LetterCase::Lower, "lower");
        });
        ui.separator();
        ScrollArea::vertical().max_height(260.0).auto_shrink([false, true]).show(ui, |ui| {
            match &plan {
                Ok(list) => {
                    for (from, to) in list.iter().take(500) {
                        let old = from.file_name().unwrap_or_default().to_string_lossy();
                        ui.horizontal(|ui| {
                            ui.add(egui::Label::new(RichText::new(old).size(12.5).color(p.dim)).truncate());
                            ui.label(RichText::new("→").color(p.faint));
                            ui.add(egui::Label::new(RichText::new(to).size(12.5)).truncate());
                        });
                    }
                }
                Err(message) => {
                    ui.label(RichText::new(message).color(p.danger));
                }
            }
        });
        ui.separator();
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.add_enabled(plan.is_ok(), Button::new("Rename")).clicked() {
                apply = true;
            }
            if ui.button("Cancel").clicked() {
                close = true;
            }
        });
    });

    let (enter, escape) = ctx.input_mut(|i| (i.key_pressed(Key::Enter), i.consume_key(Modifiers::NONE, Key::Escape)));
    if escape || close {
        return None;
    }
    if (apply || enter) && plan.is_ok() {
        let Ok(list) = plan else { return None };
        let outcome = fsextra::run_batch(&list);
        if let Some(id) = app.sh.worker.record_renames(&list, &outcome) {
            app.sh.undo.push(id);
        }
        match outcome {
            Ok(count) => {
                app.sh.say(format!("Renamed {count} items"), false);
                app.refresh_visible(&ctx);
            }
            Err(message) => app.sh.say(message, true),
        }
        return None;
    }
    Some(Modal::BatchRename(state))
}

pub fn find_replace(app: &mut App, ui: &mut Ui, mut state: Box<FindReplaceState>) -> Option<Modal> {
    let ctx = ui.ctx().clone();
    let p = app.sh.palette;
    let (mut close, mut apply) = (false, false);
    if state.preview.as_ref().is_none_or(|(options, _)| *options != state.options) {
        state.preview = Some((state.options.clone(), rename::preview(&state.sources, &state.options)));
    }

    egui::Modal::new(gid("find-replace")).frame(Frame::popup(&ctx.global_style()).fill(p.bar).inner_margin(Margin::same(16))).show(&ctx, |ui| {
        ui.set_width(600.0_f32.min(ctx.content_rect().width() - 80.0));
        ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
        ui.label(RichText::new(format!("Find and replace in {} names", state.sources.len())).size(16.0).strong());
        let options = &mut state.options;
        let find = ui.add(TextEdit::singleline(&mut options.find).hint_text("Find").desired_width(f32::INFINITY));
        if std::mem::take(&mut state.fresh) {
            find.request_focus();
        }
        ui.add(TextEdit::singleline(&mut options.replace).hint_text("Replace with").desired_width(f32::INFINITY));
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut options.regex, "Regular expression").on_hover_text("Groups go in the replacement as $1, or ${1} when letters follow");
            ui.checkbox(&mut options.match_case, "Match case");
            ui.checkbox(&mut options.all, "Every match").on_hover_text("Off changes only the first match in each name");
            ui.checkbox(&mut options.number, "Number items").on_hover_text("${} in the replacement becomes a number. ${start=10,increment=2,padding=3} sets how it counts");
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Change").color(p.dim));
            ui.selectable_value(&mut options.scope, NameScope::NameAndExtension, "Whole name");
            ui.selectable_value(&mut options.scope, NameScope::NameOnly, "Name only");
            ui.selectable_value(&mut options.scope, NameScope::ExtensionOnly, "Extension only");
            ui.add_space(8.0);
            ui.checkbox(&mut options.skip_folders, "Skip folders");
            ui.checkbox(&mut options.skip_files, "Skip files");
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Letters").color(p.dim));
            ui.selectable_value(&mut options.format, TextFormat::Keep, "Keep");
            ui.selectable_value(&mut options.format, TextFormat::Lower, "lower");
            ui.selectable_value(&mut options.format, TextFormat::Upper, "UPPER");
            ui.selectable_value(&mut options.format, TextFormat::Title, "Every Word");
            ui.selectable_value(&mut options.format, TextFormat::Sentence, "First word");
        });
        ui.label(RichText::new("Dates in the replacement: $YYYY $YY $MM $DD $hh $mm $ss, from when the file was created.").size(11.5).color(p.faint));
        ui.separator();
        let Some((_, preview)) = &state.preview else { return };
        ScrollArea::vertical().max_height(240.0).auto_shrink([false, true]).show(ui, |ui| {
            for row in preview.rows.iter().take(1000) {
                let old = row.path.file_name().unwrap_or_default().to_string_lossy();
                ui.horizontal(|ui| {
                    if row.new_name == old {
                        ui.add(egui::Label::new(RichText::new(old).size(12.5).color(p.faint)).truncate());
                    } else {
                        ui.add(egui::Label::new(RichText::new(old).size(12.5).color(p.dim)).truncate());
                        ui.label(RichText::new("→").color(p.faint));
                        ui.add(egui::Label::new(RichText::new(&row.new_name).size(12.5)).truncate());
                    }
                });
            }
        });
        if let Some(problem) = &preview.problem {
            ui.label(RichText::new(problem).color(p.danger));
        }
        ui.separator();
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let usable = preview.problem.is_none() && !preview.plan.is_empty();
            let label = if preview.plan.is_empty() { "Nothing to rename".to_owned() } else { format!("Rename {}", preview.plan.len()) };
            apply |= ui.add_enabled(usable, Button::new(label)).clicked();
            close |= ui.button("Cancel").clicked();
        });
    });

    let (enter, escape) = ctx.input_mut(|i| (i.key_pressed(Key::Enter), i.consume_key(Modifiers::NONE, Key::Escape)));
    if escape || close {
        return None;
    }
    let ready = state.preview.as_ref().is_some_and(|(_, preview)| preview.problem.is_none() && !preview.plan.is_empty());
    if (apply || enter) && ready {
        let Some((_, preview)) = &state.preview else { return None };
        let outcome = fsextra::run_batch(&preview.plan);
        if let Some(id) = app.sh.worker.record_renames(&preview.plan, &outcome) {
            app.sh.undo.push(id);
        }
        match outcome {
            Ok(count) => {
                app.sh.say(format!("Renamed {count} items"), false);
                app.refresh_visible(&ctx);
            }
            Err(message) => app.sh.say(message, true),
        }
        return None;
    }
    Some(Modal::FindReplace(state))
}

pub fn resize_custom(app: &mut App, ui: &mut Ui, mut width: u32, mut height: u32) -> Option<Modal> {
    let ctx = ui.ctx().clone();
    let p = app.sh.palette;
    let (mut close, mut apply) = (false, false);
    egui::Modal::new(gid("resize-custom")).frame(Frame::popup(&ctx.global_style()).fill(p.bar).inner_margin(Margin::same(16))).show(&ctx, |ui| {
        ui.spacing_mut().item_spacing = egui::vec2(6.0, 8.0);
        ui.label(RichText::new("Resize to a custom size").size(16.0).strong());
        ui.horizontal(|ui| {
            ui.add(egui::DragValue::new(&mut width).range(1..=crate::resize::LARGEST_SIDE).suffix(" wide"));
            ui.label("×");
            ui.add(egui::DragValue::new(&mut height).range(1..=crate::resize::LARGEST_SIDE).suffix(" high"));
        });
        ui.label(RichText::new("Makes copies. How they fit is under Settings, Resizing pictures.").size(11.5).color(p.faint));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            apply |= ui.button("Resize").clicked();
            close |= ui.button("Cancel").clicked();
        });
    });
    let (enter, escape) = ctx.input_mut(|i| (i.key_pressed(Key::Enter), i.consume_key(Modifiers::NONE, Key::Escape)));
    if escape || close {
        return None;
    }
    if apply || enter {
        let name = format!("{width}x{height}");
        app.resize_selected(ResizePreset { name, width, height });
        return None;
    }
    Some(Modal::ResizeCustom { width, height })
}

pub fn save_layout(app: &mut App, ui: &mut Ui, mut name: String, mut fresh: bool) -> Option<Modal> {
    let ctx = ui.ctx().clone();
    let p = app.sh.palette;
    let mut save = false;
    let mut close = false;
    egui::Modal::new(gid("save-layout")).frame(Frame::popup(&ctx.global_style()).fill(p.bar).inner_margin(Margin::same(16))).show(&ctx, |ui| {
        ui.set_width(340.0);
        ui.label(RichText::new("Save this workspace").size(16.0).strong());
        ui.label(RichText::new("Keeps the window size, panels, tabs, pins and each tab's view, to switch back to later. Using an existing name updates it.").color(p.dim));
        let response = ui.add(TextEdit::singleline(&mut name).hint_text("Workspace name").desired_width(f32::INFINITY));
        if fresh {
            response.request_focus();
            fresh = false;
        }
        save = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            save |= ui.button("Save").clicked();
            close = ui.button("Cancel").clicked();
        });
        let existing: Vec<String> = app.sh.layouts.iter().map(|(n, _)| n.clone()).collect();
        for existing_name in existing {
            ui.horizontal(|ui| {
                ui.label(RichText::new(&existing_name).color(p.dim));
                if ui.small_button("Delete").clicked() {
                    app.sh.layouts.retain(|(n, _)| *n != existing_name);
                    if app.sh.workspace.as_deref() == Some(existing_name.as_str()) {
                        app.sh.workspace = None;
                    }
                }
            });
        }
    });
    let escape = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
    if close || escape {
        return None;
    }
    let trimmed = name.trim().to_owned();
    if save && !trimmed.is_empty() {
        let layout = app.snapshot_layout();
        crate::app::remember_workspace(&mut app.sh.layouts, &trimmed, layout);
        app.sh.workspace = Some(trimmed.clone());
        app.sh.say(format!("Saved workspace \"{trimmed}\""), false);
        return None;
    }
    Some(Modal::SaveLayout { name, fresh })
}

/// A small prompt for a pattern such as `*.jpg`, selecting what fits it in the active panel.
pub fn select_pattern(app: &mut App, ui: &mut Ui, mut text: String, mut add: bool, mut fresh: bool) -> Option<Modal> {
    let ctx = ui.ctx().clone();
    let p = app.sh.palette;
    let (mut apply, mut close) = (false, false);
    // Counted again only when the pattern or the list changes, not on every repaint (a big folder
    // made each frame of this dialog take a noticeable moment).
    let count_id = gid("select-pattern-count");
    let stamp = (text.clone(), app.pane().view_generation, app.pane().view.len());
    let count = match ctx.data(|d| d.get_temp::<((String, u64, usize), usize)>(count_id)) {
        Some((at, count)) if at == stamp => count,
        _ => {
            let patterns = crate::organize::split_patterns(&text);
            let pane = app.pane();
            let count = pane.view.iter().filter(|&&index| patterns.iter().any(|pattern| crate::organize::wildcard_match(pattern, &pane.entries[index as usize].name))).count();
            ctx.data_mut(|d| d.insert_temp(count_id, (stamp, count)));
            count
        }
    };
    egui::Modal::new(gid("select-pattern")).frame(Frame::popup(&ctx.global_style()).fill(p.bar).inner_margin(Margin::same(16))).show(&ctx, |ui| {
        ui.set_width(360.0);
        ui.label(RichText::new("Select by pattern").size(16.0).strong());
        ui.label(RichText::new("* stands for anything, ? for one character. Separate several with ;").color(p.dim));
        let response = ui.add(TextEdit::singleline(&mut text).hint_text("*.jpg; *.png").desired_width(f32::INFINITY));
        if fresh {
            response.request_focus();
            fresh = false;
        }
        apply = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        ui.checkbox(&mut add, "Add to what's selected");
        ui.label(RichText::new(format!("{count} of {} items match", app.pane().view.len())).size(12.0).color(p.faint));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            apply |= ui.button("Select").clicked();
            close = ui.button("Cancel").clicked();
        });
    });
    if close || ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
        return None;
    }
    if apply {
        let selected = app.pane_mut().select_matching(&text, add);
        app.sh.last_pattern = text;
        app.sh.say(format!("{selected} {} match", if selected == 1 { "item" } else { "items" }), false);
        return None;
    }
    Some(Modal::SelectPattern { text, add, fresh })
}

/// Closing a pinned tab by itself asks first; closing several at once simply leaves it.
pub fn confirm_close_pinned(app: &mut App, ui: &mut Ui, panel: u64, uid: u64) -> Option<Modal> {
    let ctx = ui.ctx().clone();
    let p = app.sh.palette;
    let at = app.panels.iter().position(|candidate| candidate.id == panel)?;
    let index = app.panels[at].tabs.iter().position(|tab| tab.uid == uid)?;
    let title = app.panels[at].tabs[index].title();
    let (escape, enter) = ctx.input_mut(|i| (i.consume_key(Modifiers::NONE, Key::Escape), i.consume_key(Modifiers::NONE, Key::Enter)));
    let mut decision = if escape { Some(false) } else if enter { Some(true) } else { None };
    let frame = Frame::popup(&ctx.global_style()).fill(p.bar).inner_margin(Margin::same(18));
    egui::Modal::new(gid("confirm-close-pinned")).frame(frame).show(&ctx, |ui| {
        ui.set_width(380.0);
        ui.label(RichText::new("Close this pinned tab?").size(16.0).strong());
        ui.add_space(4.0);
        ui.label(format!("\"{title}\" is pinned, so it's kept open unless you close it here."));
        ui.add_space(8.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.button("Close it").clicked() {
                decision = Some(true);
            }
            if ui.button("Keep it").clicked() {
                decision = Some(false);
            }
        });
    });
    match decision {
        Some(true) => {
            app.close_tab_now(panel, index);
            None
        }
        Some(false) => None,
        None => Some(Modal::ConfirmClosePinned { panel, uid }),
    }
}

/// Names a search being saved, or renames one already in the sidebar.
pub fn name_search(app: &mut App, ui: &mut Ui, at: Option<usize>, mut name: String, collection: bool, mut fresh: bool) -> Option<Modal> {
    let ctx = ui.ctx().clone();
    let p = app.sh.palette;
    let (mut save, mut close) = (false, false);
    let search = match at {
        Some(index) => app.sh.saved_searches.get(index)?.clone(),
        None => crate::settings::SavedSearch { collection, ..crate::settings::SavedSearch::of_pane(app.pane(), &name) },
    };
    let title = match (at, search.collection) {
        (Some(_), _) => "Rename",
        (None, true) => "Make a smart collection",
        (None, false) => "Save this search",
    };
    egui::Modal::new(gid("name-search")).frame(Frame::popup(&ctx.global_style()).fill(p.bar).inner_margin(Margin::same(16))).show(&ctx, |ui| {
        ui.set_width(380.0);
        ui.label(RichText::new(title).size(16.0).strong());
        ui.label(RichText::new(search.describe()).color(p.dim));
        if search.collection && at.is_none() {
            ui.label(RichText::new("It shows in the sidebar like a folder, and its results follow the index as files come and go.").size(12.0).color(p.faint));
        }
        let response = ui.add(TextEdit::singleline(&mut name).hint_text("Name").desired_width(f32::INFINITY));
        if fresh {
            response.request_focus();
            fresh = false;
        }
        save = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            save |= ui.button(if at.is_some() { "Rename" } else { "Save" }).clicked();
            close = ui.button("Cancel").clicked();
        });
    });
    if close || ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
        return None;
    }
    let trimmed = name.trim().to_owned();
    if save && !trimmed.is_empty() {
        let searches = &mut app.sh.saved_searches;
        match at {
            Some(index) => {
                if let Some(search) = searches.get_mut(index) {
                    search.name = trimmed.clone();
                }
                // A collection's open tabs take the new name too.
                for tab in app.panels.iter_mut().flat_map(|panel| panel.tabs.iter_mut()) {
                    if tab.collection.as_deref() == Some(search.name.as_str()) {
                        tab.collection = Some(trimmed.clone());
                    }
                }
            }
            None => {
                // A name already used is updated rather than repeated.
                searches.retain(|old| !(old.name == trimmed && old.collection == search.collection));
                searches.push(crate::settings::SavedSearch { name: trimmed.clone(), ..search.clone() });
                if search.collection {
                    app.pane_mut().collection = Some(trimmed.clone());
                }
            }
        }
        app.sh.say(format!("Saved \"{trimmed}\" in the sidebar"), false);
        return None;
    }
    Some(Modal::NameSearch { at, name, collection, fresh })
}

pub fn confirm_delete(


app: &mut App, ui: &mut Ui, paths: Vec<PathBuf>) -> Option<Modal> {
    let ctx = ui.ctx().clone();
    let p = app.sh.palette;
    let in_trash = fsextra::is_trash(&app.pane().dir);
    let mut decision = None;
    if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
        decision = Some(false);
    }
    let frame = Frame::popup(&ctx.global_style()).fill(p.bar).inner_margin(Margin::same(18));
    egui::Modal::new(gid("confirm-delete")).frame(frame).show(&ctx, |ui| {
        ui.set_width(400.0);
        ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
        let title = if paths.len() == 1 { "Delete this item permanently?".to_owned() } else { format!("Delete {} items permanently?", paths.len()) };
        ui.label(RichText::new(title).size(16.0).strong());
        for path in paths.iter().take(5) {
            let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
            ui.add(egui::Label::new(RichText::new(name).color(p.dim)).truncate());
        }
        if paths.len() > 5 {
            ui.label(RichText::new(format!("and {} more", paths.len() - 5)).color(p.dim));
        }
        let trash = if cfg!(windows) { "Recycle Bin" } else { "Trash" };
        ui.label(if in_trash { "This can't be undone.".to_owned() } else { format!("This skips the {trash} and can't be undone.") });
        // Asked of the drives once, not on every repaint (a share that's stopped answering would
        // freeze the window).
        let no_bin_id = gid(("confirm-delete-no-bin", paths.len(), paths.first().cloned()));
        let no_bin = match ui.ctx().data(|d| d.get_temp::<bool>(no_bin_id)) {
            Some(known) => known,
            None => {
                let known = paths.iter().take(50).any(|path| !fsextra::has_recycle_bin(path));
                ui.ctx().data_mut(|d| d.insert_temp(no_bin_id, known));
                known
            }
        };
        if !in_trash && no_bin {
            ui.label(RichText::new(format!("It's on a network or removable drive, which has no {trash}, so it can only be deleted permanently.")).color(p.dim));
        }
        ui.add_space(4.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let delete = Button::new(RichText::new("Delete permanently").color(Color32::WHITE)).fill(p.danger);
            if ui.add(delete).clicked() {
                decision = Some(true);
            }
            if ui.button("Cancel").clicked() {
                decision = Some(false);
            }
        });
    });
    match decision {
        Some(true) => {
            if in_trash {
                let items: Vec<_> = app.pane().selected_entries().filter_map(|e| e.trash.clone()).collect();
                app.sh.worker.submit(Job::for_trash_items(JobKind::Purge, items));
            } else {
                app.sh.worker.submit(Job::new(JobKind::Delete, paths, None));
            }
            None
        }
        Some(false) => None,
        None => Some(Modal::ConfirmDelete(paths)),
    }
}

/// Clicking a bookmark that can't be opened asks whether to remove it, as the original asks of
/// its Go-to entries (`0x140002170`), rather than failing to open it.
pub fn forget_place(app: &mut App, ui: &mut Ui, path: PathBuf, state: fsextra::PlaceState) -> Option<Modal> {
    let ctx = ui.ctx().clone();
    let p = app.sh.palette;
    let mut decision = None;
    if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
        decision = Some(false);
    }
    let name = path.file_name().map_or_else(|| path.to_string_lossy().into_owned(), |name| name.to_string_lossy().into_owned());
    let why = match state {
        fsextra::PlaceState::Offline => format!("\"{name}\" is on a drive that isn't connected right now. Keep the bookmark if the drive will be back."),
        _ => format!("\"{name}\" isn't where it was saved any more. It may have been moved, renamed or deleted."),
    };
    let frame = Frame::popup(&ctx.global_style()).fill(p.bar).inner_margin(Margin::same(18));
    egui::Modal::new(gid("forget-place")).frame(frame).show(&ctx, |ui| {
        ui.set_width(400.0);
        ui.label(RichText::new("Remove this bookmark?").size(16.0).strong());
        ui.add_space(4.0);
        ui.label(why);
        ui.label(RichText::new(path.to_string_lossy()).size(12.0).color(p.dim));
        ui.add_space(8.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.add(Button::new(RichText::new("Remove bookmark").color(Color32::WHITE)).fill(p.danger)).clicked() {
                decision = Some(true);
            }
            if ui.button("Keep it").clicked() {
                decision = Some(false);
            }
        });
    });
    match decision {
        Some(true) => {
            app.sh.bookmarks.retain(|bookmark| *bookmark != path);
            app.sh.place_states.remove(&path);
            None
        }
        Some(false) => None,
        None => Some(Modal::ForgetPlace(path, state)),
    }
}

pub fn confirm_empty_trash(app: &mut App, ui: &mut Ui) -> Option<Modal> {
    let ctx = ui.ctx().clone();
    let p = app.sh.palette;
    let mut decision = None;
    if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
        decision = Some(false);
    }
    let frame = Frame::popup(&ctx.global_style()).fill(p.bar).inner_margin(Margin::same(18));
    egui::Modal::new(gid("confirm-empty")).frame(frame).show(&ctx, |ui| {
        ui.set_width(380.0);
        ui.label(RichText::new("Empty the trash?").size(16.0).strong());
        ui.add_space(4.0);
        ui.label("Everything in it is removed for good. This can't be undone.");
        ui.add_space(8.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let empty = Button::new(RichText::new("Empty the trash").color(Color32::WHITE)).fill(p.danger);
            if ui.add(empty).clicked() {
                decision = Some(true);
            }
            if ui.button("Cancel").clicked() {
                decision = Some(false);
            }
        });
    });
    match decision {
        Some(true) => {
            match fsextra::all_trash_items() {
                Ok(items) => app.sh.worker.submit(Job::for_trash_items(JobKind::Purge, items)),
                Err(message) => app.sh.say(message, true),
            }
            None
        }
        Some(false) => None,
        None => Some(Modal::ConfirmEmptyTrash),
    }
}
