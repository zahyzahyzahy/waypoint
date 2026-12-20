//! The Glass style's frosted backing: the Mac's own blur of whatever is behind the window.
//!
//! The window is see-through, and a system blur view sits in the window's frame just behind the
//! view Waypoint draws into. Where Waypoint paints with see-through colours, the blur shows.
//! It goes beside Waypoint's view rather than inside it: anything inside would be drawn on top.

use std::cell::RefCell;

use objc2::rc::Retained;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSAutoresizingMaskOptions, NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView, NSWindowOrderingMode};

thread_local! {
    static BLUR: RefCell<Option<Retained<NSVisualEffectView>>> = const { RefCell::new(None) };
}

/// Puts the blur behind the window, or takes it away. Call from the window's own thread.
/// Returns whether the blur is now there.
pub fn set(on: bool) -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return false };
    BLUR.with(|blur| {
        let mut blur = blur.borrow_mut();
        if !on {
            if let Some(view) = blur.take() {
                view.removeFromSuperview();
            }
            return false;
        }
        if blur.is_some() {
            return true;
        }
        let app = NSApplication::sharedApplication(mtm);
        let Some(window) = app.mainWindow().or_else(|| app.keyWindow()).or_else(|| app.windows().firstObject()) else { return false };
        let Some(content) = window.contentView() else { return false };
        // The window's frame view, which holds the content view and the title bar.
        let Some(frame) = (unsafe { content.superview() }) else { return false };
        let view = NSVisualEffectView::initWithFrame(mtm.alloc(), frame.bounds());
        view.setMaterial(NSVisualEffectMaterial::UnderWindowBackground);
        view.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
        view.setState(NSVisualEffectState::FollowsWindowActiveState);
        view.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
        frame.addSubview_positioned_relativeTo(&view, NSWindowOrderingMode::Below, Some(&content));
        *blur = Some(view);
        true
    })
}
