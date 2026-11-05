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

/// Draws a PDF's first page, from a background thread. Windows has this built in.
#[cfg(windows)]
pub fn pdf_first_page(path: &Path, size: u32) -> Option<image::DynamicImage> {
    use windows::core::HSTRING;
    use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
    use windows::Storage::Streams::{DataReader, InMemoryRandomAccessStream};
    use windows::Storage::StorageFile;
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

    let full = std::path::absolute(path).ok()?;
    // Fails harmlessly on a thread where it's already been started.
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let render = || -> windows::core::Result<Vec<u8>> {
        let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(full.as_os_str()))?.join()?;
        let document = PdfDocument::LoadFromFileAsync(&file)?.join()?;
        let page = document.GetPage(0)?;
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
        Ok(bytes)
    };
    image::load_from_memory(&render().ok()?).ok()
}

/// Draws a PDF's first page, from a background thread, with the Mac's own thumbnail maker.
#[cfg(target_os = "macos")]
pub fn pdf_first_page(path: &Path, size: u32) -> Option<image::DynamicImage> {
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Duration, Instant};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    const GIVE_UP: Duration = Duration::from_secs(15);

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
    if let Ok(mut child) = child {
        let started = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if started.elapsed() > GIVE_UP => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                Err(_) => break,
            }
        }
        // It names the picture after the file, with .png on the end.
        let picture = folder.join(format!("{}.png", path.file_name()?.to_string_lossy()));
        made = image::open(picture).ok();
    }
    let _ = std::fs::remove_dir_all(&folder);
    made
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn pdf_first_page(_path: &Path, _size: u32) -> Option<image::DynamicImage> {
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
