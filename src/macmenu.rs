//! macOS only: the menu bar at the top of the screen.

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver};

use eframe::egui::{self, Key};
use muda::accelerator::{Accelerator, Code, Modifiers};
use muda::{AboutMetadata, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu};

use crate::app::Action;
use crate::commands::{command_of, Keymap};

pub struct MacMenu {
    _menu: Menu,
    actions: HashMap<MenuId, Action>,
    events: Receiver<MenuId>,
}

/// Keys that text boxes need for themselves, so a menu must never take them first.
fn text_keys(key: Key) -> bool {
    matches!(key, Key::A | Key::C | Key::V | Key::X | Key::Z)
}

fn code_for(key: Key) -> Option<Code> {
    Some(match key {
        Key::A => Code::KeyA, Key::B => Code::KeyB, Key::C => Code::KeyC, Key::D => Code::KeyD, Key::E => Code::KeyE,
        Key::F => Code::KeyF, Key::G => Code::KeyG, Key::H => Code::KeyH, Key::I => Code::KeyI, Key::J => Code::KeyJ,
        Key::K => Code::KeyK, Key::L => Code::KeyL, Key::M => Code::KeyM, Key::N => Code::KeyN, Key::O => Code::KeyO,
        Key::P => Code::KeyP, Key::Q => Code::KeyQ, Key::R => Code::KeyR, Key::S => Code::KeyS, Key::T => Code::KeyT,
        Key::U => Code::KeyU, Key::V => Code::KeyV, Key::W => Code::KeyW, Key::X => Code::KeyX, Key::Y => Code::KeyY,
        Key::Z => Code::KeyZ,
        Key::Num0 => Code::Digit0, Key::Num1 => Code::Digit1, Key::Num2 => Code::Digit2, Key::Num3 => Code::Digit3,
        Key::Num4 => Code::Digit4, Key::Num5 => Code::Digit5, Key::Num6 => Code::Digit6, Key::Num7 => Code::Digit7,
        Key::Num8 => Code::Digit8, Key::Num9 => Code::Digit9,
        Key::Comma => Code::Comma, Key::Equals => Code::Equal, Key::Minus => Code::Minus,
        Key::OpenBracket => Code::BracketLeft, Key::CloseBracket => Code::BracketRight,
        Key::ArrowUp => Code::ArrowUp, Key::ArrowDown => Code::ArrowDown,
        _ => return None,
    })
}

/// The first key for a command that's safe for the menu to show and catch.
fn accelerator_for(keymap: &Keymap, action: Action) -> Option<Accelerator> {
    let command = command_of(action)?;
    keymap.keys_for(command).into_iter().find_map(|binding| {
        if !binding.modifiers.command || text_keys(binding.key) {
            return None;
        }
        let mut modifiers = Modifiers::SUPER;
        if binding.modifiers.shift {
            modifiers |= Modifiers::SHIFT;
        }
        if binding.modifiers.ctrl {
            modifiers |= Modifiers::CONTROL;
        }
        if binding.modifiers.alt {
            modifiers |= Modifiers::ALT;
        }
        Some(Accelerator::new(Some(modifiers), code_for(binding.key)?))
    })
}

struct Builder<'a> {
    keymap: &'a Keymap,
    actions: HashMap<MenuId, Action>,
}

impl Builder<'_> {
    fn add(&mut self, menu: &Submenu, label: &str, action: Action) {
        let item = MenuItem::new(label, true, accelerator_for(self.keymap, action));
        self.actions.insert(item.id().clone(), action);
        let _ = menu.append(&item);
    }

    fn submenu(&mut self, title: &str, items: &[Option<(&str, Action)>]) -> Submenu {
        let menu = Submenu::new(title, true);
        for item in items {
            match item {
                Some((label, action)) => self.add(&menu, label, *action),
                None => {
                    let _ = menu.append(&PredefinedMenuItem::separator());
                }
            }
        }
        menu
    }
}

impl MacMenu {
    pub fn install(keymap: &Keymap, ctx: &egui::Context) -> MacMenu {
        use Action as A;
        let mut build = Builder { keymap, actions: HashMap::new() };
        let bar = Menu::new();

        let app_menu = Submenu::new("Waypoint", true);
        let about = AboutMetadata { name: Some("Waypoint".to_owned()), version: Some(env!("CARGO_PKG_VERSION").to_owned()), ..Default::default() };
        let _ = app_menu.append(&PredefinedMenuItem::about(Some("About Waypoint"), Some(about)));
        let _ = app_menu.append(&PredefinedMenuItem::separator());
        build.add(&app_menu, "Settings…", A::Options);
        let _ = app_menu.append(&PredefinedMenuItem::separator());
        let _ = app_menu.append(&PredefinedMenuItem::services(None));
        let _ = app_menu.append(&PredefinedMenuItem::separator());
        let _ = app_menu.append(&PredefinedMenuItem::hide(None));
        let _ = app_menu.append(&PredefinedMenuItem::hide_others(None));
        let _ = app_menu.append(&PredefinedMenuItem::show_all(None));
        let _ = app_menu.append(&PredefinedMenuItem::separator());
        // Closing the normal way lets the session and settings save first.
        let quit = MenuItem::new("Quit Waypoint", true, Some(Accelerator::new(Some(Modifiers::SUPER), Code::KeyQ)));
        build.actions.insert(quit.id().clone(), A::CloseWindow);
        let _ = app_menu.append(&quit);

        let file = build.submenu("File", &[
            Some(("New Tab", A::NewTab)),
            Some(("New Window", A::TabToWindow)),
            Some(("New Folder", A::NewFolder)),
            Some(("New Folder with Selection", A::NewFolderWithSelection)),
            Some(("New File", A::NewFile)),
            None,
            Some(("Open", A::Open)),
            Some(("Open With…", A::OpenWith)),
            Some(("Quick Look", A::QuickLook)),
            Some(("Show in Finder", A::Reveal)),
            None,
            Some(("Get Info", A::Properties)),
            Some(("Rename", A::Rename)),
            Some(("Rename Many…", A::BatchRename)),
            Some(("Find and Replace in Names…", A::FindReplaceNames)),
            Some(("Compress", A::Compress)),
            Some(("Make Alias", A::MakeShortcut)),
            Some(("Share…", A::ShareFiles)),
            Some(("Move to Trash", A::Trash)),
            Some(("Eject", A::EjectDrive)),
            None,
            Some(("Connect to Shared Folder…", A::ConnectShare)),
            Some(("Transfers", A::ShowTransfers)),
            Some(("Checksums…", A::Checksums)),
            Some(("Find Duplicates…", A::FindDuplicates)),
            Some(("Organize Files…", A::Organize)),
            Some(("What's Using Space…", A::DiskUsage)),
            Some(("Search Index…", A::IndexSettings)),
            None,
            Some(("Pin Tab", A::TogglePinTab)),
            Some(("Close Tab", A::CloseTab)),
        ]);
        let edit = build.submenu("Edit", &[
            Some(("Undo", A::Undo)),
            None,
            Some(("Cut", A::Cut)),
            Some(("Copy", A::Copy)),
            Some(("Copy Path", A::CopyPath)),
            Some(("Copy Name", A::CopyName)),
            Some(("Paste", A::Paste)),
            Some(("Duplicate", A::Duplicate)),
            None,
            Some(("Select All", A::SelectAll)),
            Some(("Select None", A::SelectNone)),
            Some(("Invert Selection", A::InvertSelection)),
            Some(("Select Same Type", A::SelectSameType)),
            Some(("Select by Pattern…", A::SelectPattern)),
            Some(("Compare with Next Panel", A::ComparePanels)),
            Some(("Compare and Sync…", A::SyncPanels)),
            None,
            Some(("Filter", A::FocusFilter)),
            Some(("Search Subfolders", A::ToggleSubfolders)),
            Some(("Search Whole Drives", A::SearchDrives)),
            Some(("Search the Index", A::SearchIndex)),
        ]);
        let view = build.submenu("View", &[
            Some(("Details", A::ViewDetails)),
            Some(("Tree", A::ViewTree)),
            Some(("List", A::ViewList)),
            Some(("Medium Icons", A::ViewMedium)),
            Some(("Large Icons", A::ViewLarge)),
            Some(("Extra Large Icons", A::ViewHuge)),
            None,
            Some(("Sidebar", A::ToggleSidebar)),
            Some(("Inspector", A::ToggleInspector)),
            Some(("Hidden Files", A::ToggleHidden)),
            None,
            Some(("Zoom In", A::UiZoomIn)),
            Some(("Zoom Out", A::UiZoomOut)),
            Some(("Actual Size", A::UiZoomReset)),
            Some(("Bigger Icons", A::ZoomIn)),
            Some(("Smaller Icons", A::ZoomOut)),
            None,
            Some(("Split Right", A::SplitRight)),
            Some(("Split Below", A::SplitBottom)),
            Some(("Switch Workspace…", A::LoadLayout)),
            Some(("Save Workspace…", A::SaveLayout)),
            None,
            Some(("Enter Full Screen", A::Fullscreen)),
        ]);
        let go = build.submenu("Go", &[
            Some(("Back", A::Back)),
            Some(("Forward", A::Forward)),
            Some(("Enclosing Folder", A::Up)),
            None,
            Some(("Go to Folder…", A::GoTo)),
            Some(("Computer", A::OpenComputer)),
            Some(("Home", A::GoHome)),
            Some(("Desktop", A::GoDesktop)),
            Some(("Documents", A::GoDocuments)),
            Some(("Downloads", A::GoDownloads)),
            Some(("Applications", A::GoApplications)),
            Some(("Trash", A::OpenTrash)),
            Some(("GitHub", A::OpenGitHub)),
            None,
            Some(("Bookmark This Folder", A::ToggleBookmark)),
        ]);
        let window = Submenu::new("Window", true);
        let _ = window.append(&PredefinedMenuItem::minimize(None));
        let _ = window.append(&PredefinedMenuItem::maximize(None));
        window.set_as_windows_menu_for_nsapp();
        let help = build.submenu("Help", &[Some(("All Commands", A::Commands)), Some(("Privacy Settings…", A::OpenPrivacySettings))]);
        help.set_as_help_menu_for_nsapp();

        let _ = bar.append_items(&[&app_menu, &file, &edit, &view, &go, &window, &help]);
        bar.init_for_nsapp();

        let (tx, events) = mpsc::channel();
        let wake = ctx.clone();
        MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
            let _ = tx.send(event.id);
            wake.request_repaint();
        }));
        MacMenu { _menu: bar, actions: build.actions, events }
    }

    /// The commands chosen from the menu since this was last asked.
    pub fn chosen(&self) -> Vec<Action> {
        self.events.try_iter().filter_map(|id| self.actions.get(&id).copied()).collect()
    }
}
