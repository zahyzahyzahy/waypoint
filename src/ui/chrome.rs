//! The window's own buttons and edges, where Waypoint draws them in place of the system's title bar.

use eframe::egui::{self, pos2, vec2, Color32, CursorIcon, Rect, ResizeDirection, Sense, Stroke, Ui, ViewportCommand};

use super::gid;
use crate::theme::Palette;

/// How wide each of the three window buttons is, as Windows draws its own.
pub const BUTTON_W: f32 = 46.0;
/// The red Windows turns its close button under the pointer.
const CLOSE_RED: Color32 = Color32::from_rgb(0xC4, 0x2B, 0x1C);
/// How far in from an edge, and from a corner, a press resizes the window.
const EDGE: f32 = 5.0;
const CORNER: f32 = 10.0;

/// How much of a tab strip the window buttons take, where Waypoint draws them.
pub fn buttons_width() -> f32 {
    if crate::theme::own_title_bar() { 3.0 * BUTTON_W } else { 0.0 }
}

/// Whether a panel given `rect` reaches the window's top right corner, so its tabs carry the buttons.
/// Floating panels sit a little in from the edge, hence the slack.
pub fn at_top_right(ui: &Ui, rect: Rect) -> bool {
    const SLACK: f32 = 12.0;
    let window = ui.ctx().content_rect();
    rect.right() >= window.right() - SLACK && rect.top() <= window.top() + SLACK
}

fn maximized(ui: &Ui) -> bool {
    ui.input(|i| i.viewport().maximized.unwrap_or(false))
}

#[derive(Clone, Copy, PartialEq)]
enum Button {
    Minimize,
    Maximize,
    Close,
}

/// Minimise, maximise or restore, and close, at the right end of `strip`.
pub fn window_buttons(ui: &mut Ui, p: &Palette, strip: Rect) {
    let zoomed = maximized(ui);
    let buttons = [(Button::Minimize, "Minimise"), (Button::Maximize, if zoomed { "Restore" } else { "Maximise" }), (Button::Close, "Close")];
    for (at, (button, tip)) in buttons.into_iter().enumerate() {
        let left = strip.right() - BUTTON_W * (3 - at) as f32;
        let rect = Rect::from_min_size(pos2(left, strip.top()), vec2(BUTTON_W, strip.height()));
        let response = ui.interact(rect, gid(("window-button", at)), Sense::click()).on_hover_text(tip);
        let lit = ui.ctx().animate_bool(response.id.with("lit"), response.hovered());
        let closing = button == Button::Close;
        if lit > 0.0 {
            let fill = if closing { CLOSE_RED } else { p.hover };
            ui.painter().rect_filled(rect, 0.0, fill.gamma_multiply(lit));
        }
        let color = if closing && response.hovered() { Color32::WHITE } else if response.hovered() { p.text } else { p.dim };
        paint_glyph(ui, rect.center(), button, zoomed, color);
        if response.clicked() {
            ui.ctx().send_viewport_cmd(match button {
                Button::Minimize => ViewportCommand::Minimized(true),
                Button::Maximize => ViewportCommand::Maximized(!zoomed),
                Button::Close => ViewportCommand::Close,
            });
        }
    }
}

/// The marks on the buttons, ten points across and one thin line, as Windows draws them.
fn paint_glyph(ui: &Ui, center: egui::Pos2, button: Button, zoomed: bool, color: Color32) {
    let painter = ui.painter();
    let stroke = Stroke::new(1.0, color);
    // On whole pixels, so the thin lines stay sharp.
    let center = pos2(center.x.round() + 0.5, center.y.round() + 0.5);
    let half = 5.0;
    match button {
        Button::Minimize => {
            painter.hline(center.x - half..=center.x + half, center.y, stroke);
        }
        Button::Maximize if zoomed => {
            // Two squares, the back one showing above and to the right.
            let front = Rect::from_min_max(pos2(center.x - half, center.y - half + 2.0), pos2(center.x + half - 2.0, center.y + half));
            painter.rect_stroke(front, 0.0, stroke, egui::StrokeKind::Middle);
            let back = front.translate(vec2(2.0, -2.0));
            painter.line_segment([pos2(back.left(), front.top()), back.left_top()], stroke);
            painter.line_segment([back.left_top(), back.right_top()], stroke);
            painter.line_segment([back.right_top(), back.right_bottom()], stroke);
            painter.line_segment([back.right_bottom(), pos2(front.right(), back.bottom())], stroke);
        }
        Button::Maximize => {
            painter.rect_stroke(Rect::from_center_size(center, vec2(2.0 * half, 2.0 * half)), 0.0, stroke, egui::StrokeKind::Middle);
        }
        Button::Close => {
            painter.line_segment([center + vec2(-half, -half), center + vec2(half, half)], stroke);
            painter.line_segment([center + vec2(half, -half), center + vec2(-half, half)], stroke);
        }
    }
}

/// Which way a press at `pointer` resizes a window filling `window`, if it's on an edge or corner.
pub fn resize_direction(window: Rect, pointer: egui::Pos2) -> Option<ResizeDirection> {
    if !window.contains(pointer) {
        return None;
    }
    let near = |distance: f32, reach: f32| distance < reach;
    let (left, right) = (pointer.x - window.left(), window.right() - pointer.x);
    let (top, bottom) = (pointer.y - window.top(), window.bottom() - pointer.y);
    // A corner reaches further along each edge than the edge reaches in.
    let corner = |a: f32, b: f32| (near(a, EDGE) && near(b, CORNER)) || (near(a, CORNER) && near(b, EDGE));
    Some(if corner(top, left) {
        ResizeDirection::NorthWest
    } else if corner(top, right) {
        ResizeDirection::NorthEast
    } else if corner(bottom, left) {
        ResizeDirection::SouthWest
    } else if corner(bottom, right) {
        ResizeDirection::SouthEast
    } else if near(top, EDGE) {
        ResizeDirection::North
    } else if near(bottom, EDGE) {
        ResizeDirection::South
    } else if near(left, EDGE) {
        ResizeDirection::West
    } else if near(right, EDGE) {
        ResizeDirection::East
    } else {
        return None;
    })
}

/// Lets the window's edges and corners resize it, as the frame the system would have drawn does.
/// A maximised or full-screen window has no edges to pull. Call before anything else is drawn, so
/// nothing under an edge also takes the press.
pub fn resize_bands(ui: &Ui) {
    let fixed = ui.input(|i| i.viewport().maximized.unwrap_or(false) || i.viewport().fullscreen.unwrap_or(false));
    if fixed {
        return;
    }
    let window = ui.ctx().content_rect();
    let Some(pointer) = ui.input(|i| i.pointer.hover_pos()) else { return };
    let Some(direction) = resize_direction(window, pointer) else { return };
    // Don't take over while something is already being dragged across the edge.
    if ui.input(|i| i.pointer.any_down() && !i.pointer.any_pressed()) {
        return;
    }
    ui.ctx().set_cursor_icon(match direction {
        ResizeDirection::North | ResizeDirection::South => CursorIcon::ResizeVertical,
        ResizeDirection::East | ResizeDirection::West => CursorIcon::ResizeHorizontal,
        ResizeDirection::NorthWest | ResizeDirection::SouthEast => CursorIcon::ResizeNwSe,
        ResizeDirection::NorthEast | ResizeDirection::SouthWest => CursorIcon::ResizeNeSw,
    });
    if ui.input(|i| i.pointer.primary_pressed()) {
        ui.ctx().send_viewport_cmd(ViewportCommand::BeginResize(direction));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edges_and_corners_resize_and_the_middle_does_not() {
        let window = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0));
        let at = |x: f32, y: f32| resize_direction(window, pos2(x, y));
        assert!(matches!(at(2.0, 300.0), Some(ResizeDirection::West)));
        assert!(matches!(at(798.0, 300.0), Some(ResizeDirection::East)));
        assert!(matches!(at(400.0, 1.0), Some(ResizeDirection::North)));
        assert!(matches!(at(400.0, 598.0), Some(ResizeDirection::South)));
        assert!(matches!(at(2.0, 8.0), Some(ResizeDirection::NorthWest)));
        assert!(matches!(at(792.0, 2.0), Some(ResizeDirection::NorthEast)));
        assert!(matches!(at(3.0, 597.0), Some(ResizeDirection::SouthWest)));
        assert!(matches!(at(797.0, 592.0), Some(ResizeDirection::SouthEast)));
        assert!(at(400.0, 300.0).is_none());
        assert!(at(400.0, 8.0).is_none(), "just inside the top edge is the tab strip's");
        assert!(at(-5.0, 300.0).is_none());
    }
}
