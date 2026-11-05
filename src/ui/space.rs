//! The window that shows what's using the space below a folder, as a treemap you can click into.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Duration;

use eframe::egui::{self, ecolor::Hsva, vec2, Align2, Color32, FontId, RichText, Sense, Stroke, StrokeKind};

use super::gid;
use crate::app::{App, Request};
use crate::diskuse::{self, SpaceRun, Usage};
use crate::fsops;

/// The most items drawn as their own box; the rest share one.
const MOST_BOXES: usize = 80;
const TYPES_SHOWN: usize = 10;

pub struct SpaceState {
    dir: PathBuf,
    back: Vec<PathBuf>,
    run: Option<SpaceRun>,
    usage: Option<Result<Usage, String>>,
    panel: u64,
}

impl SpaceState {
    pub fn new(dir: PathBuf, panel: u64, ctx: &egui::Context) -> SpaceState {
        let run = Some(diskuse::spawn_measure(dir.clone(), ctx.clone()));
        SpaceState { dir, back: Vec::new(), run, usage: None, panel }
    }

    fn go(&mut self, dir: PathBuf, remember: bool, ctx: &egui::Context) {
        if remember {
            self.back.push(std::mem::replace(&mut self.dir, dir));
        } else {
            self.dir = dir;
        }
        self.usage = None;
        self.run = Some(diskuse::spawn_measure(self.dir.clone(), ctx.clone()));
    }
}

fn color_for(index: usize, is_dir: bool, dark: bool) -> Color32 {
    let hue = (index as f32 * 0.618_034).fract();
    let (saturation, value) = match (is_dir, dark) {
        (true, true) => (0.45, 0.55),
        (false, true) => (0.25, 0.42),
        (true, false) => (0.35, 0.85),
        (false, false) => (0.18, 0.78),
    };
    Hsva::new(hue, saturation, value, 1.0).into()
}

pub fn window(app: &mut App, ctx: &egui::Context) {
    let p = app.sh.palette;
    let sh = &mut app.sh;
    let Some(state) = sh.space.as_mut() else { return };
    if let Some(outcome) = state.run.as_ref().and_then(|run| run.rx.try_recv().ok()) {
        state.run = None;
        state.usage = Some(outcome);
    }
    let mut open = true;
    let mut go_to: Option<(PathBuf, bool)> = None;
    let mut show_in_panel = false;
    egui::Window::new("What's using space")
        .id(gid("space-window"))
        .open(&mut open)
        .default_size([760.0, 560.0])
        .min_width(560.0)
        .pivot(Align2::CENTER_CENTER)
        .default_pos(ctx.content_rect().center())
        .collapsible(false)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                if ui.add_enabled(!state.back.is_empty(), egui::Button::new("Back")).clicked() {
                    if let Some(previous) = state.back.last().cloned() {
                        go_to = Some((previous, false));
                    }
                }
                if let Some(parent) = state.dir.parent().filter(|_| state.back.is_empty()) {
                    if ui.button("Up").on_hover_text("The folder this is in").clicked() {
                        go_to = Some((parent.to_path_buf(), true));
                    }
                }
                ui.label(RichText::new(state.dir.display().to_string()).strong());
                if ui.small_button("Open here").on_hover_text("Shows this folder in the panel").clicked() {
                    show_in_panel = true;
                }
            });
            ui.separator();
            if let Some(run) = &state.run {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(format!(
                        "Adding up… {} files, {}",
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
            let usage = match &state.usage {
                Some(Ok(usage)) => usage,
                Some(Err(error)) => {
                    ui.label(RichText::new(error).color(p.danger));
                    return;
                }
                None => return,
            };
            let mut summary = format!("{} in {} items", fsops::format_size(usage.total), fsops::format_count(usage.parts.len() as u64));
            if usage.unreadable > 0 {
                summary.push_str(&format!(". {} folders couldn't be read, so it may be more", usage.unreadable));
            }
            ui.label(RichText::new(summary).color(p.dim));

            // The treemap: one box per item, biggest first, and one for the rest.
            let height = (ctx.content_rect().height() * 0.42).clamp(180.0, 380.0);
            let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
            let mut shown: Vec<(String, u64, Option<PathBuf>, bool)> =
                usage.parts.iter().take(MOST_BOXES).filter(|part| part.size > 0).map(|part| (part.name.clone(), part.size, part.is_dir.then(|| part.path.clone()), part.is_dir)).collect();
            let rest: u64 = usage.parts.iter().skip(MOST_BOXES).map(|part| part.size).sum();
            if rest > 0 {
                shown.push((format!("{} smaller items", usage.parts.len() - MOST_BOXES), rest, None, false));
            }
            let values: Vec<f32> = shown.iter().map(|(_, size, _, _)| *size as f32).collect();
            let boxes = diskuse::treemap(&values, area);
            let painter = ui.painter_at(area);
            for (index, ((name, size, folder, is_dir), rect)) in shown.iter().zip(&boxes).enumerate() {
                if !rect.is_positive() {
                    continue;
                }
                let inner = rect.shrink(1.0);
                let response = ui.interact(inner, ui.scope_id().with(("space-box", index)), if folder.is_some() { Sense::click() } else { Sense::hover() });
                let mut fill = color_for(index, *is_dir, p.dark);
                if response.hovered() {
                    fill = fill.gamma_multiply(1.25);
                }
                painter.rect(inner, 3.0, fill, Stroke::new(1.0, p.bar), StrokeKind::Inside);
                if inner.width() > 46.0 && inner.height() > 30.0 {
                    let text = painter.layout(format!("{name}\n{}", fsops::format_size(*size)), FontId::proportional(12.0), Color32::WHITE, inner.width() - 8.0);
                    if text.size().y <= inner.height() - 6.0 {
                        painter.galley(inner.min + vec2(5.0, 4.0), text, Color32::WHITE);
                    }
                }
                let share = *size as f64 / usage.total.max(1) as f64 * 100.0;
                let tip = format!("{name}\n{} ({share:.1}%){}", fsops::format_size(*size), if folder.is_some() { "\nClick to look inside" } else { "" });
                if response.on_hover_text(tip).clicked() {
                    if let Some(folder) = folder {
                        go_to = Some((folder.clone(), true));
                    }
                }
            }
            if shown.is_empty() {
                painter.text(area.center(), Align2::CENTER_CENTER, "This folder is empty.", FontId::proportional(13.0), p.dim);
            }

            ui.add_space(6.0);
            ui.label(RichText::new("By type").strong());
            let biggest = usage.types.first().map_or(1, |kind| kind.size.max(1));
            for kind in usage.types.iter().take(TYPES_SHOWN) {
                ui.horizontal(|ui| {
                    let name = if kind.extension.is_empty() { "No extension".to_owned() } else { format!(".{}", kind.extension) };
                    ui.add_sized([110.0, 16.0], egui::Label::new(RichText::new(name).size(12.0)));
                    let (bar, _) = ui.allocate_exact_size(vec2((ui.available_width() - 190.0).max(40.0), 10.0), Sense::hover());
                    ui.painter().rect_filled(bar, 2.0, p.hover);
                    let filled = egui::Rect::from_min_size(bar.min, vec2(bar.width() * kind.size as f32 / biggest as f32, bar.height()));
                    ui.painter().rect_filled(filled, 2.0, p.accent);
                    ui.label(RichText::new(format!("{}, {} {}", fsops::format_size(kind.size), fsops::format_count(kind.files), if kind.files == 1 { "file" } else { "files" })).size(12.0).color(p.dim));
                });
            }
        });
    if let Some((dir, remember)) = go_to {
        if !remember {
            state.back.pop();
        }
        state.go(dir, remember, ctx);
    }
    if show_in_panel {
        sh.active_panel = state.panel;
        sh.requests.push(Request::Navigate(state.dir.clone()));
    }
    if !open {
        sh.space = None;
    }
}
