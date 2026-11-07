//! WebDAV through `curl`: Nextcloud, ownCloud, many NAS boxes and web hosts. HTTPS by default.

use std::path::Path;

use super::curl::{self, Call};
use super::{listing, split_last, Item, Profile, Provider};

pub struct WebDav {
    base: String,
    user: String,
    secret: String,
}

impl WebDav {
    pub fn new(profile: &Profile, secret: String) -> WebDav {
        let scheme = if profile.secure { "https" } else { "http" };
        WebDav { base: format!("{scheme}://{}:{}", profile.host, profile.port_or_default()), user: profile.user.clone(), secret }
    }

    fn url(&self, path: &str, folder: bool) -> String {
        let encoded: Vec<String> = path.split('/').map(crate::network::percent_encode).collect();
        let mut url = format!("{}{}", self.base, encoded.join("/"));
        if folder && !url.ends_with('/') {
            url.push('/');
        }
        url
    }

    fn call(&self, url: String) -> Call {
        Call::new(&url).sign_in(&self.user, &self.secret)
    }

    fn request(&self, method: &str, path: &str, folder: bool, headers: &[String]) -> Result<(u16, Vec<u8>), String> {
        let mut call = self.call(self.url(path, folder)).arg("-X").arg(method);
        for header in headers {
            call = call.arg("-H").arg(header.clone());
        }
        curl::http(&call)
    }
}

/// What an HTTP status means, when it isn't success.
fn status_problem(status: u16) -> String {
    match status {
        401 => "The server refused the sign-in. Check the user name and password.".into(),
        403 => "This sign-in isn't allowed to do that here.".into(),
        404 | 409 => "That isn't on the server (or the folder it's in isn't).".into(),
        405 => "Something with that name already exists, or the server doesn't allow that here.".into(),
        412 => "Something with that name already exists.".into(),
        423 => "It's locked on the server by someone else.".into(),
        507 => "The server is out of space.".into(),
        other => format!("The server said no (HTTP {other})."),
    }
}

fn ok(status: u16) -> Result<(), String> {
    if (200..300).contains(&status) {
        Ok(())
    } else {
        Err(status_problem(status))
    }
}

impl Provider for WebDav {
    fn list(&self, dir: &str) -> Result<Vec<Item>, String> {
        let (status, body) = self.request("PROPFIND", dir, true, &["Depth: 1".into(), "Content-Type: application/xml".into()])?;
        if status != 207 {
            return Err(status_problem(status));
        }
        let body = String::from_utf8_lossy(&body);
        let own = dir.trim_end_matches('/');
        let mut items = Vec::new();
        for response in listing::elements(&body, "response") {
            let Some(href) = listing::element(response, "href") else { continue };
            // A server may give a whole address or only its path.
            let path = href.split_once("://").map_or(href.as_str(), |(_, rest)| rest.find('/').map_or("/", |at| &rest[at..]));
            let path = listing::percent_decode(path);
            let trimmed = path.trim_end_matches('/');
            // The folder itself is listed too; only what's directly inside it counts.
            let (parent, name) = split_last(trimmed);
            if trimmed.is_empty() || trimmed == own || parent.trim_end_matches('/') != own || name.is_empty() {
                continue;
            }
            let name = name.to_owned();
            let is_dir = !listing::elements(response, "collection").is_empty();
            let size = listing::element(response, "getcontentlength").and_then(|size| size.parse().ok()).unwrap_or(0);
            let modified = listing::element(response, "getlastmodified").and_then(|text| listing::http_date(&text));
            items.push(Item { name, is_dir, size, modified, is_link: false });
        }
        Ok(items)
    }

    fn download(&self, path: &str, to: &Path, size: u64, progress: &mut dyn FnMut(u64) -> bool) -> Result<(), String> {
        let call = self.call(self.url(path, false)).arg("--fail").arg("--output").arg(to.to_string_lossy().into_owned());
        curl::transfer(&call, Some(to), size, progress).map(|_| ())
    }

    fn upload(&self, from: &Path, path: &str, progress: &mut dyn FnMut(u64) -> bool) -> Result<(), String> {
        // Up under a temporary name, then moved into place with "don't overwrite", which the
        // server itself refuses if the name has been taken.
        let (dir, name) = split_last(path);
        let partial = super::join(dir, &format!(".{name}.waypoint-partial"));
        let size = std::fs::metadata(from).map_or(0, |meta| meta.len());
        let call = self.call(self.url(&partial, false)).arg("--fail").arg("--upload-file").arg(from.to_string_lossy().into_owned());
        if let Err(error) = curl::transfer(&call, None, size, progress) {
            // What arrived of a stopped or failed upload is taken away again.
            let _ = self.request("DELETE", &partial, false, &[]);
            return Err(error);
        }
        let moved = self.rename(&partial, path);
        if moved.is_err() {
            let _ = self.request("DELETE", &partial, false, &[]);
        }
        moved
    }

    fn make_folder(&self, path: &str) -> Result<(), String> {
        ok(self.request("MKCOL", path, true, &[])?.0)
    }

    fn rename(&self, from: &str, to: &str) -> Result<(), String> {
        let (status, _) = self.request("MOVE", from, false, &[format!("Destination: {}", self.url(to, false)), "Overwrite: F".into()])?;
        // A folder's address ends in a slash; servers point there rather than moving it.
        if matches!(status, 301 | 302 | 307 | 308) {
            let (status, _) = self.request("MOVE", from, true, &[format!("Destination: {}", self.url(to, true)), "Overwrite: F".into()])?;
            return ok(status);
        }
        ok(status)
    }

    fn remove(&self, path: &str, is_dir: bool) -> Result<(), String> {
        ok(self.request("DELETE", path, is_dir, &[])?.0)
    }

    fn removes_whole_folders(&self) -> bool {
        true
    }
}
