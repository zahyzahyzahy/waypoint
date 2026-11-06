//! Colours, fonts and the small icons, all drawn in code so they stay sharp at any size.

use std::path::Path;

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
pub const SCHEMES: &[&str] = &["Mac Dark", "Mac Light", "Harbor", "Slate", "Lagoon", "Midnight", "Paper", "Sand"];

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

/// How wide the Mac's three window buttons are, and how tall the bar they sit in, in screen points.
pub const MAC_BUTTONS_W: f32 = 78.0;
pub const MAC_TITLE_H: f32 = 28.0;

/// How long things take to ease between states, in seconds.
pub const ANIMATION_TIME: f32 = 0.14;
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
    palette
}

pub fn apply_settings(settings: &Settings, palette: &Palette, ctx: &egui::Context) {
    ctx.set_zoom_factor(settings.ui_scale());
    let animations = settings.animations;
    let tooltips = settings.tooltips;
    ctx.all_styles_mut(|style| {
        style.animation_time = if animations { ANIMATION_TIME } else { 0.0 };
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

/// Uses the chosen fonts, or the system's own, falling back to egui's built-in font.
pub fn install_fonts(ctx: &egui::Context, settings: &Settings) {
    // Starts from nothing, so that a font chosen earlier doesn't linger.
    ctx.set_fonts(egui::FontDefinitions::default());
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
    if let Some(bytes) = first_font(&settings.ui_font, MAIN_FONTS) {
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
    if let Some(bytes) = first_font(&settings.mono_font, TEXT_FONTS) {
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
}

fn scaled(rect: Rect, x: f32, y: f32) -> egui::Pos2 {
    pos2(rect.left() + x * rect.width(), rect.top() + y * rect.height())
}

pub fn draw_icon(painter: &Painter, rect: Rect, icon: Icon, color: Color32) {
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
        Icon::Drive => {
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
    let scale = rect.width();
    let tab = Rect::from_min_size(rect.min + vec2(0.0, 0.14 * scale), vec2(0.44 * scale, 0.2 * scale));
    painter.rect_filled(tab, 0.08 * scale, color);
    let body = Rect::from_min_max(rect.min + vec2(0.0, 0.24 * scale), rect.min + vec2(scale, 0.88 * scale));
    painter.rect_filled(body, 0.08 * scale, color);
    let shine = Rect::from_min_max(body.min, pos2(body.max.x, body.min.y + 0.05 * scale));
    painter.rect_filled(shine, 0.0, Color32::from_white_alpha(28));
}

pub fn draw_file(painter: &Painter, rect: Rect, color: Color32, page: Color32) {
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
    fn every_scheme_in_the_list_is_really_there() {
        let fallback = scheme_named("no such scheme").list;
        for name in SCHEMES.iter().filter(|name| **name != "Harbor") {
            assert_ne!(scheme_named(name).list, fallback, "{name}");
        }
    }

    #[test]
    fn every_colour_in_settings_can_be_changed() {
        let mut palette = Palette::dark();
        for name in CUSTOM_COLORS {
            assert!(color_of(&mut palette, name).is_some(), "{name}");
        }
    }
}
