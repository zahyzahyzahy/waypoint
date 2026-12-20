//! macOS only: what Finder's menu offers, asked of the system directly. Finder's own menu can't be
//! read by another program, so each of these uses the same service Finder does.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::Command;

use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AnyThread, MainThreadMarker};
use objc2_app_kit::{NSApplication, NSBitmapImageRep, NSColor, NSColorSpace, NSCompositingOperation, NSDeviceRGBColorSpace, NSGraphicsContext, NSImage, NSImageInterpolation, NSPasteboard, NSPasteboardWriting, NSPerformService, NSSharingServicePicker, NSWorkspace};
use objc2_foundation::{NSArray, NSPoint, NSRect, NSRectEdge, NSSize, NSString, NSURLBookmarkResolutionOptions, NSURLIsAliasFileKey, NSURLTagNamesKey, NSNumber, NSURL};

fn file_url(path: &Path) -> Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()))
}

fn path_of(url: &NSURL) -> Option<PathBuf> {
    url.path().map(|path| PathBuf::from(path.to_string()))
}

pub struct AppChoice {
    pub name: String,
    pub path: PathBuf,
    pub is_default: bool,
}

/// The apps that can open a file, its default one first, as in Finder's Open With.
pub fn apps_for(path: &Path) -> Vec<AppChoice> {
    autoreleasepool(|_| {
        let workspace = NSWorkspace::sharedWorkspace();
        let url = file_url(path);
        let default = workspace.URLForApplicationToOpenURL(&url).and_then(|app| path_of(&app));
        let mut seen = std::collections::HashSet::new();
        let mut apps: Vec<AppChoice> = workspace
            .URLsForApplicationsToOpenURL(&url)
            .iter()
            .filter_map(|app| path_of(&app))
            .filter(|app| seen.insert(app.clone()))
            .map(|app| AppChoice {
                name: app.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
                is_default: default.as_ref() == Some(&app),
                path: app,
            })
            .collect();
        apps.sort_by_key(|app| (!app.is_default, app.name.to_lowercase()));
        apps
    })
}

pub fn open_with_app(paths: &[PathBuf], app: &Path) -> Result<(), String> {
    let output = Command::new("/usr/bin/open").arg("-a").arg(app).args(paths).output().map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
    }
}

thread_local! {
    // The system doesn't keep the picker alive by itself while it's showing.
    static PICKER: RefCell<Option<Retained<NSSharingServicePicker>>> = const { RefCell::new(None) };
}

/// The system's Share menu, at the pointer.
pub fn share(paths: &[PathBuf]) -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or("That has to be asked for from the window.")?;
    let app = NSApplication::sharedApplication(mtm);
    let window = app.keyWindow().or_else(|| app.mainWindow()).ok_or("There's no window to show it in.")?;
    let view = window.contentView().ok_or("There's no window to show it in.")?;
    let urls: Vec<Retained<AnyObject>> = paths.iter().map(|path| file_url(path).into_super().into_super()).collect();
    let items = NSArray::from_retained_slice(&urls);
    let picker = unsafe { NSSharingServicePicker::initWithItems(NSSharingServicePicker::alloc(), &items) };
    let point = view.convertPoint_fromView(window.mouseLocationOutsideOfEventStream(), None);
    picker.showRelativeToRect_ofView_preferredEdge(NSRect::new(NSPoint::new(point.x, point.y), NSSize::new(1.0, 1.0)), &view, NSRectEdge::MinY);
    PICKER.with(|cell| *cell.borrow_mut() = Some(picker));
    Ok(())
}

/// Finder's standard tags.
pub const TAGS: &[&str] = &["Red", "Orange", "Yellow", "Green", "Blue", "Purple", "Gray"];

pub fn tags_of(path: &Path) -> Vec<String> {
    autoreleasepool(|_| {
        let url = file_url(path);
        let mut value: Option<Retained<AnyObject>> = None;
        if unsafe { url.getResourceValue_forKey_error(&mut value, NSURLTagNamesKey) }.is_err() {
            return Vec::new();
        }
        let Some(names) = value.and_then(|value| value.downcast::<NSArray>().ok()) else { return Vec::new() };
        names.iter().filter_map(|name| name.downcast::<NSString>().ok()).map(|name| name.to_string()).collect()
    })
}

fn set_tags(path: &Path, tags: &[String]) -> Result<(), String> {
    autoreleasepool(|_| {
        let names: Vec<Retained<NSString>> = tags.iter().map(|tag| NSString::from_str(tag)).collect();
        let array = NSArray::from_retained_slice(&names);
        let value: &AnyObject = &array;
        unsafe { file_url(path).setResourceValue_forKey_error(Some(value), NSURLTagNamesKey) }.map_err(|error| error.localizedDescription().to_string())
    })
}

/// Puts a tag on everything chosen, or takes it off if they all have it already.
pub fn toggle_tag(paths: &[PathBuf], tag: &str) -> Result<(), String> {
    let all_have = paths.iter().all(|path| tags_of(path).iter().any(|name| name == tag));
    for path in paths {
        let mut tags = tags_of(path);
        tags.retain(|name| name != tag);
        if !all_have {
            tags.push(tag.to_owned());
        }
        set_tags(path, &tags)?;
    }
    Ok(())
}

/// Quick Actions someone has made or installed, by name.
pub fn quick_actions() -> Vec<String> {
    let mut folders = vec![PathBuf::from("/Library/Services")];
    folders.extend(dirs::home_dir().map(|home| home.join("Library/Services")));
    let mut names: Vec<String> = folders
        .iter()
        .filter_map(|folder| std::fs::read_dir(folder).ok())
        .flatten()
        .flatten()
        .map(|item| item.path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "workflow"))
        .filter_map(|path| path.file_stem().map(|stem| stem.to_string_lossy().into_owned()))
        .collect();
    names.sort_by_key(|name| name.to_lowercase());
    names.dedup();
    names
}

pub fn run_quick_action(name: &str, paths: &[PathBuf]) -> Result<(), String> {
    MainThreadMarker::new().ok_or("That has to be asked for from the window.")?;
    let urls: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> = paths.iter().map(|path| ProtocolObject::from_retained(file_url(path))).collect();
    let pasteboard = NSPasteboard::pasteboardWithUniqueName();
    pasteboard.clearContents();
    pasteboard.writeObjects(&NSArray::from_retained_slice(&urls));
    if NSPerformService(&NSString::from_str(name), Some(&pasteboard)) {
        Ok(())
    } else {
        Err(format!("\"{name}\" didn't run. It may not work on these items."))
    }
}

/// The picture out of a system icon, at about this size. Safe off the main thread.
///
/// The icon is drawn straight into a bitmap of exactly that size. Asking for the icon's TIFF instead
/// encodes every size it has, up to 1024 pixels, and then going through PNG costs as much again:
/// 50 to 500 ms an app icon, which froze the right-click menu while it read "Open with".
fn picture_of(image: &NSImage, size: u32) -> Option<image::DynamicImage> {
    let side = isize::try_from(size).ok().filter(|&side| side > 0)?;
    let blank = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            side,
            side,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            0,
            0,
        )
    }?;
    // Drawn in sRGB, as the pictures are shown.
    let rep = blank.bitmapImageRepByRetaggingWithColorSpace(&NSColorSpace::sRGBColorSpace()).unwrap_or(blank);
    let points = NSSize::new(f64::from(size), f64::from(size));
    // One point to a pixel, so the system picks the icon's version made for this many pixels.
    rep.setSize(points);
    let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep)?;
    NSGraphicsContext::saveGraphicsState_class();
    NSGraphicsContext::setCurrentContext(Some(&context));
    context.setImageInterpolation(NSImageInterpolation::High);
    let whole = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 0.0));
    image.drawInRect_fromRect_operation_fraction(NSRect::new(NSPoint::new(0.0, 0.0), points), whole, NSCompositingOperation::Copy, 1.0);
    context.flushGraphics();
    NSGraphicsContext::restoreGraphicsState_class();

    let data = rep.bitmapData();
    let stride = usize::try_from(rep.bytesPerRow()).ok()?;
    let width = size as usize;
    if data.is_null() || stride < width * 4 || rep.bitsPerPixel() != 32 {
        return None;
    }
    let mut pixels = Vec::with_capacity(width * width * 4);
    for row in 0..width {
        // SAFETY: the bitmap is `side` rows of `stride` bytes, owned by `rep`, which outlives this.
        let line = unsafe { std::slice::from_raw_parts(data.add(row * stride), width * 4) };
        for pixel in line.as_chunks::<4>().0 {
            // The bitmap holds colours multiplied by their alpha; pictures here are kept without.
            let alpha = pixel[3];
            let undo = |channel: u8| if alpha == 0 { 0 } else { ((u32::from(channel) * 255 + u32::from(alpha) / 2) / u32::from(alpha)).min(255) as u8 };
            pixels.extend_from_slice(&[undo(pixel[0]), undo(pixel[1]), undo(pixel[2]), alpha]);
        }
    }
    image::RgbaImage::from_raw(size, size, pixels).map(image::DynamicImage::ImageRgba8)
}

/// What the system shows for this particular item, such as an app's own icon.
pub fn icon_for_path(path: &Path, size: u32) -> Option<image::DynamicImage> {
    autoreleasepool(|_| picture_of(&NSWorkspace::sharedWorkspace().iconForFile(&NSString::from_str(&path.to_string_lossy())), size))
}

/// What the system shows for any file with this extension.
#[allow(deprecated)]
pub fn icon_for_extension(extension: &str, size: u32) -> Option<image::DynamicImage> {
    autoreleasepool(|_| picture_of(&NSWorkspace::sharedWorkspace().iconForFileType(&NSString::from_str(extension)), size))
}

/// The accent colour chosen in System Settings.
pub fn accent_color() -> Option<[u8; 3]> {
    let color = NSColor::controlAccentColor().colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())?;
    let channel = |value: f64| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    Some([channel(color.redComponent()), channel(color.greenComponent()), channel(color.blueComponent())])
}

/// Where a Finder alias leads, if this is one. Plain links are handled like any other link.
pub fn resolve_alias(path: &Path) -> Option<PathBuf> {
    autoreleasepool(|_| {
        let url = file_url(path);
        let mut value: Option<Retained<AnyObject>> = None;
        unsafe { url.getResourceValue_forKey_error(&mut value, NSURLIsAliasFileKey) }.ok()?;
        if !value?.downcast::<NSNumber>().ok()?.boolValue() {
            return None;
        }
        let target = NSURL::URLByResolvingAliasFileAtURL_options_error(&url, NSURLBookmarkResolutionOptions::WithoutUI).ok()?;
        path_of(&target)
    })
}

pub fn open_privacy_settings() -> Result<(), String> {
    let address = "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles";
    Command::new("/usr/bin/open").arg(address).status().map(|_| ()).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// App icons come out at the size asked for, with real colour in them and see-through corners,
    /// and quickly: the right-click menu makes one for every app in "Open with".
    #[test]
    fn app_icons_are_drawn_at_the_size_asked_for_and_quickly() {
        let finder = Path::new("/System/Library/CoreServices/Finder.app");
        if !finder.exists() {
            eprintln!("No Finder here, so icons weren't tested.");
            return;
        }
        let started = std::time::Instant::now();
        let picture = icon_for_path(finder, 32).expect("Finder has an icon").to_rgba8();
        let took = started.elapsed();
        assert_eq!(picture.dimensions(), (32, 32));
        assert_eq!(picture.get_pixel(0, 0)[3], 0, "the corner is see-through");
        let middle = picture.get_pixel(16, 16);
        assert_eq!(middle[3], 255, "the middle is solid");
        assert!(middle[0] != middle[2] || middle[1] != middle[2], "and has colour in it: {middle:?}");
        let started = std::time::Instant::now();
        let times = 20;
        for _ in 0..times {
            icon_for_path(finder, 32).unwrap();
        }
        let each = started.elapsed() / times;
        eprintln!("first icon in {took:?}, then {each:?} each");
        assert!(each < std::time::Duration::from_millis(40), "an icon took {each:?}");
        let extension = icon_for_extension("txt", 64).expect("text files have an icon").to_rgba8();
        assert_eq!(extension.dimensions(), (64, 64));
    }
}

/// Puts files on the clipboard the way Finder does, so any app can paste them. Each file gets its
/// own item with its address; the first also carries the older list of paths, which some apps
/// still read instead (Microsoft's Windows App, for one, to send files to a remote PC), and the
/// names as plain text. Returns whether the clipboard took them.
pub fn copy_files(paths: &[PathBuf]) -> bool {
    use objc2_app_kit::{NSPasteboardItem, NSPasteboardTypeFileURL, NSPasteboardTypeString};
    autoreleasepool(|_| {
        let paths: Vec<PathBuf> = paths.iter().filter_map(|path| path.canonicalize().ok()).collect();
        if paths.is_empty() {
            return false;
        }
        let items: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> = paths
            .iter()
            .enumerate()
            .map(|(i, path)| {
                let item = NSPasteboardItem::new();
                let url = file_url(path).absoluteString().unwrap_or_default();
                item.setString_forType(&url, unsafe { NSPasteboardTypeFileURL });
                if i == 0 {
                    let all: Vec<Retained<NSString>> = paths.iter().map(|p| NSString::from_str(&p.to_string_lossy())).collect();
                    let list = NSArray::from_retained_slice(&all);
                    unsafe { item.setPropertyList_forType(&list, &NSString::from_str("NSFilenamesPboardType")) };
                    let names: Vec<String> = paths.iter().map(|p| p.file_name().map_or_else(|| p.to_string_lossy().into_owned(), |n| n.to_string_lossy().into_owned())).collect();
                    item.setString_forType(&NSString::from_str(&names.join("\r")), unsafe { NSPasteboardTypeString });
                }
                ProtocolObject::from_retained(item)
            })
            .collect();
        let pasteboard = NSPasteboard::generalPasteboard();
        pasteboard.clearContents();
        pasteboard.writeObjects(&NSArray::from_retained_slice(&items))
    })
}

#[cfg(test)]
mod copy_tests {
    /// Changes the real clipboard, so it only runs when asked for: `cargo test -- --ignored copied_files`.
    #[test]
    #[ignore]
    fn copied_files_look_like_finders() {
        let dir = std::env::temp_dir().join("waypoint copy test");
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("one.txt"), dir.join("two words.txt"));
        std::fs::write(&a, "1").unwrap();
        std::fs::write(&b, "2").unwrap();
        assert!(super::copy_files(&[a.clone(), b.clone()]));
        let mut clipboard = arboard::Clipboard::new().unwrap();
        let back = clipboard.get().file_list().unwrap();
        assert_eq!(back, vec![a.canonicalize().unwrap(), b.canonicalize().unwrap()]);
    }
}
