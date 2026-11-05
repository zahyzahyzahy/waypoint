//! macOS only: the system's own Quick Look panel, the one Finder opens with the space bar.
//!
//! The panel looks along the window's chain of responders for something willing to control it, so
//! a small object joins that chain. It also supplies the items and hears the panel's key presses.

use std::cell::RefCell;
use std::path::PathBuf;
use std::ptr;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Mutex, OnceLock};

use eframe::egui;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, NSObject};
use objc2::{define_class, msg_send, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSApplication, NSResponder};
use objc2_foundation::{NSString, NSURL};

// The panel's class lives in this framework.
#[link(name = "Quartz", kind = "framework")]
unsafe extern "C" {}

static ITEMS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static MOVE: AtomicIsize = AtomicIsize::new(0);
static WAKE: OnceLock<egui::Context> = OnceLock::new();

/// What an arrow key asks for: a step along a row, or a whole row up or down.
pub const ROW_UP: isize = -1000;
pub const ROW_DOWN: isize = 1000;

const KEY_DOWN: usize = 10;
const SPACE: u16 = 49;
const LEFT: u16 = 123;
const RIGHT: u16 = 124;
const DOWN: u16 = 125;
const UP: u16 = 126;

fn url_of_item(index: isize) -> Option<Retained<NSURL>> {
    let items = ITEMS.lock().ok()?;
    let path = items.get(usize::try_from(index).ok()?)?;
    Some(NSURL::fileURLWithPath(&NSString::from_str(path)))
}

define_class!(
    #[unsafe(super(NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "WaypointQuickLookController"]
    struct Controller;

    impl Controller {
        #[unsafe(method(acceptsPreviewPanelControl:))]
        fn accepts_control(&self, _panel: *mut AnyObject) -> Bool {
            Bool::YES
        }

        #[unsafe(method(beginPreviewPanelControl:))]
        fn begin_control(&self, panel: *mut AnyObject) {
            unsafe {
                let _: () = msg_send![panel, setDataSource: self];
                let _: () = msg_send![panel, setDelegate: self];
            }
        }

        #[unsafe(method(endPreviewPanelControl:))]
        fn end_control(&self, panel: *mut AnyObject) {
            unsafe {
                let _: () = msg_send![panel, setDataSource: ptr::null_mut::<AnyObject>()];
                let _: () = msg_send![panel, setDelegate: ptr::null_mut::<AnyObject>()];
            }
        }

        #[unsafe(method(numberOfPreviewItemsInPreviewPanel:))]
        fn item_count(&self, _panel: *mut AnyObject) -> isize {
            ITEMS.lock().map_or(0, |items| items.len() as isize)
        }

        #[unsafe(method_id(previewPanel:previewItemAtIndex:))]
        fn item_at(&self, _panel: *mut AnyObject, index: isize) -> Option<Retained<NSURL>> {
            url_of_item(index)
        }

        // Space closes the panel and arrows move through the list, as they do in Finder. Everything
        // else, such as Esc, is left for the panel.
        #[unsafe(method(previewPanel:handleEvent:))]
        fn handle_event(&self, panel: *mut AnyObject, event: *mut AnyObject) -> Bool {
            unsafe {
                let kind: usize = msg_send![event, type];
                if kind != KEY_DOWN {
                    return Bool::NO;
                }
                let key: u16 = msg_send![event, keyCode];
                let step = match key {
                    SPACE => {
                        let _: () = msg_send![panel, orderOut: ptr::null_mut::<AnyObject>()];
                        return Bool::YES;
                    }
                    LEFT => -1,
                    RIGHT => 1,
                    UP => ROW_UP,
                    DOWN => ROW_DOWN,
                    _ => return Bool::NO,
                };
                MOVE.store(step, Ordering::Relaxed);
                if let Some(ctx) = WAKE.get() {
                    ctx.request_repaint();
                }
                Bool::YES
            }
        }
    }
);

impl Controller {
    fn new(mtm: MainThreadMarker) -> Retained<Controller> {
        let this = Self::alloc(mtm).set_ivars(());
        unsafe { msg_send![super(this), init] }
    }
}

thread_local! {
    static CONTROLLER: RefCell<Option<Retained<Controller>>> = const { RefCell::new(None) };
}

fn panel() -> Option<*mut AnyObject> {
    let class = AnyClass::get(c"QLPreviewPanel")?;
    let panel: *mut AnyObject = unsafe { msg_send![class, sharedPreviewPanel] };
    (!panel.is_null()).then_some(panel)
}

fn set_items(paths: &[PathBuf]) {
    if let Ok(mut items) = ITEMS.lock() {
        *items = paths.iter().map(|path| path.to_string_lossy().into_owned()).collect();
    }
}

pub fn is_open() -> bool {
    panel().is_some_and(|panel| {
        let visible: Bool = unsafe { msg_send![panel, isVisible] };
        visible.as_bool()
    })
}

/// Opens the panel on these items, or closes it if it's open. False means the system's panel
/// couldn't be used, so the caller should try something else.
pub fn toggle(paths: &[PathBuf], ctx: &egui::Context) -> bool {
    let _ = WAKE.set(ctx.clone());
    let (Some(mtm), Some(panel)) = (MainThreadMarker::new(), panel()) else { return false };
    if is_open() {
        unsafe {
            let _: () = msg_send![panel, orderOut: ptr::null_mut::<AnyObject>()];
        }
        return true;
    }
    let app = NSApplication::sharedApplication(mtm);
    let Some(window) = app.keyWindow().or_else(|| app.mainWindow()) else { return false };
    set_items(paths);
    CONTROLLER.with(|cell| {
        let mut cell = cell.borrow_mut();
        let controller = cell.get_or_insert_with(|| Controller::new(mtm));
        unsafe { window.setNextResponder(Some(controller)) };
    });
    unsafe {
        let _: () = msg_send![panel, updateController];
        let _: () = msg_send![panel, reloadData];
        let _: () = msg_send![panel, makeKeyAndOrderFront: ptr::null_mut::<AnyObject>()];
    }
    true
}

/// Shows these items instead, if the panel is open.
pub fn show_items(paths: &[PathBuf]) {
    if let Some(panel) = panel() {
        if is_open() {
            set_items(paths);
            unsafe {
                let _: () = msg_send![panel, reloadData];
            }
        }
    }
}

/// The arrow key pressed in the panel since this was last asked, if any.
pub fn take_move() -> isize {
    MOVE.swap(0, Ordering::Relaxed)
}
