//! The Settings window: pages down the side, and a search that looks through all of them.

use std::sync::mpsc::{self, Receiver};

use eframe::egui::{self, vec2, Align, Button, Color32, ComboBox, Key, Layout, Modifiers, RichText, ScrollArea, Sense, Slider, Stroke, TextEdit, Ui, Window};

use super::gid;
use crate::app::{Action, App, Modal, Request};
use crate::commands::COMMANDS;
use crate::fsops;
use crate::network;
use crate::resize::ResizeFit;
use crate::settings::{CharacterKeys, LoadThumbnails, MenuChoices, TREE_GAP_RANGE, InspectorSide, NewTabPlace, Settings, Startup, StoreRecents, FONT_SIZE_RANGE, SIDEBAR_SECTIONS, SPACING_RANGE, THUMBNAIL_LIMIT_RANGE, UI_ZOOM_RANGE};
use crate::theme::{self, ACCENTS, CUSTOM_COLORS, SCHEMES};
use crate::thumbjobs::ThumbJob;
use crate::thumbstore::{self, Usage};
use crate::view::ViewMode;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Appearance,
    Colours,
    Sidebar,
    Files,
    Pictures,
    Copying,
    Menu,
    Mouse,
    Panels,
    Shortcuts,
    Index,
    Network,
    GitHub,
    Data,
}

const PAGES: &[(Page, &str)] = &[
    (Page::Appearance, "Appearance"),
    (Page::Colours, "Colours"),
    (Page::Sidebar, "Sidebar"),
    (Page::Files, "Files and folders"),
    (Page::Pictures, "Resizing pictures"),
    (Page::Copying, "Copying and moving"),
    (Page::Menu, "Right-click menu"),
    (Page::Mouse, "Mouse and keyboard"),
    (Page::Panels, "Panels and startup"),
    (Page::Shortcuts, "Keyboard shortcuts"),
    (Page::Index, "Search index"),
    (Page::Network, "Shared folders"),
    (Page::GitHub, "GitHub"),
    (Page::Data, "Data"),
];

pub struct SettingsState {
    pub query: String,
    pub page: Page,
    fonts: Vec<theme::FontChoice>,
    fonts_rx: Option<Receiver<Vec<theme::FontChoice>>>,
    font_filter: String,
    confirm_reset: bool,
    github_token: String,
    github_status: Option<&'static str>,
    github_rx: Option<Receiver<&'static str>>,
    /// What's typed for the index's exclusions, applied with a button so typing doesn't rebuild it.
    index_folders: Option<String>,
    index_extensions: Option<String>,
    /// The thumbnail limit while it's being dragged or typed, which isn't applied until then.
    limit_typed: Option<u32>,
}

impl SettingsState {
    pub fn new(ctx: &egui::Context) -> SettingsState {
        // Listing fonts means reading folders, so it stays off the drawing thread.
        let (tx, rx) = mpsc::channel();
        let wake = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(theme::list_fonts());
            wake.request_repaint();
        });
        SettingsState {
            query: String::new(),
            page: Page::Appearance,
            fonts: Vec::new(),
            fonts_rx: Some(rx),
            font_filter: String::new(),
            confirm_reset: false,
            github_token: String::new(),
            github_status: None,
            github_rx: Some(check_github(ctx)),
            index_folders: None,
            index_extensions: None,
            limit_typed: None,
        }
    }
}

/// What the settings changed, carried out once drawing has finished.
#[derive(Default)]
struct Effects {
    restyle: bool,
    relist: bool,
    fonts: bool,
}

fn visible(query: &str, label: &str) -> bool {
    query.is_empty() || fsops::fuzzy_score(query, &label.to_lowercase()).is_some()
}

fn heading(ui: &mut Ui, text: &str, color: Color32) {
    ui.add_space(10.0);
    ui.label(RichText::new(text).size(12.0).strong().color(color));
    ui.add_space(2.0);
}

/// One setting: its name and explanation on the left, its control on the right.
fn row(ui: &mut Ui, query: &str, label: &str, tip: &str, dim: Color32, control: impl FnOnce(&mut Ui) -> bool) -> bool {
    if !visible(query, label) {
        return false;
    }
    let mut changed = false;
    let width = ui.available_width();
    ui.horizontal(|ui| {
        ui.set_min_height(30.0);
        ui.vertical(|ui| {
            ui.set_max_width(width * 0.55);
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(label);
            if !tip.is_empty() {
                ui.label(RichText::new(tip).size(11.5).color(dim));
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            changed = control(ui);
        });
    });
    ui.add_space(3.0);
    changed
}

/// An on and off switch, the kind a Mac uses in its own settings.
fn switch(ui: &mut Ui, on: &mut bool, accent: Color32, off: Color32) -> bool {
    let size = vec2(34.0, 19.0);
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let how_far = ui.ctx().animate_bool_responsive(response.id, *on);
    let radius = rect.height() / 2.0;
    let track = if *on { accent } else { off };
    ui.painter().rect_filled(rect, radius, track);
    let x = egui::lerp(rect.left() + radius..=rect.right() - radius, how_far);
    ui.painter().circle_filled(egui::pos2(x, rect.center().y), radius - 2.0, Color32::WHITE);
    response.changed()
}

/// Changing the interface's size while dragging would move the slider out from under the pointer,
/// so the new size waits until the slider is let go.
fn sized_slider(ui: &mut Ui, slider: Slider) -> bool {
    let response = ui.add(slider);
    (response.changed() && !response.dragged()) || response.drag_stopped()
}

struct Cx<'a> {
    query: &'a str,
    dim: Color32,
    accent: Color32,
    off: Color32,
}

impl Cx<'_> {
    fn toggle(&self, ui: &mut Ui, label: &str, tip: &str, value: &mut bool) -> bool {
        let (accent, off) = (self.accent, self.off);
        row(ui, self.query, label, tip, self.dim, |ui| switch(ui, value, accent, off))
    }

    fn choice<T: PartialEq + Copy>(&self, ui: &mut Ui, label: &str, tip: &str, value: &mut T, options: &[(T, &str)]) -> bool {
        row(ui, self.query, label, tip, self.dim, |ui| {
            let mut changed = false;
            let shown = options.iter().find(|(option, _)| option == value).map_or("", |(_, name)| *name);
            ComboBox::from_id_salt(label).selected_text(shown).width(190.0).show_ui(ui, |ui| {
                for (option, name) in options {
                    changed |= ui.selectable_value(value, *option, *name).changed();
                }
            });
            changed
        })
    }

    fn scheme(&self, ui: &mut Ui, label: &str, tip: &str, value: &mut String) -> bool {
        row(ui, self.query, label, tip, self.dim, |ui| {
            let mut changed = false;
            ComboBox::from_id_salt(label).selected_text(value.as_str()).width(190.0).show_ui(ui, |ui| {
                for name in SCHEMES {
                    if ui.selectable_label(value == name, *name).clicked() {
                        (*name).clone_into(value);
                        changed = true;
                    }
                }
            });
            changed
        })
    }

    fn font(&self, ui: &mut Ui, label: &str, tip: &str, value: &mut String, fonts: &[theme::FontChoice], filter: &mut String) -> bool {
        row(ui, self.query, label, tip, self.dim, |ui| {
            let mut changed = false;
            let shown = fonts.iter().find(|font| font.path == *value).map_or(if value.is_empty() { "System font" } else { "Chosen font" }, |font| font.name.as_str());
            ComboBox::from_id_salt(label).selected_text(shown).width(190.0).height(320.0).show_ui(ui, |ui| {
                ui.add(TextEdit::singleline(filter).hint_text("Filter fonts…").desired_width(170.0));
                if ui.selectable_label(value.is_empty(), "System font").clicked() {
                    value.clear();
                    changed = true;
                }
                let needle = filter.trim().to_lowercase();
                for font in fonts.iter().filter(|font| fsops::fuzzy_score(&needle, &font.name.to_lowercase()).is_some()) {
                    if ui.selectable_label(*value == font.path, font.name.as_str()).clicked() {
                        value.clone_from(&font.path);
                        changed = true;
                    }
                }
            });
            changed
        })
    }
}

fn appearance_page(app: &mut App, ui: &mut Ui, cx: &Cx, state: &mut SettingsState, fx: &mut Effects) {
    let view = app.pane().view_settings.clone();
    let s = &mut app.sh.settings;
    heading(ui, "Style", cx.accent);
    fx.restyle |= style_picker(ui, cx, s);
    fx.restyle |= icon_pack_picker(ui, cx, s);
    use crate::settings::Motion;
    let mut motion = s.motion_level();
    let choices = [(Motion::Off, "Off"), (Motion::Reduced, "Reduced: fades only"), (Motion::Fast, "Fast"), (Motion::Lively, "Lively, a little springy")];
    if cx.choice(ui, "Motion", "How things move as they open, change and settle. Reduced keeps the quick fades and stops everything sliding, growing and shrinking.", &mut motion, &choices) {
        s.set_motion(motion);
        fx.restyle = true;
    }

    heading(ui, "Drawing", cx.accent);
    ui.label(format!("Drawing: {}", crate::render::in_use()))
        .on_hover_text("What draws the window: the system's modern graphics where they start, and OpenGL where they don't.");

    heading(ui, "Theme", cx.accent);
    fx.restyle |= cx.toggle(ui, "Follow the system's light or dark", "Changes scheme when the system does.", &mut s.follow_system_theme);
    fx.restyle |= cx.scheme(ui, "Colour scheme", "Used when not following the system.", &mut s.scheme);
    fx.restyle |= cx.scheme(ui, "Scheme when the system is light", "", &mut s.light_scheme);
    fx.restyle |= cx.scheme(ui, "Scheme when the system is dark", "", &mut s.dark_scheme);
    let picked = row(ui, cx.query, "Accent colour", "Colours selections and highlights.", cx.dim, |ui| {
        let mut changed = false;
        ui.spacing_mut().item_spacing.x = 5.0;
        for (name, hex) in ACCENTS.iter().rev() {
            let color = theme::rgb(*hex);
            let (rect, response) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::click());
            ui.painter().circle_filled(rect.center(), 8.0, color);
            if s.custom_colors.get("Accent") == Some(&[color.r(), color.g(), color.b()]) {
                ui.painter().circle_stroke(rect.center(), 9.0, Stroke::new(1.5, cx.dim));
            }
            if response.on_hover_text(*name).clicked() {
                let selection = color.gamma_multiply(0.85);
                s.custom_colors.insert("Accent".to_owned(), [color.r(), color.g(), color.b()]);
                s.custom_colors.insert("Selection".to_owned(), [selection.r(), selection.g(), selection.b()]);
                changed = true;
            }
        }
        changed
    });
    fx.restyle |= picked;

    heading(ui, "Zoom and size", cx.accent);
    ui.label(RichText::new("Click any number beside a slider to type a value.").size(11.5).color(cx.dim));
    fx.restyle |= row(ui, cx.query, "Interface zoom", "Makes everything in the window bigger or smaller.", cx.dim, |ui| {
        sized_slider(ui, Slider::new(&mut s.ui_zoom, UI_ZOOM_RANGE).step_by(5.0).suffix("%"))
    });
    fx.restyle |= row(ui, cx.query, "Font size", "In points.", cx.dim, |ui| sized_slider(ui, Slider::new(&mut s.font_size, FONT_SIZE_RANGE).step_by(1.0)));
    row(ui, cx.query, "Space between rows", "", cx.dim, |ui| ui.add(Slider::new(&mut s.spacing, SPACING_RANGE).step_by(1.0)).changed());
    let mut zoom = view.content_zoom;
    let mut zoom_changed = false;
    row(ui, cx.query, "Zoom in this folder", "From details at 0% to extra large icons at 100%.", cx.dim, |ui| {
        zoom_changed = ui.add(Slider::new(&mut zoom, 0.0..=1.0).custom_formatter(|value, _| format!("{:.0}%", value * 100.0)).custom_parser(parse_percent)).changed();
        zoom_changed
    });
    if zoom_changed {
        app.sh.requests.push(Request::ContentZoom(zoom));
    }
    let s = &mut app.sh.settings;

    heading(ui, "Fonts", cx.accent);
    fx.fonts |= cx.font(ui, "Interface font", "", &mut s.ui_font, &state.fonts, &mut state.font_filter);
    fx.fonts |= cx.font(ui, "Text preview font", "Used for text in the inspector.", &mut s.mono_font, &state.fonts, &mut state.font_filter);
    row(ui, cx.query, "Text preview size", "In points.", cx.dim, |ui| ui.add(Slider::new(&mut s.inspector_font, FONT_SIZE_RANGE).step_by(1.0)).changed());

    heading(ui, "Details", cx.accent);
    fx.restyle |= cx.toggle(ui, "Round corners", "Rounds buttons, pop-ups and selections.", &mut s.round_corners);
    fx.restyle |= cx.toggle(ui, "Tooltips", "Explains buttons when you point at them.", &mut s.tooltips);
    cx.toggle(ui, "Check for updates", "Asks GitHub when Waypoint starts whether a newer version is out, and offers it in the status bar. Nothing is downloaded until you click, and nothing about you or your files is sent.", &mut s.check_updates);
    cx.toggle(ui, "Alternating row colours", "Shades every other row.", &mut s.alternating_rows);
    row(ui, cx.query, "Inactive panel opacity", "How clearly panels you aren't using show.", cx.dim, |ui| ui.add(Slider::new(&mut s.inactive_opacity, 0.0..=100.0).step_by(1.0).suffix("%")).changed());
}

/// The styles and the classic look, each shown as a small picture of the window.
fn style_picker(ui: &mut Ui, cx: &Cx, s: &mut Settings) -> bool {
    if !visible(cx.query, "Style look mist dusk sage glass ledger classic") {
        return false;
    }
    let mut changed = false;
    let in_use = theme::style_in_use(s).map(|style| style.name);
    let dark_now = theme::scheme_named(&s.scheme).dark;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
        for style in theme::STYLES {
            let p = theme::scheme_named(if dark_now { style.dark } else { style.light });
            let (rect, response) = ui.allocate_exact_size(vec2(118.0, 96.0), Sense::click());
            let chosen = in_use == Some(style.name);
            let lit = ui.ctx().animate_bool(response.id.with("lit"), response.hovered() || chosen);
            let rect = rect.translate(vec2(0.0, -2.0 * lit));
            let picture = egui::Rect::from_min_size(rect.min, vec2(rect.width(), 70.0));
            // A tiny window: the sidebar, the list and a selected row.
            ui.painter().rect_filled(picture, 9.0, p.side);
            let card = egui::Rect::from_min_max(picture.min + vec2(30.0, 0.0), picture.max);
            ui.painter().rect_filled(card, egui::CornerRadius { nw: 0, sw: 0, ne: 9, se: 9 }, p.list);
            for (i, width) in [0.5f32, 0.75, 0.6].iter().enumerate() {
                let y = card.top() + 9.0 + i as f32 * 12.0;
                let line = egui::Rect::from_min_size(egui::pos2(card.left() + 8.0, y), vec2((card.width() - 16.0) * width, 6.0));
                ui.painter().rect_filled(line, 3.0, if i == 1 { p.selected } else { p.border });
            }
            for i in 0..4 {
                let dot = egui::pos2(picture.left() + 17.0, picture.top() + 16.0 + i as f32 * 12.0);
                ui.painter().circle_filled(dot, 3.0, if i == 0 { p.folder } else { p.dim.gamma_multiply(0.6) });
            }
            let ring = if chosen { Stroke::new(2.0, cx.accent) } else { Stroke::new(1.0, cx.off) };
            ui.painter().rect_stroke(picture, 9.0, ring, egui::StrokeKind::Outside);
            ui.painter().text(egui::pos2(rect.left() + 2.0, picture.bottom() + 8.0), egui::Align2::LEFT_TOP, style.name, egui::FontId::proportional(13.0), if chosen { cx.accent } else { ui.visuals().text_color() });
            if response.on_hover_text(style.about).clicked() && !chosen {
                style.choose(s);
                s.follow_system_theme = true;
                changed = true;
            }
        }
    });
    ui.add_space(4.0);
    changed
}

/// Icon packs, each with a few of its icons to compare.
fn icon_pack_picker(ui: &mut Ui, cx: &Cx, s: &mut Settings) -> bool {
    row(ui, cx.query, "Icons", "Open-source icon sets: Lucide, Phosphor, Tabler, Remix and MingCute.", cx.dim, |ui| {
        let mut changed = false;
        ComboBox::from_id_salt("icon-pack").selected_text(s.icon_pack.as_str()).width(190.0).height(360.0).show_ui(ui, |ui| {
            for (name, _) in theme::ICON_PACKS {
                let selected = s.icon_pack == *name;
                let response = ui.selectable_label(selected, *name);
                // Shows the pack's own icons beside its name, drawn from that pack.
                let before = s.icon_pack.clone();
                theme::set_icon_pack(name);
                let color = ui.visuals().text_color();
                for (i, icon) in [theme::Icon::Home, theme::Icon::Search, theme::Icon::Usb, theme::Icon::Trash, theme::Icon::Gear].into_iter().enumerate() {
                    let spot = egui::Rect::from_center_size(egui::pos2(response.rect.right() - 82.0 + i as f32 * 17.0, response.rect.center().y), vec2(13.0, 13.0));
                    theme::draw_icon(ui.painter(), spot, icon, color);
                }
                theme::set_icon_pack(&before);
                if response.clicked() && !selected {
                    (*name).clone_into(&mut s.icon_pack);
                    theme::set_icon_pack(name);
                    changed = true;
                }
            }
        });
        changed
    })
}

fn colours_page(app: &mut App, ui: &mut Ui, cx: &Cx, fx: &mut Effects) {
    heading(ui, "Colours", cx.accent);
    let mut current = app.sh.palette;
    for name in CUSTOM_COLORS {
        let color = theme::color_of(&mut current, name).unwrap_or(Color32::WHITE);
        fx.restyle |= row(ui, cx.query, name, "", cx.dim, |ui| {
            let mut color = color;
            let changed = ui.color_edit_button_srgba(&mut color).changed();
            if changed {
                app.sh.settings.custom_colors.insert((*name).to_owned(), [color.r(), color.g(), color.b()]);
            }
            changed
        });
    }
    if visible(cx.query, "Back to the scheme's own colours") {
        ui.add_space(6.0);
        if ui.button("Back to the scheme's own colours").clicked() {
            app.sh.settings.custom_colors.clear();
            fx.restyle = true;
        }
    }
}

fn pictures_page(app: &mut App, ui: &mut Ui, cx: &Cx) {
    let s = &mut app.sh.settings;
    heading(ui, "Resizing pictures", cx.accent);
    ui.label(RichText::new("Right-click pictures and choose Resize pictures. This makes copies, and never changes the originals.").size(11.5).color(cx.dim));
    cx.choice(ui, "How pictures fit the size", "", &mut s.resize_fit, &[(ResizeFit::Fit, "Keep the whole picture"), (ResizeFit::Fill, "Fill it, cutting off the edges"), (ResizeFit::Stretch, "Stretch to the exact size")]);
    cx.toggle(ui, "Only make pictures smaller", "Leaves pictures alone that are already smaller.", &mut s.resize_shrink_only);
    row(ui, cx.query, "JPEG quality", "Higher looks better and makes bigger files.", cx.dim, |ui| ui.add(Slider::new(&mut s.resize_jpeg_quality, 10..=100).suffix("%")).changed());

    heading(ui, "Sizes in the menu", cx.accent);
    if !visible(cx.query, "Sizes in the menu presets width height") {
        return;
    }
    let mut remove = None;
    for (index, preset) in s.resize_presets.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            ui.push_id(index, |ui| {
                ui.add(TextEdit::singleline(&mut preset.name).desired_width(130.0).hint_text("Name"));
                ui.add(egui::DragValue::new(&mut preset.width).range(1..=crate::resize::LARGEST_SIDE));
                ui.label("×");
                ui.add(egui::DragValue::new(&mut preset.height).range(1..=crate::resize::LARGEST_SIDE));
                if ui.small_button("Remove").clicked() {
                    remove = Some(index);
                }
            });
        });
    }
    if let Some(index) = remove {
        s.resize_presets.remove(index);
    }
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        if ui.button("Add a size").clicked() {
            s.resize_presets.push(crate::resize::ResizePreset { name: "New size".to_owned(), width: 1280, height: 720 });
        }
        if ui.button("Restore the standard sizes").clicked() {
            s.resize_presets = crate::resize::standard_presets();
        }
    });
}

fn copying_page(app: &mut App, ui: &mut Ui, cx: &Cx) {
    let s = &mut app.sh.settings;
    heading(ui, "Copying and moving", cx.accent);
    ui.label(RichText::new("Copies never replace anything unless you choose so below, and a file only takes its name once it's whole. Everything copied, moved or deleted is listed in Transfers.").size(11.5).color(cx.dim));
    cx.choice(ui, "When the name is taken where it's going", "Replacing only ever replaces an older file, and the older one goes to the trash. Folders are never merged: they're kept both.", &mut s.on_conflict, &[(crate::fsops::Conflict::KeepBoth, crate::fsops::Conflict::KeepBoth.label()), (crate::fsops::Conflict::Skip, crate::fsops::Conflict::Skip.label()), (crate::fsops::Conflict::ReplaceOlder, crate::fsops::Conflict::ReplaceOlder.label())]);
    cx.toggle(ui, "Check each copy against its original", "Reads every copied file back and compares it byte for byte before it counts as copied. Slower, but a copy that doesn't match is never kept.", &mut s.verify_copies);
    row(ui, cx.query, "Speed limit", "Megabytes a second copies on this computer may use, so other work stays quick. 0 is as fast as possible.", cx.dim, |ui| ui.add(egui::DragValue::new(&mut s.copy_speed_limit).range(0.0..=10_000.0).speed(1.0).suffix(" MB/s")).changed());
    cx.toggle(ui, "Show Transfers for long jobs", "Opens the Transfers window by itself when a job has been running a couple of seconds. Quick ones never show it.", &mut s.show_long_transfers);
}

/// One kind of menu: everything it's known to hold, each with a switch.
fn menu_section(ui: &mut Ui, cx: &Cx, title: &str, choices: &mut MenuChoices, seeds: &[(&str, &str)]) {
    heading(ui, title, cx.accent);
    let mut items: Vec<(String, String)> = seeds.iter().map(|(id, label)| ((*id).to_owned(), (*label).to_owned())).collect();
    for (id, label) in &choices.known {
        if let Some(seen) = items.iter_mut().find(|(known, _)| known == id) {
            seen.1.clone_from(label);
        } else {
            items.push((id.clone(), label.clone()));
        }
    }
    // Hidden from inside a submenu, so not among the top level commands seen.
    for id in &choices.hidden {
        if !items.iter().any(|(known, _)| known == id) {
            items.push((id.clone(), id.clone()));
        }
    }
    for (id, label) in items {
        let mut on = !choices.is_hidden(&id);
        if cx.toggle(ui, &label, "", &mut on) {
            choices.set_hidden(&id, !on);
        }
    }
    if !choices.hidden.is_empty() && ui.button("Show everything").clicked() {
        choices.hidden.clear();
    }
}

fn menu_page(app: &mut App, ui: &mut Ui, cx: &Cx) {
    let s = &mut app.sh.settings;
    ui.add_space(10.0);
    ui.label(RichText::new("Choose what each right-click menu shows. Commands other programs add appear here once you've seen them in a menu. You can also hide one from the menu itself, with the eye beside it.").size(11.5).color(cx.dim));
    let mut file_items: Vec<(&str, &str)> = super::context_menu::FILE_ITEMS.to_vec();
    if cfg!(target_os = "macos") {
        file_items.extend_from_slice(super::context_menu::MAC_FILE_ITEMS);
    }
    menu_section(ui, cx, "On files and folders", &mut s.menu_files, &file_items);
    menu_section(ui, cx, "Inside a folder", &mut s.menu_folders, super::context_menu::FOLDER_ITEMS);
}

fn sidebar_page(app: &mut App, ui: &mut Ui, cx: &Cx) {
    heading(ui, "Sidebar", cx.accent);
    cx.toggle(ui, "Show the sidebar", "", &mut app.sh.show_sidebar);
    for section in SIDEBAR_SECTIONS {
        let hidden = app.sh.settings.hidden_sections.iter().any(|name| name == section);
        let mut on = !hidden;
        if cx.toggle(ui, &format!("Show {section}"), "", &mut on) {
            if on {
                app.sh.settings.hidden_sections.retain(|name| name != section);
            } else {
                app.sh.settings.hidden_sections.push((*section).to_owned());
            }
        }
    }
}

/// A whole number with a comma every three digits.
fn grouped(number: u64) -> String {
    let digits = number.to_string();
    let mut text = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

fn megabytes(bytes: u64) -> String {
    let size = bytes as f64 / f64::from(1 << 20);
    if size < 10.0 {
        format!("{:.1} MB", size.max(0.1))
    } else {
        format!("{} MB", grouped(size.round() as u64))
    }
}

fn thumbnails(count: u64) -> String {
    format!("{} {}", grouped(count), if count == 1 { "thumbnail" } else { "thumbnails" })
}

/// How much is kept, as Settings shows it.
pub(crate) fn usage_text(usage: &Usage) -> String {
    if usage.count == 0 {
        return "Nothing kept yet".to_owned();
    }
    format!("{} in {}", megabytes(usage.bytes), thumbnails(usage.count))
}

/// What Trim now or Remove all did.
pub(crate) fn freed_text(usage: &Usage) -> String {
    if usage.count == 0 {
        return "Nothing to remove".to_owned();
    }
    format!("Removed {}, {}", thumbnails(usage.count), megabytes(usage.bytes))
}

/// The number box for the limit. `value` only changes once it's let go or typing is done, as
/// dragging through a low number would delete thumbnails.
fn limit_control(ui: &mut Ui, typed: &mut Option<u32>, value: &mut u32) -> egui::Response {
    let mut shown = typed.unwrap_or(*value);
    let response = ui.add(egui::DragValue::new(&mut shown).range(THUMBNAIL_LIMIT_RANGE).speed(10.0).suffix(" MB"));
    if response.dragged() || response.has_focus() {
        *typed = Some(shown);
    } else {
        *value = shown;
        *typed = None;
    }
    response
}

/// Whether thumbnails are kept between runs, where, how much room they take and ways to free it.
fn kept_thumbnails(app: &mut App, ui: &mut Ui, cx: &Cx, state: &mut SettingsState) {
    cx.toggle(ui, "Keep thumbnails between runs", "Thumbnails of pictures you've seen are kept on this computer, so folders open with their pictures at once.", &mut app.sh.settings.keep_thumbnails);
    if !visible(cx.query, "Kept in thumbnails size now limit trim remove all") {
        return;
    }
    ui.add_enabled_ui(app.sh.settings.keep_thumbnails, |ui| {
        if let Some(folder) = thumbstore::folder() {
            ui.horizontal_wrapped(|ui| {
                ui.label("Kept in:");
                ui.add(egui::Label::new(folder.display().to_string()).selectable(true).wrap());
            });
            let show = if cfg!(target_os = "macos") {
                "Show in Finder"
            } else if cfg!(windows) {
                "Show in Explorer"
            } else {
                "Show in Files"
            };
            if ui.button(show).clicked() {
                // The folder is only made once there's something to keep.
                let there = folder.ancestors().find(|place| place.is_dir()).unwrap_or(&folder);
                if let Err(error) = crate::actions::reveal(there) {
                    app.sh.say(format!("Couldn't show it: {error}"), true);
                }
            }
        }
        let size = match &app.sh.thumbnails {
            // Still being counted, on another thread.
            Some(store) if !store.loaded() => {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
                "Counting…".to_owned()
            }
            Some(store) => usage_text(&store.usage()),
            None => usage_text(&Usage::default()),
        };
        ui.label(format!("Size now: {size}"));
        ui.horizontal(|ui| {
            ui.label("Limit:");
            limit_control(ui, &mut state.limit_typed, &mut app.sh.settings.thumbnail_limit_mb);
        });
        ui.horizontal(|ui| {
            let busy = app.sh.thumbnail_jobs.busy();
            let trim = ui.add_enabled(!busy, Button::new("Trim now")).on_hover_text("Removes thumbnails of pictures that have changed or been deleted. Pictures on a drive that isn't connected, or whose whole folder is gone, are left; the limit removes those in time.");
            if trim.clicked() {
                app.sh.start_thumbnail_job(ThumbJob::Trim, ui.ctx());
            }
            if ui.add_enabled(!busy, Button::new("Remove all")).clicked() {
                app.sh.start_thumbnail_job(ThumbJob::RemoveAll, ui.ctx());
            }
            if busy {
                ui.spinner();
            }
        });
    });
    ui.add_space(6.0);
}

fn files_page(app: &mut App, ui: &mut Ui, cx: &Cx, state: &mut SettingsState, fx: &mut Effects) {
    let s = &mut app.sh.settings;
    heading(ui, "Showing files", cx.accent);
    cx.toggle(ui, "Show file extensions", "Shows .txt, .png and so on.", &mut s.show_extension);
    fx.relist |= cx.toggle(ui, "Show hidden files", "Files marked hidden, and dot files.", &mut s.show_hidden);
    fx.relist |= cx.toggle(ui, "Show system files", "Files the system marks as its own.", &mut s.show_system);
    let mut thumbnails = s.load_thumbnails();
    if cx.choice(ui, "Thumbnails", "Small previews of pictures. On network drives they're slower, because each picture has to be fetched.", &mut thumbnails, &[(LoadThumbnails::Never, "Never"), (LoadThumbnails::LocalDisk, "Local disks only"), (LoadThumbnails::Always, "Always")]) {
        s.set_load_thumbnails(thumbnails);
    }
    kept_thumbnails(app, ui, cx, state);
    let s = &mut app.sh.settings;
    cx.toggle(ui, "Play animated pictures", "GIFs and animated WebPs move in the inspector, and under the pointer in icon views.", &mut s.play_animations);
    if cfg!(target_os = "macos") {
        cx.toggle(ui, "System icons", "The Mac's own icons for apps and files.", &mut s.system_icons);
    }
    cx.toggle(ui, "Compact paths", "Starts paths at your home folder.", &mut s.compact_paths);
    cx.toggle(ui, "Path trail", "Keeps subfolders you visited in the path bar.", &mut s.breadcrumb_trail);
    row(ui, cx.query, "Tree arrow spacing", "Space between a tree's arrows and the checkboxes.", cx.dim, |ui| ui.add(Slider::new(&mut s.tree_gap, TREE_GAP_RANGE).step_by(1.0)).changed());

    heading(ui, "Folder sizes", cx.accent);
    fx.relist |= cx.toggle(ui, "Calculate folder sizes", "Adds up each folder in the background.", &mut s.folder_sizes);
    fx.relist |= cx.toggle(ui, "On hard disks", "Slower on spinning disks.", &mut s.folder_sizes_hard_disk);
    fx.relist |= cx.toggle(ui, "On network drives", "Slower over a network.", &mut s.folder_sizes_network);

    heading(ui, "Recent items", cx.accent);
    cx.choice(ui, "Remember recent paths", "", &mut s.store_recents, &[(StoreRecents::Always, "Always"), (StoreRecents::ThisRun, "Until I close the app"), (StoreRecents::Off, "Never")]);
    cx.toggle(ui, "Mark recently used items", "A dot beside things you used lately.", &mut s.highlight_recents);
    fx.relist |= cx.toggle(ui, "Sort recently used items to the top", "", &mut s.sort_recents);
}

fn mouse_page(app: &mut App, ui: &mut Ui, cx: &Cx) {
    let s = &mut app.sh.settings;
    heading(ui, "Mouse", cx.accent);
    cx.toggle(ui, "Selection boxes", "A tick box on each item for selecting several.", &mut s.selection_boxes);
    cx.toggle(ui, "Open with a single click", "One click opens instead of two.", &mut s.single_click);
    cx.toggle(ui, "Single click for folders only", "Files still take two clicks.", &mut s.single_click_folders_only);
    cx.toggle(ui, "Select by pointing", "Items are selected as the pointer passes over them.", &mut s.hover_select);
    cx.toggle(ui, "Underline on pointing", "Underlines the name under the pointer.", &mut s.underline_hover);
    cx.toggle(ui, "Double-click empty space to go up", "Goes to the parent folder.", &mut s.double_click_parent);
    cx.toggle(ui, "Scroll past the last item", "Leaves room at the end of a list.", &mut s.scroll_past_end);
    cx.toggle(ui, "Reverse scroll direction", "", &mut s.reverse_scroll);

    heading(ui, "Keyboard", cx.accent);
    cx.choice(ui, "When typing letters", "", &mut s.character_keys, &[(CharacterKeys::Filter, "Filter the folder"), (CharacterKeys::Jump, "Jump to the typed name"), (CharacterKeys::Hotkeys, "Use them as shortcuts")]);
    if cfg!(target_os = "macos") {
        cx.toggle(ui, "Space bar opens Quick Look", "Turn off to have it open the inspector instead.", &mut s.space_quick_look);
        cx.toggle(ui, "Return renames, as in Finder", "Cmd and Down still opens things.", &mut s.return_renames);
    }
}

fn panels_page(app: &mut App, ui: &mut Ui, cx: &Cx) {
    let layouts: Vec<String> = app.sh.layouts.iter().map(|(name, _)| name.clone()).collect();
    let s = &mut app.sh.settings;
    heading(ui, "Panels", cx.accent);
    cx.choice(ui, "Inspector position", "", &mut s.inspector_side, &[(InspectorSide::Auto, "Automatic"), (InspectorSide::Right, "On the right"), (InspectorSide::Below, "Below")]);
    cx.choice(ui, "New tabs show", "", &mut s.new_tab, &[(NewTabPlace::Current, "The current folder"), (NewTabPlace::Home, "Home"), (NewTabPlace::Computer, "All drives")]);

    heading(ui, "Startup", cx.accent);
    row(ui, cx.query, "On startup open", "", cx.dim, |ui| {
        let shown = match &s.startup {
            Startup::LastSession => "Where I left off".to_owned(),
            Startup::Home => "Home".to_owned(),
            Startup::Computer => "All drives".to_owned(),
            Startup::Layout(name) => format!("Layout: {name}"),
        };
        ComboBox::from_id_salt("startup").selected_text(shown).width(190.0).show_ui(ui, |ui| {
            ui.selectable_value(&mut s.startup, Startup::LastSession, "Where I left off");
            ui.selectable_value(&mut s.startup, Startup::Home, "Home");
            ui.selectable_value(&mut s.startup, Startup::Computer, "All drives");
            for name in &layouts {
                ui.selectable_value(&mut s.startup, Startup::Layout(name.clone()), format!("Layout: {name}"));
            }
        });
        false
    });
}

fn shortcuts_page(app: &mut App, ui: &mut Ui, cx: &Cx) {
    heading(ui, "Keyboard shortcuts", cx.accent);
    if visible(cx.query, "Change keyboard shortcuts") {
        if ui.button("Change a shortcut…").clicked() {
            app.sh.pending.push(Action::Commands);
        }
        ui.label(RichText::new("Opens the list of commands, where any key can be reassigned.").size(11.5).color(cx.dim));
        ui.add_space(6.0);
    }
    let mut last_group = "";
    for command in COMMANDS {
        let keys = app.sh.keymap.labels_for(command.action);
        if keys.is_empty() || !visible(cx.query, command.label) {
            continue;
        }
        if command.group != last_group {
            last_group = command.group;
            ui.add_space(6.0);
            ui.label(RichText::new(command.group).size(11.5).strong().color(cx.dim));
        }
        ui.horizontal(|ui| {
            ui.label(command.label);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(keys.join("    ")).size(12.0).color(cx.dim));
            });
        });
    }
}

/// Splits a list typed with commas.
fn listed(text: &str) -> Vec<String> {
    text.split([',', ';']).map(str::trim).filter(|part| !part.is_empty()).map(str::to_owned).collect()
}

const INDEX_HELP: &[&str] = &[
    "Every word has to be in the name, or in a folder above it: report 2024",
    "ext:pdf  or  ext:jpg,png    file endings",
    "type:image, video, audio, document, code, archive, app, folder or file",
    "size:>10mb  size:<500kb  size:1mb..5mb",
    "modified:<7d  (in the last week)  modified:>1y  modified:today  modified:2024-03",
    "in:C:\\Work  for one folder, or in:photos for any folder with that in its name",
    "content:word  for words inside text files and office documents, when that's turned on",
    "-word  leaves out anything with that word, and sort:name, sort:date, sort:size or sort:location picks the order",
];

fn index_page(app: &mut App, ui: &mut Ui, cx: &Cx, state: &mut SettingsState) {
    heading(ui, "Search index", cx.accent);
    if !visible(cx.query, "Search index instant names folders drives exclude rebuild pause contents") {
        return;
    }
    ui.label(RichText::new("Keeps the names of everything in the folders you choose, so searching them is instant. It reads the disk gently in the background, follows changes as they happen, and stays on this computer.").size(11.5).color(cx.dim));
    ui.add_space(4.0);
    // Whether the folder listed fine is already known, so the disk isn't asked every frame.
    let here = (!app.pane().is_virtual() && app.pane().error.is_none()).then(|| app.pane().dir.clone());
    let s = &mut app.sh.settings.index;
    let mut on = s.enabled;
    if cx.toggle(ui, "Keep a search index", "Search it from the button at the end of the search box.", &mut on) {
        s.enabled = on;
        if on && s.roots.is_empty() {
            s.roots.extend(dirs::home_dir());
        }
    }
    index_status(app, ui, cx);

    heading(ui, "Folders and drives to index", cx.accent);
    let s = &mut app.sh.settings.index;
    if s.roots.is_empty() {
        ui.label(RichText::new("Your home folder, until you choose others.").size(11.5).color(cx.dim));
    }
    let mut remove = None;
    for (at, root) in s.roots.iter().enumerate() {
        ui.horizontal(|ui| {
            ui.label(root.display().to_string());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.small_button("Remove").clicked() {
                    remove = Some(at);
                }
            });
        });
    }
    if let Some(at) = remove {
        s.roots.remove(at);
    }
    ui.horizontal_wrapped(|ui| {
        if let Some(home) = dirs::home_dir().filter(|home| !s.roots.contains(home)) {
            if ui.button("Add the home folder").clicked() {
                s.roots.push(home);
            }
        }
        if let Some(dir) = here.filter(|dir| !s.roots.contains(dir)) {
            if ui.button("Add this panel's folder").on_hover_text(dir.display().to_string()).clicked() {
                s.roots.push(dir);
            }
        }
        ComboBox::from_id_salt("index-add-drive").selected_text("Add a drive").width(150.0).show_ui(ui, |ui| {
            for volume in &app.sh.volumes {
                let path = &volume.place.path;
                if !s.roots.contains(path) && ui.selectable_label(false, format!("{}   ·   {}", volume.place.label, volume.kind_label())).clicked() {
                    s.roots.push(path.clone());
                }
            }
        });
    });

    heading(ui, "Left out", cx.accent);
    let folders = state.index_folders.get_or_insert_with(|| s.exclude_folders.join(", "));
    row(ui, cx.query, "Folders", "Names such as node_modules, or full paths, with commas between.", cx.dim, |ui| ui.add(TextEdit::singleline(folders).desired_width(240.0)).changed());
    let extensions = state.index_extensions.get_or_insert_with(|| s.exclude_extensions.join(", "));
    row(ui, cx.query, "File endings", "Such as tmp, bak.", cx.dim, |ui| ui.add(TextEdit::singleline(extensions).desired_width(240.0)).changed());
    let (new_folders, new_extensions) = (listed(folders), listed(extensions));
    ui.horizontal(|ui| {
        let differs = new_folders != s.exclude_folders || new_extensions != s.exclude_extensions;
        if ui.add_enabled(differs, Button::new("Apply")).on_hover_text("The index is built again to match").clicked() {
            s.exclude_folders = new_folders;
            s.exclude_extensions = new_extensions;
        }
        if ui.button("Back to the usual folders").clicked() {
            s.exclude_folders = crate::index::default_exclusions();
            state.index_folders = Some(s.exclude_folders.join(", "));
        }
    });

    heading(ui, "Inside files", cx.accent);
    let tip = format!("Text, Markdown, CSV, JSON and code files up to {} each, and Word, Excel, PowerPoint and OpenDocument files up to {}, for content:word. Uses more memory and takes longer.", fsops::format_size(crate::index::scan::LARGEST_TEXT_FILE), fsops::format_size(crate::index::scan::LARGEST_DOCUMENT));
    cx.toggle(ui, "Index the words inside text files and documents", &tip, &mut s.contents);

    heading(ui, "How to search", cx.accent);
    for line in INDEX_HELP {
        ui.label(RichText::new(*line).size(11.5).color(cx.dim));
    }
    if !s.enabled {
        if let Some(file) = crate::index::default_file().filter(|file| file.exists()) {
            ui.add_space(6.0);
            if ui.button("Delete the saved index").on_hover_text(file.display().to_string()).clicked() {
                match crate::index::delete_saved(&file) {
                    Ok(()) => app.sh.say("Deleted the saved index", false),
                    Err(why) => app.sh.say(format!("Couldn't delete the saved index: {why}"), true),
                }
            }
        }
    }
}

/// How the index is doing, with buttons to pause it or start over.
fn index_status(app: &mut App, ui: &mut Ui, cx: &Cx) {
    let Some(index) = &app.sh.index else { return };
    let status = index.status();
    ui.horizontal(|ui| {
        if status.state == crate::index::State::Working {
            ui.spinner();
        }
        ui.label(RichText::new(status.summary()).strong());
    });
    let mut details = Vec::new();
    if let Some(when) = status.last_change {
        details.push(format!("Last change {}", fsops::format_date(Some(when))));
    }
    if let Some(when) = status.saved {
        details.push(format!("saved {}", fsops::format_date(Some(when))));
    }
    details.push(if status.watching { "changes are followed as they happen".to_owned() } else { "changes are picked up when Waypoint next starts".to_owned() });
    if status.text_bytes > 0 {
        details.push(format!("{} of text", fsops::format_size(status.text_bytes as u64)));
    }
    ui.label(RichText::new(details.join(", ")).size(11.5).color(cx.dim));
    for path in &status.offline {
        ui.label(RichText::new(format!("Not connected: {}. What was found there is kept.", path.display())).size(11.5).color(cx.dim));
    }
    if let Some(note) = &status.note {
        ui.label(RichText::new(note).size(11.5).color(cx.dim));
    }
    ui.horizontal(|ui| {
        let paused = app.sh.settings.index.paused;
        if ui.button(if paused { "Resume" } else { "Pause" }).clicked() {
            app.sh.settings.index.paused = !paused;
        }
        if ui.button("Rebuild").on_hover_text("Throws the index away and reads everything again").clicked() {
            index.rebuild();
        }
    });
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
}

fn network_page(app: &mut App, ui: &mut Ui, cx: &Cx) {
    heading(ui, "Shared folders", cx.accent);
    if visible(cx.query, "Connect to a shared folder") && ui.button("Connect to a shared folder…").clicked() {
        app.sh.pending.push(Action::ConnectShare);
    }
    ui.add_space(4.0);
    for share in app.sh.shares.clone() {
        if !visible(cx.query, &share.address) {
            continue;
        }
        ui.horizontal(|ui| {
            ui.label(network::parse_address(&share.address).map_or_else(|_| share.address.clone(), |address| address.label()));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Remove").clicked() {
                    app.sh.requests.push(Request::ForgetShare(share.address.clone()));
                }
            });
        });
    }
}

fn check_github(ctx: &egui::Context) -> Receiver<&'static str> {
    let (tx, rx) = mpsc::channel();
    let wake = ctx.clone();
    std::thread::spawn(move || {
        let _ = tx.send(crate::github::sign_in_status());
        wake.request_repaint();
    });
    rx
}

fn github_page(app: &mut App, ui: &mut Ui, cx: &Cx, state: &mut SettingsState) {
    heading(ui, "GitHub", cx.accent);
    if !visible(cx.query, "GitHub sign in token repositories") {
        return;
    }
    ui.label(state.github_status.unwrap_or("Checking…"));
    ui.add_space(4.0);
    ui.label(RichText::new("If GitHub's gh tool is signed in on this computer, there's nothing to do. Otherwise paste a personal access token here. It's kept in the system's password store and only ever sent to GitHub. Browsing is read only, so a token that can only read is enough.").size(11.5).color(cx.dim));
    ui.add_space(6.0);
    ui.add(TextEdit::singleline(&mut state.github_token).password(true).hint_text("Personal access token").desired_width(320.0));
    ui.horizontal(|ui| {
        let token = state.github_token.trim().to_owned();
        if ui.add_enabled(!token.is_empty(), Button::new("Save token")).clicked() {
            match crate::github::save_token(&token) {
                Ok(()) => {
                    state.github_token.clear();
                    state.github_status = None;
                    state.github_rx = Some(check_github(ui.ctx()));
                    app.sh.say("Saved your GitHub token", false);
                }
                Err(message) => app.sh.say(message, true),
            }
        }
        if ui.button("Remove saved token").clicked() {
            match crate::github::save_token("") {
                Ok(()) => {
                    state.github_status = None;
                    state.github_rx = Some(check_github(ui.ctx()));
                }
                Err(message) => app.sh.say(message, true),
            }
        }
        if ui.button("Show my repositories").clicked() {
            app.sh.pending.push(Action::OpenGitHub);
        }
    });
}

fn data_page(app: &mut App, ui: &mut Ui, cx: &Cx, state: &mut SettingsState, fx: &mut Effects) {
    heading(ui, "Remembered things", cx.accent);
    if visible(cx.query, "Clear forget remembered data") {
        ui.horizontal_wrapped(|ui| {
            if ui.button("Clear recent paths").clicked() {
                app.sh.pending.push(Action::ClearRecents);
            }
            if ui.button("Clear bookmarks").clicked() {
                app.sh.pending.push(Action::ClearBookmarks);
            }
            if ui.button("Forget saved folder views").clicked() {
                app.sh.pending.push(Action::ClearFolderViews);
            }
        });
    }
    heading(ui, "Start over", cx.accent);
    if visible(cx.query, "Reset all settings to defaults") {
        if state.confirm_reset {
            ui.label("This puts every setting back as it was at first. Bookmarks and layouts stay.");
            ui.horizontal(|ui| {
                if ui.button("Reset all settings").clicked() {
                    // The note about kept thumbnails is only ever said once.
                    let thumbnails_notice_shown = app.sh.settings.thumbnails_notice_shown;
                    app.sh.settings = Settings { thumbnails_notice_shown, ..Settings::default() };
                    fx.restyle = true;
                    fx.fonts = true;
                    fx.relist = true;
                    state.confirm_reset = false;
                }
                if ui.button("Cancel").clicked() {
                    state.confirm_reset = false;
                }
            });
        } else if ui.button("Reset all settings…").clicked() {
            state.confirm_reset = true;
        }
    }
}

fn draw_page(page: Page, app: &mut App, ui: &mut Ui, cx: &Cx, state: &mut SettingsState, fx: &mut Effects) {
    match page {
        Page::Appearance => appearance_page(app, ui, cx, state, fx),
        Page::Colours => colours_page(app, ui, cx, fx),
        Page::Sidebar => sidebar_page(app, ui, cx),
        Page::Files => files_page(app, ui, cx, state, fx),
        Page::Pictures => pictures_page(app, ui, cx),
        Page::Copying => copying_page(app, ui, cx),
        Page::Menu => menu_page(app, ui, cx),
        Page::Mouse => mouse_page(app, ui, cx),
        Page::Panels => panels_page(app, ui, cx),
        Page::Shortcuts => shortcuts_page(app, ui, cx),
        Page::Index => index_page(app, ui, cx, state),
        Page::Network => network_page(app, ui, cx),
        Page::GitHub => github_page(app, ui, cx, state),
        Page::Data => data_page(app, ui, cx, state, fx),
    }
}

pub fn settings_window(app: &mut App, ui: &mut Ui, mut state: SettingsState) -> Option<Modal> {
    let ctx = ui.ctx().clone();
    if let Some(rx) = &state.fonts_rx {
        if let Ok(fonts) = rx.try_recv() {
            state.fonts = fonts;
            state.fonts_rx = None;
        }
    }
    if let Some(rx) = &state.github_rx {
        if let Ok(status) = rx.try_recv() {
            state.github_status = Some(status);
            state.github_rx = None;
        }
    }
    let p = app.sh.palette;
    let screen = ctx.content_rect();
    let size = vec2(760.0_f32.min(screen.width() - 40.0), 580.0_f32.min(screen.height() - 60.0));
    let needle = state.query.trim().to_lowercase();
    let mut open = true;
    let mut fx = Effects::default();

    Window::new("Settings")
        .id(gid("settings"))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .default_pos(screen.center() - size / 2.0)
        .fixed_size(size)
        .show(&ctx, |ui| {
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(170.0);
                    ui.add(TextEdit::singleline(&mut state.query).hint_text("Search settings…").desired_width(166.0));
                    ui.add_space(8.0);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for (page, label) in PAGES {
                        let selected = needle.is_empty() && state.page == *page;
                        let button = Button::new(*label).selected(selected).frame(selected).min_size(vec2(166.0, 26.0));
                        if ui.add(button).clicked() {
                            state.page = *page;
                            state.query.clear();
                        }
                    }
                });
                ui.separator();
                ui.vertical(|ui| {
                    let cx = Cx { query: needle.as_str(), dim: p.dim, accent: p.accent, off: p.border };
                    ScrollArea::vertical().id_salt("settings-page").auto_shrink(false).max_height(size.y).show(ui, |ui| {
                        ui.set_width(ui.available_width() - 14.0);
                        if needle.is_empty() {
                            draw_page(state.page, app, ui, &cx, &mut state, &mut fx);
                        } else {
                            // A search looks through every page at once.
                            for (page, _) in PAGES {
                                draw_page(*page, app, ui, &cx, &mut state, &mut fx);
                            }
                        }
                    });
                });
            });
        });

    if fx.restyle {
        app.sh.style_dirty = true;
    }
    if fx.relist {
        app.mark_all_views_dirty();
    }
    if fx.fonts {
        theme::install_fonts(&ctx, &app.sh.settings, app.sh.palette.ledger);
        app.sh.extra_fonts_requested = false;
    }
    let nothing_focused = ctx.memory(|m| m.focused().is_none());
    let escape = nothing_focused && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
    if !open || escape {
        // Closed while the limit was still being typed.
        if let Some(limit) = state.limit_typed {
            app.sh.settings.thumbnail_limit_mb = limit;
        }
        return None;
    }
    Some(Modal::Options(Box::new(state)))
}

fn parse_percent(text: &str) -> Option<f64> {
    text.trim().trim_end_matches('%').trim().parse::<f64>().ok().map(|value| value / 100.0)
}

/// A value from 0 to 1 shown as a percentage, which can be dragged or clicked and typed.
pub fn percent_value(value: &mut f32) -> egui::DragValue<'_> {
    egui::DragValue::new(value).range(0.0..=1.0).speed(0.005).custom_formatter(|value, _| format!("{:.0}%", value * 100.0)).custom_parser(parse_percent)
}

/// A short name for the view, for the status bar.
pub fn view_name(mode: ViewMode) -> &'static str {
    match mode {
        ViewMode::Details => "Details",
        ViewMode::Tree => "Tree",
        ViewMode::List => "List",
        ViewMode::Medium => "M icons",
        ViewMode::Large => "L icons",
        ViewMode::Huge => "XL icons",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Event, PointerButton, Pos2, Rect};

    #[test]
    fn sizes_are_said_plainly() {
        assert_eq!(usage_text(&Usage { bytes: 0, count: 0 }), "Nothing kept yet");
        assert_eq!(usage_text(&Usage { bytes: 212 << 20, count: 18_430 }), "212 MB in 18,430 thumbnails");
        assert_eq!(usage_text(&Usage { bytes: 900 << 10, count: 1 }), "0.9 MB in 1 thumbnail");
        assert_eq!(freed_text(&Usage { bytes: 0, count: 0 }), "Nothing to remove");
        assert_eq!(freed_text(&Usage { bytes: 212 << 20, count: 18_430 }), "Removed 18,430 thumbnails, 212 MB");
    }

    /// One frame of the limit's number box, and where it was drawn.
    fn frame(ctx: &egui::Context, events: Vec<Event>, typed: &mut Option<u32>, value: &mut u32) -> Rect {
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 300.0))), events, ..Default::default() };
        let mut drawn = Rect::NOTHING;
        // Nothing is drawn here, so the pictures to draw with are let go.
        ctx.run_ui(input, |ui| drawn = limit_control(ui, typed, value).rect).textures_delta.clear();
        drawn
    }

    fn button(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }
    }

    /// Dragging passes through low values, which would delete thumbnails, so nothing changes until
    /// the box is let go.
    #[test]
    fn a_dragged_limit_waits_to_be_let_go() {
        let ctx = egui::Context::default();
        let (mut typed, mut value) = (None, 500);
        let at = frame(&ctx, Vec::new(), &mut typed, &mut value).center();
        frame(&ctx, vec![Event::PointerMoved(at), button(at, true)], &mut typed, &mut value);
        let low = at - vec2(150.0, 0.0);
        frame(&ctx, vec![Event::PointerMoved(low)], &mut typed, &mut value);
        frame(&ctx, Vec::new(), &mut typed, &mut value);
        assert_eq!(value, 500);
        assert!(typed.is_some_and(|shown| shown < 500), "{typed:?}");
        frame(&ctx, vec![button(low, false)], &mut typed, &mut value);
        frame(&ctx, Vec::new(), &mut typed, &mut value);
        assert!(value < 500);
        assert_eq!(typed, None);
    }

    #[test]
    fn a_typed_limit_waits_until_typing_is_done() {
        let ctx = egui::Context::default();
        let (mut typed, mut value) = (None, 500);
        let at = frame(&ctx, Vec::new(), &mut typed, &mut value).center();
        frame(&ctx, vec![Event::PointerMoved(at), button(at, true)], &mut typed, &mut value);
        frame(&ctx, vec![button(at, false)], &mut typed, &mut value);
        frame(&ctx, Vec::new(), &mut typed, &mut value);
        frame(&ctx, vec![Event::Text("1000".to_owned())], &mut typed, &mut value);
        frame(&ctx, Vec::new(), &mut typed, &mut value);
        assert_eq!((typed, value), (Some(1000), 500));
        let elsewhere = Pos2::new(350.0, 250.0);
        frame(&ctx, vec![Event::PointerMoved(elsewhere), button(elsewhere, true)], &mut typed, &mut value);
        frame(&ctx, vec![button(elsewhere, false)], &mut typed, &mut value);
        frame(&ctx, Vec::new(), &mut typed, &mut value);
        assert_eq!((typed, value), (None, 1000));
    }
}
