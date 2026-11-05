//! Connecting to shared folders on other computers, over SMB. Passwords are only ever handed to
//! the system: they're never saved, and on a Mac they go to the helper program through a pipe,
//! where other programs can't see them.

use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShareAddress {
    pub server: String,
    pub share: String,
    /// Anything after the share's name, separated by `/`.
    pub folder: String,
    pub user: String,
}

fn strip_prefix_ignoring_case<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let start = text.get(..prefix.len())?;
    start.eq_ignore_ascii_case(prefix).then(|| &text[prefix.len()..])
}

/// Understands `server/share`, `\\server\share`, `//server/share` and `smb://user@server/share`.
pub fn parse_address(text: &str) -> Result<ShareAddress, String> {
    let text = text.trim();
    let (rest, encoded) = match strip_prefix_ignoring_case(text, "smb://") {
        Some(rest) => (rest.to_owned(), true),
        None => (text.replace('\\', "/").trim_start_matches('/').to_owned(), false),
    };
    let mut parts = rest.split('/').filter(|part| !part.is_empty()).map(|part| if encoded { percent_decode(part) } else { part.to_owned() });
    let host = parts.next().ok_or("Type the computer's name, for example nas/photos.")?;
    let (user, server) = match host.rsplit_once('@') {
        Some((user, server)) => (user.to_owned(), server.to_owned()),
        None => (String::new(), host),
    };
    if server.is_empty() || server.chars().any(char::is_whitespace) {
        return Err("That computer name doesn't look right. It can't contain spaces.".to_owned());
    }
    let share = parts.next().unwrap_or_default();
    let folder = parts.collect::<Vec<_>>().join("/");
    Ok(ShareAddress { server, share, folder, user })
}

impl ShareAddress {
        #[cfg(test)]
    pub fn key(&self) -> String {
        format!("{}/{}", self.server, self.share).to_lowercase()
    }

    pub fn label(&self) -> String {
        if self.share.is_empty() {
            self.server.clone()
        } else {
            format!("{} on {}", self.share, self.server)
        }
    }

    /// The address in plain form, as it's saved and shown.
    pub fn plain(&self) -> String {
        format!("{}/{}", self.server, self.share)
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    fn windows_root(&self) -> String {
        format!(r"\\{}\{}", self.server, self.share)
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    fn windows_path(&self) -> String {
        let mut path = self.windows_root();
        if !self.folder.is_empty() {
            path.push('\\');
            path.push_str(&self.folder.replace('/', "\\"));
        }
        path
    }

    #[cfg_attr(windows, allow(dead_code))]
    fn url(&self, user: &str) -> String {
        let mut url = String::from("smb://");
        if !user.is_empty() {
            url.push_str(&percent_encode(user));
            url.push('@');
        }
        url.push_str(&self.server);
        if !self.share.is_empty() {
            url.push('/');
            url.push_str(&percent_encode(&self.share));
        }
        url
    }
}

pub(crate) fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let code = (bytes[at] == b'%').then(|| text.get(at + 1..at + 3)).flatten().and_then(|hex| u8::from_str_radix(hex, 16).ok());
        if let Some(code) = code {
            out.push(code);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Puts text inside AppleScript's quotes.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn apple_text(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Reads the lines the `mount` command prints, such as
/// `//me@nas/My%20Photos on /Volumes/My Photos (smbfs, nodev, nosuid, mounted by me)`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn smb_mounts(listing: &str) -> Vec<(String, String, PathBuf)> {
    let mut found = Vec::new();
    for line in listing.lines() {
        let Some((source, rest)) = line.split_once(" on ") else { continue };
        let Some((path, kind)) = rest.rsplit_once(" (") else { continue };
        if !kind.starts_with("smbfs") {
            continue;
        }
        let source = source.trim_start_matches('/');
        let Some((host, share)) = source.split_once('/') else { continue };
        let server = host.rsplit_once('@').map_or(host, |(_, server)| server);
        found.push((server.to_lowercase(), percent_decode(share).to_lowercase(), PathBuf::from(path)));
    }
    found
}

/// Reads what `smbutil view` prints: a heading, a line of dashes, then a share on each line. The
/// type is read from under the heading, since a share's own name can have "Disk" in it.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn smbutil_shares(listing: &str) -> Vec<String> {
    let mut lines = listing.lines().skip_while(|line| !line.starts_with("Share"));
    let Some(column) = lines.next().and_then(|heading| heading.find("Type")) else { return Vec::new() };
    let mut shares: Vec<String> = Vec::new();
    for line in lines.skip_while(|line| !line.starts_with("---")).skip(1) {
        let Some((name, rest)) = line.is_char_boundary(column).then(|| line.split_at(column)) else { continue };
        let name = name.trim();
        if rest.split_whitespace().next() == Some("Disk") && !name.is_empty() && !name.ends_with('$') {
            shares.push(name.to_owned());
        }
    }
    shares.sort_by_key(|share| share.to_lowercase());
    shares
}

/// A Mac can list a server as `nas` or `nas.local`, so either counts as the same computer.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn same_server(a: &str, b: &str) -> bool {
    let (a, b) = (a.to_lowercase(), b.to_lowercase());
    a == b || a.starts_with(&format!("{b}.")) || b.starts_with(&format!("{a}."))
}

#[cfg(windows)]
mod platform {
    use super::*;
    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::NetworkManagement::NetManagement::NetApiBufferFree;
    use windows::Win32::NetworkManagement::WNet::{WNetAddConnection2W, WNetCancelConnection2W, CONNECT_TEMPORARY, NETRESOURCEW, NET_CONNECT_FLAGS, RESOURCETYPE_DISK};
    use windows::Win32::Storage::FileSystem::{NetShareEnum, SHARE_INFO_1};

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn describe(code: u32) -> String {
        match code {
            5 | 86 | 1326 => "The name or password wasn't accepted.".to_owned(),
            53 | 1231 | 1203 => "That computer couldn't be reached. Check its name and that it's on your network.".to_owned(),
            67 => "That shared folder couldn't be found. Check the computer's name and the folder's name.".to_owned(),
            1219 => "You're already connected to that computer under a different name. Disconnect first, then try again.".to_owned(),
            2401 | 2404 => "Some files on that share are still open. Close them, then try again.".to_owned(),
            other => format!("Couldn't connect (Windows error {other})."),
        }
    }

    fn connect(root: &str, user: &str, password: &str) -> u32 {
        let mut remote = wide(root);
        let resource = NETRESOURCEW { dwType: RESOURCETYPE_DISK, lpRemoteName: PWSTR(remote.as_mut_ptr()), ..Default::default() };
        let user = wide(user);
        let mut secret = wide(password);
        let user_arg = if user.len() > 1 { PCWSTR(user.as_ptr()) } else { PCWSTR::null() };
        let secret_arg = if secret.len() > 1 { PCWSTR(secret.as_ptr()) } else { PCWSTR::null() };
        let result = unsafe { WNetAddConnection2W(&resource, secret_arg, user_arg, CONNECT_TEMPORARY) };
        secret.fill(0);
        result.0
    }

    /// With no name or password, Windows uses the ones you signed in with.
    pub fn mount(address: &ShareAddress, user: &str, password: &str) -> Result<PathBuf, String> {
        match connect(&address.windows_root(), user, password) {
            0 => Ok(PathBuf::from(address.windows_path())),
            code => Err(describe(code)),
        }
    }

    pub fn unmount(address: &ShareAddress, _path: &std::path::Path) -> Result<(), String> {
        let name = wide(&address.windows_root());
        let code = unsafe { WNetCancelConnection2W(PCWSTR(name.as_ptr()), NET_CONNECT_FLAGS(0), false) };
        if code.0 == 0 {
            Ok(())
        } else {
            Err(describe(code.0))
        }
    }

    /// The shared folders a computer offers, leaving out hidden ones and printers.
    pub fn list_shares(server: &str, user: &str, password: &str) -> Result<Vec<String>, String> {
        const MAX_PREFERRED_LENGTH: u32 = u32::MAX;
        const HIDDEN_SHARE: u32 = 0x8000_0000;
        const TYPE_MASK: u32 = 0xFF;
        let ipc = format!(r"\\{server}\IPC$");
        let signed_in = !user.is_empty() && connect(&ipc, user, password) == 0;
        let name = wide(&format!(r"\\{server}"));
        let (mut buffer, mut read, mut total): (*mut u8, u32, u32) = (std::ptr::null_mut(), 0, 0);
        let code = unsafe { NetShareEnum(PCWSTR(name.as_ptr()), 1, &mut buffer, MAX_PREFERRED_LENGTH, &mut read, &mut total, None) };
        let mut shares = Vec::new();
        if code == 0 && !buffer.is_null() {
            let infos = unsafe { std::slice::from_raw_parts(buffer as *const SHARE_INFO_1, read as usize) };
            for info in infos {
                let kind = info.shi1_type.0;
                if kind & TYPE_MASK == 0 && kind & HIDDEN_SHARE == 0 {
                    shares.push(unsafe { info.shi1_netname.to_string() }.unwrap_or_default());
                }
            }
        }
        if !buffer.is_null() {
            unsafe { NetApiBufferFree(Some(buffer as *const _)) };
        }
        if signed_in {
            let ipc = wide(&ipc);
            let _ = unsafe { WNetCancelConnection2W(PCWSTR(ipc.as_ptr()), NET_CONNECT_FLAGS(0), false) };
        }
        if code != 0 {
            return Err(describe(code));
        }
        shares.sort_by_key(|share| share.to_lowercase());
        Ok(shares)
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use std::process::Command;

    pub(super) fn current_mounts() -> Vec<(String, String, PathBuf)> {
        let output = Command::new("/sbin/mount").output();
        output.map_or_else(|_| Vec::new(), |out| smb_mounts(&String::from_utf8_lossy(&out.stdout)))
    }

    /// With no password given, the Mac shows its own sign-in window and can use the Keychain.
    /// With no share given, it asks which share you want.
    pub fn mount(address: &ShareAddress, user: &str, password: &str) -> Result<PathBuf, String> {
        let before = current_mounts();
        let user = if user.is_empty() { address.user.as_str() } else { user };
        let mut script = format!("mount volume {}", apple_text(&address.url(user)));
        if !user.is_empty() && !password.is_empty() {
            script.push_str(&format!(" as user name {} with password {}", apple_text(user), apple_text(password)));
        }
        crate::system::run_apple_script(&script)?;
        let after = current_mounts();
        let found = if address.share.is_empty() {
            after.iter().find(|mount| !before.contains(mount))
        } else {
            let share = address.share.to_lowercase();
            after.iter().find(|(server, name, _)| *name == share && same_server(server, &address.server))
        };
        let Some((_, _, root)) = found else {
            return Err("The Mac said it connected, but the share couldn't be found. Look for it in Finder.".to_owned());
        };
        Ok(if address.folder.is_empty() { root.clone() } else { root.join(&address.folder) })
    }

    pub fn unmount(_address: &ShareAddress, path: &std::path::Path) -> Result<(), String> {
        let output = Command::new("/usr/sbin/diskutil").arg("unmount").arg(path).output().map_err(|error| error.to_string())?;
        if output.status.success() {
            Ok(())
        } else {
            Err("Couldn't disconnect. Close any files open on that share, then try again.".to_owned())
        }
    }

    /// Asks the computer which folders it shares. `smbutil` only takes a password on its command
    /// line, where other programs on this Mac could glimpse it, so a typed one is used only for this
    /// one short run. With none typed it tries without asking, then as a guest.
    pub fn list_shares(server: &str, user: &str, password: &str) -> Result<Vec<String>, String> {
        let view = |flag: Option<&str>, target: String| -> Option<Vec<String>> {
            let mut command = Command::new("/usr/bin/smbutil");
            command.arg("view");
            if let Some(flag) = flag {
                command.arg(flag);
            }
            let output = command.arg(target).stdin(std::process::Stdio::null()).output().ok()?;
            output.status.success().then(|| smbutil_shares(&String::from_utf8_lossy(&output.stdout)))
        };
        let person = percent_encode(user);
        let listed = if !user.is_empty() && !password.is_empty() {
            view(None, format!("//{person}:{}@{server}", percent_encode(password)))
        } else if !user.is_empty() {
            view(Some("-N"), format!("//{person}@{server}"))
        } else {
            view(Some("-N"), format!("//{server}")).or_else(|| view(Some("-G"), format!("//{server}")))
        };
        listed.ok_or_else(|| "Couldn't list that computer's folders. Type its name and password above and try again, or let the Mac ask.".to_owned())
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod platform {
    use super::*;
    use std::io::Write;
    use std::process::{Command, Stdio};

    pub fn mount(address: &ShareAddress, user: &str, password: &str) -> Result<PathBuf, String> {
        if address.share.is_empty() {
            return Err("Type the share's name too, for example nas/photos.".to_owned());
        }
        let mut child = Command::new("gio")
            .args(["mount", &address.url(user)])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|_| "Connecting needs the gio program, which wasn't found.".to_owned())?;
        if let Some(mut input) = child.stdin.take() {
            let _ = writeln!(input, "{user}\nWORKGROUP\n{password}");
        }
        let output = child.wait_with_output().map_err(|error| error.to_string())?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
        }
        let runtime = dirs::runtime_dir().ok_or("Couldn't find where the share was connected.")?;
        let root = runtime.join("gvfs").join(format!("smb-share:server={},share={}", address.server.to_lowercase(), address.share.to_lowercase()));
        Ok(if address.folder.is_empty() { root } else { root.join(&address.folder) })
    }

    pub fn unmount(address: &ShareAddress, _path: &std::path::Path) -> Result<(), String> {
        let output = Command::new("gio").args(["mount", "-u", &address.url("")]).output().map_err(|error| error.to_string())?;
        if output.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
        }
    }

    pub fn list_shares(_server: &str, _user: &str, _password: &str) -> Result<Vec<String>, String> {
        Err("Type the share's name too, for example nas/photos.".to_owned())
    }
}

pub use platform::{list_shares, mount, unmount};

/// True where the system itself asks which share you want when only a computer is named.
pub const SYSTEM_PICKS_SHARE: bool = cfg!(target_os = "macos");

/// Leaving the name and password blank is the usual way on a Mac.
pub const SYSTEM_ASKS_FOR_PASSWORD: bool = cfg!(target_os = "macos");

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(text: &str) -> ShareAddress {
        parse_address(text).unwrap()
    }

    #[test]
    fn every_way_of_writing_an_address_means_the_same() {
        for text in ["nas/photos", r"\\nas\photos", "//nas/photos", "smb://nas/photos", "SMB://nas/photos/", "  nas/photos  "] {
            let address = parsed(text);
            assert_eq!((address.server.as_str(), address.share.as_str(), address.folder.as_str()), ("nas", "photos", ""), "{text}");
        }
    }

    #[test]
    fn an_address_can_name_a_person_and_a_folder_inside_the_share() {
        let address = parsed("smb://sam@nas/My%20Photos/2026/june");
        assert_eq!(address.user, "sam");
        assert_eq!(address.share, "My Photos");
        assert_eq!(address.folder, "2026/june");
        assert_eq!(address.windows_path(), r"\\nas\My Photos\2026\june");
    }

    #[test]
    fn just_a_computer_name_is_allowed() {
        let address = parsed("nas");
        assert_eq!(address.share, "");
        assert_eq!(address.label(), "nas");
    }

    #[test]
    fn nonsense_addresses_are_refused() {
        assert!(parse_address("").is_err());
        assert!(parse_address("my nas/photos").is_err());
        assert!(parse_address("///").is_err());
    }

    #[test]
    fn urls_escape_what_they_have_to() {
        let address = parsed("nas/My Photos");
        assert_eq!(address.url(""), "smb://nas/My%20Photos");
        assert_eq!(address.url("sam lee"), "smb://sam%20lee@nas/My%20Photos");
    }

    #[test]
    fn a_share_is_the_same_share_however_it_was_typed() {
        assert_eq!(parsed("NAS/Photos").key(), parsed(r"\\nas\photos").key());
    }

    #[test]
    fn apple_script_text_cant_break_out_of_its_quotes() {
        assert_eq!(apple_text(r#"a"b\c"#), r#""a\"b\\c""#);
    }

    #[test]
    fn the_macs_mount_list_is_read_correctly() {
        let listing = "/dev/disk3s1 on / (apfs, local)\n//sam@NAS._smb._tcp.local/My%20Photos on /Volumes/My Photos (smbfs, nodev, nosuid, mounted by sam)\nmap auto_home on /System/Volumes/Data/home (autofs)\n";
        let found = smb_mounts(listing);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, "nas._smb._tcp.local");
        assert_eq!(found[0].1, "my photos");
        assert_eq!(found[0].2, PathBuf::from("/Volumes/My Photos"));
    }

    #[test]
    fn the_macs_share_list_is_read_correctly() {
        let listing = "Share                                           Type       Comments\n-------------------------------\nphotos                                          Disk\nMy Disk Backup                                  Disk       songs\nIPC$                                            Pipe       Remote IPC\nprinter                                         Printer\nsecret$                                         Disk\n\n5 shares listed\n";
        assert_eq!(smbutil_shares(listing), ["My Disk Backup", "photos"]);
        assert!(smbutil_shares("nothing useful").is_empty());
    }

    #[test]
    fn a_mac_can_name_a_computer_more_than_one_way() {
        assert!(same_server("NAS", "nas"));
        assert!(same_server("nas.local", "nas"));
        assert!(same_server("nas", "nas._smb._tcp.local"));
        assert!(!same_server("nas2", "nas"));
    }

    /// Connects to this computer's own hidden share, so it needs Windows' file sharing turned on.
    #[cfg(windows)]
    #[test]
    #[ignore = "uses this computer's file sharing"]
    fn connects_to_this_computers_own_share_and_disconnects() {
        let address = parsed(r"\\localhost\C$");
        let path = mount(&address, "", "").unwrap();
        assert!(std::fs::read_dir(&path).is_ok());
        unmount(&address, &path).unwrap();
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "waits for the network to give up"]
    fn a_computer_that_isnt_there_gives_a_plain_message() {
        let error = mount(&parsed("no-such-computer-here/none"), "", "").unwrap_err();
        assert!(!error.is_empty());
    }
}
