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

#[cfg(not(target_os = "macos"))]
pub fn compress(_paths: &[PathBuf], _directory: &Path) -> Result<String, String> {
    Err("This system doesn't offer that".to_owned())
}
