//! Commands the operating system does for us: properties, choosing an app and so on.

use std::path::{Path, PathBuf};

/// Runs on a Mac only: hands a script to the system's script runner through a pipe.
#[cfg(target_os = "macos")]
pub fn run_apple_script(script: &str) -> Result<String, String> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut child = Command::new("/usr/bin/osascript")
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| error.to_string())?;
    if let Some(mut input) = child.stdin.take() {
        input.write_all(script.as_bytes()).map_err(|error| error.to_string())?;
    }
    let output = child.wait_with_output().map_err(|error| error.to_string())?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned());
    }
    let message = String::from_utf8_lossy(&output.stderr);
    // -128 is the person pressing Cancel, which isn't a failure worth mentioning.
    if message.contains("-128") {
        return Err(String::new());
    }
    // -1743 means the Mac's privacy settings are blocking us from asking Finder.
    if message.contains("-1743") {
        return Err("The Mac blocked this. Allow Waypoint under System Settings, Privacy & Security, Automation.".to_owned());
    }
    Err(message.trim().rsplit(": ").next().unwrap_or("That didn't work.").to_owned())
}

#[cfg(windows)]
fn shell_verb(paths: &[PathBuf], verb: &str) -> Result<(), String> {
    let Some(directory) = paths.first().and_then(|path| path.parent()) else { return Err("Choose something first".to_owned()) };
    let shell = crate::shellmenu::ShellMenu::for_items(paths, directory, false).ok_or("Windows doesn't offer that for this item")?;
    shell.invoke_verb(verb)
}

#[cfg(target_os = "macos")]
pub use crate::macfinder::{open_privacy_settings, open_with_app, resolve_alias, run_quick_action, share, toggle_tag};

#[cfg(not(target_os = "macos"))]
mod not_a_mac {
    use std::path::{Path, PathBuf};

    const ONLY_ON_A_MAC: &str = "That's only on a Mac";

    pub fn open_privacy_settings() -> Result<(), String> {
        Err(ONLY_ON_A_MAC.to_owned())
    }

    pub fn open_with_app(_paths: &[PathBuf], _app: &Path) -> Result<(), String> {
        Err(ONLY_ON_A_MAC.to_owned())
    }

    pub fn resolve_alias(_path: &Path) -> Option<PathBuf> {
        None
    }

    pub fn run_quick_action(_name: &str, _paths: &[PathBuf]) -> Result<(), String> {
        Err(ONLY_ON_A_MAC.to_owned())
    }

    pub fn share(_paths: &[PathBuf]) -> Result<(), String> {
        Err(ONLY_ON_A_MAC.to_owned())
    }

    pub fn toggle_tag(_paths: &[PathBuf], _tag: &str) -> Result<(), String> {
        Err(ONLY_ON_A_MAC.to_owned())
    }
}

#[cfg(not(target_os = "macos"))]
pub use not_a_mac::{open_privacy_settings, open_with_app, resolve_alias, run_quick_action, share, toggle_tag};

/// Whether a drive letter is on a USB connection. Only asks about the disk, and opens nothing on it.
#[cfg(windows)]
pub fn is_usb_drive(mount: &Path) -> bool {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Storage::FileSystem::{BusTypeUsb, CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
    use windows::Win32::System::Ioctl::{PropertyStandardQuery, StorageDeviceProperty, IOCTL_STORAGE_QUERY_PROPERTY, STORAGE_DEVICE_DESCRIPTOR, STORAGE_PROPERTY_QUERY};
    use windows::Win32::System::IO::DeviceIoControl;

    let Some(letter) = mount.to_string_lossy().chars().next().filter(char::is_ascii_alphabetic) else { return false };
    let name = HSTRING::from(format!(r"\\.\{letter}:"));
    let Ok(handle) = (unsafe { CreateFileW(&name, 0, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES(0), None) }) else {
        return false;
    };
    let query = STORAGE_PROPERTY_QUERY { PropertyId: StorageDeviceProperty, QueryType: PropertyStandardQuery, ..Default::default() };
    let mut description = STORAGE_DEVICE_DESCRIPTOR::default();
    let asked = unsafe {
        DeviceIoControl(
            handle,
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some(std::ptr::from_ref(&query).cast()),
            size_of::<STORAGE_PROPERTY_QUERY>() as u32,
            Some(std::ptr::from_mut(&mut description).cast()),
            size_of::<STORAGE_DEVICE_DESCRIPTOR>() as u32,
            None,
            None,
        )
    };
    let _ = unsafe { CloseHandle(handle) };
    asked.is_ok() && description.BusType == BusTypeUsb
}

#[cfg(not(windows))]
pub fn is_usb_drive(_mount: &Path) -> bool {
    false
}

/// Asks the system to eject a drive, from a background thread, and waits to see that it went.
pub fn eject(mount: &Path) -> Result<(), String> {
    if cfg!(debug_assertions) && std::env::var_os("WAYPOINT_FAKE_EJECT").is_some() {
        return Ok(());
    }
    request_eject(mount)?;
    for _ in 0..20 {
        if !mount.exists() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
    Err("It didn't eject. Something may still be using it.".to_owned())
}

#[cfg(windows)]
fn request_eject(mount: &Path) -> Result<(), String> {
    // The same command Explorer has, which also tells Windows to let go of the hardware.
    let shell = crate::shellmenu::ShellMenu::for_items(&[mount.to_path_buf()], mount, false).ok_or("Windows doesn't offer that for this drive")?;
    shell.invoke_verb("eject")
}

#[cfg(target_os = "macos")]
fn request_eject(mount: &Path) -> Result<(), String> {
    let output = std::process::Command::new("/usr/sbin/diskutil").arg("eject").arg(mount).output().map_err(|error| error.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    // A disk that's only partly ours can refuse to eject but still unmount.
    let output = std::process::Command::new("/usr/sbin/diskutil").arg("unmount").arg(mount).output().map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        Err("It didn't eject. Something may still be using it.".to_owned())
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn request_eject(mount: &Path) -> Result<(), String> {
    let output = std::process::Command::new("gio").args(["mount", "--eject"]).arg(mount).output().map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
    }
}

#[cfg(windows)]
pub fn show_properties(paths: &[PathBuf]) -> Result<(), String> {
    shell_verb(paths, "properties")
}

#[cfg(windows)]
pub fn open_with(paths: &[PathBuf]) -> Result<(), String> {
    shell_verb(&paths[..paths.len().min(1)], "openas")
}

#[cfg(target_os = "macos")]
pub fn show_properties(paths: &[PathBuf]) -> Result<(), String> {
    use crate::network::apple_text;
    let mut script = String::from("tell application \"Finder\"\nactivate\n");
    for path in paths {
        script.push_str(&format!("open information window of (POSIX file {} as alias)\n", apple_text(&path.to_string_lossy())));
    }
    script.push_str("end tell");
    run_apple_script(&script).map(|_| ())
}

#[cfg(target_os = "macos")]
pub fn open_with(paths: &[PathBuf]) -> Result<(), String> {
    use crate::network::apple_text;
    let mut script = String::from("set chosen to choose application with prompt \"Open with:\" as alias\nset command to \"open -a \" & quoted form of POSIX path of chosen\n");
    for path in paths {
        script.push_str(&format!("set command to command & \" \" & quoted form of {}\n", apple_text(&path.to_string_lossy())));
    }
    script.push_str("do shell script command");
    run_apple_script(&script).map(|_| ())
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn show_properties(_paths: &[PathBuf]) -> Result<(), String> {
    Err("This system doesn't offer that".to_owned())
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn open_with(_paths: &[PathBuf]) -> Result<(), String> {
    Err("This system doesn't offer that".to_owned())
}

/// Makes a Windows shortcut (.lnk) at `at` that opens `target`, as the original does with the
/// system's ShellLink object (`0x140110ae0`, "Win_CreateShortcut"): the target, its folder as the
/// working folder, then saved.
#[cfg(windows)]
pub fn create_shortcut(target: &Path, at: &Path) -> Result<(), String> {
    use windows::core::{Interface, HSTRING};
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};

    let full = std::path::absolute(target).map_err(|e| e.to_string())?;
    // Fails harmlessly on a thread where it's already been started.
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let make = || -> windows::core::Result<()> {
        let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }?;
        unsafe { link.SetPath(&HSTRING::from(full.as_os_str())) }?;
        if let Some(folder) = full.parent() {
            unsafe { link.SetWorkingDirectory(&HSTRING::from(folder.as_os_str())) }?;
        }
        let file: IPersistFile = link.cast()?;
        unsafe { file.Save(&HSTRING::from(at.as_os_str()), true) }
    };
    make().map_err(|error| format!("The shortcut couldn't be made: {}", error.message()))
}

#[cfg(not(windows))]
pub fn create_shortcut(_target: &Path, _at: &Path) -> Result<(), String> {
    Err("Shortcuts of this kind are only made on Windows.".to_owned())
}

/// A page of a PDF drawn as a picture, and how many pages there are, if that's known.
pub struct PdfPage {
    pub image: image::DynamicImage,
    pub pages: Option<usize>,
}

/// Draws a PDF's first page, for thumbnails.
pub fn pdf_first_page(path: &Path, size: u32) -> Option<image::DynamicImage> {
    pdf_page(path, 0, size).map(|page| page.image)
}

/// Draws one page of a PDF, from a background thread, so its longer side is `size` pixels.
/// Windows has this built in, and can draw any page.
#[cfg(windows)]
pub fn pdf_page(path: &Path, index: usize, size: u32) -> Option<PdfPage> {
    use windows::core::HSTRING;
    use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
    use windows::Storage::Streams::{DataReader, InMemoryRandomAccessStream};
    use windows::Storage::StorageFile;
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

    let full = std::path::absolute(path).ok()?;
    // Fails harmlessly on a thread where it's already been started.
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let render = || -> windows::core::Result<Option<(Vec<u8>, usize)>> {
        let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(full.as_os_str()))?.join()?;
        let document = PdfDocument::LoadFromFileAsync(&file)?.join()?;
        let pages = document.PageCount()? as usize;
        if index >= pages {
            return Ok(None);
        }
        let page = document.GetPage(index as u32)?;
        let shape = page.Size()?;
        let options = PdfPageRenderOptions::new()?;
        if shape.Width >= shape.Height {
            options.SetDestinationWidth(size)?;
        } else {
            options.SetDestinationHeight(size)?;
        }
        let stream = InMemoryRandomAccessStream::new()?;
        page.RenderWithOptionsToStreamAsync(&stream, &options)?.join()?;
        let length = stream.Size()? as u32;
        let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
        reader.LoadAsync(length)?.join()?;
        let mut bytes = vec![0u8; length as usize];
        reader.ReadBytes(&mut bytes)?;
        Ok(Some((bytes, pages)))
    };
    let (bytes, pages) = render().ok()??;
    Some(PdfPage { image: image::load_from_memory(&bytes).ok()?, pages: Some(pages) })
}

/// On a Mac only the first page can be drawn: the system's thumbnail maker draws nothing else,
/// and drawing other pages would need PDFKit, which Waypoint doesn't link to.
#[cfg(target_os = "macos")]
pub fn pdf_page(path: &Path, index: usize, size: u32) -> Option<PdfPage> {
    if index > 0 {
        return None;
    }
    quicklook_thumbnail(path, size).map(|image| PdfPage { image, pages: None })
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn pdf_page(_path: &Path, _index: usize, _size: u32) -> Option<PdfPage> {
    None
}

/// Asks the Mac's own thumbnail maker for a picture of a file. It runs as a separate program that
/// only reads the file, and is stopped if it takes too long.
#[cfg(target_os = "macos")]
fn quicklook_thumbnail(path: &Path, size: u32) -> Option<image::DynamicImage> {
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);

    let name = path.file_name()?.to_string_lossy().into_owned();
    let folder = std::env::temp_dir().join(format!("waypoint-thumbs-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&folder).ok()?;
    let size_text = size.to_string();
    let child = Command::new("/usr/bin/qlmanage")
        .args(["-t", "-s", &size_text, "-o"])
        .arg(&folder)
        .arg(path)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let mut made = None;
    if let Ok(child) = child {
        wait_or_stop(child, 15);
        // It names the picture after the file, with .png on the end.
        made = image::open(folder.join(format!("{name}.png"))).ok();
    }
    let _ = std::fs::remove_dir_all(&folder);
    made
}

/// Waits for a helper program, stopping it after `seconds`. Returns its output if it finished.
#[cfg(target_os = "macos")]
fn wait_or_stop(mut child: std::process::Child, seconds: u64) -> Option<Vec<u8>> {
    use std::io::Read;
    use std::time::{Duration, Instant};
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() > Duration::from_secs(seconds) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => return None,
        }
    }
    let mut output = Vec::new();
    if let Some(mut out) = child.stdout.take() {
        let _ = out.read_to_end(&mut output);
    }
    Some(output)
}

/// A picture of a file from the system's thumbnail store (Windows) or thumbnail maker (Mac), for
/// videos and anything else the system knows how to picture. `None` if it has no picture for it.
#[cfg(windows)]
pub fn system_thumbnail(path: &Path, size: u32) -> Option<image::DynamicImage> {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::SIZE;
    use windows::Win32::Graphics::Gdi::{CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS};
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
    use windows::Win32::UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK, SIIGBF_THUMBNAILONLY};

    let full = std::path::absolute(path).ok()?;
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let factory: IShellItemImageFactory = unsafe { SHCreateItemFromParsingName(&HSTRING::from(full.as_os_str()), None) }.ok()?;
    let side = size.clamp(16, 1024) as i32;
    // Only a real thumbnail: without this, Windows would hand back the file's icon instead.
    let bitmap = unsafe { factory.GetImage(SIZE { cx: side, cy: side }, SIIGBF_THUMBNAILONLY | SIIGBF_BIGGERSIZEOK) }.ok()?;
    let mut shape = BITMAP::default();
    let described = unsafe { GetObjectW(bitmap.into(), size_of::<BITMAP>() as i32, Some(std::ptr::from_mut(&mut shape).cast())) };
    let (width, height) = (shape.bmWidth, shape.bmHeight.abs());
    let mut pixels = Vec::new();
    if described > 0 && (1..=4096).contains(&width) && (1..=4096).contains(&height) {
        let mut header = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                // Negative means the rows come top first.
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        pixels = vec![0u8; width as usize * height as usize * 4];
        let dc = unsafe { CreateCompatibleDC(None) };
        let rows = unsafe { GetDIBits(dc, bitmap, 0, height as u32, Some(pixels.as_mut_ptr().cast()), &mut header, DIB_RGB_COLORS) };
        let _ = unsafe { DeleteDC(dc) };
        if rows != height {
            pixels.clear();
        }
    }
    let _ = unsafe { DeleteObject(bitmap.into()) };
    if pixels.is_empty() {
        return None;
    }
    // The bitmap is blue, green, red, alpha. Some thumbnails leave alpha at zero throughout.
    let opaque = pixels.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 0);
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        if opaque {
            pixel[3] = 255;
        }
    }
    image::RgbaImage::from_raw(width as u32, height as u32, pixels).map(image::DynamicImage::ImageRgba8)
}

#[cfg(target_os = "macos")]
pub fn system_thumbnail(path: &Path, size: u32) -> Option<image::DynamicImage> {
    quicklook_thumbnail(path, size)
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn system_thumbnail(_path: &Path, _size: u32) -> Option<image::DynamicImage> {
    None
}

/// What the system's own file properties say about a sound or video: its length, picture size
/// and sound format. Used for formats Waypoint doesn't read itself, such as MKV, AVI and WMA.
#[cfg(windows)]
pub fn media_properties(path: &Path) -> Option<crate::media::MediaInfo> {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::PROPERTYKEY;
    use windows::Win32::Storage::EnhancedStorage::{
        PKEY_Audio_ChannelCount, PKEY_Audio_EncodingBitrate, PKEY_Audio_SampleRate, PKEY_Media_Duration, PKEY_Video_FrameHeight,
        PKEY_Video_FrameRate, PKEY_Video_FrameWidth, PKEY_Video_TotalBitrate,
    };
    use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToUInt64};
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
    use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreFromParsingName, GPS_DEFAULT};

    let full = std::path::absolute(path).ok()?;
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let store: IPropertyStore = unsafe { SHGetPropertyStoreFromParsingName(&HSTRING::from(full.as_os_str()), None, GPS_DEFAULT) }.ok()?;
    let number = |key: &PROPERTYKEY| -> Option<u64> {
        let mut value = unsafe { store.GetValue(key) }.ok()?;
        let read = unsafe { PropVariantToUInt64(&value) }.ok();
        let _ = unsafe { PropVariantClear(&mut value) };
        read.filter(|&n| n > 0)
    };
    let small = |key: &PROPERTYKEY| number(key).and_then(|n| u32::try_from(n).ok());
    let bitrate = small(&PKEY_Video_TotalBitrate).or_else(|| small(&PKEY_Audio_EncodingBitrate));
    let info = crate::media::MediaInfo {
        // In units of 100 nanoseconds.
        duration: number(&PKEY_Media_Duration).map(|ticks| ticks as f64 / 10_000_000.0),
        width: small(&PKEY_Video_FrameWidth),
        height: small(&PKEY_Video_FrameHeight),
        // In frames per thousand seconds.
        frame_rate: small(&PKEY_Video_FrameRate).map(|rate| f64::from(rate) / 1000.0),
        sample_rate: small(&PKEY_Audio_SampleRate),
        channels: small(&PKEY_Audio_ChannelCount).and_then(|n| u16::try_from(n).ok()),
        bitrate: bitrate.map(|bps| bps / 1000),
        ..Default::default()
    };
    Some(info)
}

/// What Spotlight knows about a sound or video, from the `mdls` tool, which only reads its index.
#[cfg(target_os = "macos")]
pub fn media_properties(path: &Path) -> Option<crate::media::MediaInfo> {
    use std::process::{Command, Stdio};
    let child = Command::new("/usr/bin/mdls")
        .args(["-name", "kMDItemDurationSeconds", "-name", "kMDItemPixelWidth", "-name", "kMDItemPixelHeight"])
        .args(["-name", "kMDItemAudioSampleRate", "-name", "kMDItemAudioChannelCount", "-name", "kMDItemTotalBitRate"])
        .arg(path)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let output = String::from_utf8(wait_or_stop(child, 5)?).ok()?;
    let mut info = crate::media::MediaInfo::default();
    for line in output.lines() {
        let Some((key, value)) = line.split_once('=') else { continue };
        let Ok(value) = value.trim().parse::<f64>() else { continue };
        if !value.is_finite() || value <= 0.0 {
            continue;
        }
        match key.trim() {
            "kMDItemDurationSeconds" => info.duration = Some(value),
            "kMDItemPixelWidth" => info.width = Some(value as u32),
            "kMDItemPixelHeight" => info.height = Some(value as u32),
            "kMDItemAudioSampleRate" => info.sample_rate = Some(value as u32),
            "kMDItemAudioChannelCount" => info.channels = Some(value as u16),
            "kMDItemTotalBitRate" => info.bitrate = Some((value / 1000.0) as u32),
            _ => {}
        }
    }
    Some(info)
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn media_properties(_path: &Path) -> Option<crate::media::MediaInfo> {
    None
}

/// A stand-in for the Mac's own preview panel, in case that can't be used.
#[cfg(target_os = "macos")]
pub fn quick_look(paths: &[PathBuf]) -> Result<(), String> {
    use std::process::{Command, Stdio};
    Command::new("/usr/bin/qlmanage").arg("-p").args(paths).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map(|_| ()).map_err(|error| error.to_string())
}

#[cfg(not(target_os = "macos"))]
pub fn quick_look(_paths: &[PathBuf]) -> Result<(), String> {
    Err("This system doesn't offer that".to_owned())
}

/// Makes a zip beside the items, the way Finder's Compress does. Takes a while, so it belongs on
/// a background thread.
#[cfg(target_os = "macos")]
pub fn compress(paths: &[PathBuf], directory: &Path) -> Result<String, String> {
    use std::process::Command;
    let name = match paths {
        [one] => format!("{}.zip", one.file_name().unwrap_or_default().to_string_lossy()),
        _ => "Archive.zip".to_owned(),
    };
    let target = crate::fsops::unique_path(directory, std::ffi::OsStr::new(&name));
    let output = if let [one] = paths {
        Command::new("/usr/bin/ditto").args(["-c", "-k", "--sequesterRsrc", "--keepParent"]).arg(one).arg(&target).output()
    } else {
        let names = paths.iter().filter_map(|path| path.file_name());
        Command::new("/usr/bin/zip").arg("-r").arg("-y").arg(&target).args(names).current_dir(directory).output()
    };
    let output = output.map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(format!("Made {}", target.file_name().unwrap_or_default().to_string_lossy()))
    } else {
        Err("Couldn't make the zip".to_owned())
    }
}

/// Makes a ZIP with Waypoint's own writer, since this system has no simple built-in one.
#[cfg(not(target_os = "macos"))]
pub fn compress(paths: &[PathBuf], directory: &Path) -> Result<String, String> {
    let made = crate::archive::create_zip(paths, directory, &std::sync::atomic::AtomicBool::new(false))?;
    Ok(format!("Made {}", made.file_name().unwrap_or_default().to_string_lossy()))
}

#[cfg(test)]
mod tests {
    /// The system's thumbnails come back as pictures of a sensible size, or not at all.
    #[test]
    fn system_thumbnails_are_bounded() {
        let folder = std::env::temp_dir().join(format!("waypoint-thumb-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let picture = folder.join("red.png");
        image::RgbaImage::from_pixel(300, 200, image::Rgba([200, 30, 30, 255])).save(&picture).unwrap();
        if let Some(thumbnail) = super::system_thumbnail(&picture, 128) {
            println!("thumbnail {}x{}", thumbnail.width(), thumbnail.height());
            assert!(thumbnail.width() > 0 && thumbnail.width() <= 4096 && thumbnail.height() <= 4096);
        }
        assert!(super::system_thumbnail(&folder.join("missing.mp4"), 128).is_none());
        assert!(super::pdf_page(&folder.join("missing.pdf"), 0, 64).is_none());
        let _ = super::media_properties(&picture);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}

/// Whether the system has been asked to move things less: "Reduce motion" on a Mac, "Animation
/// effects" switched off on Windows. Waypoint starts out on reduced motion where it has.
pub fn prefers_reduced_motion() -> bool {
    #[cfg(target_os = "macos")]
    {
        use objc2::msg_send;
        use objc2_app_kit::NSWorkspace;
        let workspace = NSWorkspace::sharedWorkspace();
        let reduce: bool = unsafe { msg_send![&*workspace, accessibilityDisplayShouldReduceMotion] };
        reduce
    }
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS};
        let mut animated = windows::core::BOOL(1);
        let asked = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(std::ptr::from_mut(&mut animated).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)) };
        asked.is_ok() && !animated.as_bool()
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        false
    }
}
