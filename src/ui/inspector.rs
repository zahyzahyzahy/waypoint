//! The inspector: details and a preview of whatever is selected.

use std::path::PathBuf;

use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Frame, Rect, RichText, ScrollArea, Sense, TextEdit, TextWrapMode, Ui};

use super::files::draw_entry_icon;
use super::{divider, gid, paint_centered_y, small_icon_button, text_galley, tip_for};
use crate::app::{Action, ImageScale, Inspector, Panel, Shared};
use crate::fsextra::{self, DirStats};
use crate::fsops::{self, Entry, Kind};
use crate::preview::{Details, PREVIEW_SIZE};
use crate::theme::{draw_folder, draw_file, Icon, Palette};

pub fn draw(ui: &mut Ui, panel: &mut Panel, sh: &mut Shared, area: Rect) {
    let p = sh.palette;
    ui.painter().rect_filled(area, 0.0, p.side);
    ui.spacing_mut().item_spacing = vec2(2.0, 4.0);
    let id = panel.id;
    let Panel { tabs, active, inspector, .. } = panel;
    let pane = &tabs[*active];

    let mut content = ui.new_child(egui::UiBuilder::new().max_rect(area.shrink(8.0)).layout(egui::Layout::top_down(egui::Align::LEFT)));
    let selected_count = pane.selected_count;
    let single = if selected_count > 1 { None } else { pane.cursor_entry() };
    let details = single.map(|entry| sh.loader.details(&entry.path).cloned().unwrap_or_default());
    let is_image = single.is_some_and(|e| (e.kind == Kind::Image || e.is_pdf()) && e.is_file);
    let has_text = details.as_ref().is_some_and(|d| d.text.is_some());
    let has_children = details.as_ref().is_some_and(|d| !d.children.is_empty());
    toolbar(&mut content, sh, inspector, is_image, has_text, has_text || has_children);

    if inspector.filter_open {
        let filter_id = gid(("inspector-filter", id));
        let hint = if has_text { "Filter lines…" } else { "Filter items…" };
        let width = content.available_width();
        let response = content.add(TextEdit::singleline(&mut inspector.filter).id(filter_id).hint_text(hint).desired_width(width));
        if response.lost_focus() && content.input(|i| i.key_pressed(egui::Key::Escape)) {
            inspector.filter_open = false;
            inspector.filter.clear();
        }
    }

    if selected_count > 1 {
        many_selected(&mut content, pane.selected_entries().collect(), &p);
        return;
    }
    let Some(entry) = single else {
        folder_summary(&mut content, pane, &p);
        return;
    };
    let details = details.unwrap_or_default();

    if inspector.details {
        title(&mut content, entry, &p);
        info_block(&mut content, entry, &details, &p);
    }
    let width = content.available_width();
    let rest = content.available_rect_before_wrap();
    if rest.height() < 20.0 {
        return;
    }
    divider(&content, pos2(rest.left(), rest.top()), pos2(rest.left() + width, rest.top()), &p);
    content.add_space(4.0);

    if is_image {
        image_view(&mut content, sh, inspector, entry, &details, id);
    } else if let Some(lines) = &details.text {
        text_view(&mut content, lines, details.text_cut, inspector, sh.settings.inspector_font, sh.settings.ui_zoom, &p);
    } else if has_children {
        children_view(&mut content, &details, inspector, &p);
    } else if !inspector.details {
        let icon = Rect::from_center_size(rest.center(), vec2(72.0, 72.0));
        draw_entry_icon(&content, icon, entry, &p, false);
    } else if !entry.is_dir {
        let room = content.available_rect_before_wrap();
        content.painter().text(room.center(), Align2::CENTER_CENTER, "No preview for this kind of file", FontId::proportional(12.5), p.faint);
    }
}

fn toolbar(ui: &mut Ui, sh: &mut Shared, inspector: &mut Inspector, is_image: bool, has_text: bool, can_filter: bool) {
    let p = sh.palette;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 1.0;
        let toggle = |ui: &mut Ui, sh: &mut Shared, icon: Icon, label: &str, action: Action, on: bool| {
            let tip = tip_for(sh, label, action);
            if small_icon_button(ui, &p, icon, &tip, on).clicked() {
                sh.pending.push(action);
            }
        };
        toggle(ui, sh, Icon::Close, "Close inspector", Action::ToggleInspector, false);
        toggle(ui, sh, Icon::Sort, "Extra details", Action::InspectorDetails, inspector.details);
        toggle(ui, sh, Icon::Preview, "Switch inspector side", Action::InspectorLayout, false);
        if is_image || has_text {
            toggle(ui, sh, Icon::Plus, "Bigger", Action::InspectorBigger, false);
            toggle(ui, sh, Icon::Up, "Smaller", Action::InspectorSmaller, false);
        }
        if has_text {
            toggle(ui, sh, Icon::Forward, "Wrap long lines", Action::InspectorWrap, inspector.wrap);
            toggle(ui, sh, Icon::List, "Line numbers", Action::InspectorLines, inspector.line_numbers);
            toggle(ui, sh, Icon::Menu, "Show spaces and tabs", Action::InspectorWhitespace, inspector.whitespace);
        }
        if can_filter {
            toggle(ui, sh, Icon::Funnel, "Filter contents", Action::InspectorFilter, inspector.filter_open);
        }
        if is_image {
            toggle(ui, sh, Icon::Grid, "Checkerboard behind pictures", Action::InspectorGrid, inspector.checkerboard);
            toggle(ui, sh, Icon::Layers, "Fit or actual size", Action::InspectorScale, inspector.image_scale != ImageScale::Fit);
        }
    });
}

fn title(ui: &mut Ui, entry: &Entry, p: &Palette) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::hover());
        draw_entry_icon(ui, rect, entry, p, false);
        ui.add(egui::Label::new(RichText::new(&entry.name).size(14.5).strong()).wrap_mode(TextWrapMode::Wrap));
    });
}

fn info_row(ui: &mut Ui, label: &str, value: &str, p: &Palette) {
    if value.is_empty() {
        return;
    }
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let (rect, _) = ui.allocate_exact_size(vec2(82.0, 17.0), Sense::hover());
        let galley = text_galley(ui, label, 12.0, p.faint, rect.width());
        paint_centered_y(ui, rect, rect.left(), galley);
        ui.add(egui::Label::new(RichText::new(value).size(12.0).color(p.text)).wrap_mode(TextWrapMode::Wrap));
    });
}

fn info_block(ui: &mut Ui, entry: &Entry, details: &Details, p: &Palette) {
    if let Some(drive) = &entry.drive {
        info_row(ui, "File system", &drive.file_system, p);
        info_row(ui, "Capacity", &fsops::format_size(drive.total), p);
        info_row(ui, "Free", &fsops::format_size(drive.free), p);
        info_row(ui, "Full", &format!("{}%", drive.percent_full()), p);
        return;
    }
    info_row(ui, "Type", &entry.kind_label(), p);
    if entry.is_dir {
        if let Some(stats) = entry.stats {
            let partial = if stats.unreadable > 0 { " (some folders couldn't be read)" } else { "" };
            info_row(ui, "Size", &format!("{}{partial}", fsops::format_size(stats.size)), p);
            info_row(ui, "Subfolders", &stats.folders.to_string(), p);
            info_row(ui, "Files", &stats.files.to_string(), p);
        } else if let Some(items) = details.folder_items {
            info_row(ui, "Contains", &format!("{items} items"), p);
        }
    } else {
        info_row(ui, "Size", &format!("{} ({} bytes)", fsops::format_size(entry.size), entry.size), p);
    }
    if let Some((width, height)) = details.dimensions {
        info_row(ui, "Dimensions", &format!("{width} × {height}"), p);
    }
    if let Some(lines) = &details.text {
        let more = if details.text_cut { "+" } else { "" };
        info_row(ui, "Text", &format!("UTF-8, {}{more} lines", lines.len()), p);
    }
    info_row(ui, "Created", &fsops::format_date(entry.created), p);
    info_row(ui, "Modified", &fsops::format_date(entry.modified), p);
    info_row(ui, "Accessed", &fsops::format_date(entry.accessed), p);
    if let Some(deleted) = entry.deleted {
        info_row(ui, "Deleted", &fsops::format_date(Some(deleted)), p);
    }
    if let Some(original) = &entry.original {
        info_row(ui, "Was in", original, p);
    } else {
        info_row(ui, "Path", &entry.path.to_string_lossy(), p);
    }
    if entry.is_link {
        let target = std::fs::read_link(&entry.path).map_or_else(|_| String::new(), |t: PathBuf| t.to_string_lossy().into_owned());
        info_row(ui, "Points to", &target, p);
    }
}

fn folder_summary(ui: &mut Ui, pane: &crate::pane::Pane, p: &Palette) {
    ui.add_space(8.0);
    ui.label(RichText::new(pane.title()).size(14.5).strong());
    ui.add_space(4.0);
    let (folders, files) = pane.view.iter().fold((0, 0), |(folders, files), &i| {
        if pane.entries[i as usize].is_dir { (folders + 1, files) } else { (folders, files + 1) }
    });
    info_row(ui, "Folders", &folders.to_string(), p);
    info_row(ui, "Files", &files.to_string(), p);
    info_row(ui, "Size", &fsops::format_size(pane.total_size), p);
    if !fsextra::is_virtual(&pane.dir) {
        info_row(ui, "Path", &pane.dir.to_string_lossy(), p);
    }
}

fn many_selected(ui: &mut Ui, entries: Vec<&Entry>, p: &Palette) {
    let folders = entries.iter().filter(|e| e.is_dir).count();
    let files = entries.len() - folders;
    ui.add_space(8.0);
    ui.label(RichText::new(format!("{} selected", entries.len())).size(14.5).strong());
    ui.add_space(4.0);
    info_row(ui, "Folders", &folders.to_string(), p);
    info_row(ui, "Files", &files.to_string(), p);
    let mut below = DirStats::default();
    let mut size = 0;
    for entry in &entries {
        size += entry.effective_size();
        if let Some(stats) = &entry.stats {
            below.add(stats);
        }
    }
    info_row(ui, "Total size", &fsops::format_size(size), p);
    if below.folders + below.files > 0 {
        info_row(ui, "Subfolders", &below.folders.to_string(), p);
        info_row(ui, "Files inside", &below.files.to_string(), p);
    }
    let mut types: Vec<&str> = entries.iter().filter(|e| !e.is_dir).map(|e| e.extension()).filter(|e| !e.is_empty()).collect();
    types.sort_unstable();
    types.dedup();
    if !types.is_empty() {
        info_row(ui, "Types", &types.join(", "), p);
    }
    ui.add_space(6.0);
    let dim = p.dim;
    let area = ScrollArea::vertical().id_salt("selected-list").auto_shrink(false);
    area.show(ui, |ui| {
        for entry in entries.iter().take(500) {
            ui.add(egui::Label::new(RichText::new(&entry.name).size(12.0).color(dim)).truncate());
        }
    });
}

fn checkerboard(ui: &Ui, rect: Rect, p: &Palette) {
    const TILE: f32 = 12.0;
    let (light, dark) = if p.dark { (Color32::from_gray(58), Color32::from_gray(42)) } else { (Color32::from_gray(245), Color32::from_gray(222)) };
    ui.painter().rect_filled(rect, 0.0, light);
    let painter = ui.painter_at(rect);
    let (columns, rows) = ((rect.width() / TILE).ceil() as i32, (rect.height() / TILE).ceil() as i32);
    for row in 0..rows.min(200) {
        for column in 0..columns.min(200) {
            if (row + column) % 2 == 1 {
                let tile = Rect::from_min_size(rect.min + vec2(column as f32 * TILE, row as f32 * TILE), vec2(TILE, TILE));
                painter.rect_filled(tile, 0.0, dark);
            }
        }
    }
}

fn image_view(ui: &mut Ui, sh: &mut Shared, inspector: &mut Inspector, entry: &Entry, details: &Details, id: u64) {
    let p = sh.palette;
    let area = ui.available_rect_before_wrap();
    let response = ui.interact(area, gid(("inspector-image", id)), Sense::click_and_drag());
    let Some(texture) = sh.loader.image(&entry.path, PREVIEW_SIZE, entry.modified) else {
        ui.painter().text(area.center(), Align2::CENTER_CENTER, "Loading…", FontId::proportional(12.5), p.faint);
        return;
    };
    let size = texture.size_vec2();
    // The preview may be scaled down from the file; "actual size" means the file's own pixels.
    let real = details.dimensions.map_or(size, |(w, h)| vec2(w as f32, h as f32));
    let fit = (area.width() / real.x).min(area.height() / real.y).min(1.0);
    let scale = match inspector.image_scale {
        ImageScale::Fit => fit,
        ImageScale::Actual => 1.0,
        ImageScale::Custom(value) => value,
    };

    if response.hovered() {
        let (scroll, command) = ui.input(|i| (i.smooth_scroll_delta.y, i.modifiers.command));
        if scroll != 0.0 && (command || inspector.image_scale != ImageScale::Fit) {
            let factor = (scroll * 0.004).exp();
            inspector.image_scale = ImageScale::Custom((scale * factor).clamp(0.05, 32.0));
        }
    }
    if response.dragged() && inspector.image_scale != ImageScale::Fit {
        inspector.pan += response.drag_delta();
    }
    if response.double_clicked() {
        inspector.pan = vec2(0.0, 0.0);
        inspector.image_scale = if inspector.image_scale == ImageScale::Fit { ImageScale::Actual } else { ImageScale::Fit };
    }

    let shown = real * scale;
    let pan = if inspector.image_scale == ImageScale::Fit { vec2(0.0, 0.0) } else { inspector.pan };
    let rect = Rect::from_center_size(area.center() + pan, shown);
    let painter = ui.painter_at(area);
    if inspector.checkerboard {
        checkerboard(ui, rect.intersect(area), &p);
    }
    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    painter.image(texture.id(), rect, uv, Color32::WHITE);
    let label = format!("{:.0}%", scale * 100.0);
    painter.text(area.right_bottom() - vec2(6.0, 4.0), Align2::RIGHT_BOTTOM, label, FontId::proportional(11.5), p.dim);
}

fn show_whitespace(line: &str) -> String {
    line.replace(' ', "·").replace('\t', "→   ")
}

fn text_view(ui: &mut Ui, lines: &[String], cut: bool, inspector: &Inspector, base_font: f32, ui_zoom: f32, p: &Palette) {
    // In points, kept apart from the font size but following the interface zoom.
    let size = (base_font + inspector.font_delta).clamp(8.0, 32.0) * 4.0 / 3.0 / ui.ctx().zoom_factor() * ui_zoom / 100.0;
    let font = FontId::monospace(size);
    let needle = inspector.filter.trim().to_lowercase();
    let shown: Vec<usize> = if needle.is_empty() {
        (0..lines.len()).collect()
    } else {
        lines.iter().enumerate().filter(|(_, line)| line.to_lowercase().contains(&needle)).map(|(at, _)| at).collect()
    };
    let digits = (lines.len().max(1).ilog10() + 1) as usize;
    let row_h = size * 1.35;
    let line_text = |at: usize| {
        let body = if inspector.whitespace { show_whitespace(&lines[at]) } else { lines[at].clone() };
        if inspector.line_numbers {
            format!("{:>digits$}  {body}", at + 1)
        } else {
            body
        }
    };
    Frame::NONE.show(ui, |ui| {
        if inspector.wrap {
            ScrollArea::vertical().id_salt("inspector-text").auto_shrink(false).show(ui, |ui| {
                for &at in shown.iter().take(5000) {
                    ui.add(egui::Label::new(RichText::new(line_text(at)).font(font.clone()).color(p.dim)).wrap_mode(TextWrapMode::Wrap));
                }
                if cut {
                    ui.label(RichText::new("Only the start of this file is shown.").size(11.5).color(p.faint));
                }
            });
        } else {
            let area = ScrollArea::both().id_salt("inspector-text").auto_shrink(false);
            area.show_rows(ui, row_h, shown.len(), |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for index in range {
                    let text = line_text(shown[index]);
                    let (rect, _) = ui.allocate_exact_size(vec2((text.chars().count() as f32 + 1.0) * size * 0.62, row_h), Sense::hover());
                    ui.painter().text(rect.left_center(), Align2::LEFT_CENTER, text, font.clone(), p.dim);
                }
            });
        }
    });
}

fn children_view(ui: &mut Ui, details: &Details, inspector: &Inspector, p: &Palette) {
    let needle = inspector.filter.trim().to_lowercase();
    let shown: Vec<&(String, bool, u64)> = details
        .children
        .iter()
        .filter(|(name, _, _)| needle.is_empty() || fsops::fuzzy_score(&needle, &name.to_lowercase()).is_some())
        .collect();
    let area = ScrollArea::vertical().id_salt("inspector-children").auto_shrink(false);
    area.show_rows(ui, 22.0, shown.len(), |ui, range| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for index in range {
            let (name, is_dir, size) = shown[index];
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
            let icon = Rect::from_center_size(pos2(rect.left() + 9.0, rect.center().y), vec2(13.0, 13.0));
            if *is_dir {
                draw_folder(ui.painter(), icon, p.folder);
            } else {
                draw_file(ui.painter(), icon, p.dim, Color32::from_gray(if p.dark { 112 } else { 200 }));
            }
            let galley = text_galley(ui, name, 12.5, p.text, rect.width() - 90.0);
            paint_centered_y(ui, rect, rect.left() + 22.0, galley);
            if !is_dir {
                let text = fsops::format_size(*size);
                ui.painter().text(rect.right_center() - vec2(8.0, 0.0), Align2::RIGHT_CENTER, text, FontId::proportional(11.5), p.faint);
            }
        }
    });
}
