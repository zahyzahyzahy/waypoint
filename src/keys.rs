//! Keyboard handling: the shortcuts in the key map, plus moving around the list.

use std::path::PathBuf;

use eframe::egui::{self, Event, Key, Modifiers};

use crate::app::{Action, App, DropHow, Modal, Request};
use crate::settings::CharacterKeys;
use crate::ui;

impl App {
    pub fn handle_keys(&mut self, ctx: &egui::Context) {
        if self.sh.rename.is_some() || matches!(self.sh.modal, Some(Modal::ConfirmDelete(_) | Modal::ConfirmEmptyTrash)) {
            return;
        }
        // While a command waits for a new key, that key belongs to the palette.
        if matches!(&self.sh.modal, Some(Modal::Palette(state)) if state.capture.is_some()) {
            return;
        }

        // These work even while typing in a box.
        let mut fired: Vec<Action> = Vec::new();
        ctx.input_mut(|i| {
            for (binding, action) in &self.sh.keymap.global {
                if i.consume_key(binding.modifiers, binding.key) {
                    fired.push(*action);
                }
            }
        });
        for action in fired {
            self.run(action, ctx);
        }

        if self.sh.modal.is_some() || ctx.egui_wants_keyboard_input() || self.sh.filter_keys_frame == Some(ctx.cumulative_frame_nr()) {
            return;
        }

        let mut fired: Vec<Action> = Vec::new();
        let mut typed = String::new();
        let mut erase = false;
        let mut escape = false;
        let mut moves: Vec<(isize, bool, bool)> = Vec::new();
        let mut jump: Option<(bool, bool)> = None;
        let mut tree_step: Option<bool> = None;
        let mode = self.pane().view_settings.mode;
        let (page, columns) = {
            let pane = self.pane();
            let row = ui::row_height(&self.sh.settings, mode, pane.view_settings.content_zoom);
            (((pane.viewport_h / row) as isize - 1).max(1), pane.columns.max(1) as isize)
        };
        let side_keys_move = columns > 1;
        let is_tree = mode == crate::view::ViewMode::Tree;
        let character_keys = self.sh.settings.character_keys;
        let mut dropped: Vec<PathBuf> = Vec::new();

        let return_renames = cfg!(target_os = "macos") && self.sh.settings.return_renames;
        ctx.input_mut(|i| {
            if return_renames && i.consume_key(Modifiers::NONE, Key::Enter) {
                fired.push(Action::Rename);
            }
            for (binding, action) in &self.sh.keymap.local {
                // Unmodified letters only act as shortcuts if the person asked for that.
                let plain_letter = binding.modifiers.is_none() && is_character_key(binding.key)
                    || binding.modifiers == Modifiers::SHIFT && binding.key != Key::Space && is_character_key(binding.key);
                if plain_letter && character_keys != CharacterKeys::Hotkeys {
                    continue;
                }
                // Shift and an arrow extends the selection unless a tree can use it.
                if matches!(action, Action::TreeOpenAll | Action::TreeCloseAll) && !is_tree {
                    continue;
                }
                if i.consume_key(binding.modifiers, binding.key) {
                    fired.push(*action);
                }
            }
            let shift = i.modifiers.shift;
            let only_highlight = i.modifiers.command;
            if !i.modifiers.alt {
                let step = columns;
                if i.consume_key(Modifiers::NONE, Key::ArrowDown) {
                    moves.push((step, shift, only_highlight));
                }
                if i.consume_key(Modifiers::NONE, Key::ArrowUp) {
                    moves.push((-step, shift, only_highlight));
                }
                if side_keys_move && i.consume_key(Modifiers::NONE, Key::ArrowRight) {
                    moves.push((1, shift, only_highlight));
                }
                if side_keys_move && i.consume_key(Modifiers::NONE, Key::ArrowLeft) {
                    moves.push((-1, shift, only_highlight));
                }
                if is_tree && i.consume_key(Modifiers::NONE, Key::ArrowRight) {
                    tree_step = Some(true);
                }
                if is_tree && i.consume_key(Modifiers::NONE, Key::ArrowLeft) {
                    tree_step = Some(false);
                }
                if i.consume_key(Modifiers::NONE, Key::PageDown) {
                    moves.push((page * step, shift, only_highlight));
                }
                if i.consume_key(Modifiers::NONE, Key::PageUp) {
                    moves.push((-page * step, shift, only_highlight));
                }
                if i.consume_key(Modifiers::NONE, Key::Home) {
                    jump = Some((false, shift));
                }
                if i.consume_key(Modifiers::NONE, Key::End) {
                    jump = Some((true, shift));
                }
            }
            if i.consume_key(Modifiers::NONE, Key::Backspace) {
                erase = true;
            }
            if i.consume_key(Modifiers::NONE, Key::Escape) {
                escape = true;
            }
            let modifiers = i.modifiers;
            i.events.retain(|event| match event {
                Event::Copy => {
                    fired.push(Action::Copy);
                    false
                }
                Event::Cut => {
                    // Windows reports Shift+Delete as "cut"; here it means delete permanently.
                    fired.push(if cfg!(windows) && modifiers.shift { Action::DeleteForever } else { Action::Cut });
                    false
                }
                Event::Paste(_) | Event::PasteImage(_) => {
                    fired.push(Action::Paste);
                    false
                }
                // Ctrl+Alt together is how some keyboards type characters like @.
                Event::Text(text) if (!modifiers.command && !modifiers.ctrl) || modifiers.alt => {
                    typed.push_str(text);
                    false
                }
                _ => true,
            });
            if !i.raw.dropped_files.is_empty() {
                dropped = i.raw.dropped_files.drain(..).map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect();
            }
            if i.pointer.button_pressed(egui::PointerButton::Extra1) {
                fired.push(Action::Back);
            }
            if i.pointer.button_pressed(egui::PointerButton::Extra2) {
                fired.push(Action::Forward);
            }
        });

        // A key that ran a command has done its job, whatever text it also produced.
        if !fired.is_empty() {
            typed.clear();
        }
        if !dropped.is_empty() {
            self.sh.requests.push(Request::Drop { paths: dropped, dest: PathBuf::new(), how: DropHow::Copy });
        }
        for action in fired {
            self.run(action, ctx);
        }
        let pane = self.pane_mut();
        for (delta, extend, only_highlight) in moves {
            if only_highlight {
                pane.move_cursor_only(delta);
            } else {
                pane.move_cursor(delta, extend);
            }
        }
        if let Some((to_end, extend)) = jump {
            let target = if to_end { pane.view.len().saturating_sub(1) } else { 0 };
            pane.cursor_to(target, extend);
        }
        if let Some(open) = tree_step {
            self.tree_step(open, ctx);
        }
        let mut refocus_filter = false;
        let pane = self.pane_mut();
        if erase {
            if pane.filter.is_empty() || pane.filter_kept {
                pane.go_up(ctx);
            } else {
                pane.filter_start.get_or_insert_with(|| pane.filter.clone());
                pane.filter.pop();
                pane.filter_changed(ctx);
                // The cursor goes back to the box, so more presses can't leave the folder.
                refocus_filter = true;
            }
        }
        if escape && std::mem::take(&mut self.sh.filter_box_focused) {
            self.pane_mut().revert_filter(ctx);
        } else if escape {
            // One thing at a time: what's selected, then what's waiting to be cut, then the filter.
            let selected = self.pane().selected_count > 0;
            let dir = self.pane().dir.clone();
            let cut_here = self.sh.clip.cut && self.sh.clip.paths.iter().any(|path| path.parent() == Some(dir.as_path()));
            if selected {
                self.pane_mut().select_none();
            } else if cut_here {
                self.sh.clip = Default::default();
                if let Some(clipboard) = self.sh.clipboard.as_mut() {
                    let _ = clipboard.clear();
                }
            } else {
                let pane = self.pane_mut();
                pane.filter_start = None;
                if pane.deep {
                    pane.filter.clear();
                    pane.set_deep(false, ctx);
                } else if !pane.filter.is_empty() {
                    pane.filter.clear();
                    pane.filter_changed(ctx);
                }
            }
        }
        if refocus_filter {
            self.sh.focus_filter = Some(self.sh.active_panel);
        }
        if !typed.is_empty() {
            // Space never starts a filter; once the text cursor is in the box it goes there instead.
            if typed == " " {
                if character_keys != CharacterKeys::Hotkeys {
                    let quick_look = cfg!(target_os = "macos") && self.sh.settings.space_quick_look;
                    self.run(if quick_look { Action::QuickLook } else { Action::ToggleInspector }, ctx);
                }
                return;
            }
            let pane = self.pane_mut();
            match character_keys {
                CharacterKeys::Filter => {
                    pane.filter_start.get_or_insert_with(|| pane.filter.clone());
                    pane.filter.push_str(&typed);
                    pane.filter_changed(ctx);
                    // From here the text cursor owns Backspace, until Esc.
                    self.sh.focus_filter = Some(self.sh.active_panel);
                }
                CharacterKeys::Jump => pane.jump_to_typed(&typed),
                CharacterKeys::Hotkeys => {}
            }
        }
    }

    /// Right arrow opens a folder or steps inside; left closes it or steps out.
    fn tree_step(&mut self, open: bool, ctx: &egui::Context) {
        let pane = self.pane_mut();
        let Some(at) = pane.cursor else { return };
        let entry = &pane.entries[pane.view[at] as usize];
        let (path, depth, is_dir) = (entry.path.clone(), entry.depth, entry.is_dir && !entry.is_link);
        let expanded = pane.is_expanded(&path);
        if open {
            if is_dir && !expanded {
                pane.expand(path, depth, ctx);
            } else if is_dir {
                pane.move_cursor(1, false);
            }
        } else if is_dir && expanded {
            pane.collapse(&path);
        } else if let Some(parent) = path.parent() {
            let found = pane.view.iter().position(|&i| pane.entries[i as usize].path == parent);
            if let Some(found) = found {
                pane.cursor_to(found, false);
            }
        }
    }
}

fn is_character_key(key: Key) -> bool {
    let name = key.name();
    name.len() == 1 || name.starts_with("Num") || key == Key::Space
}
