#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod animation;
mod app;
mod apps;
mod archive;
mod commands;
mod decode;
#[cfg(target_os = "macos")]
mod decode_mac;
#[cfg(windows)]
mod decode_win;
mod diskuse;
mod doctext;
mod dsstore;
mod fsextra;
mod fsguard;
mod fsops;
mod github;
mod hashing;
mod highlight;
mod history;
mod instances;
mod index;
mod jsontree;
#[cfg(target_os = "macos")]
mod macblur;
#[cfg(target_os = "macos")]
mod macfinder;
mod rename;
mod render;
mod resize;
mod keys;
#[cfg(target_os = "macos")]
mod macmenu;
mod media;
mod menu;
mod motion;
mod network;
mod organize;
mod own;
mod player;
mod pane;
mod preview;
#[cfg(target_os = "macos")]
mod quicklook;
mod remote;
mod settings;
mod sharp;
mod sync;
mod table;
#[cfg(windows)]
mod shellmenu;
mod system;
#[cfg(debug_assertions)]
mod testdrive;
mod theme;
mod thumbjobs;
mod thumbstore;
mod timings;
mod ui;
mod update;
mod view;

use std::path::PathBuf;
use std::time::Duration;

use eframe::egui;

fn main() -> eframe::Result {
    timings::mark_launch();
    // Started by ssh to fetch a password for a remote connection: do only that.
    if let Some(variable) = std::env::var_os(remote::ASKPASS_VARIABLE) {
        std::process::exit(remote::answer_askpass(&variable.to_string_lossy()));
    }
    // Noted before anything can move it.
    let _ = update::program();
    // Other running Waypoints learn this one is here, so they leave its work in progress alone.
    instances::announce();
    let mut options = app::Options { screenshot: None, start_dir: None };
    let mut updated_from = None;
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--screenshot" {
            let Some(file) = args.next() else {
                eprintln!("--screenshot needs a file name");
                std::process::exit(2);
            };
            options.screenshot = Some(PathBuf::from(file));
        } else if arg == "--export-icon" {
            // Used by the Mac packaging script to make the app's icon.
            let Some(file) = args.next() else {
                eprintln!("--export-icon needs a file name");
                std::process::exit(2);
            };
            let picture = image::RgbaImage::from_raw(1024, 1024, theme::make_icon(1024)).expect("icon size");
            if let Err(error) = picture.save(&file) {
                eprintln!("Couldn't save the icon: {error}");
                std::process::exit(1);
            }
            return Ok(());
        } else if arg == update::FROM_ARGUMENT {
            updated_from = args.next().map(PathBuf::from);
        } else {
            let path = PathBuf::from(arg);
            if path.is_dir() || crate::archive::is_archive_file(&path) || crate::remote::is_remote(&path) {
                options.start_dir = Some(path);
            }
        }
    }

    if updated_from.is_some_and(|old| !update::take_over(&old)) {
        return Ok(());
    }

    let taking_picture = options.screenshot.is_some();
    if taking_picture {
        // A picture run must always end, even if the window can never be drawn.
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_secs(120));
            eprintln!("Gave up waiting for the window to draw");
            std::process::exit(3);
        });
    }

    let icon = egui::IconData { rgba: theme::make_icon(128), width: 128, height: 128 };
    let viewport = egui::ViewportBuilder::default()
        .with_title("Waypoint")
        .with_app_id("waypoint")
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([640.0, 400.0])
        .with_icon(icon);
    // On a Mac the window's content runs up behind the title bar, as Finder's does.
    #[cfg(target_os = "macos")]
    // See-through, so the Glass style can show the system's blur behind it. Other styles paint
    // every pixel solid, so they look as before.
    let viewport = viewport.with_fullsize_content_view(true).with_titlebar_shown(false).with_title_shown(false).with_transparent(!taking_picture);
    // On Windows there's no title bar: the tabs run to the top, with the window's buttons at their end.
    #[cfg(windows)]
    let viewport = viewport.with_decorations(false);
    let choice = render::first_choice(std::env::var(render::VARIABLE).ok().as_deref());
    match run(choice, false, viewport.clone(), options.clone(), taking_picture) {
        Err(error) if render::should_fall_back(choice, render::app_created()) => {
            // The modern renderer couldn't start (no usable Metal, DirectX or Vulkan): OpenGL, as before.
            eprintln!("Couldn't start with the modern renderer ({error}); starting with OpenGL");
            run(render::Choice::OpenGl, true, viewport, options, taking_picture)
        }
        result => result,
    }
}

/// Opens the window with the given renderer and runs until it closes. `fell_back` says this is
/// the second try, after the modern renderer couldn't start.
fn run(
    choice: render::Choice,
    fell_back: bool,
    viewport: egui::ViewportBuilder,
    options: app::Options,
    taking_picture: bool,
) -> eframe::Result {
    let mut native = eframe::NativeOptions {
        viewport,
        persist_window: !taking_picture,
        persistence_path: own::settings_file(),
        renderer: match choice {
            render::Choice::Modern => eframe::Renderer::Wgpu,
            render::Choice::OpenGl => eframe::Renderer::Glow,
        },
        ..Default::default()
    };
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut native.wgpu_options.wgpu_setup {
        use eframe::wgpu::{Backends, PowerPreference};
        setup.instance_descriptor.backends = render::modern_backends(Backends::from_env());
        setup.power_preference = render::modern_power(PowerPreference::from_env());
    }
    eframe::run_native(
        "Waypoint",
        native,
        Box::new(move |cc| {
            render::note_app_created();
            let backend = cc.wgpu_render_state.as_ref().map(|state| render::backend_name(state.adapter.get_info().backend));
            render::set_in_use(render::label(backend, fell_back));
            Ok(Box::new(app::App::new(cc, options)))
        }),
    )
}
