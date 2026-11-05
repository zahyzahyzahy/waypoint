//! macOS only: what Finder's menu offers, asked of the system directly. Finder's own menu can't be
//! read by another program, so each of these uses the same service Finder does.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::Command;

use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AnyThread, MainThreadMarker};
use objc2_app_kit::{NSApplication, NSBitmapImageFileType, NSBitmapImageRep, NSColor, NSColorSpace, NSImage, NSPasteboard, NSPasteboardWriting, NSPerformService, NSSharingServicePicker, NSWorkspace};
use objc2_foundation::{NSArray, NSData, NSDictionary, NSPoint, NSRect, NSRectEdge, NSSize, NSString, NSURLBookmarkResolutionOptions, NSURLIsAliasFileKey, NSURLTagNamesKey, NSNumber, NSURL};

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
fn picture_of(image: &NSImage, size: u32) -> Option<image::DynamicImage> {
    image.setSize(NSSize::new(f64::from(size), f64::from(size)));
    let data = image.TIFFRepresentation()?;
    let wanted = isize::try_from(size).ok()?;
    let mut best: Option<Retained<NSBitmapImageRep>> = None;
    for rep in NSBitmapImageRep::imageRepsWithData(&data).iter() {
        let Ok(rep) = rep.downcast::<NSBitmapImageRep>() else { continue };
        let width = rep.pixelsWide();
        // The smallest that's big enough, or else the biggest there is.
        let better = best.as_ref().is_none_or(|current| {
            let now = current.pixelsWide();
            (width >= wanted && (now < wanted || width < now)) || (now < wanted && width > now)
        });
        if better {
            best = Some(rep);
        }
    }
    let properties = NSDictionary::new();
    let png: Retained<NSData> = unsafe { best?.representationUsingType_properties(NSBitmapImageFileType::PNG, &properties) }?;
    image::load_from_memory(&png.to_vec()).ok()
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
