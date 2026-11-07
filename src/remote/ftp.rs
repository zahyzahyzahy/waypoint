//! FTP and FTPS through `curl`. FTPS (explicit TLS, the usual kind) is the default; plain FTP is
//! only used when chosen, with a warning where the connection is set up.

use std::path::Path;

use super::curl::{self, Call};
use super::{listing, split_last, Item, Profile, Provider};

pub struct Ftp {
    base: String,
    user: String,
    secret: String,
    secure: bool,
}

impl Ftp {
    pub fn new(profile: &Profile, secret: String) -> Ftp {
        Ftp { base: format!("ftp://{}:{}", profile.host, profile.port_or_default()), user: profile.user.clone(), secret, secure: profile.secure }
    }

    /// An address on the server, each part made safe for a URL.
    fn url(&self, path: &str, folder: bool) -> String {
        let encoded: Vec<String> = path.split('/').map(crate::network::percent_encode).collect();
        let mut url = format!("{}{}", self.base, encoded.join("/"));
        if folder && !url.ends_with('/') {
            url.push('/');
        }
        url
    }

    fn call(&self, url: String) -> Call {
        let mut call = Call::new(&url).sign_in(&self.user, &self.secret);
        if self.secure {
            call = call.arg("--ssl-reqd");
        }
        call
    }

    /// Sends FTP commands (such as `DELE /a.txt`) without transferring anything.
    fn command(&self, commands: &[String]) -> Result<(), String> {
        let mut call = self.call(self.url("/", true)).arg("--list-only").arg("--output").arg(if cfg!(windows) { "NUL" } else { "/dev/null" });
        for command in commands {
            call = call.arg("--quote").arg(command.clone());
        }
        curl::run(&call).map(|_| ())
    }
}

/// A path as FTP commands take it: relative to the folder the sign-in starts in, as an FTP
/// address's path is too. Line breaks would start another command, so they're refused.
fn plain(path: &str) -> Result<String, String> {
    if path.contains(['\r', '\n']) {
        return Err("That name can't be used on an FTP server.".into());
    }
    let relative = path.trim_start_matches('/');
    Ok(if relative.is_empty() { ".".to_owned() } else { relative.to_owned() })
}

impl Provider for Ftp {
    fn list(&self, dir: &str) -> Result<Vec<Item>, String> {
        let out = curl::run(&self.call(self.url(dir, true)))?;
        Ok(String::from_utf8_lossy(&out).lines().filter_map(listing::ls_line).collect())
    }

    fn download(&self, path: &str, to: &Path, size: u64, progress: &mut dyn FnMut(u64) -> bool) -> Result<(), String> {
        let call = self.call(self.url(path, false)).arg("--output").arg(to.to_string_lossy().into_owned());
        curl::transfer(&call, Some(to), size, progress).map(|_| ())
    }

    fn upload(&self, from: &Path, path: &str, progress: &mut dyn FnMut(u64) -> bool) -> Result<(), String> {
        // Sent under a temporary name and renamed once whole, so a cut-off upload never looks
        // finished. FTP's rename can replace on some servers, so the name is checked just before.
        let (dir, name) = split_last(path);
        let partial = super::join(dir, &format!(".{name}.waypoint-partial"));
        let size = std::fs::metadata(from).map_or(0, |meta| meta.len());
        let call = self.call(self.url(&partial, false)).arg("--upload-file").arg(from.to_string_lossy().into_owned()).arg("--ftp-create-dirs");
        if let Err(error) = curl::transfer(&call, None, size, progress) {
            // What arrived of a stopped or failed upload is taken away again.
            let _ = self.command(&[format!("DELE {}", plain(&partial)?)]);
            return Err(error);
        }
        if self.stat(path)?.is_some() {
            let _ = self.command(&[format!("DELE {}", plain(&partial)?)]);
            return Err("Something with that name appeared on the server meanwhile, so it was left as it was.".into());
        }
        self.rename(&partial, path)
    }

    fn make_folder(&self, path: &str) -> Result<(), String> {
        self.command(&[format!("MKD {}", plain(path)?)])
    }

    fn rename(&self, from: &str, to: &str) -> Result<(), String> {
        self.command(&[format!("RNFR {}", plain(from)?), format!("RNTO {}", plain(to)?)])
    }

    fn remove(&self, path: &str, is_dir: bool) -> Result<(), String> {
        self.command(&[format!("{} {}", if is_dir { "RMD" } else { "DELE" }, plain(path)?)])
    }
}
