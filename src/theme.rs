//! Colours, fonts and the small icons, all drawn in code so they stay sharp at any size.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use eframe::egui::{self, pos2, vec2, Color32, CornerRadius, FontData, FontFamily, FontId, Painter, Rect, Stroke, TextStyle};
use eframe::epaint::text::{FontInsert, FontPriority, InsertFontFamily};

use crate::fsops::Kind;
use crate::settings::Settings;

#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub list: Color32,
    pub side: Color32,
    pub bar: Color32,
    pub field: Color32,
    pub border: Color32,
    pub text: Color32,
    pub dim: Color32,
    pub faint: Color32,
    pub accent: Color32,
    pub selected: Color32,
    pub hover: Color32,
    pub folder: Color32,
    pub danger: Color32,
    pub alt_row: Color32,
    /// Text on a selected item.
    pub on_selected: Color32,
    /// Headings of sections that open and close.
    pub group: Color32,
    pub radius: f32,
    /// How far icon tiles rise toward the pointer, on a shadow: 0 for none, the classic look.
    pub lift: f32,
    /// The Glass style, which puts the system's blur behind the window where it can.
    pub glass: bool,
    /// The system's blur is behind the window, so the big surfaces are painted see-through.
    pub frost: bool,
    /// The Ledger style: panels float on `ground`, labels are small capitals in the fixed-width
    /// font, and bars are drawn as rows of cells.
    pub ledger: bool,
    /// The Carbon style: square panels that meet edge to edge at hairlines, with tight rows.
    pub flat: bool,
    /// What shows between and around floating panels.
    pub ground: Color32,
    /// Cards that sit on a panel, such as a drive and how full it is.
    pub card: Color32,
}

pub fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

impl Palette {
    pub fn dark() -> Palette {
        Palette {
            dark: true,
            list: rgb(0x191B1C),
            side: rgb(0x1F2223),
            bar: rgb(0x272A2B),
            field: rgb(0x1B1B1C),
            border: rgb(0x343A3B),
            text: rgb(0xDDDEE0),
            dim: rgb(0x6B7078),
            faint: rgb(0x595959),
            accent: rgb(0x00ADEE),
            selected: rgb(0x0079A6),
            hover: rgb(0x2B3030),
            folder: rgb(0xE5B567),
            danger: rgb(0xFF6666),
            alt_row: rgb(0x1F2224),
            on_selected: rgb(0xDDDEE0),
            group: rgb(0x9A9C9D),
            radius: 5.0,
            lift: 0.0,
            glass: false,
            frost: false,
            ledger: false,
            flat: false,
            ground: rgb(0x1F2223),
            card: rgb(0x191B1C),
        }
    }

    pub fn light() -> Palette {
        Palette {
            dark: false,
            list: rgb(0xFFFFFF),
            side: rgb(0xF8F8F8),
            bar: rgb(0xEBEBEB),
            field: rgb(0xFFFFFF),
            border: rgb(0xD8D8D9),
            text: rgb(0x3E3F40),
            dim: rgb(0x8A8A8C),
            faint: rgb(0x666666),
            accent: rgb(0x0078CC),
            selected: rgb(0x00ADEE),
            hover: rgb(0xE4E4E6),
            folder: rgb(0xD69A2D),
            danger: rgb(0xFF6666),
            alt_row: rgb(0xF2F2F2),
            on_selected: rgb(0xFFFFFF),
            group: rgb(0x828485),
            radius: 5.0,
            lift: 0.0,
            glass: false,
            frost: false,
            ledger: false,
            flat: false,
            ground: rgb(0xF8F8F8),
            card: rgb(0xFFFFFF),
        }
    }

    /// How round a floating panel's corners are.
    pub fn panel_radius(&self) -> f32 {
        if self.radius > 0.0 && !self.flat { 14.0 } else { 0.0 }
    }

    /// A big surface's colour: see-through over the blur when there is one. `backdrop` surfaces
    /// (the window and sidebar) let more through than cards do.
    pub fn frosted(&self, color: Color32, backdrop: bool) -> Color32 {
        if !self.frost {
            return color;
        }
        let alpha = match (backdrop, self.dark) {
            (true, true) => 105,
            (true, false) => 90,
            (false, true) => 190,
            (false, false) => 195,
        };
        Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
    }

    /// The soft two-layer shadow under anything lifted, `strength` 0 to 1.
    pub fn paint_shadow(&self, painter: &Painter, rect: Rect, radius: f32, strength: f32) {
        let (near, far) = if self.dark { (90.0, 110.0) } else { (14.0, 20.0) };
        for (offset, blur, alpha) in [(1.0, 3.0, near), (6.0, 22.0, far)] {
            let shadow = egui::epaint::Shadow {
                offset: [0, offset as i8],
                blur: blur as u8,
                spread: 0,
                color: Color32::from_black_alpha((alpha * strength.clamp(0.0, 1.0)) as u8),
            };
            painter.add(shadow.as_shape(rect, CornerRadius::same(radius as u8)));
        }
    }

    pub fn kind_color(&self, kind: Kind) -> Color32 {
        match kind {
            Kind::Folder => self.folder,
            Kind::Image => rgb(0x4FB3A5),
            Kind::Video => rgb(0xB583E0),
            Kind::Audio => rgb(0xE07FA8),
            Kind::Archive => rgb(0xC99A5B),
            Kind::Document => rgb(0x6AA2E8),
            Kind::Code => rgb(0x7DB46C),
            Kind::App => rgb(0xE08A5B),
            Kind::Other => self.dim,
        }
    }

    pub fn apply(&self, ctx: &egui::Context) {
        let mut visuals = if self.dark { egui::Visuals::dark() } else { egui::Visuals::light() };
        visuals.panel_fill = self.list;
        visuals.window_fill = self.bar;
        visuals.extreme_bg_color = self.field;
        visuals.window_stroke = Stroke::new(1.0, self.border);
        visuals.selection.bg_fill = self.selected;
        visuals.selection.stroke = Stroke::new(1.0, self.accent);
        visuals.override_text_color = Some(self.text);
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, self.border);
        visuals.widgets.inactive.weak_bg_fill = self.bar;
        visuals.widgets.hovered.weak_bg_fill = self.hover;
        visuals.widgets.active.weak_bg_fill = self.selected;
        let corner = self.radius as u8;
        let radius = CornerRadius::same(corner);
        visuals.window_corner_radius = CornerRadius::same(corner + corner / 2);
        visuals.menu_corner_radius = CornerRadius::same(corner + corner / 3);
        visuals.widgets.noninteractive.corner_radius = radius;
        visuals.widgets.inactive.corner_radius = radius;
        visuals.widgets.hovered.corner_radius = radius;
        visuals.widgets.active.corner_radius = radius;
        visuals.widgets.open.corner_radius = radius;
        ctx.set_visuals_of(if self.dark { egui::Theme::Dark } else { egui::Theme::Light }, visuals);
        ctx.set_theme(if self.dark { egui::Theme::Dark } else { egui::Theme::Light });
    }
}

/// Colour schemes to choose from.
pub const SCHEMES: &[&str] = &[
    "Carbon Light", "Carbon Dark", "Mist Light", "Mist Dark", "Dusk Light", "Dusk Dark", "Sage Light", "Sage Dark", "Glass Light", "Glass Dark", "Ledger Light", "Ledger Dark",
    "Mac Dark", "Mac Light", "Harbor", "Slate", "Lagoon", "Midnight", "Paper", "Sand",
];

/// The looks offered in Settings, each a light scheme and a dark one that follow the system.
pub struct Style {
    pub name: &'static str,
    pub light: &'static str,
    pub dark: &'static str,
    pub about: &'static str,
}

pub const STYLES: &[Style] = &[
    Style { name: "Carbon", light: "Carbon Light", dark: "Carbon Dark", about: "Flat and dense: square panels edge to edge, with nothing wasted." },
    Style { name: "Mist", light: "Mist Light", dark: "Mist Dark", about: "Cool and airy, with panels floating on soft shadows." },
    Style { name: "Dusk", light: "Dusk Light", dark: "Dusk Dark", about: "Warm and low-glare, made for long evenings." },
    Style { name: "Sage", light: "Sage Light", dark: "Sage Dark", about: "Calm green-greys, big round corners, lots of room." },
    Style { name: "Glass", light: "Glass Light", dark: "Glass Dark", about: "Frosted panels that let the desktop show through." },
    Style { name: "Ledger", light: "Ledger Light", dark: "Ledger Dark", about: "Ink on paper: floating panels, small capital labels, almost no colour." },
    Style { name: "Classic", light: if cfg!(target_os = "macos") { "Mac Light" } else { "Paper" }, dark: if cfg!(target_os = "macos") { "Mac Dark" } else { "Harbor" }, about: "The original flat Waypoint look." },
];

/// The style whose two schemes are the ones in use, if they are one of a pair.
pub fn style_in_use(settings: &Settings) -> Option<&'static Style> {
    STYLES.iter().find(|style| settings.light_scheme == style.light && settings.dark_scheme == style.dark)
}

impl Style {
    /// Puts this style in use: its light and dark schemes, following the system.
    pub fn choose(&self, settings: &mut Settings) {
        let dark_now = scheme_named(&settings.scheme).dark;
        self.light.clone_into(&mut settings.light_scheme);
        self.dark.clone_into(&mut settings.dark_scheme);
        (if dark_now { self.dark } else { self.light }).clone_into(&mut settings.scheme);
    }
}

/// Accent colours to pick from, the same set a Mac offers.
pub const ACCENTS: &[(&str, u32)] = &[
    ("Blue", 0x0A84FF),
    ("Purple", 0xA550A7),
    ("Pink", 0xF74F9E),
    ("Red", 0xE0383E),
    ("Orange", 0xF7821B),
    ("Yellow", 0xFFC600),
    ("Green", 0x62BA46),
    ("Graphite", 0x8C8C8C),
];

/// True where the window's content runs behind the title bar, leaving room for the three buttons.
pub fn mac_window() -> bool {
    if cfg!(target_os = "macos") {
        return true;
    }
    // Lets the layout be looked at while developing on another system.
    cfg!(debug_assertions) && std::env::var_os("WAYPOINT_MAC_LOOK").is_some()
}

/// True where Waypoint draws the window's minimise, maximise and close buttons itself, in the
/// strip of tabs, because the window has no title bar from the system.
pub fn own_title_bar() -> bool {
    if cfg!(windows) {
        return true;
    }
    // Lets the layout be looked at while developing on another system.
    cfg!(debug_assertions) && std::env::var_os("WAYPOINT_WIN_LOOK").is_some()
}

/// How wide the Mac's three window buttons are, and how tall the bar they sit in, in screen points.
pub const MAC_BUTTONS_W: f32 = 78.0;
pub const MAC_TITLE_H: f32 = 28.0;

/// How long things take to ease between states, in seconds.
pub const ANIMATION_TIME: f32 = 0.14;
/// The same with lively motion, which leaves room for a small overshoot.
pub const ANIMATION_TIME_LIVELY: f32 = 0.22;

static LIVELY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Eases a movement that's `t` of the way through (0 to 1): a smooth stop, or with lively motion
/// a soft spring that runs a touch past and settles back.
pub fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if LIVELY.load(Ordering::Relaxed) {
        // A gentle back-out: overshoots by about 6%.
        let c1 = 1.0;
        let c3 = c1 + 1.0;
        1.0 + c3 * (t - 1.0).powi(3) + c1 * (t - 1.0).powi(2)
    } else {
        egui::emath::easing::cubic_out(t)
    }
}
/// How long anything waits before explaining itself, in seconds.
pub const TOOLTIP_DELAY: f32 = 0.75;
/// Moving straight on from one explanation to the next skips the wait, for this long, in seconds.
pub const TOOLTIP_GRACE: f32 = 0.15;

/// Colours that can be changed one by one in Options.
pub const CUSTOM_COLORS: &[&str] = &["List", "Sidebar", "Bars", "Text boxes", "Border", "Text", "Secondary text", "Section headings", "Accent", "Selection", "Text on selection", "Hover", "Alternating rows", "Folders", "Warnings"];

pub fn scheme_named(name: &str) -> Palette {
    let dark = Palette::dark();
    let light = Palette::light();
    match name {
        "Carbon Dark" => Palette {
            list: rgb(0x17191A), side: rgb(0x1D1F20), bar: rgb(0x232627), field: rgb(0x151617), border: rgb(0x2E3233),
            text: rgb(0xDCDEE0), dim: rgb(0x8B9096), faint: rgb(0x5F6468), accent: rgb(0x2F9FE0), selected: rgb(0x12384F),
            hover: rgb(0x272B2C), folder: rgb(0xE8B93F), danger: rgb(0xE5645F), alt_row: rgb(0x17191A), on_selected: rgb(0xDCDEE0),
            group: rgb(0x8B9096), radius: 2.0, flat: true, ground: rgb(0x1D1F20), card: rgb(0x17191A), ..dark
        },
        "Carbon Light" => Palette {
            list: rgb(0xFFFFFF), side: rgb(0xF3F4F5), bar: rgb(0xEBEDEE), field: rgb(0xFFFFFF), border: rgb(0xD9DCDF),
            text: rgb(0x1F2224), dim: rgb(0x62686D), faint: rgb(0x9AA0A5), accent: rgb(0x0F7FC4), selected: rgb(0xD8ECF9),
            hover: rgb(0xE9EBED), folder: rgb(0xE0A920), danger: rgb(0xD6453F), alt_row: rgb(0xFFFFFF), on_selected: rgb(0x1F2224),
            group: rgb(0x62686D), radius: 2.0, flat: true, ground: rgb(0xF3F4F5), card: rgb(0xFFFFFF), ..light
        },
        "Mac Dark" => Palette {
            list: rgb(0x1E1E1E), side: rgb(0x2A2A2C), bar: rgb(0x2C2C2E), field: rgb(0x1C1C1E), border: rgb(0x3A3A3C),
            text: rgb(0xEDEDF0), dim: rgb(0x98989D), faint: rgb(0x636366), accent: rgb(0x0A84FF), selected: rgb(0x0A5FD6),
            hover: rgb(0x323234), folder: rgb(0x62B5F6), danger: rgb(0xFF453A), alt_row: rgb(0x232325), on_selected: rgb(0xFFFFFF),
            group: rgb(0x98989D), radius: 6.0, ..dark
        },
        "Mac Light" => Palette {
            list: rgb(0xFFFFFF), side: rgb(0xF0F0F2), bar: rgb(0xF6F6F6), field: rgb(0xFFFFFF), border: rgb(0xD9D9DC),
            text: rgb(0x1D1D1F), dim: rgb(0x6E6E73), faint: rgb(0xAEAEB2), accent: rgb(0x007AFF), selected: rgb(0x0A64D8),
            hover: rgb(0xECECEE), folder: rgb(0x5AB0F2), danger: rgb(0xFF3B30), alt_row: rgb(0xF5F5F7), on_selected: rgb(0xFFFFFF),
            group: rgb(0x6E6E73), radius: 6.0, ..light
        },
        "Slate" => Palette {
            list: rgb(0x37383C), side: rgb(0x3D3E42), bar: rgb(0x44454A), field: rgb(0x36363B), border: rgb(0x515257),
            text: rgb(0xE7E8EB), dim: rgb(0x959599), faint: rgb(0x4D4D4D), hover: rgb(0x47484D), alt_row: rgb(0x3C3E42),
            on_selected: rgb(0xF8F9FB), group: rgb(0xABACAF), ..dark
        },
        "Lagoon" => Palette {
            list: rgb(0x002B36), side: rgb(0x003442), bar: rgb(0x003C4D), field: rgb(0x002F3B), border: rgb(0x265561),
            text: rgb(0xF2F2F2), dim: rgb(0x6B8F99), faint: rgb(0x4D4D4D), hover: rgb(0x1E434D), danger: rgb(0xBF616A),
            alt_row: rgb(0x003340), on_selected: rgb(0xF2F2F2), group: rgb(0x9DAFB4), ..dark
        },
        "Midnight" => Palette {
            list: rgb(0x002451), side: rgb(0x00204A), bar: rgb(0x001D42), field: rgb(0x001F47), border: rgb(0x2D4462),
            text: rgb(0xE7E7E7), dim: rgb(0x6B7F99), faint: rgb(0x666666), hover: rgb(0x0A356B), danger: rgb(0xFF4D4D),
            alt_row: rgb(0x00295C), on_selected: rgb(0xF2F2F2), group: rgb(0xA1ABB7), ..dark
        },
        "Mist Light" => Palette {
            side: rgb(0xE9EDF2), list: rgb(0xFFFFFF), bar: rgb(0xFFFFFF), field: rgb(0xF1F4F8), border: rgb(0xE1E6ED),
            text: rgb(0x1E2430), dim: rgb(0x6B7586), faint: rgb(0xA3ABB8), accent: rgb(0x3A7BC8), selected: rgb(0x3A7BC8),
            hover: rgb(0xE4E9F0), folder: rgb(0xE9AE47), danger: rgb(0xD9534F), alt_row: rgb(0xF7F9FB), on_selected: rgb(0xFFFFFF),
            group: rgb(0x6B7586), radius: 7.0, lift: 1.0, ..light
        },
        "Mist Dark" => Palette {
            side: rgb(0x141920), list: rgb(0x1C222B), bar: rgb(0x1C222B), field: rgb(0x161B22), border: rgb(0x2A323E),
            text: rgb(0xE3E8EF), dim: rgb(0x8B95A7), faint: rgb(0x5A6475), accent: rgb(0x6AA6E6), selected: rgb(0x4A86C8),
            hover: rgb(0x252D38), folder: rgb(0xE8B860), danger: rgb(0xFF6B6B), alt_row: rgb(0x1F262F), on_selected: rgb(0xFFFFFF),
            group: rgb(0x8B95A7), radius: 7.0, lift: 1.0, ..dark
        },
        "Dusk Light" => Palette {
            side: rgb(0xE4DFDA), list: rgb(0xF8F6F4), bar: rgb(0xF8F6F4), field: rgb(0xEFEBE7), border: rgb(0xDDD6CF),
            text: rgb(0x2A2522), dim: rgb(0x7A706A), faint: rgb(0xADA39B), accent: rgb(0xB8692E), selected: rgb(0xB8692E),
            hover: rgb(0xE6E0DA), folder: rgb(0xD49A45), danger: rgb(0xC84B3C), alt_row: rgb(0xF3F0ED), on_selected: rgb(0xFFFFFF),
            group: rgb(0x7A706A), radius: 6.0, lift: 0.8, ..light
        },
        "Dusk Dark" => Palette {
            side: rgb(0x1D1A18), list: rgb(0x231F1D), bar: rgb(0x231F1D), field: rgb(0x1A1716), border: rgb(0x36302C),
            text: rgb(0xEEE7E1), dim: rgb(0xA59A92), faint: rgb(0x6A615B), accent: rgb(0xE9A66A), selected: rgb(0xC9844A),
            hover: rgb(0x2F2A27), folder: rgb(0xE5B567), danger: rgb(0xFF7A6B), alt_row: rgb(0x27221F), on_selected: rgb(0x1C1410),
            group: rgb(0xA59A92), radius: 6.0, lift: 0.8, ..dark
        },
        "Sage Light" => Palette {
            side: rgb(0xE6ECE7), list: rgb(0xF9FBF9), bar: rgb(0xF9FBF9), field: rgb(0xEEF3EF), border: rgb(0xDAE2DC),
            text: rgb(0x1F2A24), dim: rgb(0x66756C), faint: rgb(0xA0ADA5), accent: rgb(0x3C8C68), selected: rgb(0x3C8C68),
            hover: rgb(0xDDE6DF), folder: rgb(0xD9A441), danger: rgb(0xC9503F), alt_row: rgb(0xF3F6F3), on_selected: rgb(0xFFFFFF),
            group: rgb(0x66756C), radius: 9.0, lift: 1.0, ..light
        },
        "Sage Dark" => Palette {
            side: rgb(0x141A17), list: rgb(0x1B2420), bar: rgb(0x1B2420), field: rgb(0x161D1A), border: rgb(0x2A3630),
            text: rgb(0xDDE7E1), dim: rgb(0x8EA096), faint: rgb(0x56645C), accent: rgb(0x72C39C), selected: rgb(0x3E8F69),
            hover: rgb(0x24302A), folder: rgb(0xDDB259), danger: rgb(0xFF7A70), alt_row: rgb(0x1F2924), on_selected: rgb(0xFFFFFF),
            group: rgb(0x8EA096), radius: 9.0, lift: 1.0, ..dark
        },
        "Glass Light" => Palette {
            side: rgb(0xD3DDEB), list: rgb(0xF4F7FC), bar: rgb(0xF4F7FC), field: rgb(0xFFFFFF), border: rgb(0xD3DAE4),
            text: rgb(0x1B2230), dim: rgb(0x5D6779), faint: rgb(0x9AA3B2), accent: rgb(0x2F74E0), selected: rgb(0x2F74E0),
            hover: rgb(0xD5DDE8), folder: rgb(0xEAA93B), danger: rgb(0xE0483E), alt_row: rgb(0xF1F4F8), on_selected: rgb(0xFFFFFF),
            group: rgb(0x5D6779), radius: 8.0, lift: 1.0, glass: true, ..light
        },
        "Glass Dark" => Palette {
            side: rgb(0x161B26), list: rgb(0x252C3A), bar: rgb(0x252C3A), field: rgb(0x1B1F27), border: rgb(0x343B48),
            text: rgb(0xE6EAF1), dim: rgb(0x9BA4B4), faint: rgb(0x5E6676), accent: rgb(0x5A9BF5), selected: rgb(0x3F7FE0),
            hover: rgb(0x2C3240), folder: rgb(0xEBB85A), danger: rgb(0xFF6B60), alt_row: rgb(0x272C37), on_selected: rgb(0xFFFFFF),
            group: rgb(0x9BA4B4), radius: 8.0, lift: 1.0, glass: true, ..dark
        },
        "Ledger Light" => Palette {
            side: rgb(0xF4F5F2), list: rgb(0xFFFFFF), bar: rgb(0xF4F5F2), field: rgb(0xFFFFFF), border: rgb(0xE3E5E0),
            text: rgb(0x17181A), dim: rgb(0x63665F), faint: rgb(0x8B8E86), accent: rgb(0x17181A), selected: rgb(0xE6E8E3),
            hover: rgb(0xECEDE9), folder: rgb(0xB9801F), danger: rgb(0xB93A30), alt_row: rgb(0xFAFAF8), on_selected: rgb(0x17181A),
            group: rgb(0x696C65), radius: 8.0, lift: 1.0, ledger: true, ground: rgb(0xE9EAE6), card: rgb(0xFFFFFF), ..light
        },
        "Ledger Dark" => Palette {
            side: rgb(0x1B1C1E), list: rgb(0x1B1C1E), bar: rgb(0x1B1C1E), field: rgb(0x141517), border: rgb(0x2E3033),
            text: rgb(0xECEDEA), dim: rgb(0xA0A39C), faint: rgb(0x70736D), accent: rgb(0xF2F1EA), selected: rgb(0x303236),
            hover: rgb(0x28292C), folder: rgb(0xE0B25C), danger: rgb(0xFF7A6B), alt_row: rgb(0x1F2022), on_selected: rgb(0xFFFFFF),
            group: rgb(0x8C8F88), radius: 8.0, lift: 1.0, ledger: true, ground: rgb(0x0E0F10), card: rgb(0x232426), ..dark
        },
        "Paper" => light,
        "Sand" => Palette {
            list: rgb(0xFDF6E3), side: rgb(0xEEE8D5), bar: rgb(0xE6DEC9), field: rgb(0xF7F1DD), border: rgb(0xCCC8BC),
            text: rgb(0x595854), dim: rgb(0x8F897E), faint: rgb(0x8C8C8C), accent: rgb(0x0065EE), hover: rgb(0xDBD7CA),
            alt_row: rgb(0xF0EAD7), on_selected: rgb(0xF7F7F7), group: rgb(0x8F8B84), ..light
        },
        _ => dark,
    }
}

fn custom_slot<'a>(palette: &'a mut Palette, name: &str) -> Option<&'a mut Color32> {
    Some(match name {
        "List" => &mut palette.list,
        "Sidebar" => &mut palette.side,
        "Bars" => &mut palette.bar,
        "Border" => &mut palette.border,
        "Text" => &mut palette.text,
        "Secondary text" => &mut palette.dim,
        "Accent" => &mut palette.accent,
        "Selection" => &mut palette.selected,
        "Hover" => &mut palette.hover,
        "Folders" => &mut palette.folder,
        "Text boxes" => &mut palette.field,
        "Section headings" => &mut palette.group,
        "Text on selection" => &mut palette.on_selected,
        "Alternating rows" => &mut palette.alt_row,
        "Warnings" => &mut palette.danger,
        _ => return None,
    })
}

/// One colour of the scheme in use, for the colour pickers in Options.
pub fn color_of(palette: &mut Palette, name: &str) -> Option<Color32> {
    custom_slot(palette, name).map(|slot| *slot)
}

/// The colours in force: the chosen scheme, with any colours the person changed on top.
pub fn palette_for(settings: &Settings, ctx: &egui::Context) -> Palette {
    let name = if settings.follow_system_theme {
        match ctx.input(|i| i.raw.system_theme) {
            Some(egui::Theme::Light) => settings.light_scheme.as_str(),
            _ => settings.dark_scheme.as_str(),
        }
    } else {
        settings.scheme.as_str()
    };
    // Lets a scheme be looked at while developing, without changing saved settings.
    let preview = if cfg!(debug_assertions) { std::env::var("WAYPOINT_SCHEME").ok() } else { None };
    let mut palette = scheme_named(preview.as_deref().unwrap_or(name));
    if !settings.round_corners {
        palette.radius = 0.0;
    }
    // The Mac schemes follow the accent colour chosen in System Settings.
    #[cfg(target_os = "macos")]
    if preview.as_deref().unwrap_or(name).starts_with("Mac") {
        if let Some([r, g, b]) = crate::macfinder::accent_color() {
            palette.accent = Color32::from_rgb(r, g, b);
            palette.selected = palette.accent;
        }
    }
    for (color, value) in &settings.custom_colors {
        if let Some(slot) = custom_slot(&mut palette, color) {
            *slot = Color32::from_rgb(value[0], value[1], value[2]);
        }
    }
    if palette.glass && blur_active() {
        palette.frost = true;
        // Rows and pointing tint whatever is under them rather than covering the frost.
        palette.alt_row = if palette.dark { Color32::from_white_alpha(5) } else { Color32::from_black_alpha(5) };
        palette.hover = if palette.dark { Color32::from_white_alpha(16) } else { Color32::from_black_alpha(12) };
    }
    palette
}

static FLAT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether the look in use is Carbon's, for the few sums done where there's no palette to ask.
pub fn scheme_in_use_is_flat() -> bool {
    FLAT.load(Ordering::Relaxed)
}

static BLUR_ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether the system's blur is behind the window (only ever on a Mac, in the Glass style).
pub fn blur_active() -> bool {
    BLUR_ACTIVE.load(Ordering::Relaxed)
}

pub fn set_blur_active(on: bool) {
    BLUR_ACTIVE.store(on, Ordering::Relaxed);
}

pub fn apply_settings(settings: &Settings, palette: &Palette, ctx: &egui::Context) {
    ctx.set_zoom_factor(settings.ui_scale());
    let animations = settings.animations;
    let lively = animations && settings.lively_motion;
    LIVELY.store(lively, Ordering::Relaxed);
    set_icon_pack(&settings.icon_pack);
    // Lets an icon pack be looked at while developing, without changing saved settings.
    if cfg!(debug_assertions) {
        if let Ok(pack) = std::env::var("WAYPOINT_ICONS") {
            set_icon_pack(&pack);
        }
    }
    FILLED_FOLDERS.store(palette.flat, Ordering::Relaxed);
    FLAT.store(palette.flat, Ordering::Relaxed);
    let tooltips = settings.tooltips;
    ctx.all_styles_mut(|style| {
        style.animation_time = if lively { ANIMATION_TIME_LIVELY } else if animations { ANIMATION_TIME } else { 0.0 };
        style.scroll_animation = if animations { egui::style::ScrollAnimation::new(1500.0, egui::Rangef::new(0.1, 0.25)) } else { egui::style::ScrollAnimation::none() };
        style.interaction.selectable_labels = false;
        style.spacing.button_padding = vec2(8.0, 4.0);
        style.spacing.menu_margin = egui::Margin::same(5);
        style.spacing.scroll = egui::style::ScrollStyle::solid();
        style.spacing.scroll.bar_width = 8.0;
        style.spacing.scroll.floating = true;
        // Tooltips can't be switched off outright, so they wait until they'll never show.
        style.interaction.tooltip_delay = if tooltips { TOOLTIP_DELAY } else { f32::MAX };
        style.interaction.tooltip_grace_time = TOOLTIP_GRACE;
        style.text_styles.insert(TextStyle::Body, FontId::proportional(13.5));
        style.text_styles.insert(TextStyle::Button, FontId::proportional(13.0));
        style.text_styles.insert(TextStyle::Small, FontId::proportional(11.5));
        style.text_styles.insert(TextStyle::Monospace, FontId::monospace(12.5));
        style.text_styles.insert(TextStyle::Heading, FontId::proportional(17.0));
    });
    palette.apply(ctx);
}

/// A font file found on this computer.
#[derive(Clone, PartialEq, Debug)]
pub struct FontChoice {
    pub name: String,
    pub path: String,
}

/// Whether a file starts the way fonts do. A broken font would otherwise stop the app starting.
fn looks_like_a_font(bytes: &[u8]) -> bool {
    matches!(bytes.get(..4), Some([0, 1, 0, 0] | b"OTTO" | b"true" | b"ttcf"))
}

/// The font files on this computer, for choosing from in Settings.
pub fn list_fonts() -> Vec<FontChoice> {
    let mut folders: Vec<std::path::PathBuf> = Vec::new();
    if cfg!(windows) {
        folders.push("C:\\Windows\\Fonts".into());
        if let Some(local) = dirs::data_local_dir() {
            folders.push(local.join("Microsoft\\Windows\\Fonts"));
        }
    } else if cfg!(target_os = "macos") {
        folders.extend(["/System/Library/Fonts".into(), "/System/Library/Fonts/Supplemental".into(), "/Library/Fonts".into()]);
        if let Some(home) = dirs::home_dir() {
            folders.push(home.join("Library/Fonts"));
        }
    } else {
        folders.extend(["/usr/share/fonts/truetype/dejavu".into(), "/usr/share/fonts/truetype/noto".into(), "/usr/share/fonts/opentype/noto".into()]);
        if let Some(home) = dirs::home_dir() {
            folders.push(home.join(".fonts"));
        }
    }
    let mut fonts = Vec::new();
    for folder in folders {
        let Ok(read) = std::fs::read_dir(folder) else { continue };
        for item in read.flatten() {
            let path = item.path();
            let extension = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
            if matches!(extension.as_str(), "ttf" | "otf" | "ttc") {
                let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                fonts.push(FontChoice { name, path: path.to_string_lossy().into_owned() });
            }
        }
    }
    fonts.sort_by_key(|font| font.name.to_lowercase());
    fonts.dedup_by(|a, b| a.name == b.name);
    fonts
}

fn first_font(chosen: &str, candidates: &[&str]) -> Option<Vec<u8>> {
    let read = |path: &str| std::fs::read(path).ok().filter(|bytes| looks_like_a_font(bytes));
    (!chosen.is_empty()).then(|| read(chosen)).flatten().or_else(|| candidates.iter().find_map(|path| read(path)))
}

/// The Ledger style's own typefaces, carried in the app. See assets/fonts/OFL.txt.
const GEIST: &[u8] = include_bytes!("../assets/fonts/Geist-Regular.ttf");
const GEIST_MONO: &[u8] = include_bytes!("../assets/fonts/GeistMono-Regular.ttf");

static LEDGER_FONTS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Changes the fonts when the Ledger style comes into use or goes out of it. True when it did,
/// so the caller knows the fonts for other scripts need loading again.
pub fn follow_fonts(ctx: &egui::Context, settings: &Settings, palette: &Palette) -> bool {
    if LEDGER_FONTS.load(Ordering::Relaxed) == palette.ledger {
        return false;
    }
    install_fonts(ctx, settings, palette.ledger);
    true
}

/// Uses the chosen fonts, or the Ledger style's, or the system's own, falling back to egui's
/// built-in font.
pub fn install_fonts(ctx: &egui::Context, settings: &Settings, ledger: bool) {
    LEDGER_FONTS.store(ledger, Ordering::Relaxed);
    // Starts from nothing, so that a font chosen earlier doesn't linger.
    ctx.set_fonts(egui::FontDefinitions::default());
    // A font the person chose in Settings always wins over the style's.
    let carried = |chosen: &str, font: &'static [u8]| (ledger && chosen.is_empty()).then(|| font.to_vec());
    const MAIN_FONTS: &[&str] = if cfg!(windows) {
        &["C:\\Windows\\Fonts\\segoeui.ttf"]
    } else if cfg!(target_os = "macos") {
        &["/System/Library/Fonts/SFNS.ttf", "/System/Library/Fonts/HelveticaNeue.ttc", "/System/Library/Fonts/Helvetica.ttc"]
    } else {
        &[
            "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        ]
    };
    if let Some(bytes) = carried(&settings.ui_font, GEIST).or_else(|| first_font(&settings.ui_font, MAIN_FONTS)) {
        ctx.add_font(FontInsert::new(
            "system-ui",
            FontData::from_owned(bytes),
            vec![InsertFontFamily { family: FontFamily::Proportional, priority: FontPriority::Highest }],
        ));
    }
    const TEXT_FONTS: &[&str] = if cfg!(windows) {
        &["C:\\Windows\\Fonts\\consola.ttf"]
    } else if cfg!(target_os = "macos") {
        &["/System/Library/Fonts/SFNSMono.ttf", "/System/Library/Fonts/Menlo.ttc"]
    } else {
        &["/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf"]
    };
    if let Some(bytes) = carried(&settings.mono_font, GEIST_MONO).or_else(|| first_font(&settings.mono_font, TEXT_FONTS)) {
        ctx.add_font(FontInsert::new(
            "system-mono",
            FontData::from_owned(bytes),
            vec![InsertFontFamily { family: FontFamily::Monospace, priority: FontPriority::Highest }],
        ));
    }
}

/// True for characters the main fonts usually lack, such as Chinese, Japanese, Korean, Arabic and Thai.
pub fn needs_extra_fonts(name: &str) -> bool {
    name.chars().any(|c| (0x0590..0x2000).contains(&(c as u32)) || (0x2E80..0xFB00).contains(&(c as u32)))
}

/// Loads the large fallback fonts on a background thread, only once a name actually needs them.
/// This keeps startup quick and memory low for everyone else.
pub fn load_extra_fonts(ctx: egui::Context) {
    std::thread::spawn(move || {
        const CANDIDATES: &[&str] = if cfg!(windows) {
            &[
                "C:\\Windows\\Fonts\\msyh.ttc",
                "C:\\Windows\\Fonts\\YuGothM.ttc",
                "C:\\Windows\\Fonts\\malgun.ttf",
                "C:\\Windows\\Fonts\\Nirmala.ttf",
                "C:\\Windows\\Fonts\\arial.ttf",
                "C:\\Windows\\Fonts\\tahoma.ttf",
            ]
        } else if cfg!(target_os = "macos") {
            &[
                "/System/Library/Fonts/Hiragino Sans GB.ttc",
                "/System/Library/Fonts/AppleSDGothicNeo.ttc",
                "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
            ]
        } else {
            &[
                "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
                "/usr/share/fonts/truetype/noto/NotoSansArabic-Regular.ttf",
            ]
        };
        for path in CANDIDATES.iter().filter(|path| Path::new(path).is_file()) {
            let Ok(bytes) = std::fs::read(path) else { continue };
            ctx.add_font(FontInsert::new(
                path,
                FontData::from_owned(bytes),
                vec![
                    InsertFontFamily { family: FontFamily::Proportional, priority: FontPriority::Lowest },
                    InsertFontFamily { family: FontFamily::Monospace, priority: FontPriority::Lowest },
                ],
            ));
        }
        ctx.request_repaint();
    });
}

// ------------------------------------------------------------------------------------------------
// Icons

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Back,
    Forward,
    Up,
    Reload,
    Search,
    Split,
    List,
    Grid,
    Preview,
    Plus,
    Close,
    Home,
    Drive,
    Menu,
    Hidden,
    Sun,
    Moon,
    Layers,
    Funnel,
    Star,
    SplitDown,
    Sort,
    Save,
    Tree,
    Trash,
    Computer,
    Clock,
    Check,
    Expand,
    Collapse,
    Network,
    Gear,
    Repo,
    Eject,
    Pin,
    Lock,
    /// A drive that can be unplugged. The built-in icons draw it as any other drive.
    Usb,
}

// ------------------------------------------------------------------------------------------------
// Icon packs: open-source SVG icons, drawn sharp at any size. See assets/ICON-PACKS-LICENSES.md.

/// The packs offered in Settings, with their key in assets/icon-packs.json. The first is the
/// icons drawn in code, which every other pack falls back to.
pub const ICON_PACKS: &[(&str, &str)] = &[
    ("Waypoint", ""),
    ("Lucide", "lucide"),
    ("Phosphor", "ph"),
    ("Phosphor Light", "ph-light"),
    ("Phosphor Bold", "ph-bold"),
    ("Phosphor Duotone", "ph-duotone"),
    ("Phosphor Fill", "ph-fill"),
    ("Tabler", "tabler"),
    ("Remix", "ri"),
    ("MingCute", "mingcute"),
];

static ICON_PACK: AtomicUsize = AtomicUsize::new(0);
/// The Carbon style draws folders solid. With the pack Waypoint starts with, they come from its
/// filled twin; a pack someone chose is left as it is.
static FILLED_FOLDERS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
const STOCK_PACK: &str = "Phosphor";
const FILLED_PACK: &str = "Phosphor Fill";

/// Which pack a picture comes from: the chosen one, except for Carbon's solid folders.
fn pack_for(slot: &str) -> usize {
    let chosen = ICON_PACK.load(Ordering::Relaxed);
    if slot == "folder" && FILLED_FOLDERS.load(Ordering::Relaxed) && ICON_PACKS.get(chosen).is_some_and(|(name, _)| *name == STOCK_PACK) {
        return ICON_PACKS.iter().position(|(name, _)| *name == FILLED_PACK).unwrap_or(chosen);
    }
    chosen
}

/// Chooses the pack every icon is drawn from, by its name in Settings.
pub fn set_icon_pack(name: &str) {
    ICON_PACK.store(ICON_PACKS.iter().position(|(shown, _)| *shown == name).unwrap_or(0), Ordering::Relaxed);
}

type PackIcons = HashMap<String, HashMap<String, (String, f32, f32)>>;

fn pack_icons() -> &'static PackIcons {
    static ICONS: OnceLock<PackIcons> = OnceLock::new();
    ICONS.get_or_init(|| serde_json::from_str(include_str!("../assets/icon-packs.json")).unwrap_or_default())
}

/// Each picture made once per pack, icon and size in pixels, then reused.
type IconCache = Mutex<HashMap<(usize, &'static str, u32), Option<egui::TextureHandle>>>;

fn icon_texture(ctx: &egui::Context, slot: &'static str, pixels: u32) -> Option<egui::TextureId> {
    let pack = pack_for(slot);
    let key = ICON_PACKS.get(pack)?.1;
    if key.is_empty() {
        return None;
    }
    static CACHE: OnceLock<IconCache> = OnceLock::new();
    let mut cache = CACHE.get_or_init(Default::default).lock().ok()?;
    cache
        .entry((pack, slot, pixels))
        .or_insert_with(|| {
            let (body, width, height) = pack_icons().get(key)?.get(slot)?;
            let image = rasterize_icon(body, *width, *height, pixels)?;
            Some(ctx.load_texture(format!("icon-{key}-{slot}-{pixels}"), image, egui::TextureOptions::LINEAR))
        })
        .as_ref()
        .map(egui::TextureHandle::id)
}

/// Draws the icon in white, so painting it tinted gives it any colour.
fn rasterize_icon(body: &str, width: f32, height: f32, pixels: u32) -> Option<egui::ColorImage> {
    use resvg::{tiny_skia, usvg};
    let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {height}" color="white">{body}</svg>"#);
    let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(pixels, pixels)?;
    let scale = pixels as f32 / width.max(height);
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    Some(egui::ColorImage::from_rgba_premultiplied([pixels as usize, pixels as usize], pixmap.data()))
}

/// Paints the chosen pack's picture for `slot`. False when the built-in icons are in use, or the
/// pack has no such icon, so the caller draws its own.
fn paint_pack_icon(painter: &Painter, rect: Rect, slot: &'static str, color: Color32) -> bool {
    if ICON_PACK.load(Ordering::Relaxed) == 0 {
        return false;
    }
    let side = rect.width().min(rect.height());
    let square = Rect::from_center_size(rect.center(), vec2(side, side));
    let pixels = (side * painter.ctx().pixels_per_point()).ceil().clamp(8.0, 512.0) as u32;
    let Some(texture) = icon_texture(painter.ctx(), slot, pixels) else { return false };
    painter.image(texture, square, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), color);
    true
}

fn icon_slot(icon: Icon) -> &'static str {
    match icon {
        Icon::Back => "back",
        Icon::Forward => "forward",
        Icon::Up => "up",
        Icon::Reload => "reload",
        Icon::Search => "search",
        Icon::Split => "split",
        Icon::List => "list",
        Icon::Grid => "grid",
        Icon::Preview => "preview",
        Icon::Plus => "plus",
        Icon::Close => "close",
        Icon::Home => "home",
        Icon::Drive => "drive",
        Icon::Usb => "usb",
        Icon::Menu => "menu",
        Icon::Hidden => "hidden",
        Icon::Sun => "sun",
        Icon::Moon => "moon",
        Icon::Layers => "layers",
        Icon::Funnel => "funnel",
        Icon::Star => "star",
        Icon::SplitDown => "splitdown",
        Icon::Sort => "sort",
        Icon::Save => "save",
        Icon::Tree => "tree",
        Icon::Trash => "trash",
        Icon::Computer => "computer",
        Icon::Clock => "clock",
        Icon::Check => "check",
        Icon::Expand => "expand",
        Icon::Collapse => "collapse",
        Icon::Network => "network",
        Icon::Gear => "gear",
        Icon::Repo => "repo",
        Icon::Eject => "eject",
        Icon::Pin => "pin",
        Icon::Lock => "lock",
    }
}

/// A file's icon by its kind, from the chosen pack, or the built-in page or folder.
pub fn draw_kind(painter: &Painter, rect: Rect, kind: Kind, color: Color32, page: Color32) {
    let slot = match kind {
        Kind::Folder => "folder",
        Kind::Image => "image",
        Kind::Video => "video",
        Kind::Audio => "audio",
        Kind::Archive => "archive",
        Kind::Document => "document",
        Kind::Code => "code",
        Kind::App => "app",
        Kind::Other => "file",
    };
    if paint_pack_icon(painter, rect, slot, color) {
        return;
    }
    if kind == Kind::Folder {
        draw_folder(painter, rect, color);
    } else {
        draw_file(painter, rect, color, page);
    }
}

fn scaled(rect: Rect, x: f32, y: f32) -> egui::Pos2 {
    pos2(rect.left() + x * rect.width(), rect.top() + y * rect.height())
}

pub fn draw_icon(painter: &Painter, rect: Rect, icon: Icon, color: Color32) {
    if paint_pack_icon(painter, rect, icon_slot(icon), color) {
        return;
    }
    let stroke = Stroke::new(1.4, color);
    let line = |points: &[(f32, f32)]| {
        for pair in points.windows(2) {
            painter.line_segment([scaled(rect, pair[0].0, pair[0].1), scaled(rect, pair[1].0, pair[1].1)], stroke);
        }
    };
    let radius = rect.width();
    match icon {
        Icon::Back => line(&[(0.6, 0.2), (0.3, 0.5), (0.6, 0.8)]),
        Icon::Forward => line(&[(0.4, 0.2), (0.7, 0.5), (0.4, 0.8)]),
        Icon::Up => {
            line(&[(0.2, 0.55), (0.5, 0.25), (0.8, 0.55)]);
            line(&[(0.5, 0.25), (0.5, 0.85)]);
        }
        Icon::Reload => {
            let center = scaled(rect, 0.5, 0.5);
            let points: Vec<_> = (0..=20)
                .map(|step| {
                    let angle = -0.6 + step as f32 / 20.0 * 5.0;
                    center + vec2(angle.cos(), angle.sin()) * radius * 0.34
                })
                .collect();
            painter.add(egui::Shape::line(points, stroke));
            line(&[(0.82, 0.12), (0.82, 0.34), (0.6, 0.34)]);
        }
        Icon::Search => {
            painter.circle_stroke(scaled(rect, 0.44, 0.44), radius * 0.26, stroke);
            line(&[(0.63, 0.63), (0.85, 0.85)]);
        }
        Icon::Split => {
            painter.rect_stroke(
                Rect::from_min_max(scaled(rect, 0.12, 0.2), scaled(rect, 0.88, 0.8)),
                2.0,
                stroke,
                egui::StrokeKind::Middle,
            );
            line(&[(0.5, 0.2), (0.5, 0.8)]);
        }
        Icon::List => {
            for y in [0.28, 0.5, 0.72] {
                line(&[(0.18, y), (0.82, y)]);
            }
        }
        Icon::Grid => {
            for (x, y) in [(0.18, 0.18), (0.56, 0.18), (0.18, 0.56), (0.56, 0.56)] {
                painter.rect_stroke(
                    Rect::from_min_max(scaled(rect, x, y), scaled(rect, x + 0.26, y + 0.26)),
                    1.0,
                    stroke,
                    egui::StrokeKind::Middle,
                );
            }
        }
        Icon::Preview => {
            painter.rect_stroke(
                Rect::from_min_max(scaled(rect, 0.12, 0.2), scaled(rect, 0.88, 0.8)),
                2.0,
                stroke,
                egui::StrokeKind::Middle,
            );
            line(&[(0.62, 0.2), (0.62, 0.8)]);
        }
        Icon::Plus => {
            line(&[(0.5, 0.2), (0.5, 0.8)]);
            line(&[(0.2, 0.5), (0.8, 0.5)]);
        }
        Icon::Close => {
            line(&[(0.27, 0.27), (0.73, 0.73)]);
            line(&[(0.73, 0.27), (0.27, 0.73)]);
        }
        Icon::Home => {
            line(&[(0.14, 0.5), (0.5, 0.18), (0.86, 0.5)]);
            line(&[(0.26, 0.42), (0.26, 0.84), (0.74, 0.84), (0.74, 0.42)]);
        }
        Icon::Drive | Icon::Usb => {
            painter.rect_stroke(
                Rect::from_min_max(scaled(rect, 0.12, 0.3), scaled(rect, 0.88, 0.72)),
                2.0,
                stroke,
                egui::StrokeKind::Middle,
            );
            painter.circle_filled(scaled(rect, 0.72, 0.51), 1.2, color);
        }
        Icon::Menu => {
            for x in [0.25, 0.5, 0.75] {
                painter.circle_filled(scaled(rect, x, 0.5), 1.3, color);
            }
        }
        Icon::Hidden => {
            let left = scaled(rect, 0.1, 0.5);
            let right = scaled(rect, 0.9, 0.5);
            for bend in [-0.42_f32, 0.42] {
                let points: Vec<_> = (0..=14)
                    .map(|step| {
                        let t = step as f32 / 14.0;
                        let lift = (t * std::f32::consts::PI).sin() * bend * rect.height() * 0.8;
                        left + (right - left) * t + vec2(0.0, lift)
                    })
                    .collect();
                painter.add(egui::Shape::line(points, stroke));
            }
            painter.circle_filled(scaled(rect, 0.5, 0.5), radius * 0.1, color);
        }
        Icon::Sun => {
            let center = scaled(rect, 0.5, 0.5);
            painter.circle_stroke(center, radius * 0.17, stroke);
            for step in 0..8 {
                let angle = step as f32 * std::f32::consts::FRAC_PI_4;
                let direction = vec2(angle.cos(), angle.sin()) * radius;
                painter.line_segment([center + direction * 0.28, center + direction * 0.4], stroke);
            }
        }
        Icon::Moon => {
            let center = scaled(rect, 0.5, 0.5);
            let points: Vec<_> = (0..=20)
                .map(|step| {
                    let angle = 0.9 + step as f32 / 20.0 * 4.3;
                    center + vec2(angle.cos(), angle.sin()) * radius * 0.32
                })
                .collect();
            let inner: Vec<_> = (0..=20)
                .rev()
                .map(|step| {
                    let angle = 1.3 + step as f32 / 20.0 * 3.5;
                    center + vec2(0.1 * radius, -0.08 * radius) + vec2(angle.cos(), angle.sin()) * radius * 0.22
                })
                .collect();
            let mut outline = points;
            outline.extend(inner);
            let first = outline[0];
            outline.push(first);
            painter.add(egui::Shape::line(outline, stroke));
        }
        Icon::Layers => {
            line(&[(0.5, 0.18), (0.86, 0.38), (0.5, 0.58), (0.14, 0.38), (0.5, 0.18)]);
            line(&[(0.14, 0.62), (0.5, 0.82), (0.86, 0.62)]);
        }
        Icon::Funnel => line(&[(0.14, 0.2), (0.86, 0.2), (0.58, 0.54), (0.58, 0.84), (0.42, 0.74), (0.42, 0.54), (0.14, 0.2)]),
        Icon::Star => line(&[(0.5, 0.12), (0.62, 0.38), (0.9, 0.42), (0.7, 0.62), (0.75, 0.9), (0.5, 0.76), (0.25, 0.9), (0.3, 0.62), (0.1, 0.42), (0.38, 0.38), (0.5, 0.12)]),
        Icon::SplitDown => {
            painter.rect_stroke(Rect::from_min_max(scaled(rect, 0.12, 0.2), scaled(rect, 0.88, 0.8)), 2.0, stroke, egui::StrokeKind::Middle);
            line(&[(0.12, 0.5), (0.88, 0.5)]);
        }
        Icon::Sort => {
            line(&[(0.16, 0.26), (0.84, 0.26)]);
            line(&[(0.16, 0.5), (0.62, 0.5)]);
            line(&[(0.16, 0.74), (0.4, 0.74)]);
        }
        Icon::Save => {
            line(&[(0.5, 0.14), (0.5, 0.64)]);
            line(&[(0.28, 0.44), (0.5, 0.66), (0.72, 0.44)]);
            line(&[(0.18, 0.84), (0.82, 0.84)]);
        }
        Icon::Tree => {
            line(&[(0.26, 0.18), (0.26, 0.78), (0.5, 0.78)]);
            line(&[(0.26, 0.46), (0.5, 0.46)]);
            line(&[(0.26, 0.18), (0.8, 0.18)]);
            line(&[(0.6, 0.46), (0.84, 0.46)]);
            line(&[(0.6, 0.78), (0.84, 0.78)]);
        }
        Icon::Trash => {
            line(&[(0.16, 0.28), (0.84, 0.28)]);
            line(&[(0.26, 0.28), (0.32, 0.86), (0.68, 0.86), (0.74, 0.28)]);
            line(&[(0.4, 0.28), (0.42, 0.14), (0.58, 0.14), (0.6, 0.28)]);
        }
        Icon::Computer => {
            painter.rect_stroke(Rect::from_min_max(scaled(rect, 0.12, 0.18), scaled(rect, 0.88, 0.68)), 2.0, stroke, egui::StrokeKind::Middle);
            line(&[(0.32, 0.84), (0.68, 0.84)]);
            line(&[(0.5, 0.68), (0.5, 0.84)]);
        }
        Icon::Clock => {
            painter.circle_stroke(scaled(rect, 0.5, 0.5), radius * 0.36, stroke);
            line(&[(0.5, 0.26), (0.5, 0.52), (0.68, 0.62)]);
        }
        Icon::Check => line(&[(0.18, 0.54), (0.42, 0.78), (0.84, 0.26)]),
        Icon::Expand => line(&[(0.34, 0.2), (0.68, 0.5), (0.34, 0.8)]),
        Icon::Collapse => line(&[(0.2, 0.34), (0.5, 0.68), (0.8, 0.34)]),
        Icon::Pin => {
            line(&[(0.32, 0.14), (0.68, 0.14)]);
            line(&[(0.4, 0.14), (0.4, 0.4), (0.24, 0.6), (0.76, 0.6), (0.6, 0.4), (0.6, 0.14)]);
            line(&[(0.5, 0.6), (0.5, 0.9)]);
        }
        Icon::Lock => {
            let body = Rect::from_min_max(scaled(rect, 0.22, 0.46), scaled(rect, 0.78, 0.88));
            painter.rect_stroke(body, radius * 0.06, stroke, egui::StrokeKind::Middle);
            let center = scaled(rect, 0.5, 0.46);
            let shackle: Vec<_> = (0..=16)
                .map(|step| {
                    let angle = std::f32::consts::PI * (1.0 + step as f32 / 16.0);
                    center + vec2(angle.cos() * 0.18, angle.sin() * 0.24) * radius
                })
                .collect();
            painter.add(egui::Shape::line(shackle, stroke));
            line(&[(0.5, 0.62), (0.5, 0.72)]);
        }
        Icon::Eject => {
            line(&[(0.5, 0.18), (0.84, 0.58), (0.16, 0.58), (0.5, 0.18)]);
            line(&[(0.16, 0.8), (0.84, 0.8)]);
        }
        Icon::Repo => {
            // Two branches, the usual picture for version control.
            painter.circle_stroke(scaled(rect, 0.3, 0.2), radius * 0.1, stroke);
            painter.circle_stroke(scaled(rect, 0.3, 0.8), radius * 0.1, stroke);
            painter.circle_stroke(scaled(rect, 0.72, 0.32), radius * 0.1, stroke);
            line(&[(0.3, 0.3), (0.3, 0.7)]);
            line(&[(0.72, 0.42), (0.72, 0.5), (0.3, 0.66)]);
        }
        Icon::Gear => {
            let center = scaled(rect, 0.5, 0.5);
            painter.circle_stroke(center, radius * 0.16, stroke);
            painter.circle_stroke(center, radius * 0.32, stroke);
            for step in 0..8 {
                let angle = step as f32 * std::f32::consts::FRAC_PI_4;
                let direction = vec2(angle.cos(), angle.sin()) * radius;
                painter.line_segment([center + direction * 0.32, center + direction * 0.44], Stroke::new(2.0, color));
            }
        }
        Icon::Network => {
            painter.rect_stroke(Rect::from_min_max(scaled(rect, 0.34, 0.12), scaled(rect, 0.66, 0.38)), 1.0, stroke, egui::StrokeKind::Middle);
            painter.rect_stroke(Rect::from_min_max(scaled(rect, 0.08, 0.66), scaled(rect, 0.36, 0.88)), 1.0, stroke, egui::StrokeKind::Middle);
            painter.rect_stroke(Rect::from_min_max(scaled(rect, 0.64, 0.66), scaled(rect, 0.92, 0.88)), 1.0, stroke, egui::StrokeKind::Middle);
            line(&[(0.5, 0.38), (0.5, 0.52)]);
            line(&[(0.22, 0.66), (0.22, 0.52), (0.78, 0.52), (0.78, 0.66)]);
        }
    }
}

pub fn draw_folder(painter: &Painter, rect: Rect, color: Color32) {
    if paint_pack_icon(painter, rect, "folder", color) {
        return;
    }
    let scale = rect.width();
    let tab = Rect::from_min_size(rect.min + vec2(0.0, 0.14 * scale), vec2(0.44 * scale, 0.2 * scale));
    painter.rect_filled(tab, 0.08 * scale, color);
    let body = Rect::from_min_max(rect.min + vec2(0.0, 0.24 * scale), rect.min + vec2(scale, 0.88 * scale));
    painter.rect_filled(body, 0.08 * scale, color);
    let shine = Rect::from_min_max(body.min, pos2(body.max.x, body.min.y + 0.05 * scale));
    painter.rect_filled(shine, 0.0, Color32::from_white_alpha(28));
}

pub fn draw_file(painter: &Painter, rect: Rect, color: Color32, page: Color32) {
    if paint_pack_icon(painter, rect, "file", color) {
        return;
    }
    let scale = rect.width();
    let body = Rect::from_min_max(rect.min + vec2(0.14 * scale, 0.04 * scale), rect.min + vec2(0.86 * scale, 0.96 * scale));
    painter.rect_filled(body, 0.08 * scale, page);
    let corner = Rect::from_min_max(pos2(body.max.x - 0.28 * scale, body.min.y), pos2(body.max.x, body.min.y + 0.28 * scale));
    painter.rect_filled(corner, 0.05 * scale, color);
    let band = Rect::from_min_max(
        pos2(body.min.x + 0.12 * scale, body.max.y - 0.3 * scale),
        pos2(body.max.x - 0.12 * scale, body.max.y - 0.14 * scale),
    );
    painter.rect_filled(band, 0.03 * scale, color);
}

/// The app's own icon: an amber folder on a dark rounded square with a blue marker.
pub fn make_icon(size: u32) -> Vec<u8> {
    let mut pixels = Vec::with_capacity((size * size * 4) as usize);
    let rounded = |x: f32, y: f32, x0: f32, y0: f32, x1: f32, y1: f32, r: f32| -> f32 {
        let dx = (x0 + r - x).max(x - (x1 - r)).max(0.0);
        let dy = (y0 + r - y).max(y - (y1 - r)).max(0.0);
        let outside = (dx * dx + dy * dy).sqrt() - r;
        let box_d = (x0 - x).max(x - x1).max(y0 - y).max(y - y1);
        if dx > 0.0 && dy > 0.0 { outside } else { box_d }
    };
    let cover = |distance: f32, pixel: f32| -> f32 { (0.5 - distance / pixel).clamp(0.0, 1.0) };
    let over = |under: [f32; 4], color: [f32; 3], alpha: f32| -> [f32; 4] {
        let out = alpha + under[3] * (1.0 - alpha);
        if out <= 0.0 {
            return [0.0; 4];
        }
        let mix = |c: f32, u: f32| (c * alpha + u * under[3] * (1.0 - alpha)) / out;
        [mix(color[0], under[0]), mix(color[1], under[1]), mix(color[2], under[2]), out]
    };
    let pixel = 1.0 / size as f32;
    for row in 0..size {
        for column in 0..size {
            let x = (column as f32 + 0.5) * pixel;
            let y = (row as f32 + 0.5) * pixel;
            let mut out = [0.0_f32; 4];
            out = over(out, [0.106, 0.11, 0.137], cover(rounded(x, y, 0.06, 0.06, 0.94, 0.94, 0.2), pixel));
            let amber = [0.898, 0.71, 0.404];
            out = over(out, amber, cover(rounded(x, y, 0.2, 0.28, 0.5, 0.45, 0.04), pixel));
            out = over(out, amber, cover(rounded(x, y, 0.2, 0.36, 0.8, 0.76, 0.05), pixel));
            let dot = ((x - 0.68).powi(2) + (y - 0.62).powi(2)).sqrt() - 0.075;
            out = over(out, [0.357, 0.608, 1.0], cover(dot, pixel));
            pixels.extend(out.map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8));
        }
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_real_font_files_are_accepted() {
        assert!(looks_like_a_font(&[0, 1, 0, 0, 9]));
        assert!(looks_like_a_font(b"OTTO...."));
        assert!(looks_like_a_font(b"ttcf...."));
        assert!(!looks_like_a_font(b"<html>"));
        assert!(!looks_like_a_font(b""));
    }

    #[test]
    fn the_fonts_carried_for_ledger_are_real_fonts() {
        assert!(looks_like_a_font(GEIST));
        assert!(looks_like_a_font(GEIST_MONO));
    }

    #[test]
    fn every_scheme_in_the_list_is_really_there() {
        let fallback = scheme_named("no such scheme").list;
        for name in SCHEMES.iter().filter(|name| **name != "Harbor") {
            assert_ne!(scheme_named(name).list, fallback, "{name}");
        }
    }

    #[test]
    fn carbon_is_flat_and_square_in_both_schemes() {
        let (dark, light) = (scheme_named("Carbon Dark"), scheme_named("Carbon Light"));
        assert!(dark.flat && dark.dark && light.flat && !light.dark);
        for palette in [dark, light] {
            assert!(palette.radius <= 2.0 && palette.lift == 0.0 && palette.panel_radius() == 0.0);
        }
        assert!(!scheme_named("Ledger Dark").flat);
        assert_eq!(STYLES[0].name, "Carbon");
    }

    #[test]
    fn every_colour_in_settings_can_be_changed() {
        let mut palette = Palette::dark();
        for name in CUSTOM_COLORS {
            assert!(color_of(&mut palette, name).is_some(), "{name}");
        }
    }
}

#[cfg(test)]
mod pack_tests {
    use super::*;

    const ALL: &[Icon] = &[
        Icon::Back, Icon::Forward, Icon::Up, Icon::Reload, Icon::Search, Icon::Split, Icon::List, Icon::Grid, Icon::Preview,
        Icon::Plus, Icon::Close, Icon::Home, Icon::Drive, Icon::Menu, Icon::Hidden, Icon::Sun, Icon::Moon, Icon::Layers,
        Icon::Funnel, Icon::Star, Icon::SplitDown, Icon::Sort, Icon::Save, Icon::Tree, Icon::Trash, Icon::Computer, Icon::Clock,
        Icon::Check, Icon::Expand, Icon::Collapse, Icon::Network, Icon::Gear, Icon::Repo, Icon::Eject, Icon::Pin, Icon::Lock, Icon::Usb,
    ];
    const KINDS: &[&str] = &["folder", "file", "image", "video", "audio", "archive", "document", "code", "app"];

    /// Every pack offered has every icon Waypoint draws, and each one draws something.
    #[test]
    fn every_pack_has_every_icon() {
        let packs = pack_icons();
        for (name, key) in ICON_PACKS.iter().skip(1) {
            let pack = packs.get(*key).unwrap_or_else(|| panic!("{name} is missing"));
            for slot in ALL.iter().map(|icon| icon_slot(*icon)).chain(KINDS.iter().copied()) {
                let (body, width, height) = pack.get(slot).unwrap_or_else(|| panic!("{name} has no {slot}"));
                let image = rasterize_icon(body, *width, *height, 32).unwrap_or_else(|| panic!("{name} {slot} won't draw"));
                assert!(image.pixels.iter().any(|pixel| pixel.a() > 0), "{name} {slot} draws nothing");
            }
        }
    }

    /// Each style's light and dark schemes exist and are what they say.
    #[test]
    fn styles_pair_a_light_and_a_dark_scheme() {
        for style in STYLES {
            assert!(SCHEMES.contains(&style.light) && SCHEMES.contains(&style.dark), "{}", style.name);
            assert!(!scheme_named(style.light).dark && scheme_named(style.dark).dark, "{}", style.name);
        }
    }
}
