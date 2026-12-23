//! Which renderer draws the window: the modern one (Metal, DirectX 12 or Vulkan, through wgpu)
//! where it starts, and OpenGL where it doesn't.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

/// The renderer to start with.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Choice {
    /// Metal, DirectX 12 or Vulkan, through wgpu.
    Modern,
    OpenGl,
}

/// The environment variable that forces OpenGL when set to `gl`, for testing and support.
pub const VARIABLE: &str = "WAYPOINT_RENDERER";

/// What to try first, given the value of [`VARIABLE`]. Only `gl` (in any letter case, spaces
/// around it ignored) asks for OpenGL.
pub fn first_choice(variable: Option<&str>) -> Choice {
    match variable {
        Some(value) if value.trim().eq_ignore_ascii_case("gl") => Choice::OpenGl,
        _ => Choice::Modern,
    }
}

/// Whether a start that failed should be tried again with OpenGL: only when the modern renderer
/// was the one tried and the app never came to exist. A run that began and then ended badly is
/// not started again, and neither is OpenGL itself.
pub fn should_fall_back(tried: Choice, app_created: bool) -> bool {
    tried == Choice::Modern && !app_created
}

/// The name shown for what's drawing. `modern_backend` is the graphics system wgpu chose, when
/// wgpu is drawing.
pub fn label(modern_backend: Option<&str>, fell_back: bool) -> String {
    match (modern_backend, fell_back) {
        (Some(name), _) => name.to_owned(),
        (None, false) => "OpenGL".to_owned(),
        (None, true) => "OpenGL (fallback)".to_owned(),
    }
}

static IN_USE: OnceLock<String> = OnceLock::new();
static APP_CREATED: AtomicBool = AtomicBool::new(false);

/// Remembers what's drawing, for this run.
pub fn set_in_use(label: String) {
    let _ = IN_USE.set(label);
}

/// What's drawing this run. Shown by the timings overlay and in Settings.
pub fn in_use() -> String {
    IN_USE.get().cloned().unwrap_or_else(|| "OpenGL".to_owned())
}

/// Called once the renderer has started and the app is about to be made.
pub fn note_app_created() {
    APP_CREATED.store(true, Ordering::Relaxed);
}

pub fn app_created() -> bool {
    APP_CREATED.load(Ordering::Relaxed)
}

/// The graphics systems the modern renderer may use: Metal, DirectX 12 and Vulkan, and not wgpu's
/// own OpenGL, so that a machine with none of them gets the OpenGL renderer Waypoint has always
/// had. `asked` is what wgpu's `WGPU_BACKEND` variable names, if it's set.
pub fn modern_backends(asked: Option<eframe::wgpu::Backends>) -> eframe::wgpu::Backends {
    asked.unwrap_or(eframe::wgpu::Backends::PRIMARY)
}

/// Which graphics card to use where there are two: the one that saves power, since a file manager
/// has no need to wake the other and keep it awake. `asked` is wgpu's `WGPU_POWER_PREF`, if set.
pub fn modern_power(asked: Option<eframe::wgpu::PowerPreference>) -> eframe::wgpu::PowerPreference {
    asked.unwrap_or(eframe::wgpu::PowerPreference::LowPower)
}

/// The plain name of a graphics system wgpu can draw with.
pub fn backend_name(backend: eframe::wgpu::Backend) -> &'static str {
    use eframe::wgpu::Backend;
    match backend {
        Backend::Metal => "Metal",
        Backend::Dx12 => "DirectX 12",
        Backend::Vulkan => "Vulkan",
        Backend::Gl => "OpenGL (through wgpu)",
        _ => "wgpu",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_gl_forces_opengl() {
        assert_eq!(first_choice(None), Choice::Modern);
        assert_eq!(first_choice(Some("gl")), Choice::OpenGl);
        assert_eq!(first_choice(Some(" GL ")), Choice::OpenGl);
        assert_eq!(first_choice(Some("")), Choice::Modern);
        assert_eq!(first_choice(Some("metal")), Choice::Modern);
    }

    #[test]
    fn falls_back_only_from_modern_before_the_app_exists() {
        assert!(should_fall_back(Choice::Modern, false));
        assert!(!should_fall_back(Choice::Modern, true));
        assert!(!should_fall_back(Choice::OpenGl, false));
        assert!(!should_fall_back(Choice::OpenGl, true));
    }

    #[test]
    fn names_what_is_drawing() {
        assert_eq!(label(Some("Metal"), false), "Metal");
        assert_eq!(label(None, false), "OpenGL");
        assert_eq!(label(None, true), "OpenGL (fallback)");
    }

    #[test]
    fn the_modern_renderer_leaves_opengl_to_the_fallback() {
        use eframe::wgpu::Backends;
        let chosen = modern_backends(None);
        assert!(chosen.contains(Backends::METAL | Backends::DX12 | Backends::VULKAN));
        assert!(!chosen.intersects(Backends::GL));
        // Asking for particular ones (wgpu's own WGPU_BACKEND) is still honoured.
        assert_eq!(modern_backends(Some(Backends::GL)), Backends::GL);
    }

    #[test]
    fn the_modern_renderer_prefers_the_graphics_card_that_saves_power() {
        use eframe::wgpu::PowerPreference;
        assert_eq!(modern_power(None), PowerPreference::LowPower);
        assert_eq!(modern_power(Some(PowerPreference::HighPerformance)), PowerPreference::HighPerformance);
    }

    #[test]
    fn opengl_inside_the_modern_renderer_is_named_apart() {
        assert_eq!(backend_name(eframe::wgpu::Backend::Gl), "OpenGL (through wgpu)");
        assert_eq!(backend_name(eframe::wgpu::Backend::Metal), "Metal");
    }
}
