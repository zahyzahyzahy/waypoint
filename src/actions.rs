//! What every command does.

use std::path::{Path, PathBuf};
use std::process::Command as Process;

use eframe::egui;

use crate::thumbjobs::ThumbJob;
use crate::menu::MenuTarget;
use crate::network;
use crate::system;
use crate::ui::connect::ConnectState;
use crate::ui::settings_page::SettingsState;
use crate::app::{Action, App, BatchRename, Clip, ClosedTab, DropHow, FindReplaceState, ImageScale, Inspector, Modal, PaletteMode, PaletteState, Panel, RenameState, Request};
use crate::fsextra::{self, LetterCase, RenameSource};
use crate::github;
use crate::fsops::{self, FolderOrder, Job, JobKind, SortKey};
use crate::pane::{Pane, ViewMode};
use crate::settings::{InspectorSide, NewTabPlace, SavedView, DEFAULT_FONT_SIZE, FONT_SIZE_RANGE, SPACING_RANGE, UI_ZOOM_RANGE};
use crate::ui;
use crate::view::{self, GroupKey};

impl App {
    pub fn palette_state(mode: PaletteMode, query: String) -> PaletteState {
        PaletteState { mode, query, selected: 0, fresh: true, capture: None, completions: None, completions_rx: None }
    }

    pub fn run(&mut self, action: Action, ctx: &egui::Context) {
        use Action as A;
        // What's on GitHub is only for looking at.
        if github::is_github(&self.pane().dir)
            && matches!(
                action,
                A::NewFolder | A::NewFile | A::Rename | A::BatchRename | A::FindReplaceNames | A::ResizeCustom | A::ShareFiles | A::NewFolderWithSelection | A::Copy | A::Cut | A::Paste | A::PasteShortcut | A::Duplicate
                    | A::Trash | A::DeleteForever | A::CopyToNextPanel | A::CopyToPreviousPanel | A::MoveToNextPanel | A::MoveToPreviousPanel
                    | A::Reveal | A::OpenTerminal | A::Compress | A::MakeShortcut | A::OpenWith | A::Properties | A::QuickLook
            )
        {
            self.sh.say("GitHub is read only here. Right-click an item for its link", false);
            return;
        }
        match action {
            A::Back => self.pane_mut().go_back(ctx),
            A::Forward => self.pane_mut().go_forward(ctx),
            A::Up => self.pane_mut().go_up(ctx),
            A::Reload => {
                self.sh.loader.forget_details();
                self.pane_mut().refresh(ctx);
            }
            A::RefreshStats => self.refresh_stats(ctx),

            A::Open => self.open_selected(ctx),
            A::OpenInTab => self.open_selected_folders(ctx, FolderTarget::Tab),
            A::OpenInRightSplit => self.open_selected_folders(ctx, FolderTarget::Split(false)),
            A::OpenInBottomSplit => self.open_selected_folders(ctx, FolderTarget::Split(true)),
            A::OpenInWindow => self.open_selected_folders(ctx, FolderTarget::Window),
            A::OpenItsFolder | A::OpenItsFolderInTab => {
                let Some(path) = self.chosen_path() else { return };
                let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else { return };
                let (parent, name) = (parent.to_path_buf(), name.to_string_lossy().into_owned());
                if action == A::OpenItsFolderInTab {
                    self.add_tab(parent, ctx);
                } else {
                    self.go(parent, ctx);
                }
                self.pane_mut().select_when_loaded(name, false);
            }
            A::OpenLinkTarget => {
                let Some(path) = self.chosen_path() else { return };
                match std::fs::canonicalize(&path) {
                    Ok(real) => {
                        let shown = real.to_string_lossy().trim_start_matches("\\\\?\\").to_owned();
                        self.open_path_text(&shown, ctx);
                    }
                    Err(error) => self.sh.say(fsops::describe_error(&error), true),
                }
            }
            A::ContextMenu => {
                let rect = self.sh.panel_rects.get(&self.sh.active_panel).copied();
                let inside = ctx.pointer_latest_pos().filter(|at| rect.is_some_and(|rect| rect.contains(*at)));
                let at = inside.or(rect.map(|rect| rect.center())).unwrap_or_default();
                let target = if self.pane().selected_paths().is_empty() { MenuTarget::Background } else { MenuTarget::Selection };
                self.open_context_menu(target, at, false, ctx);
            }
            A::ConnectShare => self.sh.modal = Some(Modal::Connect(ConnectState::new(String::new(), String::new()))),
            A::RemoteStorage => {
                if self.sh.remote_manager.is_none() {
                    self.sh.remote_manager = Some(crate::ui::remote::ManagerState::new());
                }
            }
            A::Properties | A::OpenWith | A::Compress => self.system_command(action, ctx),
            A::QuickLook => self.toggle_quick_look(ctx),
            A::Undo => self.undo_last(ctx),
            A::CopyName => {
                let names: Vec<String> = self.pane().selected_entries().map(|entry| entry.name.clone()).collect();
                if !names.is_empty() {
                    self.sh.copy_text(names.join("\n"));
                }
            }
            A::SelectSameType => {
                let pane = self.pane_mut();
                let Some(wanted) = pane.cursor_entry().map(|entry| entry.extension().to_owned()) else { return };
                let matching: Vec<usize> = pane.view.iter().enumerate().filter(|(_, index)| {
                    let entry = &pane.entries[**index as usize];
                    !entry.is_dir && entry.extension() == wanted
                }).map(|(at, _)| at).collect();
                pane.select_positions(matching.into_iter(), false);
            }
            A::ComparePanels => self.compare_panels(ctx),
            A::SelectPattern => self.sh.modal = Some(Modal::SelectPattern { text: self.sh.last_pattern.clone(), add: false, fresh: true }),
            A::SyncPanels => {
                if let Some((here, there)) = self.panel_pair() {
                    // Left and right as they are on screen: the panel that comes first is the left.
                    let order = self.panel_order();
                    let next_is_first = order.first() != Some(&self.sh.active_panel);
                    let (left, right) = if next_is_first { (there, here) } else { (here, there) };
                    self.sh.sync = Some(crate::ui::sync::SyncState::new(left, right, ctx));
                }
            }
            A::MakeShortcut => {
                let sources = self.pane().selected_paths();
                let dest = self.pane().dir.clone();
                if !sources.is_empty() && !fsextra::is_virtual(&dest) {
                    self.sh.worker.submit(Job::new(JobKind::Link, sources, Some(dest)));
                }
            }
            A::Reveal => {
                let target = self.pane().selected_paths().into_iter().next().unwrap_or_else(|| self.pane().dir.clone());
                if let Err(error) = reveal(&target) {
                    self.sh.say(format!("Couldn't show it: {error}"), true);
                }
            }
            A::OpenTerminal => {
                if self.refuse_if_virtual("a terminal") {
                    return;
                }
                if let Err(error) = open_terminal(&self.pane().dir) {
                    self.sh.say(format!("Couldn't open a terminal: {error}"), true);
                }
            }
            A::OpenComputer => self.go(PathBuf::from(fsextra::COMPUTER), ctx),
            A::GoHome => self.go_to_place(dirs::home_dir(), ctx),
            A::GoDesktop => self.go_to_place(dirs::desktop_dir(), ctx),
            A::GoDocuments => self.go_to_place(dirs::document_dir(), ctx),
            A::GoDownloads => self.go_to_place(dirs::download_dir(), ctx),
            A::GoApplications => self.go_to_place(Some(PathBuf::from("/Applications")), ctx),
            A::OpenPrivacySettings => self.say_if_failed(crate::system::open_privacy_settings()),
            A::ShareFiles => {
                let paths = self.pane().selected_paths();
                self.say_if_failed(crate::system::share(&paths));
            }
            A::NewFolderWithSelection => self.new_folder_with_selection(ctx),
            A::MenuSettings => {
                let mut state = crate::ui::settings_page::SettingsState::new(ctx);
                state.page = crate::ui::settings_page::Page::Menu;
                self.sh.modal = Some(Modal::Options(Box::new(state)));
            }
            A::OpenTrash => self.go(PathBuf::from(fsextra::TRASH), ctx),
            A::OpenGitHub => self.go(PathBuf::from(github::ROOT), ctx),
            A::OpenOnGitHub | A::CopyGitHubLink => self.github_link(action),

            A::NewTab => {
                let dir = match self.sh.settings.new_tab {
                    NewTabPlace::Current => self.pane().dir.clone(),
                    NewTabPlace::Home => dirs::home_dir().unwrap_or_else(|| self.pane().dir.clone()),
                    NewTabPlace::Computer => PathBuf::from(fsextra::COMPUTER),
                };
                self.add_tab(dir, ctx);
            }
            A::DuplicateTab => {
                let dir = self.pane().dir.clone();
                self.add_tab(dir, ctx);
            }
            A::TabToWindow => {
                let dir = self.pane().dir.clone();
                self.open_new_window(&dir);
            }
            A::TabLeft | A::TabRight => {
                let panel = self.panel_mut();
                let active = panel.active;
                panel.move_tab(active, action == A::TabRight);
            }
            A::TogglePinTab => {
                let panel = self.panel_mut();
                let (active, on) = (panel.active, !panel.pane().pinned);
                panel.set_pinned(active, on);
            }
            A::CloseTab => {
                let (id, active) = (self.sh.active_panel, self.panel().active);
                self.close_tab(id, active);
            }
            A::CloseOtherTabs => {
                let id = self.sh.active_panel;
                let active = self.panel().active;
                self.close_tabs_where(id, |index| index != active);
            }
            A::CloseLeftTabs => {
                let id = self.sh.active_panel;
                let active = self.panel().active;
                self.close_tabs_where(id, |index| index < active);
            }
            A::CloseRightTabs => {
                let id = self.sh.active_panel;
                let active = self.panel().active;
                self.close_tabs_where(id, |index| index > active);
            }
            A::CloseAllTabs => {
                let id = self.sh.active_panel;
                if self.panel().pinned_count() > 0 {
                    // The pinned tabs keep the panel open.
                    self.close_tabs_where(id, |_| true);
                } else {
                    self.close_panel(id);
                }
            }
            A::ReopenTab => {
                if let Some(closed) = self.sh.closed_tabs.pop() {
                    self.add_tab(closed.path, ctx);
                } else {
                    self.sh.say("No closed tabs to bring back", false);
                }
            }
            A::NextTab | A::PreviousTab => {
                let panel = self.panel_mut();
                let count = panel.tabs.len();
                panel.active = if action == A::NextTab { (panel.active + 1) % count } else { (panel.active + count - 1) % count };
            }
            A::SelectTab(index) => {
                let panel = self.panel_mut();
                if usize::from(index) < panel.tabs.len() {
                    panel.active = usize::from(index);
                }
            }
            A::LastTab => {
                let panel = self.panel_mut();
                panel.active = panel.tabs.len() - 1;
            }
            A::SearchTabs => self.sh.modal = Some(Modal::SearchTabs { query: String::new(), selected: 0, fresh: true }),

            A::SplitRight => self.split_panel(false, None, ctx),
            A::SplitBottom => self.split_panel(true, None, ctx),
            A::NextPanel | A::PreviousPanel => {
                let order = self.panel_order();
                let at = order.iter().position(|id| *id == self.sh.active_panel).unwrap_or(0);
                let count = order.len();
                self.sh.active_panel = order[if action == A::NextPanel { (at + 1) % count } else { (at + count - 1) % count }];
            }
            A::PanelLeft => self.focus_panel_towards(egui::vec2(-1.0, 0.0)),
            A::PanelRight => self.focus_panel_towards(egui::vec2(1.0, 0.0)),
            A::PanelAbove => self.focus_panel_towards(egui::vec2(0.0, -1.0)),
            A::PanelBelow => self.focus_panel_towards(egui::vec2(0.0, 1.0)),
            A::EvenPanels => self.layout.even(),

            A::ViewDetails => self.set_view_mode(ViewMode::Details),
            A::ViewTree => self.set_view_mode(ViewMode::Tree),
            A::ViewList => self.set_view_mode(ViewMode::List),
            A::ViewMedium => self.set_view_mode(ViewMode::Medium),
            A::ViewLarge => self.set_view_mode(ViewMode::Large),
            A::ViewHuge => self.set_view_mode(ViewMode::Huge),
            A::ZoomIn | A::ZoomOut => {
                let step = if action == A::ZoomIn { view::ZOOM_STEP } else { -view::ZOOM_STEP };
                let settings = &self.pane().view_settings;
                let start = if ViewMode::at_zoom(settings.content_zoom) == settings.mode { settings.content_zoom } else { settings.mode.zoom() };
                self.set_content_zoom(start + step);
            }
            A::UiZoomIn | A::UiZoomOut | A::UiZoomReset => {
                let zoom = &mut self.sh.settings.ui_zoom;
                *zoom = match action {
                    A::UiZoomIn => (*zoom + 10.0).min(*UI_ZOOM_RANGE.end()),
                    A::UiZoomOut => (*zoom - 10.0).max(*UI_ZOOM_RANGE.start()),
                    _ => 100.0,
                };
                self.sh.style_dirty = true;
            }
            A::TreeOpen | A::TreeClose | A::TreeOpenAll | A::TreeCloseAll => self.tree_command(action, ctx),

            // Off at every start and never saved: it's for looking into how fast things are.
            A::ShowTimings => crate::timings::set_on(!crate::timings::on()),
            A::ToggleInspector => {
                let panel = self.sh.active_panel;
                let inspector = &mut self.panel_mut().inspector;
                inspector.open = !inspector.open;
                // Closing the inspector stops the sound it was playing.
                if !self.panel().inspector.open && self.sh.player.owner == panel {
                    self.sh.player.stop();
                }
            }
            A::InspectorFind => self.with_inspector(|i| {
                i.open = true;
                i.find_open = !i.find_open;
                i.find_focus = i.find_open;
                i.find.clear();
            }),
            A::InspectorRaw => self.with_inspector(|i| i.raw = !i.raw),
            A::InspectorNextPage => self.with_inspector(|i| i.view.page_step += 1),
            A::InspectorPreviousPage => self.with_inspector(|i| i.view.page_step -= 1),
            A::PlayPause => self.with_inspector(|i| {
                i.open = true;
                i.view.toggle_play = true;
            }),
            A::InspectorDetails => self.with_inspector(|i| i.details = !i.details),
            A::InspectorLayout => {
                let current = self.panel().inspector.side.unwrap_or(self.sh.settings.inspector_side);
                let next = if current == InspectorSide::Right { InspectorSide::Below } else { InspectorSide::Right };
                self.with_inspector(|i| i.side = Some(next));
            }
            A::InspectorBigger => {
                // Kept inside 8 to 32 points, so each press does something (`0x14009ab90`).
                let base = self.sh.settings.inspector_font;
                self.with_inspector(|i| {
                    i.font_delta = (i.font_delta + 1.0).min(*FONT_SIZE_RANGE.end() - base);
                    i.image_scale = stepped_scale(i.image_scale, 0.2);
                });
            }
            A::InspectorSmaller => {
                let base = self.sh.settings.inspector_font;
                self.with_inspector(|i| {
                    i.font_delta = (i.font_delta - 1.0).max(*FONT_SIZE_RANGE.start() - base);
                    i.image_scale = stepped_scale(i.image_scale, -0.2);
                });
            }
            A::InspectorWrap => self.with_inspector(|i| i.wrap = !i.wrap),
            A::InspectorLines => self.with_inspector(|i| i.line_numbers = !i.line_numbers),
            A::InspectorWhitespace => self.with_inspector(|i| i.whitespace = !i.whitespace),
            A::InspectorFilter => self.with_inspector(|i| {
                i.open = true;
                i.filter_open = !i.filter_open;
                i.filter.clear();
            }),
            A::InspectorGrid => self.with_inspector(|i| i.checkerboard = !i.checkerboard),
            A::InspectorScale => self.with_inspector(|i| {
                i.pan = egui::Vec2::ZERO;
                i.image_scale = if i.image_scale == ImageScale::Fit { ImageScale::Actual } else { ImageScale::Fit };
            }),

            A::ToggleHidden => {
                self.sh.settings.show_hidden = !self.sh.settings.show_hidden;
                self.all_view_dirty();
            }
            A::ToggleSystem => {
                self.sh.settings.show_system = !self.sh.settings.show_system;
                self.all_view_dirty();
            }
            A::ToggleExtension => self.sh.settings.show_extension = !self.sh.settings.show_extension,
            A::ToggleFolders => self.edit_view(|view| view.show_folders = !view.show_folders),
            A::ToggleFiles => self.edit_view(|view| view.show_files = !view.show_files),
            A::CycleFolderOrder => self.edit_view(|view| {
                view.folder_order = match view.folder_order {
                    FolderOrder::First => FolderOrder::Last,
                    FolderOrder::Last => FolderOrder::Mixed,
                    FolderOrder::Mixed => FolderOrder::First,
                };
            }),
            A::ToggleHighlightRecents => self.sh.settings.highlight_recents = !self.sh.settings.highlight_recents,
            A::ToggleSortRecents => {
                self.sh.settings.sort_recents = !self.sh.settings.sort_recents;
                self.all_view_dirty();
            }
            A::ToggleTheme => {
                let dark = self.sh.palette.dark;
                self.sh.settings.follow_system_theme = false;
                self.sh.settings.scheme = if dark { self.sh.settings.light_scheme.clone() } else { self.sh.settings.dark_scheme.clone() };
                self.sh.style_dirty = true;
            }
            A::ToggleSidebar => self.sh.show_sidebar = !self.sh.show_sidebar,
            A::FilterSidebar => {
                self.sh.show_sidebar = true;
                self.sh.focus_sidebar_filter = true;
            }
            A::TogglePinFilter => {
                let pane = self.pane_mut();
                pane.pin_filter = !pane.pin_filter;
            }

            A::NewFolder => self.new_item(false, ctx),
            A::NewFile => self.new_item(true, ctx),
            A::Rename => self.start_rename(),
            A::BatchRename => self.start_batch_rename(),
            A::FindReplaceNames => self.start_find_replace(),
            A::ResizeCustom => {
                if self.pictures_to_resize().is_empty() {
                    self.sh.say("Select some pictures to resize first", false);
                } else {
                    self.sh.modal = Some(Modal::ResizeCustom { width: 1280, height: 720 });
                }
            }
            A::ResizeSettings => {
                let mut state = crate::ui::settings_page::SettingsState::new(ctx);
                state.page = crate::ui::settings_page::Page::Pictures;
                self.sh.modal = Some(Modal::Options(Box::new(state)));
            }
            A::EjectDrive => match self.drive_to_eject() {
                Some(path) => self.sh.requests.push(Request::Eject(path)),
                None => self.sh.say("That isn't a drive that can be ejected", false),
            },
            A::ToggleFolderView => {
                let dir = self.pane().dir.clone();
                if !fsextra::is_virtual(&dir) {
                    if crate::settings::view_for(&self.sh.folder_views, &dir).is_none() {
                        self.remember_view(false);
                    } else {
                        let pane = self.pane_mut();
                        pane.use_default_view = !pane.use_default_view;
                        pane.needs_view = true;
                        pane.view_is_special = true;
                        let now = if pane.use_default_view { "Using the default view" } else { "Using this folder's saved view" };
                        self.sh.say(now, false);
                    }
                }
            }
            A::Copy => self.set_clip(false),
            A::Cut => self.set_clip(true),
            A::Paste => self.paste(false),
            A::PasteShortcut => self.paste(true),
            A::Duplicate => {
                let sources = self.pane().selected_paths();
                let on_server = crate::remote::is_remote(&self.pane().dir);
                if !sources.is_empty() && (on_server || !self.refuse_if_virtual("a copy")) {
                    self.sh.worker.submit(Job::new(JobKind::Duplicate, sources, None));
                }
            }
            A::Trash => {
                if fsextra::is_trash(&self.pane().dir) {
                    self.purge_or_confirm();
                } else if !self.refuse_if_computer() {
                    // What can go to the Recycle Bin goes there; only what's on a drive without one (a
                    // network share, a USB stick, a server) is asked about, as a permanent delete is.
                    let (binnable, not): (Vec<PathBuf>, Vec<PathBuf>) = self.pane().selected_paths().into_iter().partition(|source| fsextra::has_recycle_bin(source));
                    if !binnable.is_empty() {
                        self.sh.worker.submit(Job::new(JobKind::Trash, binnable, None));
                    }
                    if !not.is_empty() {
                        self.sh.modal = Some(Modal::ConfirmDelete(not));
                    }
                }
            }
            A::DeleteForever => {
                if fsextra::is_trash(&self.pane().dir) {
                    self.purge_or_confirm();
                } else if !self.refuse_if_computer() {
                    let sources = self.pane().selected_paths();
                    if !sources.is_empty() {
                        self.sh.modal = Some(Modal::ConfirmDelete(sources));
                    }
                }
            }
            A::Restore => {
                let items: Vec<_> = self.pane().selected_entries().filter_map(|e| e.trash.clone()).collect();
                if items.is_empty() {
                    self.sh.say("Select something in the trash to restore", false);
                } else {
                    self.sh.worker.submit(Job::for_trash_items(JobKind::Restore, items));
                }
            }
            A::RestoreAll => match fsextra::all_trash_items() {
                Ok(items) => self.sh.worker.submit(Job::for_trash_items(JobKind::Restore, items)),
                Err(message) => self.sh.say(message, true),
            },
            A::EmptyTrash => self.sh.modal = Some(Modal::ConfirmEmptyTrash),
            A::CopyToNextPanel => self.send_to_panel(1, JobKind::Copy),
            A::CopyToPreviousPanel => self.send_to_panel(-1, JobKind::Copy),
            A::MoveToNextPanel => self.send_to_panel(1, JobKind::Move),
            A::MoveToPreviousPanel => self.send_to_panel(-1, JobKind::Move),

            A::SelectAll => self.pane_mut().select_all(),
            A::SelectNone => self.pane_mut().select_none(),
            A::InvertSelection => self.pane_mut().invert_selection(),
            A::ToggleCursorSelection => {
                let pane = self.pane_mut();
                if let Some(at) = pane.cursor {
                    pane.toggle(at);
                }
            }
            A::CenterCursor => {
                let pane = self.pane_mut();
                pane.center_on = pane.cursor;
            }

            A::CopyPath | A::CopyPathSmart | A::CopyPathPlain | A::CopyPathUrl | A::CopyPathMarkdown | A::CopyPathForward => {
                let mut paths = self.pane().selected_paths();
                if paths.is_empty() {
                    paths.push(self.pane().dir.clone());
                }
                let format = match action {
                    A::CopyPath => Some(fsextra::PathFormat::Quoted),
                    A::CopyPathPlain => Some(fsextra::PathFormat::Plain),
                    A::CopyPathUrl => Some(fsextra::PathFormat::Url),
                    A::CopyPathMarkdown => Some(fsextra::PathFormat::Markdown),
                    A::CopyPathForward => Some(fsextra::PathFormat::ForwardSlashes),
                    _ => None,
                };
                let text: Vec<String> = paths
                    .iter()
                    .map(|p| {
                        let text = p.to_string_lossy();
                        match format {
                            Some(format) => fsextra::path_as(p, format),
                            None => fsextra::quote_if_needed(&text),
                        }
                    })
                    .collect();
                self.sh.copy_text(text.join("\n"));
                self.sh.say(if paths.len() == 1 { "Path copied".to_owned() } else { format!("{} paths copied", paths.len()) }, false);
            }

            A::ToggleBookmark => {
                let chosen: Vec<PathBuf> = self.pane().selected_entries().filter(|e| e.is_dir).map(|e| e.path.clone()).collect();
                let targets = if chosen.is_empty() { vec![self.pane().dir.clone()] } else { chosen };
                for target in targets {
                    if self.sh.bookmarks.contains(&target) {
                        self.sh.bookmarks.retain(|b| *b != target);
                    } else {
                        self.sh.bookmarks.push(target);
                    }
                }
            }
            A::TrimThumbnails => self.sh.start_thumbnail_job(ThumbJob::Trim, ctx),
            A::RemoveThumbnails => self.sh.start_thumbnail_job(ThumbJob::RemoveAll, ctx),
            A::ClearBookmarks => self.sh.bookmarks.clear(),
            A::ClearRecents => {
                self.sh.recents.clear();
                self.sh.recents_set.clear();
                self.all_view_dirty();
            }
            A::ClearFolderViews => {
                let count = self.sh.folder_views.len();
                self.sh.folder_views.clear();
                self.sh.say(format!("Forgot saved views for {count} folders"), false);
            }
            A::CycleFolderView => {
                let dir = self.pane().dir.clone();
                match self.sh.folder_views.get(&dir).map(|saved| saved.subfolders) {
                    None => self.remember_view(false),
                    Some(false) => self.remember_view(true),
                    Some(true) => {
                        self.sh.folder_views.remove(&dir);
                        self.sh.say("This folder's view is no longer saved", false);
                    }
                }
            }
            A::SetDefaultView => {
                self.sh.default_view = self.pane().view_settings.clone();
                self.sh.say("This view is now the default", false);
            }
            A::RestoreView => {
                let pane = self.pane_mut();
                pane.use_default_view = false;
                pane.needs_view = true;
                pane.view_is_special = true;
            }

            A::FocusFilter => self.sh.focus_filter = Some(self.sh.active_panel),
            A::ToggleSubfolders => {
                if !self.pane().is_virtual() {
                    let on = !self.pane().deep;
                    self.pane_mut().set_deep(on, ctx);
                    self.sh.focus_filter = Some(self.sh.active_panel);
                }
            }
            A::ShowTransfers => self.sh.show_transfers = !self.sh.show_transfers,
            A::GitHubBranch => {
                let place = self.pane().dir.clone();
                match crate::ui::tools::BranchPicker::new(self.sh.active_panel, place, ctx) {
                    Some(picker) => self.sh.branches = Some(picker),
                    None => self.sh.say("Open a GitHub repository first", false),
                }
            }
            A::Checksums => {
                let chosen = self.pane().selected_paths();
                let folder = self.pane().dir.clone();
                if fsextra::is_virtual(&folder) {
                    return self.sh.say("Checksums are only for files in real folders", false);
                }
                match crate::ui::tools::ChecksumState::new(folder, &chosen, ctx) {
                    Ok(state) => self.sh.checksums = Some(state),
                    Err(message) => self.sh.say(message, false),
                }
            }
            A::Extract => {
                let pane = self.pane();
                let chosen = pane.selected_paths();
                let inside = crate::archive::split(&pane.dir).map(|(archive, _)| archive).or_else(|| crate::archive::is_archive_file(&pane.dir).then(|| pane.dir.clone()));
                if let Some(archive) = inside {
                    // Inside an archive: what's chosen, or everything, goes beside the archive.
                    let folder = archive.parent().map(Path::to_path_buf).unwrap_or_default();
                    let sources = if chosen.is_empty() { pane.entries.iter().map(|entry| entry.path.clone()).collect() } else { chosen };
                    self.sh.worker.submit(Job::new(JobKind::Copy, sources, Some(folder)));
                } else {
                    let archives: Vec<PathBuf> = chosen.into_iter().filter(|path| crate::archive::is_archive_file(path)).collect();
                    if archives.is_empty() {
                        return self.sh.say("Choose ZIP or TAR files to extract", false);
                    }
                    self.sh.worker.submit(Job::new(JobKind::Extract, archives, None));
                }
            }
            A::Organize => {
                // A single folder that's chosen is the one organized; otherwise the one that's open.
                let chosen: Vec<PathBuf> = self.pane().selected_entries().filter(|e| e.is_dir).map(|e| e.path.clone()).collect();
                let folder = match &chosen[..] {
                    [one] if self.pane().selected_count == 1 => one.clone(),
                    _ => self.pane().dir.clone(),
                };
                let folder = if self.pane().is_virtual() { PathBuf::new() } else { folder };
                self.sh.modal = Some(Modal::Organize(Box::new(crate::ui::organize::OrganizeState::new(&folder))));
            }
            A::CleanLeftovers => {
                let dir = self.pane().dir.clone();
                if fsextra::is_virtual(&dir) {
                    return self.sh.say("Open a real folder to look for unfinished copies", false);
                }
                self.sh.leftovers = Some(crate::ui::tools::LeftoverState::new(dir));
            }
            A::DiskUsage => {
                let chosen: Vec<PathBuf> = self.pane().selected_entries().filter(|e| e.is_dir).map(|e| e.path.clone()).collect();
                let dir = match &chosen[..] {
                    [one] => one.clone(),
                    _ => self.pane().dir.clone(),
                };
                if fsextra::is_virtual(&dir) {
                    return self.sh.say("Open a drive or folder to see what's using its space", false);
                }
                self.sh.space = Some(crate::ui::space::SpaceState::new(dir, self.sh.active_panel, ctx));
            }
            A::RemoveApps => {
                if self.sh.apps.is_none() {
                    self.sh.apps = Some(crate::ui::apps::AppsState::new(ctx));
                }
            }
            A::FindDuplicates => {
                let chosen: Vec<PathBuf> = self.pane().selected_entries().filter(|e| e.is_dir).map(|e| e.path.clone()).collect();
                let root = match &chosen[..] {
                    [one] => one.clone(),
                    _ => self.pane().dir.clone(),
                };
                if fsextra::is_virtual(&root) {
                    return self.sh.say("Duplicates can only be looked for in real folders", false);
                }
                self.sh.duplicates = Some(crate::ui::tools::DuplicateState::new(root, ctx));
            }
            A::SearchDrives => {
                if !self.pane().is_virtual() {
                    let scope = if self.pane().everywhere { crate::pane::SearchScope::Folder } else { crate::pane::SearchScope::Drives };
                    let roots = self.sh.search_roots();
                    self.pane_mut().set_search_scope(scope, &roots, ctx);
                    self.sh.focus_filter = Some(self.sh.active_panel);
                }
            }
            A::SearchIndex => {
                let Some(handle) = self.sh.index.as_ref().map(crate::index::IndexService::handle) else {
                    self.sh.say("Turn on the search index first, in Settings", false);
                    return self.run(A::IndexSettings, ctx);
                };
                if self.pane().indexed {
                    self.pane_mut().set_search_scope(crate::pane::SearchScope::Folder, &[], ctx);
                } else {
                    let sort = self.sh.settings.index.sort;
                    self.pane_mut().search_index(handle, sort, ctx);
                }
                self.sh.focus_filter = Some(self.sh.active_panel);
            }
            A::SaveSearch | A::SaveCollection => {
                let collection = action == A::SaveCollection;
                let pane = self.pane();
                if collection && !pane.indexed {
                    return self.sh.say("A smart collection is a search of the index. Choose the search index in the search box's menu first", false);
                }
                if pane.filter.trim().is_empty() && (collection || pane.hidden_types.is_empty()) {
                    return self.sh.say("Type something to search for first", false);
                }
                let name = pane.filter.trim().chars().take(40).collect();
                self.sh.modal = Some(Modal::NameSearch { at: None, name, collection, fresh: true });
            }
            A::IndexSettings => {

                let mut state = SettingsState::new(ctx);
                state.page = crate::ui::settings_page::Page::Index;
                self.sh.modal = Some(Modal::Options(Box::new(state)));
            }
            A::FocusPath => {
                let text = self.pane().dir.to_string_lossy().into_owned();
                let text = if self.pane().is_virtual() { String::new() } else { text };
                self.sh.path_edit = Some((self.sh.active_panel, text));
            }
            A::GoTo => self.toggle_palette(PaletteMode::GoTo),
            A::Commands => self.toggle_palette(PaletteMode::Commands),
            A::QuickCommands => self.toggle_palette(PaletteMode::Quick),
            A::LoadLayout => self.toggle_palette(PaletteMode::Layouts),
            A::Options => self.sh.modal = Some(Modal::Options(Box::new(SettingsState::new(ctx)))),
            A::TypesPopup => self.sh.modal = Some(Modal::Types { query: String::new(), fresh: true }),
            A::FolderDropdown => {
                let at = self.sh.panel_rects.get(&self.sh.active_panel).map_or(egui::pos2(60.0, 80.0), |rect| rect.min + egui::vec2(40.0, 76.0));
                let dir = self.pane().dir.clone();
                self.open_folder_dropdown(dir, at);
            }
            A::SaveLayout => self.sh.modal = Some(Modal::SaveLayout { name: String::new(), fresh: true }),

            A::Minimize => ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true)),
            A::Fullscreen => {
                let on = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!on));
            }
            A::CloseWindow => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            A::FontBigger | A::FontSmaller | A::FontReset => {
                let size = &mut self.sh.settings.font_size;
                *size = match action {
                    A::FontBigger => (*size + 1.0).min(*FONT_SIZE_RANGE.end()),
                    A::FontSmaller => (*size - 1.0).max(*FONT_SIZE_RANGE.start()),
                    _ => DEFAULT_FONT_SIZE,
                };
                self.sh.style_dirty = true;
            }
            A::SpacingMore | A::SpacingLess => {
                let spacing = &mut self.sh.settings.spacing;
                *spacing = (*spacing + if action == A::SpacingMore { 1.0 } else { -1.0 }).clamp(*SPACING_RANGE.start(), *SPACING_RANGE.end());
            }

            A::SortName => self.sort_by(SortKey::Name, ctx),
            A::SortModified => self.sort_by(SortKey::Modified, ctx),
            A::SortCreated => self.sort_by(SortKey::Created, ctx),
            A::SortAccessed => self.sort_by(SortKey::Accessed, ctx),
            A::SortType => self.sort_by(SortKey::Kind, ctx),
            A::SortSize => self.sort_by(SortKey::Size, ctx),
            A::SortItems => self.sort_by(SortKey::Items, ctx),
            A::SortDeleted => self.sort_by(SortKey::Deleted, ctx),
            A::SortOriginal => self.sort_by(SortKey::Original, ctx),
            A::SortFree => self.sort_by(SortKey::FreeSpace, ctx),
            A::SortFileSystem => self.sort_by(SortKey::FileSystem, ctx),
            A::SortPercent => self.sort_by(SortKey::PercentFull, ctx),
            A::SortExtension => self.sort_by(SortKey::Extension, ctx),

            A::GroupNone => self.group_by(GroupKey::None),
            A::GroupName => self.group_by(GroupKey::Name),
            A::GroupSize => self.group_by(GroupKey::Size),
            A::GroupModified => self.group_by(GroupKey::Modified),
            A::GroupCreated => self.group_by(GroupKey::Created),
            A::GroupAccessed => self.group_by(GroupKey::Accessed),
            A::GroupType => self.group_by(GroupKey::Kind),
            A::GroupItems => self.group_by(GroupKey::Items),
            A::GroupDeleted => self.group_by(GroupKey::Deleted),
            A::GroupOriginal => self.group_by(GroupKey::Original),
            A::GroupFree => self.group_by(GroupKey::FreeSpace),
            A::GroupFileSystem => self.group_by(GroupKey::FileSystem),
            A::GroupPercent => self.group_by(GroupKey::PercentFull),
            A::CollapseGroups => self.pane_mut().collapse_all_groups(),
            A::ExpandGroups => self.pane_mut().expand_all_groups(),

            A::SizeColumnsToFit => {
                let pane = self.pane_mut();
                for column in &mut pane.view_settings.columns {
                    column.width = column.kind.default_width();
                }
            }
            A::RestoreColumns => {
                let dir = self.pane().dir.clone();
                let columns = if fsextra::is_computer(&dir) {
                    view::drive_columns()
                } else if fsextra::is_trash(&dir) {
                    view::trash_columns()
                } else {
                    view::default_columns()
                };
                self.pane_mut().view_settings.columns = columns;
            }
        }
    }

    fn toggle_palette(&mut self, mode: PaletteMode) {
        let same = matches!(&self.sh.modal, Some(Modal::Palette(state)) if state.mode == mode);
        self.sh.modal = if same { None } else { Some(Modal::Palette(App::palette_state(mode, String::new()))) };
    }

    /// Fetches a file from a server into a temporary folder and opens it there. Changes to that copy
    /// stay on this computer; copy it back to the server to keep them there.
    fn open_remote_file(&mut self, path: PathBuf, ctx: &egui::Context) {
        self.sh.say(format!("Fetching {}…", crate::remote::title(&path)), false);
        let tx = self.sh.notes.0.clone();
        let wake = ctx.clone();
        let errand = self.sh.errands.clone();
        std::thread::spawn(move || {
            let _errand = errand;
            let opened = crate::remote::transfer::private_folder("opened")
                .and_then(|folder| crate::remote::transfer::copy(&path, &folder, None, false, &mut |_, _| true))
                .and_then(|file| open::that_detached(&file).map_err(|error| error.to_string()));
            if let Err(message) = opened {
                let _ = tx.send((message, true));
            }
            wake.request_repaint();
        });
    }

    /// Does something on a server in the background, then says how it went and shows panels on
    /// servers again. A slow server never holds up the window.
    fn remote_task(&mut self, work: impl FnOnce() -> Result<String, String> + Send + 'static, ctx: &egui::Context) {
        let tx = self.sh.notes.0.clone();
        let changed = self.sh.remote_changed.clone();
        let wake = ctx.clone();
        let errand = self.sh.errands.clone();
        std::thread::spawn(move || {
            let _errand = errand;
            let _ = tx.send(match work() {
                Ok(said) => (said, false),
                Err(why) => (why, true),
            });
            changed.store(true, std::sync::atomic::Ordering::Relaxed);
            wake.request_repaint();
        });
    }

    fn open_github_file(&mut self, path: PathBuf, ctx: &egui::Context) {
        self.sh.say(format!("Fetching {} from GitHub…", github::title(&path)), false);
        let tx = self.sh.notes.0.clone();
        let wake = ctx.clone();
        let errand = self.sh.errands.clone();
        std::thread::spawn(move || {
            let _errand = errand;
            let opened = github::download(&path).and_then(|file| open::that_detached(&file).map_err(|error| error.to_string()));
            if let Err(message) = opened {
                let _ = tx.send((message, true));
            }
            wake.request_repaint();
        });
    }

    /// Opens or copies the website address of what's selected, or else of this folder.
    fn github_link(&mut self, action: Action) {
        let pane = self.pane();
        if !github::is_github(&pane.dir) {
            self.sh.say("That's for items on GitHub", false);
            return;
        }
        let chosen = pane.selected_entries().next().or_else(|| pane.cursor_entry());
        let url = chosen.map_or_else(|| github::web_url(&pane.dir, true), |entry| github::web_url(&entry.path, entry.is_dir));
        if action == Action::OpenOnGitHub {
            if let Err(error) = open::that_detached(&url) {
                self.sh.say(format!("Couldn't open it: {error}"), true);
            }
        } else {
            self.sh.copy_text(url);
        }
    }

    /// Sets the place on the zoom scale, which also decides the view.
    fn set_content_zoom(&mut self, zoom: f32) {
        let zoom = zoom.clamp(0.0, 1.0);
        if ViewMode::at_zoom(zoom) != self.pane().view_settings.mode {
            self.set_view_mode(ViewMode::at_zoom(zoom));
        }
        let pane = self.pane_mut();
        pane.view_settings.content_zoom = zoom;
        pane.rows_key.0 = u64::MAX;
    }

    /// The space bar's preview. On a Mac that's the system's Quick Look.
    fn toggle_quick_look(&mut self, ctx: &egui::Context) {
        let paths = self.pane().selected_paths();
        let paths = if paths.is_empty() { self.pane().cursor_entry().map(|entry| entry.path.clone()).into_iter().collect() } else { paths };
        if paths.is_empty() {
            return;
        }
        #[cfg(target_os = "macos")]
        if crate::quicklook::toggle(&paths, ctx) {
            return;
        }
        let _ = ctx;
        if let Err(message) = system::quick_look(&paths) {
            self.sh.say(message, true);
        }
    }

    /// Things only a Mac has to look after each frame.
    pub fn poll_mac_extras(&mut self, _ctx: &egui::Context) {
        #[cfg(target_os = "macos")]
        {
            use crate::quicklook;
            let step = quicklook::take_move();
            if step != 0 {
                let columns = self.pane().columns.max(1) as isize;
                let delta = match step {
                    quicklook::ROW_UP => -columns,
                    quicklook::ROW_DOWN => columns,
                    other => other,
                };
                let pane = self.pane_mut();
                pane.move_cursor(delta, false);
                let paths = pane.selected_paths();
                quicklook::show_items(&paths);
            }
            if self.sh.mac_menu.is_none() && self.screenshot.is_none() {
                self.sh.mac_menu = Some(crate::macmenu::MacMenu::install(&self.sh.keymap, _ctx));
            }
            let chosen = self.sh.mac_menu.as_ref().map_or_else(Vec::new, |menu| menu.chosen());
            let blocked = self.sh.rename.is_some() || matches!(self.sh.modal, Some(Modal::ConfirmDelete(_) | Modal::ConfirmEmptyTrash));
            for action in chosen {
                if !blocked {
                    self.run(action, _ctx);
                }
            }
        }
    }

    /// Takes back the last rename, move or copy of this run, as the Undo button in Transfers does:
    /// only once it's checked that nothing has changed since, and never over anything. Anything
    /// deleted stays with the trash.
    fn undo_last(&mut self, _ctx: &egui::Context) {
        let undoable = {
            let list = self.sh.worker.transfers.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let can = |id: &u64| list.iter().any(|transfer| transfer.id == *id && transfer.can_undo());
            self.sh.undo.retain(|id| can(id));
            self.sh.undo.pop()
        };
        let Some(id) = undoable else {
            self.sh.say("There's nothing to undo", false);
            return;
        };
        if let Err(message) = self.sh.worker.undo(id) {
            self.sh.say(message, true);
        }
    }

    /// Selects what's missing from the next panel, or is a different size there.
    /// This panel's folder and the next panel's, if they can be compared.
    fn panel_pair(&mut self) -> Option<(PathBuf, PathBuf)> {
        let order = self.panel_order();
        if order.len() < 2 {
            self.sh.say("Split the window to have another panel to compare with", false);
            return None;
        }
        let at = order.iter().position(|id| *id == self.sh.active_panel).unwrap_or(0);
        let other_at = self.panel_index(order[(at + 1) % order.len()]);
        let here = self.pane().dir.clone();
        let there = self.panels[other_at].pane().dir.clone();
        if fsextra::is_virtual(&here) || fsextra::is_virtual(&there) {
            self.sh.say("Only real folders can be compared", false);
            return None;
        }
        if here == there {
            self.sh.say("Both panels show the same folder", false);
            return None;
        }
        Some((here, there))
    }

    /// Selects what differs from the next panel, by name, kind and contents, worked out in the
    /// background. A folder is selected if anything inside it differs.
    fn compare_panels(&mut self, ctx: &egui::Context) {
        let Some((here, there)) = self.panel_pair() else { return };
        let run = crate::sync::spawn_compare(here.clone(), there, ctx.clone());
        self.sh.compare_select = Some((self.sh.active_panel, here, run));
        self.sh.say("Comparing contents with the next panel…", false);
    }

    pub fn poll_compare(&mut self) {
        let Some(outcome) = self.sh.compare_select.as_ref().and_then(|(_, _, run)| run.rx.try_recv().ok()) else { return };
        let Some((panel_id, dir, _)) = self.sh.compare_select.take() else { return };
        let items = match outcome {
            Ok(items) => items,
            Err(error) => return self.sh.say(error, true),
        };
        let top = |item: &crate::sync::Item| item.relative.components().next().map(|part| part.as_os_str().to_string_lossy().into_owned());
        let here: std::collections::HashSet<String> = items.iter().filter(|item| item.difference != crate::sync::Difference::OnlyRight).filter_map(top).collect();
        let only_there = items.iter().filter(|item| item.difference == crate::sync::Difference::OnlyRight && item.relative.components().count() == 1).count();
        let Some(index) = self.panels.iter().position(|panel| panel.id == panel_id) else { return };
        let pane = self.panels[index].pane_mut();
        if pane.dir != dir {
            return;
        }
        let differing: Vec<usize> = pane.view.iter().enumerate().filter(|(_, at)| here.contains(&pane.entries[**at as usize].name)).map(|(at, _)| at).collect();
        let count = differing.len();
        pane.select_positions(differing.into_iter(), false);
        let mut message = format!("{count} {} here differ from the next panel, by name or contents", if count == 1 { "item" } else { "items" });
        if only_there > 0 {
            message.push_str(&format!(", and {only_there} {} only there", if only_there == 1 { "is" } else { "are" }));
        }
        self.sh.say(message, false);
    }

    /// Asks the system to do something with the selection, or the folder if nothing's selected.
    fn system_command(&mut self, action: Action, ctx: &egui::Context) {
        let selected = self.pane().selected_paths();
        let directory = self.pane().dir.clone();
        let paths = if selected.is_empty() { vec![directory.clone()] } else { selected };
        if paths.iter().any(|path| fsextra::is_virtual(path)) {
            self.sh.say("That isn't available here", false);
            return;
        }
        let tx = self.sh.notes.0.clone();
        let wake = ctx.clone();
        let work = move || {
            let outcome = match action {
                Action::Properties => system::show_properties(&paths).map(|()| String::new()),
                Action::OpenWith => system::open_with(&paths).map(|()| String::new()),
                _ => system::compress(&paths, &directory),
            };
            let note = match outcome {
                Ok(text) => (text, false),
                Err(text) => (text, true),
            };
            if !note.0.is_empty() {
                let _ = tx.send(note);
            }
            wake.request_repaint();
        };
        // Windows' shell objects must stay on this thread. Elsewhere these wait for a person or a
        // long job, so they get a thread of their own.
        if cfg!(windows) {
            work();
        } else {
            std::thread::spawn(work);
        }
    }

    fn disconnect_share(&mut self, address: &str, ctx: &egui::Context) {
        let key = address.to_lowercase();
        let Some(path) = self.sh.mounted.remove(&key) else { return };
        let Ok(parsed) = network::parse_address(address) else { return };
        let computer = PathBuf::from(fsextra::COMPUTER);
        for panel in &mut self.panels {
            for tab in &mut panel.tabs {
                if tab.dir.starts_with(&path) {
                    tab.navigate(computer.clone(), ctx);
                }
            }
        }
        let tx = self.sh.notes.0.clone();
        let (volumes_tx, volumes_rx) = std::sync::mpsc::channel();
        let wake = ctx.clone();
        std::thread::spawn(move || {
            let note = match network::unmount(&parsed, &path) {
                Ok(()) => (format!("Disconnected from {}", parsed.label()), false),
                Err(message) => (message, true),
            };
            let _ = tx.send(note);
            let _ = volumes_tx.send(fsextra::find_volumes());
            wake.request_repaint();
        });
        self.sh.volumes_rx = Some(volumes_rx);
    }

    fn with_inspector(&mut self, edit: impl FnOnce(&mut Inspector)) {
        edit(&mut self.panel_mut().inspector);
    }

    fn edit_view(&mut self, edit: impl FnOnce(&mut view::ViewSettings)) {
        let pane = self.pane_mut();
        edit(&mut pane.view_settings);
        pane.mark_view_dirty();
    }

    fn set_view_mode(&mut self, mode: ViewMode) {
        let pane = self.pane_mut();
        pane.view_settings.mode = mode;
        pane.view_settings.content_zoom = mode.zoom();
        pane.rows_key.0 = u64::MAX;
        pane.mark_view_dirty();
        pane.scroll_to = pane.cursor;
    }

    pub fn mark_all_views_dirty(&mut self) {
        self.all_view_dirty();
    }

    fn all_view_dirty(&mut self) {
        for panel in &mut self.panels {
            for pane in &mut panel.tabs {
                pane.mark_view_dirty();
            }
        }
    }

    pub fn sort_by(&mut self, key: SortKey, ctx: &egui::Context) {
        let pane = self.pane();
        // The first click on a column over the index's results sorts by it as it stands, rather
        // than turning round an order that was never shown.
        let first_over_index = pane.deep && pane.indexed && !pane.index_by_column;
        self.edit_view(|view| {
            if view.sort == key && !first_over_index {
                view.ascending = !view.ascending;
            } else {
                view.sort = key;
                // People usually want the newest and biggest first.
                view.ascending = matches!(key, SortKey::Name | SortKey::Kind | SortKey::Extension | SortKey::Original | SortKey::FileSystem);
            }
        });
        let ascending = self.pane().view_settings.ascending;
        self.pane_mut().sort_index_by_column(key, ascending, ctx);
    }

    fn group_by(&mut self, key: GroupKey) {
        let pane = self.pane_mut();
        pane.collapsed.clear();
        pane.view_settings.group = key;
        pane.mark_view_dirty();
    }

    fn refresh_stats(&mut self, ctx: &egui::Context) {
        let index = self.panel_index(self.sh.active_panel);
        let opts = self.sh.list_options();
        self.panels[index].pane_mut().refresh_chosen_stats(&opts, ctx);
    }

    fn refuse_if_computer(&mut self) -> bool {
        let refuse = fsextra::is_computer(&self.pane().dir);
        if refuse {
            self.sh.say("Drives can't be deleted from here", true);
        }
        refuse
    }

    fn refuse_if_virtual(&mut self, what: &str) -> bool {
        let refuse = self.pane().is_virtual();
        if refuse {
            self.sh.say(format!("Open a real folder to make {what}"), false);
        }
        refuse
    }

    /// Goes to a folder in the active panel and remembers it as recently visited.
    pub fn go(&mut self, dir: PathBuf, ctx: &egui::Context) {
        self.sh.remember_recent(&dir);
        self.pane_mut().navigate(dir, ctx);
    }

    pub fn add_tab(&mut self, dir: PathBuf, ctx: &egui::Context) {
        self.sh.remember_recent(&dir);
        let panel = self.panel_mut();
        let at = panel.active + 1;
        panel.active = panel.insert_tab(at, Pane::new(dir, ctx));
    }

    fn open_new_window(&mut self, dir: &Path) {
        let Some(program) = crate::update::program() else { return };
        let mut command = Process::new(program);
        if !fsextra::is_virtual(dir) {
            command.arg(dir);
        }
        if let Err(error) = command.spawn() {
            self.sh.say(format!("Couldn't open a new window: {error}"), true);
        }
    }

    /// Closes a tab. A pinned one asks first.
    pub fn close_tab(&mut self, panel_id: u64, index: usize) {
        let at = self.panel_index(panel_id);
        if let Some(tab) = self.panels[at].tabs.get(index).filter(|tab| tab.pinned) {
            self.sh.modal = Some(Modal::ConfirmClosePinned { panel: panel_id, uid: tab.uid });
            return;
        }
        self.close_tab_now(panel_id, index);
    }

    /// Closes a tab, pinned or not.
    pub fn close_tab_now(&mut self, panel_id: u64, index: usize) {
        let at = self.panel_index(panel_id);
        let only_tab = self.panels[at].tabs.len() == 1;
        if only_tab {
            self.close_panel(panel_id);
            return;
        }
        let panel = &mut self.panels[at];
        if index >= panel.tabs.len() {
            return;
        }
        let closed = panel.tabs.remove(index);
        if panel.active > index || panel.active == panel.tabs.len() {
            panel.active -= 1;
        }
        self.sh.closed_tabs.push(ClosedTab { path: closed.dir, at: std::time::Instant::now() });
    }

    /// Closes the tabs chosen, except pinned ones, which are left open and mentioned.
    fn close_tabs_where(&mut self, panel_id: u64, close: impl Fn(usize) -> bool) {
        let at = self.panel_index(panel_id);
        let keep_path = self.panels[at].pane().uid;
        let (closing, spared) = self.panels[at].closable(close);
        let mut index = 0;
        let panel = &mut self.panels[at];
        let mut closed = Vec::new();
        panel.tabs.retain(|tab| {
            let remove = closing.contains(&index);
            index += 1;
            if remove {
                closed.push(ClosedTab { path: tab.dir.clone(), at: std::time::Instant::now() });
            }
            !remove
        });
        panel.active = panel.tabs.iter().position(|tab| tab.uid == keep_path).unwrap_or(0);
        self.sh.closed_tabs.extend(closed);
        if spared > 0 {
            let what = if spared == 1 { "The pinned tab stays open" } else { "Pinned tabs stay open" };
            self.sh.say(format!("{what}. Unpin a tab to close it"), false);
        }
    }

    pub fn close_panel(&mut self, panel_id: u64) {
        if self.panels.len() == 1 {
            self.sh.say("This is the last panel", false);
            return;
        }
        let order = self.panel_order();
        let at = order.iter().position(|id| *id == panel_id).unwrap_or(0);
        if self.layout.remove(panel_id) {
            let index = self.panel_index(panel_id);
            let panel = self.panels.remove(index);
            let closed = panel.tabs.iter().map(|tab| ClosedTab { path: tab.dir.clone(), at: std::time::Instant::now() });
            self.sh.closed_tabs.extend(closed);
            if self.sh.active_panel == panel_id {
                self.sh.active_panel = order[if at == 0 { 1 } else { at - 1 }];
            }
        }
    }

    pub fn panel_order(&self) -> Vec<u64> {
        let mut order = Vec::new();
        self.layout.leaves(&mut order);
        order
    }

    /// Splits the active panel; the new one shows `dir`, or the same folder.
    pub fn split_panel(&mut self, below: bool, dir: Option<PathBuf>, ctx: &egui::Context) {
        let dir = dir.unwrap_or_else(|| self.pane().dir.clone());
        let id = self.sh.take_panel_id();
        let view = self.pane().view_settings.clone();
        let mut pane = Pane::new(dir, ctx);
        pane.view_settings = view;
        pane.view_is_special = false;
        self.panels.push(Panel { id, tabs: vec![pane], active: 0, inspector: Inspector::closed() });
        self.layout.split(self.sh.active_panel, id, below);
        self.sh.active_panel = id;
    }

    /// Picks the nearest panel lying in that direction on screen.
    fn focus_panel_towards(&mut self, direction: egui::Vec2) {
        let Some(from) = self.sh.panel_rects.get(&self.sh.active_panel).map(|rect| rect.center()) else { return };
        let best = self
            .sh
            .panel_rects
            .iter()
            .filter(|(id, _)| **id != self.sh.active_panel)
            .filter_map(|(id, rect)| {
                let offset = rect.center() - from;
                let along = offset.dot(direction);
                (along > 1.0).then(|| (*id, along + offset.dot(egui::vec2(direction.y, direction.x)).abs()))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((id, _)) = best {
            self.sh.active_panel = id;
        }
    }

    fn tree_command(&mut self, action: Action, ctx: &egui::Context) {
        use Action as A;
        let pane = self.pane_mut();
        let Some(entry) = pane.cursor_entry() else { return };
        let (path, depth, is_dir) = (entry.path.clone(), entry.depth, entry.is_dir && !entry.is_link);
        let folder = if is_dir { Some(path.clone()) } else { path.parent().map(Path::to_path_buf) };
        match action {
            A::TreeOpen if is_dir => pane.expand(path, depth, ctx),
            A::TreeOpenAll if is_dir => pane.expand_all_below(path, depth, ctx),
            A::TreeClose => {
                if let Some(folder) = folder {
                    pane.collapse(&folder);
                }
            }
            A::TreeCloseAll => {
                if let Some(folder) = folder {
                    pane.collapse_below(&folder);
                }
            }
            _ => {}
        }
    }

    /// The highlighted item, or else the first selected one.
    fn chosen_path(&self) -> Option<PathBuf> {
        let pane = self.pane();
        pane.cursor_entry().filter(|e| e.selected).or_else(|| pane.selected_entries().next()).or_else(|| pane.cursor_entry()).map(|e| e.path.clone())
    }

    pub fn open_path_text(&mut self, text: &str, ctx: &egui::Context) {
        let text = text.trim().trim_matches('"');
        if text.is_empty() {
            return;
        }
        if let Some(place) = github::from_text(text) {
            self.go(place, ctx);
            return;
        }
        let as_path = Path::new(text);
        let path = if text == "~" {
            dirs::home_dir().unwrap_or_default()
        } else if let Some(rest) = text.strip_prefix("~/") {
            dirs::home_dir().unwrap_or_default().join(rest)
        } else if as_path.is_absolute() || self.pane().is_virtual() {
            as_path.to_path_buf()
        } else {
            self.pane().dir.join(text)
        };
        if path.is_dir() {
            self.go(path, ctx);
        } else if path.is_file() {
            if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
                let (parent, name) = (parent.to_path_buf(), name.to_string_lossy().into_owned());
                self.go(parent, ctx);
                self.pane_mut().select_when_loaded(name, false);
            }
        } else {
            self.sh.say(format!("Can't find {text}"), true);
        }
    }

    fn open_selected(&mut self, ctx: &egui::Context) {
        if fsextra::is_trash(&self.pane().dir) {
            self.sh.say("Restore it from the trash to open it", false);
            return;
        }
        // While filtering, the highlighted best match wins over anything selected earlier.
        let targets = match self.pane().cursor_entry() {
            Some(entry) if !entry.selected => vec![entry.path.clone()],
            _ => self.pane().selected_paths(),
        };
        self.open_paths(targets, ctx);
    }

    /// Folders are entered; everything else opens in its usual program.
    pub fn open_paths(&mut self, targets: Vec<PathBuf>, ctx: &egui::Context) {
        const MANY: usize = 20;
        if targets.len() > MANY {
            self.sh.say(format!("That's {} items. Select {MANY} or fewer to open them together.", targets.len()), true);
            return;
        }
        let mut entered = false;
        for target in targets {
            // A file inside an archive is copied out to the temporary folder, then opened.
            let archived_file = crate::archive::inside(&target) && self.pane().entries.iter().any(|entry| entry.path == target && !entry.is_dir);
            if archived_file {
                self.sh.say(format!("Opening {} from the archive…", target.file_name().unwrap_or_default().to_string_lossy()), false);
                let (tx, wake) = (self.sh.notes.0.clone(), ctx.clone());
                std::thread::spawn(move || {
                    let opened = crate::archive::local_copy(&target).and_then(|file| open::that_detached(&file).map_err(|error| error.to_string()));
                    if let Err(message) = opened {
                        let _ = tx.send((message, true));
                    }
                    wake.request_repaint();
                });
                continue;
            }
            // An archive opens like a folder; Open with still hands it to another program.
            if crate::archive::is_archive_file(&target) {
                if entered {
                    self.add_tab(target, ctx);
                } else {
                    self.go(target, ctx);
                    entered = true;
                }
                continue;
            }
            // A file on a server comes down to a temporary copy first, then opens like any other.
            let remote_file = crate::remote::is_remote(&target) && self.pane().entries.iter().any(|entry| entry.path == target && !entry.is_dir);
            if remote_file {
                self.open_remote_file(target, ctx);
                continue;
            }
            // A file on GitHub comes down first, then opens like any other.
            let github_file = github::is_github(&target) && self.pane().entries.iter().any(|entry| entry.path == target && !entry.is_dir);
            if github_file {
                self.open_github_file(target, ctx);
                continue;
            }
            if fsextra::is_virtual(&target) || (target.is_dir() && !fsops::is_package(&target)) {
                if entered {
                    self.add_tab(target, ctx);
                } else {
                    self.go(target, ctx);
                    entered = true;
                }
            } else if let Some(folder) = crate::system::resolve_alias(&target).filter(|folder| folder.is_dir()) {
                // A Finder alias to a folder opens here, not in Finder.
                self.go(folder, ctx);
                entered = true;
            } else {
                self.sh.remember_recent(&target);
                if let Err(error) = open::that_detached(&target) {
                    self.sh.say(format!("Couldn't open it: {error}"), true);
                }
            }
        }
        self.all_view_dirty();
    }

    fn open_selected_folders(&mut self, ctx: &egui::Context, target: FolderTarget) {
        let pane = self.pane();
        let chosen: Vec<PathBuf> = pane.selected_entries().map(|e| e.path.clone()).collect();
        let chosen = if chosen.is_empty() { pane.cursor_entry().map(|e| e.path.clone()).into_iter().collect() } else { chosen };
        // For a file, it's the folder holding it that opens.
        let mut folders: Vec<PathBuf> = chosen
            .into_iter()
            .filter_map(|path| if path.is_dir() { Some(path) } else { path.parent().map(Path::to_path_buf) })
            .collect();
        folders.dedup();
        if folders.is_empty() {
            folders.push(self.pane().dir.clone());
        }
        for folder in folders {
            match target {
                FolderTarget::Tab => self.add_tab(folder, ctx),
                FolderTarget::Split(below) => self.split_panel(below, Some(folder), ctx),
                FolderTarget::Window => self.open_new_window(&folder),
            }
        }
    }

    fn new_item(&mut self, file: bool, ctx: &egui::Context) {
        if crate::remote::is_remote(&self.pane().dir) {
            if file {
                self.sh.say("New files can't be made on a server. Make one here and copy it there.", false);
                return;
            }
            let dir = self.pane().dir.clone();
            self.remote_task(
                move || {
                    let (provider, _, server) = crate::remote::open(&dir)?;
                    let taken: std::collections::HashSet<String> = provider.list(&server)?.into_iter().map(|item| item.name).collect();
                    let name = std::iter::once("New folder".to_owned()).chain((2..1000).map(|n| format!("New folder ({n})"))).find(|name| !taken.contains(name)).ok_or("Too many new folders here.")?;
                    crate::remote::make_folder(&dir, &name).map(|_| format!("Made \"{name}\". Press F2 to rename it."))
                },
                ctx,
            );
            return;
        }
        if self.refuse_if_virtual("something new") {
            return;
        }
        let dir = self.pane().dir.clone();
        let target = if file { fsextra::new_file_path(&dir) } else { fsops::new_folder_path(&dir) };
        let result = if file { fsextra::create_empty_file(&target) } else { std::fs::create_dir(&target).map_err(|e| fsops::describe_error(&e)) };
        match result {
            Ok(()) => {
                let name = target.file_name().unwrap_or_default().to_string_lossy().into_owned();
                let pane = self.pane_mut();
                pane.select_when_loaded(name, true);
                pane.refresh(ctx);
            }
            Err(message) => self.sh.say(message, true),
        }
    }

    /// Several selected items open the rename-many window; one renames in place.
    fn start_rename(&mut self) {
        if self.pane().is_virtual() && !crate::remote::is_remote(&self.pane().dir) {
            return;
        }
        if self.pane().selected_count > 1 {
            self.start_batch_rename();
        } else {
            self.start_inline_rename();
        }
    }

    pub fn start_inline_rename(&mut self) {
        let pane = self.pane();
        let chosen = pane.cursor_entry().filter(|e| e.selected).or_else(|| pane.selected_entries().next()).or_else(|| pane.cursor_entry());
        let Some(entry) = chosen else { return };
        self.sh.rename = Some(RenameState {
            path: entry.path.clone(),
            text: entry.name.clone(),
            age: 0,
            drawn: false,
            focused: false,
            commit: None,
            advance: 0,
        });
        let pane = self.pane_mut();
        pane.scroll_to = pane.cursor;
    }

    fn start_batch_rename(&mut self) {
        if self.pane().is_virtual() {
            return;
        }
        let sources: Vec<RenameSource> = self
            .pane()
            .selected_entries()
            .map(|e| RenameSource { path: e.path.clone(), created: e.created, modified: e.modified })
            .collect();
        if sources.is_empty() {
            self.sh.say("Select the items to rename first", false);
            return;
        }
        let pattern = if sources.len() > 1 { "{name} {n}{ext}" } else { "{name}{ext}" }.to_owned();
        self.sh.modal = Some(Modal::BatchRename(BatchRename { sources, pattern, start: 1, case: LetterCase::Keep }));
    }

    fn say_if_failed(&mut self, outcome: Result<(), String>) {
        if let Err(message) = outcome {
            self.sh.say(message, true);
        }
    }

    fn go_to_place(&mut self, place: Option<PathBuf>, ctx: &egui::Context) {
        match place.filter(|path| path.is_dir()) {
            Some(path) => self.go(path, ctx),
            None => self.sh.say("That folder isn't on this computer", false),
        }
    }

    /// Makes a folder here and moves what's selected into it, ready to be named.
    fn new_folder_with_selection(&mut self, ctx: &egui::Context) {
        let sources = self.pane().selected_paths();
        let dir = self.pane().dir.clone();
        if sources.is_empty() || fsextra::is_virtual(&dir) {
            self.sh.say("Select what should go in the new folder first", false);
            return;
        }
        let folder = fsops::unique_path(&dir, std::ffi::OsStr::new("New Folder With Items"));
        if let Err(error) = std::fs::create_dir(&folder) {
            self.sh.say(fsops::describe_error(&error), true);
            return;
        }
        let name = folder.file_name().unwrap_or_default().to_string_lossy().into_owned();
        self.sh.worker.submit(Job::new(JobKind::Move, sources, Some(folder)));
        self.pane_mut().select_when_loaded(name, true);
        self.pane_mut().refresh(ctx);
    }

    fn start_find_replace(&mut self) {
        if self.pane().is_virtual() {
            return;
        }
        // With nothing selected, it works on everything listed.
        let pane = self.pane();
        let source = |e: &fsops::Entry| RenameSource { path: e.path.clone(), created: e.created, modified: e.modified };
        let mut sources: Vec<RenameSource> = pane.selected_entries().map(source).collect();
        if sources.is_empty() {
            sources = pane.view.iter().map(|&index| source(&pane.entries[index as usize])).collect();
        }
        if sources.is_empty() {
            self.sh.say("There's nothing here to rename", false);
            return;
        }
        self.sh.modal = Some(Modal::FindReplace(Box::new(FindReplaceState { sources, options: Default::default(), preview: None, fresh: true })));
    }

    fn pictures_to_resize(&self) -> Vec<PathBuf> {
        self.pane().selected_entries().filter(|entry| entry.is_file && crate::resize::can_resize(&entry.path)).map(|entry| entry.path.clone()).collect()
    }

    pub fn resize_selected(&mut self, preset: crate::resize::ResizePreset) {
        let sources = self.pictures_to_resize();
        if sources.is_empty() {
            self.sh.say("Select some pictures to resize first", false);
            return;
        }
        let settings = &self.sh.settings;
        let resize = Some(crate::resize::ResizeSpec { preset, fit: settings.resize_fit, shrink_only: settings.resize_shrink_only, jpeg_quality: settings.resize_jpeg_quality });
        self.sh.worker.submit(Job { resize, ..Job::new(JobKind::Resize, sources, None) });
    }

    /// The selected drive, or else the one this folder is on.
    fn drive_to_eject(&self) -> Option<PathBuf> {
        let pane = self.pane();
        if let Some(entry) = pane.selected_entries().find(|entry| entry.drive.as_ref().is_some_and(|drive| drive.ejectable)) {
            return Some(entry.path.clone());
        }
        self.sh.volumes.iter().filter(|volume| volume.info.ejectable && pane.dir.starts_with(&volume.place.path)).max_by_key(|volume| volume.place.path.as_os_str().len()).map(|volume| volume.place.path.clone())
    }

    /// Lets go of the drive first, because a folder open on it would stop it ejecting.
    fn eject(&mut self, path: PathBuf, ctx: &egui::Context) {
        if self.sh.ejecting.is_some() {
            return;
        }
        for panel in &mut self.panels {
            for pane in &mut panel.tabs {
                if pane.dir.starts_with(&path) {
                    pane.navigate(PathBuf::from(fsextra::COMPUTER), ctx);
                }
            }
        }
        self.sh.say("Ejecting…", false);
        let (tx, rx) = std::sync::mpsc::channel();
        let wake = ctx.clone();
        std::thread::spawn(move || {
            // Long enough for the folder watchers to let go.
            std::thread::sleep(std::time::Duration::from_millis(300));
            let name = path.to_string_lossy().into_owned();
            let _ = tx.send(crate::system::eject(&path).map(|()| format!("{name} can be removed safely")));
            wake.request_repaint();
        });
        self.sh.ejecting = Some(rx);
    }

    pub fn finish_rename(&mut self, ctx: &egui::Context) {
        let Some(state) = &mut self.sh.rename else { return };
        state.age += 1;
        // The row scrolled out of sight or the folder changed under it: nothing to confirm any more.
        let abandoned = !state.drawn && state.age > 3;
        state.drawn = false;
        let decision = state.commit;
        if abandoned {
            self.sh.rename = None;
            return;
        }
        let Some(commit) = decision else { return };
        let Some(state) = self.sh.rename.take() else { return };
        if !commit {
            return;
        }
        let advance = state.advance;
        if crate::remote::is_remote(&state.path) {
            let (path, name) = (state.path.clone(), state.text.trim().to_owned());
            self.remote_task(move || crate::remote::rename(&path, &name).map(|_| format!("Renamed to \"{name}\"")), ctx);
            return;
        }
        match fsops::rename_safely(&state.path, state.text.trim()) {
            Ok(renamed) => {
                let name = renamed.file_name().unwrap_or_default().to_string_lossy().into_owned();
                if renamed != state.path {
                    if let Some(id) = self.sh.worker.record_renames(&[(state.path.clone(), name.clone())], &Ok(1)) {
                        self.sh.undo.push(id);
                    }
                }
                let pane = self.pane_mut();
                if advance == 0 {
                    pane.select_when_loaded(name, false);
                } else {
                    // Carry straight on to the neighbour; its place in the list is unchanged until the refresh.
                    pane.move_cursor(advance, false);
                    self.start_inline_rename();
                }
                self.pane_mut().refresh(ctx);
            }
            Err(message) => self.sh.say(message, true),
        }
    }

    fn set_clip(&mut self, cut: bool) {
        let on_server = crate::remote::is_remote(&self.pane().dir);
        if self.pane().is_virtual() && !on_server {
            return;
        }
        let paths = self.pane().selected_paths();
        if paths.is_empty() {
            return;
        }
        if on_server {
            // Other programs can't use a server's places, so these stay inside Waypoint.
            let count = paths.len();
            self.sh.clip = Clip { paths: paths.into_iter().collect(), cut };
            self.sh.say(format!("{} {count} — go to a folder or server and paste", if cut { "Cut" } else { "Copied" }), false);
            return;
        }
        // On the real system clipboard, so Explorer or Finder can paste them too.
        #[cfg(target_os = "macos")]
        let on_clipboard = crate::macfinder::copy_files(&paths);
        #[cfg(not(target_os = "macos"))]
        let on_clipboard = self.sh.clipboard.as_mut().is_some_and(|c| c.set().file_list(&paths).is_ok());
        if !on_clipboard {
            self.sh.say("Files are only copied inside this app: the system clipboard refused them", true);
        }
        let count = paths.len();
        self.sh.clip = Clip { paths: paths.into_iter().collect(), cut };
        if on_clipboard {
            let verb = if cut { "Cut" } else { "Copied" };
            self.sh.say(format!("{verb} {count} — go to a folder and paste"), false);
        }
    }

    /// What to paste: the system clipboard's files, marked as a move if we cut those same files.
    pub(crate) fn clipboard_files(&mut self) -> (Vec<PathBuf>, bool) {
        // Places on servers are only ever on Waypoint's own clipboard.
        if self.sh.clip.paths.iter().any(|path| crate::remote::is_remote(path)) {
            return (self.sh.clip.paths.iter().cloned().collect(), self.sh.clip.cut);
        }
        let from_system = self.sh.clipboard.as_mut().and_then(|c| c.get().file_list().ok()).unwrap_or_default();
        if from_system.is_empty() {
            return (self.sh.clip.paths.iter().cloned().collect(), self.sh.clip.cut);
        }
        let same = from_system.len() == self.sh.clip.paths.len() && from_system.iter().all(|p| self.sh.clip.paths.contains(p));
        (from_system, same && self.sh.clip.cut)
    }

    fn paste(&mut self, as_shortcut: bool) {
        let to_server = crate::remote::is_remote(&self.pane().dir);
        if !to_server && self.refuse_if_virtual("a place to paste") {
            return;
        }
        if to_server && as_shortcut {
            self.sh.say("Shortcuts can't be made on a server", false);
            return;
        }
        let dest = self.pane().dir.clone();
        let (sources, cut) = self.clipboard_files();
        if sources.is_empty() {
            self.sh.say("There are no files on the clipboard", false);
            return;
        }
        if as_shortcut {
            self.sh.worker.submit(Job::new(JobKind::Link, sources, Some(dest)));
            return;
        }
        if cut && sources.iter().all(|source| source.parent() == Some(dest.as_path())) {
            self.sh.say("These are already in this folder", false);
            return;
        }
        let kind = if cut { JobKind::Move } else { JobKind::Copy };
        self.sh.worker.submit(Job::new(kind, sources, Some(dest)));
        if cut {
            self.sh.clip = Clip::default();
        }
    }

    fn send_to_panel(&mut self, step: isize, kind: JobKind) {
        let order = self.panel_order();
        if order.len() < 2 {
            self.sh.say("Split the window to have another panel to send to", false);
            return;
        }
        let at = order.iter().position(|id| *id == self.sh.active_panel).unwrap_or(0) as isize;
        let target = order[(at + step).rem_euclid(order.len() as isize) as usize];
        let dest = self.panels[self.panel_index(target)].pane().dir.clone();
        if fsextra::is_virtual(&dest) && !crate::remote::is_remote(&dest) {
            self.sh.say("The other panel isn't showing a real folder", false);
            return;
        }
        let sources = self.pane().selected_paths();
        if !sources.is_empty() {
            self.sh.worker.submit(Job::new(kind, sources, Some(dest)));
        }
    }

    fn purge_or_confirm(&mut self) {
        let items: Vec<_> = self.pane().selected_entries().filter_map(|e| e.trash.clone()).collect();
        if !items.is_empty() {
            let sources = self.pane().selected_paths();
            self.sh.modal = Some(Modal::ConfirmDelete(sources));
        }
    }

    fn remember_view(&mut self, subfolders: bool) {
        let (dir, view) = (self.pane().dir.clone(), self.pane().view_settings.clone());
        if fsextra::is_virtual(&dir) {
            return;
        }
        self.sh.folder_views.insert(dir, SavedView { view, subfolders });
        self.pane_mut().view_is_special = true;
        self.pane_mut().use_default_view = false;
        let scope = if subfolders { "this folder and its subfolders" } else { "this folder" };
        self.sh.say(format!("View saved for {scope}"), false);
    }

    /// Switches to a workspace, a saved layout, by name. The one being left keeps how it was left,
    /// unless that's turned off.
    pub fn switch_workspace(&mut self, name: &str, ctx: &egui::Context) {
        let Some(layout) = self.sh.layouts.iter().find(|(n, _)| n == name).map(|(_, l)| l.clone()) else {
            return self.sh.say(format!("There's no workspace called \"{name}\" any more"), true);
        };
        if self.sh.settings.keep_workspace_changes {
            if let Some(current) = self.sh.workspace.clone().filter(|current| current != name) {
                let now = self.snapshot_layout();
                crate::app::remember_workspace(&mut self.sh.layouts, &current, now);
            }
        }
        self.load_layout(&layout, ctx);
        self.sh.workspace = Some(name.to_owned());
        self.sh.say(format!("Workspace \"{name}\""), false);
    }

    /// Runs a saved search in the active panel: back to its folder, with its text, where it
    /// looked and the types it hid. A collection searches the index and follows it from then on.
    pub fn run_saved_search(&mut self, search: &crate::settings::SavedSearch, ctx: &egui::Context) {
        use crate::pane::SearchScope;
        if search.scope == SearchScope::Index && self.sh.index.is_none() {
            let what = if search.collection { "collection" } else { "search" };
            return self.sh.say(format!("The search index is off, so \"{}\" can't be shown. This {what} searches it: turn it on under Settings, Search index", search.name), true);
        }
        if let Some(folder) = &search.folder {
            if !folder.is_dir() {
                return self.sh.say(format!("The folder \"{}\" searched isn't there any more", folder.display()), true);
            }
            if self.pane().dir != *folder || self.pane().deep {
                self.go(folder.clone(), ctx);
            }
        }
        let roots = self.sh.search_roots();
        let sort = self.sh.settings.index.sort;
        let handle = self.sh.index.as_ref().map(crate::index::IndexService::handle);
        let pane = self.pane_mut();
        pane.hidden_types = search.hidden_types.iter().cloned().collect();
        pane.filter = search.text.clone();
        pane.filter_start = None;
        match (search.scope, handle) {
            (SearchScope::Index, Some(handle)) => pane.search_index(handle, sort, ctx),
            (SearchScope::Folder, _) => pane.set_deep(false, ctx),
            (scope, _) => pane.set_search_scope(scope, &roots, ctx),
        }
        pane.filter_changed(ctx);
        pane.collection = search.collection.then(|| search.name.clone());
        pane.index_seen = None;
        pane.mark_view_dirty();
    }

    /// Smart collections search the index again once it has changed and settled, keeping what's
    /// listed (and selected) until the new results are in.
    pub fn follow_collections(&mut self, ctx: &egui::Context) {
        const SETTLE: std::time::Duration = std::time::Duration::from_secs(2);
        if !self.panels.iter().any(|panel| panel.tabs.iter().any(|tab| tab.collection.is_some())) {
            return;
        }
        let Some(status) = self.sh.index.as_ref().map(crate::index::IndexService::status) else { return };
        let Some(changed) = status.last_change else { return };
        let settled = changed.elapsed().is_ok_and(|since| since >= SETTLE);
        for panel in &mut self.panels {
            for tab in &mut panel.tabs {
                if tab.collection.is_none() || tab.index_seen == Some(changed) {
                    continue;
                }
                if tab.index_seen.is_none() {
                    // Just opened: its first search already has everything up to now.
                    tab.index_seen = Some(changed);
                } else if settled {
                    tab.index_seen = Some(changed);
                    tab.rerun_quietly(ctx);
                } else {
                    ctx.request_repaint_after(SETTLE);
                }
            }
        }
    }

    pub fn open_folder_dropdown(
&mut self, dir: PathBuf, at: egui::Pos2) {
        let (tx, rx) = std::sync::mpsc::channel();
        let list_dir = dir.clone();
        std::thread::spawn(move || {
            let _ = tx.send(ui::subfolders_of(&list_dir));
        });
        self.sh.modal = Some(Modal::FolderDropdown { dir, children: None, rx: Some(rx), query: String::new(), selected: 0, fresh: true, at });
    }

    pub fn apply_requests(&mut self, ctx: &egui::Context) {
        for action in std::mem::take(&mut self.sh.pending) {
            self.run(action, ctx);
        }
        for request in std::mem::take(&mut self.sh.requests) {
            match request {
                Request::ContextMenu { target, at, extended } => self.open_context_menu(target, at, extended, ctx),
                Request::ContentZoom(zoom) => self.set_content_zoom(zoom),
                Request::Bookmark(path) => {
                    if !self.sh.bookmarks.contains(&path) {
                        self.sh.bookmarks.push(path);
                    }
                }
                Request::OpenRemote(name) => crate::ui::remote::open_connection(self, &name, ctx),
                Request::ConnectShare(address, user) => {
                    let mut state = ConnectState::new(address, user);
                    state.start(ctx);
                    self.sh.modal = Some(Modal::Connect(state));
                }
                Request::DisconnectShare(address) => self.disconnect_share(&address, ctx),
                Request::ForgetShare(address) => {
                    let key = address.to_lowercase();
                    self.sh.shares.retain(|share| share.address.to_lowercase() != key);
                    self.sh.mounted.remove(&key);
                }
                Request::RefreshVolumes => self.sh.scan_volumes(ctx),
                Request::Open(path) => self.open_paths(vec![path], ctx),
                Request::OpenTab(path) => self.add_tab(path, ctx),
                Request::OpenSplit(path, below) => self.split_panel(below, Some(path), ctx),
                Request::Navigate(path) => self.go(path, ctx),
                Request::OpenPathText(text) => self.open_path_text(&text, ctx),
                Request::LoadLayout(name) => self.switch_workspace(&name, ctx),
                Request::Drop { paths, dest, how } => {
                    // Files dropped from outside the app land in the current folder.
                    let dest = if dest.as_os_str().is_empty() { self.pane().dir.clone() } else { dest };
                    if paths.iter().any(|path| github::is_github(path)) {
                        self.sh.say("GitHub is read only here, so that can't be moved or copied", true);
                    } else if fsextra::is_virtual(&dest) {
                        self.sh.say("That isn't a folder that can hold files", true);
                        continue;
                    }
                    let kind = match how {
                        DropHow::Copy => JobKind::Copy,
                        DropHow::Move => JobKind::Move,
                        DropHow::Link => JobKind::Link,
                    };
                    self.sh.worker.submit(Job::new(kind, paths, Some(dest)));
                }
                Request::Unbookmark(path) => self.sh.bookmarks.retain(|b| *b != path),
                Request::ForgetRecent(path) => {
                    self.sh.recents.retain(|p| *p != path);
                    self.sh.recents_set.remove(&path);
                }
                Request::ActivateTab(panel, index) => {
                    self.sh.active_panel = panel;
                    let at = self.panel_index(panel);
                    self.panels[at].active = index.min(self.panels[at].tabs.len() - 1);
                }
                Request::CloseTab(panel, index) => self.close_tab(panel, index),
                Request::TabAction(panel, index, action) => {
                    self.sh.active_panel = panel;
                    let at = self.panel_index(panel);
                    self.panels[at].active = index.min(self.panels[at].tabs.len() - 1);
                    self.run(action, ctx);
                }
                Request::MoveTab(from_panel, index, to_panel) => {
                    let from = self.panel_index(from_panel);
                    if from_panel != to_panel && index < self.panels[from].tabs.len() {
                        let tab = self.panels[from].tabs.remove(index);
                        let emptied = self.panels[from].tabs.is_empty();
                        if !emptied {
                            let panel = &mut self.panels[from];
                            panel.active = panel.active.min(panel.tabs.len() - 1);
                        }
                        let to = self.panel_index(to_panel);
                        let end = self.panels[to].tabs.len();
                        self.panels[to].active = self.panels[to].insert_tab(end, tab);
                        self.sh.active_panel = to_panel;
                        if emptied && self.layout.remove(from_panel) {
                            self.panels.retain(|panel| panel.id != from_panel);
                        }
                    }
                }
                Request::ReopenClosedTab(index) => {
                    if index < self.sh.closed_tabs.len() {
                        let closed = self.sh.closed_tabs.remove(index);
                        self.add_tab(closed.path, ctx);
                    }
                }
                Request::SaveViewFor(subfolders) => self.remember_view(subfolders),
                Request::ResizeImages(preset) => self.resize_selected(preset),
                Request::Eject(path) => self.eject(path, ctx),
                Request::CalculateFolder(path) => {
                    let App { panels, sh, .. } = self;
                    let active_panel = sh.active_panel;
                    let opts = sh.list_options();
                    if let Some(panel) = panels.iter_mut().find(|panel| panel.id == active_panel) {
                        panel.pane_mut().calculate_folder(path, &opts, ctx);
                    }
                }
                Request::OpenWithApp(app) => {
                    let paths = self.pane().selected_paths();
                    let outcome = crate::system::open_with_app(&paths, &app);
                    self.say_if_failed(outcome);
                }
                Request::ToggleTag(tag) => {
                    let paths = self.pane().selected_paths();
                    let outcome = crate::system::toggle_tag(&paths, &tag);
                    self.say_if_failed(outcome);
                }
                Request::QuickAction(name) => {
                    let paths = self.pane().selected_paths();
                    let outcome = crate::system::run_quick_action(&name, &paths);
                    self.say_if_failed(outcome);
                }
                Request::RunSearch(at) => {
                    if let Some(search) = self.sh.saved_searches.get(at).cloned() {
                        self.run_saved_search(&search, ctx);
                    }
                }
                Request::ForgetSearch(at) => {
                    if at < self.sh.saved_searches.len() {
                        let gone = self.sh.saved_searches.remove(at);
                        self.sh.say(format!("Removed \"{}\"", gone.name), false);
                    }
                }
                Request::ForgetViewForFolder => {

                    self.pane_mut().use_default_view = false;
                    let dir = self.pane().dir.clone();
                    self.sh.folder_views.remove(&dir);
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
enum FolderTarget {
    Tab,
    Split(bool),
    Window,
}

/// Pictures zoom by adding to the scale rather than multiplying it.
fn stepped_scale(scale: ImageScale, step: f32) -> ImageScale {
    let current = if let ImageScale::Custom(value) = scale { value } else { 1.0 };
    ImageScale::Custom((current + step).clamp(0.05, 32.0))
}

pub(crate) fn reveal(path: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        Process::new("explorer").raw_arg(format!("/select,\"{}\"", path.display())).spawn()?;
    }
    #[cfg(target_os = "macos")]
    {
        Process::new("open").arg("-R").arg(path).spawn()?;
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        open::that_detached(path.parent().unwrap_or(path))?;
    }
    Ok(())
}

fn open_terminal(dir: &Path) -> std::io::Result<()> {
    if cfg!(windows) {
        Process::new("cmd").args(["/c", "start", "cmd"]).current_dir(dir).spawn()?;
    } else if cfg!(target_os = "macos") {
        Process::new("open").args(["-a", "Terminal"]).arg(dir).spawn()?;
    } else {
        Process::new("x-terminal-emulator").current_dir(dir).spawn()?;
    }
    Ok(())
}
