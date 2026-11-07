//! S3-compatible storage (Amazon S3, Backblaze B2, Wasabi, Cloudflare R2, MinIO, SeaweedFS...)
//! through `curl`, which signs each request itself (AWS Signature Version 4).
//!
//! S3 has no folders, only names with slashes; a "folder" is what names share up to a slash, plus
//! an empty marker object ending in `/` when one is made empty. An upload is whole or nothing, so
//! no temporary name is needed, and it's sent with "only if nothing is there".

use std::path::Path;

use super::curl::{self, Call};
use super::{listing, Item, Profile, Provider};

/// The most a single upload can be; bigger needs S3's multipart upload, not done yet.
const MOST_SINGLE_UPLOAD: u64 = 5 << 30;

pub struct S3 {
    base: String,
    bucket: String,
    /// A folder inside the bucket the connection starts in, as a prefix ("photos/").
    prefix: String,
    region: String,
    key: String,
    secret: String,
}

impl S3 {
    pub fn new(profile: &Profile, secret: String) -> S3 {
        let scheme = if profile.secure { "https" } else { "http" };
        let start = profile.start.trim_matches('/');
        let (bucket, prefix) = start.split_once('/').unwrap_or((start, ""));
        let prefix = if prefix.is_empty() { String::new() } else { format!("{}/", prefix.trim_matches('/')) };
        let host = if profile.port == 0 { profile.host.clone() } else { format!("{}:{}", profile.host, profile.port) };
        let region = if profile.region.trim().is_empty() { "us-east-1".to_owned() } else { profile.region.trim().to_owned() };
        S3 { base: format!("{scheme}://{host}"), bucket: bucket.to_owned(), prefix, region, key: profile.user.clone(), secret }
    }

    /// The object name for a path: below the starting folder, without a leading slash.
    fn key_of(&self, path: &str) -> String {
        format!("{}{}", self.prefix, path.trim_start_matches('/'))
    }

    fn url_of_key(&self, key: &str) -> String {
        let encoded: Vec<String> = key.split('/').map(crate::network::percent_encode).collect();
        format!("{}/{}/{}", self.base, crate::network::percent_encode(&self.bucket), encoded.join("/"))
    }

    fn call(&self, url: String) -> Call {
        Call::new(&url).sign_in(&self.key, &self.secret).config(format!("aws-sigv4 = \"aws:amz:{}:s3\"", super::curl::quoted(&self.region)))
    }

    fn request(&self, method: &str, key: &str, headers: &[String]) -> Result<(u16, Vec<u8>), String> {
        let mut call = self.call(self.url_of_key(key)).arg("-X").arg(method);
        for header in headers {
            call = call.arg("-H").arg(header.clone());
        }
        curl::http(&call)
    }

    /// Every object name starting with `prefix`, page by page (1,000 at a time).
    fn all_keys(&self, prefix: &str) -> Result<Vec<String>, String> {
        let mut keys = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let (_, body) = self.list_page(prefix, None, token.as_deref())?;
            let body = String::from_utf8_lossy(&body).into_owned();
            for contents in listing::elements(&body, "Contents") {
                if let Some(key) = listing::element(contents, "Key") {
                    keys.push(key);
                }
            }
            token = next_token(&body);
            if token.is_none() || keys.len() > 1_000_000 {
                return Ok(keys);
            }
        }
    }

    fn list_page(&self, prefix: &str, delimiter: Option<&str>, token: Option<&str>) -> Result<(u16, Vec<u8>), String> {
        let mut query = format!("list-type=2&prefix={}", crate::network::percent_encode(prefix));
        if let Some(delimiter) = delimiter {
            query.push_str(&format!("&delimiter={}", crate::network::percent_encode(delimiter)));
        }
        if let Some(token) = token {
            query.push_str(&format!("&continuation-token={}", crate::network::percent_encode(token)));
        }
        let url = format!("{}/{}?{query}", self.base, crate::network::percent_encode(&self.bucket));
        let (status, body) = curl::http(&self.call(url))?;
        if status != 200 {
            return Err(problem(status, &body));
        }
        Ok((status, body))
    }
}

fn next_token(body: &str) -> Option<String> {
    (listing::element(body, "IsTruncated").as_deref() == Some("true")).then(|| listing::element(body, "NextContinuationToken")).flatten()
}

/// What an S3 error means, using its own code where it gives one.
fn problem(status: u16, body: &[u8]) -> String {
    let body = String::from_utf8_lossy(body);
    match listing::element(&body, "Code").as_deref() {
        Some("InvalidAccessKeyId") => "That access key isn't known to the server.".into(),
        Some("SignatureDoesNotMatch") => "The secret key doesn't match the access key (or the region is wrong).".into(),
        Some("NoSuchBucket") => "There's no bucket by that name here.".into(),
        Some("AccessDenied") => "This key isn't allowed to do that here.".into(),
        Some("PreconditionFailed") => "Something with that name already exists.".into(),
        Some("AuthorizationHeaderMalformed") => "The region is wrong for this bucket.".into(),
        Some(other) => format!("The server said no ({other})."),
        None => match status {
            403 => "This key isn't allowed to do that here.".into(),
            404 => "That isn't there.".into(),
            412 => "Something with that name already exists.".into(),
            _ => format!("The server said no (HTTP {status})."),
        },
    }
}

impl Provider for S3 {
    fn list(&self, dir: &str) -> Result<Vec<Item>, String> {
        let prefix = {
            let key = self.key_of(dir);
            if key.is_empty() || key.ends_with('/') { key } else { format!("{key}/") }
        };
        let mut items = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let (_, body) = self.list_page(&prefix, Some("/"), token.as_deref())?;
            let body = String::from_utf8_lossy(&body).into_owned();
            for common in listing::elements(&body, "CommonPrefixes") {
                if let Some(name) = listing::element(common, "Prefix").and_then(|full| full.strip_prefix(&prefix).map(|rest| rest.trim_end_matches('/').to_owned())) {
                    if !name.is_empty() {
                        items.push(Item { name, is_dir: true, size: 0, modified: None, is_link: false });
                    }
                }
            }
            for contents in listing::elements(&body, "Contents") {
                let Some(key) = listing::element(contents, "Key") else { continue };
                let Some(name) = key.strip_prefix(&prefix) else { continue };
                // The folder's own marker isn't something in it.
                if name.is_empty() || name.ends_with('/') {
                    continue;
                }
                let size = listing::element(contents, "Size").and_then(|size| size.parse().ok()).unwrap_or(0);
                let modified = listing::element(contents, "LastModified").and_then(|text| listing::iso_date(&text));
                items.push(Item { name: name.to_owned(), is_dir: false, size, modified, is_link: false });
            }
            token = next_token(&body);
            if token.is_none() || items.len() > 200_000 {
                return Ok(items);
            }
        }
    }

    fn stat(&self, path: &str) -> Result<Option<Item>, String> {
        let key = self.key_of(path);
        if key.is_empty() {
            return Ok(Some(Item { name: String::new(), is_dir: true, size: 0, modified: None, is_link: false }));
        }
        let (status, _) = curl::http(&self.call(self.url_of_key(&key)).arg("--head"))?;
        let name = super::split_last(path).1.to_owned();
        if (200..300).contains(&status) {
            return Ok(Some(Item { name, is_dir: false, size: 0, modified: None, is_link: false }));
        }
        // A folder is anything with names below it.
        let (_, body) = self.list_page(&format!("{key}/"), Some("/"), None)?;
        let body = String::from_utf8_lossy(&body);
        let has_any = listing::element(&body, "KeyCount").and_then(|count| count.parse::<u64>().ok()).unwrap_or(0) > 0;
        Ok(has_any.then_some(Item { name, is_dir: true, size: 0, modified: None, is_link: false }))
    }

    fn download(&self, path: &str, to: &Path, size: u64, progress: &mut dyn FnMut(u64) -> bool) -> Result<(), String> {
        let call = self.call(self.url_of_key(&self.key_of(path))).arg("--fail").arg("--output").arg(to.to_string_lossy().into_owned());
        curl::transfer(&call, Some(to), size, progress).map(|_| ())
    }

    fn upload(&self, from: &Path, path: &str, progress: &mut dyn FnMut(u64) -> bool) -> Result<(), String> {
        let size = std::fs::metadata(from).map_or(0, |meta| meta.len());
        if size > MOST_SINGLE_UPLOAD {
            return Err("Files over 5 GB can't be sent to S3 storage yet.".into());
        }
        // Checked first as well, for servers that ignore "only if nothing is there".
        if self.stat(path)?.is_some() {
            return Err("Something with that name already exists.".into());
        }
        let call = self
            .call(self.url_of_key(&self.key_of(path)))
            .arg("--upload-file")
            .arg(from.to_string_lossy().into_owned())
            .arg("-H")
            .arg("If-None-Match: *")
            .arg("-w")
            .arg("%{http_code}");
        let out = curl::transfer(&call, None, size, progress)?;
        let text = String::from_utf8_lossy(&out);
        let status: u16 = text.get(text.len().saturating_sub(3)..).and_then(|code| code.parse().ok()).unwrap_or(0);
        if (200..300).contains(&status) {
            Ok(())
        } else {
            Err(problem(status, text[..text.len().saturating_sub(3)].as_bytes()))
        }
    }

    fn make_folder(&self, path: &str) -> Result<(), String> {
        let key = format!("{}/", self.key_of(path).trim_end_matches('/'));
        let (status, body) = self.request("PUT", &key, &["Content-Length: 0".into()])?;
        if (200..300).contains(&status) {
            Ok(())
        } else {
            Err(problem(status, &body))
        }
    }

    fn rename(&self, from: &str, to: &str) -> Result<(), String> {
        // S3 can't rename: each object is copied to its new name, then the old one removed.
        let (old, new) = (self.key_of(from), self.key_of(to));
        let keys: Vec<String> = match self.stat(from)? {
            Some(item) if item.is_dir => self.all_keys(&format!("{old}/"))?,
            Some(_) => vec![old.clone()],
            None => return Err("That isn't there any more.".into()),
        };
        for key in &keys {
            let target = format!("{new}{}", &key[old.len()..]);
            if key.ends_with('/') {
                // An empty folder's marker: made afresh (some servers don't keep it as an object).
                let (status, body) = self.request("PUT", &target, &["Content-Length: 0".into()])?;
                if !(200..300).contains(&status) {
                    return Err(problem(status, &body));
                }
                continue;
            }
            // Checked as well as asked of the server, for servers that ignore "only if nothing is there".
            if (200..300).contains(&curl::http(&self.call(self.url_of_key(&target)).arg("--head"))?.0) {
                return Err("Something with that name already exists.".into());
            }
            let source = format!("/{}/{}", self.bucket, key.split('/').map(crate::network::percent_encode).collect::<Vec<_>>().join("/"));
            let (status, body) = self.request("PUT", &target, &[format!("x-amz-copy-source: {source}"), "If-None-Match: *".into()])?;
            if !(200..300).contains(&status) {
                return Err(problem(status, &body));
            }
        }
        for key in &keys {
            let _ = self.request("DELETE", key, &[]);
        }
        Ok(())
    }

    fn remove(&self, path: &str, is_dir: bool) -> Result<(), String> {
        let key = self.key_of(path);
        let mut keys = if is_dir { self.all_keys(&format!("{}/", key.trim_end_matches('/')))? } else { vec![key.clone()] };
        if is_dir {
            // The folder's own marker last, which some servers keep apart from the listing.
            keys.push(format!("{}/", key.trim_end_matches('/')));
            // Deepest first: some servers won't remove a folder's marker while anything is below it.
            keys.sort_by(|a, b| b.cmp(a));
            keys.dedup();
        }
        for key in keys {
            let (status, body) = self.request("DELETE", &key, &[])?;
            if !(200..300).contains(&status) && status != 404 {
                return Err(problem(status, &body));
            }
        }
        Ok(())
    }

    fn removes_whole_folders(&self) -> bool {
        true
    }
}
