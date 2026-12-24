//! Fetching the new version, holding it to its checksum, and making it ready beside the old one.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use super::place;
use super::release::Download;
use crate::remote::curl::{self, Call};

/// Fetches the file into `folder` with the system's `curl`, telling `progress` the percentage so
/// far and stopping if it says so. What arrives is kept only if its checksum is right.
pub fn fetch(download: &Download, folder: &Path, progress: &mut dyn FnMut(u8) -> bool) -> Result<PathBuf, String> {
    fs::create_dir_all(folder).map_err(|error| crate::fsops::describe_error(&error))?;
    let name = download.address.rsplit('/').next().unwrap_or("download");
    let file = folder.join(name);
    place::remove(&file);
    // Never anything but a secure connection, wherever GitHub sends it on to. (Only development
    // builds are ever given a file on this computer instead: see `from` in `mod.rs`.)
    let kind = if cfg!(debug_assertions) && download.address.starts_with("file:") { "=file" } else { "=https" };
    let mut call = Call::new(&download.address).arg("--fail").arg("--location").arg("--proto").arg(kind);
    if download.size > 0 {
        call = call.arg("--max-filesize").arg(download.size.to_string());
    }
    let call = call.arg("--output").arg(file.to_string_lossy());
    let total = download.size;
    let fetched = curl::transfer(&call, Some(&file), total, &mut |done| progress((done.min(total) * 100).checked_div(total).unwrap_or(0) as u8));
    if let Err(why) = fetched {
        place::remove(&file);
        return Err(if why == crate::fsops::STOPPED { why } else { format!("The download failed. {why}") });
    }
    check(&file, &download.sha256)?;
    Ok(file)
}

/// Compares a file with the checksum it should have. One that differs is deleted.
fn check(file: &Path, sha256: &str) -> Result<(), String> {
    let hash = crate::hashing::hash_file(file, None, &AtomicBool::new(false), &crate::hashing::Counter::default());
    match hash {
        Ok(hash) if crate::hashing::hex(&hash) == sha256 => Ok(()),
        Ok(_) => {
            place::remove(file);
            Err("The download isn't the file GitHub lists, so it was deleted.".to_owned())
        }
        Err(why) => {
            place::remove(file);
            Err(format!("The download couldn't be checked. {why}"))
        }
    }
}

/// Puts the new version beside the installed one, as `fresh`. Nothing is left there if it fails.
pub fn make_ready(file: &Path, folder: &Path, fresh: &Path) -> Result<(), String> {
    place::remove(fresh);
    let made = unpack(file, folder, fresh);
    if made.is_err() {
        place::remove(fresh);
    }
    made
}

/// On Windows the download is the program.
#[cfg(windows)]
fn unpack(file: &Path, _folder: &Path, fresh: &Path) -> Result<(), String> {
    copy_program(file, fresh)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn unpack(file: &Path, folder: &Path, fresh: &Path) -> Result<(), String> {
    unpack_archive(file, folder, fresh)
}

#[cfg(any(test, not(target_os = "macos")))]
fn copy_program(file: &Path, fresh: &Path) -> Result<(), String> {
    fs::copy(file, fresh).map_err(|error| format!("The new version couldn't be put beside this one. {}", crate::fsops::describe_error(&error)))?;
    Ok(())
}

/// On Linux it's an archive with the program in a folder. (Compiled for the tests everywhere.)
#[cfg(any(test, not(any(windows, target_os = "macos"))))]
fn unpack_archive(file: &Path, folder: &Path, fresh: &Path) -> Result<(), String> {
    let program = crate::archive::extract(file, "Waypoint/waypoint", folder, &AtomicBool::new(false), &mut |_| true)?;
    copy_program(&program, fresh)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(fresh, fs::Permissions::from_mode(0o755)).map_err(|error| crate::fsops::describe_error(&error))?;
    }
    Ok(())
}

/// On a Mac it's a disk image with the app in it: opened without showing it, its signature
/// checked, and the app copied out.
#[cfg(target_os = "macos")]
fn unpack(file: &Path, folder: &Path, fresh: &Path) -> Result<(), String> {
    let image = folder.join(IMAGE);
    fs::create_dir_all(&image).map_err(|error| crate::fsops::describe_error(&error))?;
    let opened = ["attach".as_ref(), "-nobrowse".as_ref(), "-readonly".as_ref(), "-noautoopen".as_ref(), "-mountpoint".as_ref(), image.as_os_str(), file.as_os_str()];
    tool("/usr/bin/hdiutil", &opened).map_err(|why| format!("The disk image couldn't be opened. {why}"))?;
    let app = image.join("Waypoint.app");
    let copied = tool("/usr/bin/codesign", &["--verify".as_ref(), "--deep".as_ref(), app.as_os_str()])
        .map_err(|why| format!("The new version's signature isn't right. {why}"))
        .and_then(|()| tool("/usr/bin/ditto", &[app.as_os_str(), fresh.as_os_str()]).map_err(|why| format!("The new version couldn't be put beside this one. {why}")));
    close_image(folder);
    copied
}

/// Where in the download's folder the disk image is opened.
#[cfg(target_os = "macos")]
const IMAGE: &str = "image";

/// Closes the disk image if it's open, as it is after a Waypoint was cut off while copying from it.
#[cfg(target_os = "macos")]
pub fn close_image(folder: &Path) {
    let image = folder.join(IMAGE);
    if image.join("Waypoint.app").exists() {
        let _ = tool("/usr/bin/hdiutil", &["detach".as_ref(), "-force".as_ref(), image.as_os_str()]);
    }
}

/// Runs one of the system's own tools. If it fails, gives the last line it said.
#[cfg(target_os = "macos")]
fn tool(program: &str, args: &[&std::ffi::OsStr]) -> Result<(), String> {
    let output = std::process::Command::new(program).args(args).stdin(std::process::Stdio::null()).output().map_err(|error| crate::fsops::describe_error(&error))?;
    if output.status.success() {
        return Ok(());
    }
    Err(String::from_utf8_lossy(&output.stderr).lines().rev().find(|line| !line.trim().is_empty()).unwrap_or_default().trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder with a stand-in for the release file in it, fetched by curl from the disk.
    fn stand_in(name: &str, contents: &[u8]) -> (PathBuf, Download) {
        let dir = std::env::temp_dir().join(format!("waypoint-update-fetch-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("release.bin"), contents).unwrap();
        let mut hasher = crate::hashing::Sha256::default();
        hasher.update(contents);
        let path = dir.join("release.bin").to_string_lossy().replace('\\', "/");
        let address = format!("file:///{}", path.trim_start_matches('/'));
        (dir, Download { version: "0.4.0".into(), address, sha256: crate::hashing::hex(&hasher.finish()), size: contents.len() as u64 })
    }

    #[test]
    fn a_file_with_the_right_checksum_is_kept() {
        let (dir, download) = stand_in("right", b"the new version");
        let mut last = 0;
        let file = fetch(&download, &dir.join("1-1"), &mut |percent| {
            last = percent;
            true
        })
        .unwrap();
        assert_eq!(fs::read(file).unwrap(), b"the new version");
        assert_eq!(last, 100);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_with_another_checksum_is_deleted() {
        let (dir, download) = stand_in("wrong", b"the new version");
        let folder = dir.join("1-1");
        let refused = fetch(&Download { sha256: "0".repeat(64), ..download }, &folder, &mut |_| true);
        assert!(refused.is_err_and(|why| why.contains("isn't the file GitHub lists")));
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_that_is_not_there_is_a_plain_failure() {
        let (dir, download) = stand_in("missing", b"x");
        let refused = fetch(&Download { address: format!("{}.gone", download.address), ..download }, &dir.join("1-1"), &mut |_| true);
        assert!(refused.is_err_and(|why| why.starts_with("The download failed.")));
        let _ = fs::remove_dir_all(&dir);
    }

    fn tar_gz(name: &str, contents: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut header = [0u8; 512];
        header[..name.len()].copy_from_slice(name.as_bytes());
        header[100..107].copy_from_slice(b"0000755");
        header[124..135].copy_from_slice(format!("{:011o}", contents.len()).as_bytes());
        header[156] = b'0';
        let mut packed = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        packed.write_all(&header).unwrap();
        packed.write_all(contents).unwrap();
        packed.write_all(&vec![0; 512 - contents.len() % 512 + 1024]).unwrap();
        packed.finish().unwrap()
    }

    #[test]
    fn the_program_is_taken_out_of_the_linux_archive() {
        let (dir, _) = stand_in("archive", b"");
        let (file, fresh) = (dir.join("Waypoint-linux-x64.tar.gz"), dir.join("waypoint.new-1-1"));
        fs::write(&file, tar_gz("Waypoint/waypoint", b"the new program")).unwrap();
        unpack_archive(&file, &dir, &fresh).unwrap();
        assert_eq!(fs::read(&fresh).unwrap(), b"the new program");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&fresh).unwrap().permissions().mode() & 0o777, 0o755);
        }
        fs::write(dir.join("other.tar.gz"), tar_gz("Waypoint/README.md", b"no program")).unwrap();
        assert!(unpack_archive(&dir.join("other.tar.gz"), &dir, &dir.join("waypoint.new-2-2")).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn the_windows_program_is_put_beside_the_old_one_over_an_earlier_try() {
        let (dir, _) = stand_in("ready", b"the new program");
        let fresh = dir.join("waypoint.exe.new-1-1");
        fs::write(&fresh, "half of an earlier one").unwrap();
        make_ready(&dir.join("release.bin"), &dir, &fresh).unwrap();
        assert_eq!(fs::read(&fresh).unwrap(), b"the new program");
        assert!(make_ready(&dir.join("gone.bin"), &dir, &fresh).is_err());
        assert!(!fresh.exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
