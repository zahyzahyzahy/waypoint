//! Remote storage: SFTP, FTP and FTPS, WebDAV and S3-compatible storage, browsed like folders.
//!
//! A saved connection is a `Profile`. Places on it are paths such as `remote:Work/reports/2026`,
//! where `Work` is the profile's name, so remote folders fit the tabs, the path bar, the history and
//! bookmarks like any other. Each kind of server is a `Provider`; adding another is a new file and
//! one line in `provider_for`.
//!
//! Nothing here keeps a connection open: each step opens one, as the system's `curl` and `sftp`
//! do, which makes a dropped connection simply the next step's error, and a retry a fresh start.
//! Copies to and from a server go through the same transfer list, progress, Stop and retry as local
//! ones (see `transfer`).

mod askpass;
pub(crate) mod curl;
mod ftp;
pub mod listing;
mod s3;
mod sftp;
pub mod transfer;
mod webdav;

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError, RwLock};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::fsops::{self, Entry, ListMsg};

pub use askpass::{answer as answer_askpass, VARIABLE as ASKPASS_VARIABLE};

pub const ROOT: &str = "remote:";

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Kind {
    #[default]
    Sftp,
    /// FTP; `secure` chooses FTPS (TLS), which is the default.
    Ftp,
    WebDav,
    S3,
}

impl Kind {
    pub const ALL: [Kind; 4] = [Kind::Sftp, Kind::Ftp, Kind::WebDav, Kind::S3];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Sftp => "SFTP (SSH)",
            Kind::Ftp => "FTP / FTPS",
            Kind::WebDav => "WebDAV",
            Kind::S3 => "S3-compatible storage",
        }
    }
}

/// A saved connection. The password, passphrase or secret key is never in here: it's in the
/// system's password store (Windows Credential Manager, the Mac's Keychain), or only in memory
/// for this run where there's no store or it wasn't to be saved.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub struct Profile {
    /// Also its address: `remote:<name>/...`. Unique.
    pub name: String,
    pub kind: Kind,
    /// A server name or address. For S3, the endpoint, such as `s3.eu-west-1.amazonaws.com`.
    pub host: String,
    /// 0 for the usual one.
    pub port: u16,
    /// For S3, the access key.
    pub user: String,
    /// The folder it opens in; for S3, the bucket, optionally followed by a folder.
    pub start: String,
    /// TLS: FTPS for FTP, HTTPS for WebDAV and S3. On by default; plain needs choosing.
    pub secure: bool,
    /// S3 only: the region requests are signed for.
    pub region: String,
    /// SFTP only: a private key file, instead of or as well as a password.
    pub key_file: String,
    /// Whether the password is kept in the system's password store between runs.
    pub remember: bool,
}

impl Profile {
    pub fn new(kind: Kind) -> Profile {
        Profile { kind, secure: true, remember: true, region: "us-east-1".into(), ..Profile::default() }
    }

    pub fn port_or_default(&self) -> u16 {
        if self.port != 0 {
            return self.port;
        }
        match (self.kind, self.secure) {
            (Kind::Sftp, _) => 22,
            (Kind::Ftp, _) => 21,
            (Kind::WebDav | Kind::S3, true) => 443,
            (Kind::WebDav | Kind::S3, false) => 80,
        }
    }

    /// What's wrong with it, if anything, before anything is tried.
    pub fn problem(&self) -> Option<&'static str> {
        if self.name.trim().is_empty() {
            return Some("Give it a name.");
        }
        if self.name.contains(['/', '\\', ':']) {
            return Some("A name can't contain / \\ or :.");
        }
        if self.host.trim().is_empty() {
            return Some("Say which server it's on.");
        }
        // Only what a server name or address can hold: anything else could be taken by curl or
        // ssh as something other than the server (an option, another address, a sign-in).
        let host_ok = self.host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '[' | ']')) && !self.host.starts_with('-');
        if !host_ok {
            return Some("Give the server's name or address only, without a scheme, spaces, @ or slashes.");
        }
        if self.user.starts_with('-') || self.user.contains(['\r', '\n']) || self.region.contains(['"', '\\', '\r', '\n']) {
            return Some("The user name or region holds something that can't be used.");
        }
        if self.kind == Kind::S3 && self.start.trim_matches('/').is_empty() {
            return Some("Say which bucket to open.");
        }
        None
    }

    /// Said plainly beside a connection that sends things readable.
    pub fn warning(&self) -> Option<&'static str> {
        match (self.kind, self.secure) {
            (Kind::Ftp, false) => Some("Plain FTP sends everything, your password included, readable by anyone on the way. Use it only on a network you trust, and only if the server offers nothing better."),
            (Kind::WebDav | Kind::S3, false) => Some("Without HTTPS, everything is sent readable on the way. Use it only on a network you trust."),
            _ => None,
        }
    }

    pub fn place(&self) -> PathBuf {
        PathBuf::from(format!("{ROOT}{}", self.name))
    }

    /// A short description, such as "SFTP, sam@files.example.com".
    pub fn summary(&self) -> String {
        let who = if self.user.is_empty() || self.kind == Kind::S3 { String::new() } else { format!("{}@", self.user) };
        let kind = match (self.kind, self.secure) {
            (Kind::Sftp, _) => "SFTP",
            (Kind::Ftp, true) => "FTPS",
            (Kind::Ftp, false) => "FTP",
            (Kind::WebDav, _) => "WebDAV",
            (Kind::S3, _) => "S3",
        };
        format!("{kind}, {who}{}", self.host)
    }
}

/// One thing on a server.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub is_link: bool,
}

/// What one kind of server can do. Paths are on the server, starting with `/`. Nothing here ever
/// replaces something that's there: an upload or a rename onto a taken name fails.
pub trait Provider: Send {
    fn list(&self, dir: &str) -> Result<Vec<Item>, String>;
    /// Copies a file down into `to`, which doesn't exist yet. `progress` hears the bytes so far and
    /// says whether to go on.
    fn download(&self, path: &str, to: &Path, size: u64, progress: &mut dyn FnMut(u64) -> bool) -> Result<(), String>;
    /// Copies a file up to `path`, which mustn't exist.
    fn upload(&self, from: &Path, path: &str, progress: &mut dyn FnMut(u64) -> bool) -> Result<(), String>;
    fn make_folder(&self, path: &str) -> Result<(), String>;
    fn rename(&self, from: &str, to: &str) -> Result<(), String>;
    /// Removes a file, or a folder that's already empty.
    fn remove(&self, path: &str, is_dir: bool) -> Result<(), String>;
    /// Whether removing a folder takes what's in it as well (WebDAV and S3 do it in one go).
    fn removes_whole_folders(&self) -> bool {
        false
    }
    /// What's at `path`, if anything. By default, looked up in its folder.
    fn stat(&self, path: &str) -> Result<Option<Item>, String> {
        let (dir, name) = split_last(path);
        if name.is_empty() {
            return Ok(Some(Item { name: String::new(), is_dir: true, size: 0, modified: None, is_link: false }));
        }
        Ok(self.list(dir)?.into_iter().find(|item| item.name == name))
    }
}

/// "/a/b/c.txt" as ("/a/b", "c.txt").
pub fn split_last(path: &str) -> (&str, &str) {
    let path = path.trim_end_matches('/');
    match path.rsplit_once('/') {
        Some(("", name)) => ("/", name),
        Some((dir, name)) => (dir, name),
        None => ("/", path),
    }
}

/// "/a" and "b" as "/a/b".
pub fn join(dir: &str, name: &str) -> String {
    format!("{}/{}", dir.trim_end_matches('/'), name.trim_start_matches('/'))
}

// ------------------------------------------------------------------------------------------------
// Profiles and their secrets

static PROFILES: RwLock<Vec<Profile>> = RwLock::new(Vec::new());
/// Secrets for this run only: where there's no password store, or one wasn't to be saved.
static SECRETS: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

/// Makes the saved connections known to everything that lists or copies, from any thread.
pub fn set_profiles(profiles: &[Profile]) {
    *PROFILES.write().unwrap_or_else(PoisonError::into_inner) = profiles.to_vec();
}

pub fn profile(name: &str) -> Option<Profile> {
    PROFILES.read().unwrap_or_else(PoisonError::into_inner).iter().find(|profile| profile.name == name).cloned()
}

#[cfg(any(windows, target_os = "macos"))]
fn keychain(name: &str) -> Option<keyring::Entry> {
    keyring::Entry::new("Waypoint", &format!("remote:{name}")).ok()
}

/// Whether secrets can be kept between runs here.
pub fn can_remember() -> bool {
    cfg!(any(windows, target_os = "macos"))
}

/// Keeps a connection's secret: in the password store if asked and possible, and in memory.
pub fn set_secret(profile: &Profile, secret: &str) -> Result<(), String> {
    {
        let mut secrets = SECRETS.lock().unwrap_or_else(PoisonError::into_inner);
        secrets.retain(|(name, _)| *name != profile.name);
        secrets.push((profile.name.clone(), secret.to_owned()));
    }
    #[cfg(any(windows, target_os = "macos"))]
    if profile.remember {
        let entry = keychain(&profile.name).ok_or("The password store couldn't be opened.")?;
        entry.set_password(secret).map_err(|error| format!("The password couldn't be saved: {error}"))?;
    }
    Ok(())
}

/// The secret for a connection, from this run's memory or the password store.
pub fn secret(name: &str) -> Option<String> {
    if let Some((_, secret)) = SECRETS.lock().unwrap_or_else(PoisonError::into_inner).iter().find(|(known, _)| known == name) {
        return Some(secret.clone());
    }
    #[cfg(any(windows, target_os = "macos"))]
    if let Some(secret) = keychain(name).and_then(|entry| entry.get_password().ok()) {
        SECRETS.lock().unwrap_or_else(PoisonError::into_inner).push((name.to_owned(), secret.clone()));
        return Some(secret);
    }
    None
}

/// Forgets a connection's secret everywhere (when it's removed, or "forget password").
pub fn forget_secret(name: &str) {
    SECRETS.lock().unwrap_or_else(PoisonError::into_inner).retain(|(known, _)| known != name);
    #[cfg(any(windows, target_os = "macos"))]
    if let Some(entry) = keychain(name) {
        let _ = entry.delete_credential();
    }
}

/// A connection's own way of talking to its server.
pub fn provider_for(profile: &Profile, secret: Option<String>) -> Box<dyn Provider> {
    let secret = secret.unwrap_or_default();
    match profile.kind {
        Kind::Sftp => Box::new(sftp::Sftp::new(profile, secret)),
        Kind::Ftp => Box::new(ftp::Ftp::new(profile, secret)),
        Kind::WebDav => Box::new(webdav::WebDav::new(profile, secret)),
        Kind::S3 => Box::new(s3::S3::new(profile, secret)),
    }
}

// ------------------------------------------------------------------------------------------------
// Places

pub fn is_remote(path: &Path) -> bool {
    path.to_str().is_some_and(|text| text.starts_with(ROOT))
}

/// A place's connection name and its path on the server, as "/a/b".
pub fn split(path: &Path) -> Option<(String, String)> {
    let text = path.to_str()?.strip_prefix(ROOT)?.replace('\\', "/");
    let (name, rest) = text.split_once('/').unwrap_or((&text, ""));
    let parts: Vec<&str> = rest.split('/').filter(|part| !part.is_empty() && *part != ".").collect();
    // Never "..": it would point at a different place on the server than the one shown.
    if parts.contains(&"..") {
        return None;
    }
    Some((name.to_owned(), format!("/{}", parts.join("/"))))
}

pub fn place_of(name: &str, server_path: &str) -> PathBuf {
    let rest = server_path.trim_matches('/');
    PathBuf::from(if rest.is_empty() { format!("{ROOT}{name}") } else { format!("{ROOT}{name}/{rest}") })
}

/// A place inside a remote folder, always with `/`, as the server uses.
pub fn child(dir: &Path, name: &str) -> PathBuf {
    let (connection, path) = split(dir).unwrap_or_default();
    place_of(&connection, &join(&path, name))
}

pub fn parent(path: &Path) -> Option<PathBuf> {
    let (name, rest) = split(path)?;
    (rest != "/").then(|| place_of(&name, split_last(&rest).0))
}

pub fn title(path: &Path) -> String {
    match split(path) {
        Some((name, rest)) if rest == "/" => name,
        Some((_, rest)) => split_last(&rest).1.to_owned(),
        None => String::new(),
    }
}

/// The clickable pieces of the path bar.
pub fn crumbs(path: &Path) -> Vec<(String, PathBuf)> {
    let Some((name, rest)) = split(path) else { return Vec::new() };
    let mut crumbs = vec![(name.clone(), place_of(&name, "/"))];
    let mut sofar = String::new();
    for part in rest.split('/').filter(|part| !part.is_empty()) {
        sofar = join(&sofar, part);
        crumbs.push((part.to_owned(), place_of(&name, &sofar)));
    }
    crumbs
}

/// The provider and server path for a place, or why it can't be reached.
pub fn open(path: &Path) -> Result<(Box<dyn Provider>, Profile, String), String> {
    let (name, rest) = split(path).ok_or("That isn't a remote place.")?;
    let profile = profile(&name).ok_or_else(|| format!("There's no saved connection called \"{name}\". Open Remote storage to add it."))?;
    if let Some(problem) = profile.problem() {
        return Err(format!("The connection \"{name}\" can't be used as it is: {problem} Change it in Remote storage."));
    }
    let secret = secret(&name);
    if secret.is_none() && profile.kind != Kind::Sftp {
        return Err(format!("Not connected to \"{name}\". Connect from Remote storage first."));
    }
    let server = server_path(&profile, &rest);
    Ok((provider_for(&profile, secret), profile, server))
}

/// Where a place is on the server: below the connection's starting folder.
pub fn server_path(profile: &Profile, rest: &str) -> String {
    let start = if profile.kind == Kind::S3 { String::new() } else { profile.start.trim_matches('/').to_owned() };
    if start.is_empty() {
        rest.to_owned()
    } else {
        join(&format!("/{start}"), rest)
    }
}

/// Lists a remote folder into a panel, as `fsextra` does for local ones.
pub fn list(dir: &Path, tx: &std::sync::mpsc::Sender<ListMsg>) {
    let outcome = open(dir).and_then(|(provider, _, server)| provider.list(&server));
    match outcome {
        Ok(items) => {
            // A name a server gives that can't be one item here (".", "..", with a slash or a
            // backslash) is left out: acting on it would reach somewhere else.
            let entries: Vec<Entry> = items.into_iter().filter(|item| plain_name(&item.name)).map(|item| entry_for(dir, item)).collect();
            let _ = tx.send(ListMsg::Batch(entries));
            let _ = tx.send(ListMsg::Done(None));
        }
        Err(error) => {
            let _ = tx.send(ListMsg::Done(Some(error)));
        }
    }
}

/// Whether a server's name for something is a single, ordinary name.
pub fn plain_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..") && !name.contains(['/', '\\', '\0', '\r', '\n'])
}

fn entry_for(dir: &Path, item: Item) -> Entry {
    let kind = fsops::kind_of(&item.name.to_lowercase(), item.is_dir);
    let mut entry = Entry::virtual_item(item.name.clone(), child(dir, &item.name), item.is_dir, kind);
    entry.size = item.size;
    entry.modified = item.modified;
    entry
}

/// Tries a connection, as the manager's Test button does. Gives back how many items are at the top.
pub fn test(profile: &Profile, secret: Option<String>) -> Result<usize, String> {
    if let Some(problem) = profile.problem() {
        return Err(problem.to_owned());
    }
    provider_for(profile, secret).list(&server_path(profile, "/")).map(|items| items.len())
}

/// Makes a folder in a remote folder, never over anything.
pub fn make_folder(dir: &Path, name: &str) -> Result<PathBuf, String> {
    fsops::checked_name(name)?;
    let (provider, _, server) = open(dir)?;
    let target = join(&server, name);
    if provider.stat(&target)?.is_some() {
        return Err("Something with that name already exists.".into());
    }
    provider.make_folder(&target)?;
    Ok(child(dir, name))
}

/// Renames something on a server, never over anything.
pub fn rename(path: &Path, new_name: &str) -> Result<PathBuf, String> {
    fsops::checked_name(new_name)?;
    let (provider, _, server) = open(path)?;
    let (dir, _) = split_last(&server);
    let target = join(dir, new_name);
    if provider.stat(&target)?.is_some() {
        return Err("Something with that name already exists.".into());
    }
    provider.rename(&server, &target)?;
    Ok(parent(path).map_or_else(|| path.to_path_buf(), |parent| child(&parent, new_name)))
}

#[cfg(test)]
mod tests;
