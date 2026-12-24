//! Browsing GitHub like folders, read only. `github:` is your own repositories, `github:owner` is
//! someone's, and `github:owner/repo/some/folder` is inside a repository, on its default branch.
//! `github:owner/repo@branch/some/folder` is on another branch, with any `/` in its name as `%2F`.
//!
//! It talks to GitHub through the system's `curl`, which keeps the app small. The sign-in goes to
//! curl through a pipe, where other programs can't see it.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::Sender;
use std::sync::Mutex;
use std::time::SystemTime;

use crate::fsops::{self, Entry, Kind, ListMsg};

pub const ROOT: &str = "github:";
const API: &str = "https://api.github.com";
const WEB: &str = "https://github.com";
const PER_PAGE: usize = 100;
const MOST_PAGES: usize = 10;

pub fn is_github(path: &Path) -> bool {
    path.to_str().is_some_and(|text| text.starts_with(ROOT))
}

/// The pieces after `github:`: owner, repository, then folders.
fn parts(path: &Path) -> Vec<String> {
    let text = path.to_string_lossy();
    let rest = text.strip_prefix(ROOT).unwrap_or(&text);
    rest.split(['/', '\\']).filter(|part| !part.is_empty()).map(str::to_owned).collect()
}

fn path_of(parts: &[String]) -> PathBuf {
    PathBuf::from(format!("{ROOT}{}", parts.join("/")))
}

/// One level up, or nothing from the top.
pub fn parent(path: &Path) -> Option<PathBuf> {
    let parts = parts(path);
    let (_, rest) = parts.split_last()?;
    Some(path_of(rest))
}

/// A repository's piece of the path: its name, and the branch if one was chosen.
fn split_branch(piece: &str) -> (String, Option<String>) {
    match piece.split_once('@') {
        Some((repo, branch)) if !branch.is_empty() => (repo.to_owned(), Some(branch.replace("%2F", "/").replace("%2f", "/").replace("%25", "%"))),
        _ => (piece.trim_end_matches('@').to_owned(), None),
    }
}

fn encode_branch(branch: &str) -> String {
    branch.replace('%', "%25").replace('/', "%2F")
}

/// How a piece is shown: a repository on a branch reads "repo (branch)".
fn shown(index: usize, piece: &str) -> String {
    if index != 1 {
        return piece.to_owned();
    }
    match split_branch(piece) {
        (repo, Some(branch)) => format!("{repo} ({branch})"),
        (repo, None) => repo,
    }
}

/// The owner, the repository and the chosen branch, for a place inside a repository.
pub fn repo_of(path: &Path) -> Option<(String, String, Option<String>)> {
    if !is_github(path) {
        return None;
    }
    let parts = parts(path);
    let [owner, repo, ..] = parts.as_slice() else { return None };
    let (repo, branch) = split_branch(repo);
    Some((owner.clone(), repo, branch))
}

/// The same place on another branch, or on the default one.
pub fn on_branch(path: &Path, branch: Option<&str>) -> PathBuf {
    if !is_github(path) {
        return path.to_path_buf();
    }
    let mut parts = parts(path);
    if parts.len() < 2 {
        return path.to_path_buf();
    }
    let (repo, _) = split_branch(&parts[1]);
    parts[1] = match branch {
        Some(branch) => format!("{repo}@{}", encode_branch(branch)),
        None => repo,
    };
    path_of(&parts)
}

/// The API's address for something in a repository, on its branch.
fn contents_url(parts: &[String]) -> String {
    let (repo, branch) = split_branch(&parts[1]);
    let on = branch.map(|branch| format!("?ref={}", crate::network::percent_encode(&branch))).unwrap_or_default();
    format!("{API}/repos/{}/{}/contents/{}{on}", parts[0], repo, encode_path(&parts[2..]))
}

pub fn title(path: &Path) -> String {
    let parts = parts(path);
    parts.last().map_or_else(|| "GitHub".to_owned(), |last| shown(parts.len() - 1, last))
}

/// The clickable pieces of the path bar.
pub fn crumbs(path: &Path) -> Vec<(String, PathBuf)> {
    let parts = parts(path);
    let mut crumbs = vec![("GitHub".to_owned(), PathBuf::from(ROOT))];
    for (index, part) in parts.iter().enumerate() {
        crumbs.push((shown(index, part), path_of(&parts[..=index])));
    }
    crumbs
}

/// Where this is on the GitHub website.
pub fn web_url(path: &Path, is_dir: bool) -> String {
    let parts = parts(path);
    match parts.as_slice() {
        [] => WEB.to_owned(),
        [owner] => format!("{WEB}/{owner}"),
        [owner, piece] => match split_branch(piece) {
            (repo, Some(branch)) => format!("{WEB}/{owner}/{repo}/tree/{}", encode_path(&[branch])),
            (repo, None) => format!("{WEB}/{owner}/{repo}"),
        },
        [owner, piece, rest @ ..] => {
            let kind = if is_dir { "tree" } else { "blob" };
            let (repo, branch) = split_branch(piece);
            format!("{WEB}/{owner}/{repo}/{kind}/{}/{}", branch.as_deref().map_or_else(|| "HEAD".to_owned(), |branch| encode_path(&[branch.to_owned()])), encode_path(rest))
        }
    }
}

/// Understands `github:owner/repo` and links such as `https://github.com/owner/repo`.
pub fn from_text(text: &str) -> Option<PathBuf> {
    if text.starts_with(ROOT) {
        return Some(PathBuf::from(text));
    }
    let rest = text.strip_prefix("https://github.com").or_else(|| text.strip_prefix("github.com"))?;
    if !(rest.is_empty() || rest.starts_with('/')) {
        return None;
    }
    let mut pieces: Vec<String> = rest.split('/').filter(|part| !part.is_empty()).map(str::to_owned).collect();
    // A link into a repository has `tree/branch` or `blob/branch` before the folders.
    let mut branch = None;
    if pieces.len() >= 4 && (pieces[2] == "tree" || pieces[2] == "blob") {
        branch = Some(pieces[3].clone()).filter(|branch| branch != "HEAD");
        pieces.drain(2..4);
    }
    if let Some(repo) = pieces.get_mut(1) {
        *repo = repo.trim_end_matches(".git").to_owned();
        if let Some(branch) = branch {
            *repo = format!("{repo}@{}", encode_branch(&branch));
        }
    }
    Some(path_of(&pieces))
}

fn encode_path(parts: &[String]) -> String {
    parts.iter().map(|part| crate::network::percent_encode(part)).collect::<Vec<_>>().join("/")
}

// ------------------------------------------------------------------------------------------------
// Signing in

static TOKEN: Mutex<Option<Option<String>>> = Mutex::new(None);

#[cfg(any(windows, target_os = "macos"))]
fn keychain() -> Option<keyring::Entry> {
    keyring::Entry::new("Waypoint", "github").ok()
}

/// Lets the public side be tested without touching anyone's account.
fn testing_without_sign_in() -> bool {
    cfg!(debug_assertions) && std::env::var_os("WAYPOINT_GITHUB_ANONYMOUS").is_some()
}

/// A token saved from Settings, kept in the system's password store.
fn saved_token() -> Option<String> {
    if testing_without_sign_in() {
        return None;
    }
    #[cfg(any(windows, target_os = "macos"))]
    {
        keychain()?.get_password().ok().filter(|token| !token.is_empty())
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        None
    }
}

fn command(program: &str) -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(NO_WINDOW);
    }
    command
}

/// The sign-in of GitHub's own command line tool, if it's installed. Apps started from the Finder
/// don't get the Terminal's search path, so the usual places are tried by name.
fn gh_token() -> Option<String> {
    if testing_without_sign_in() {
        return None;
    }
    let programs: &[&str] = if cfg!(target_os = "macos") { &["/opt/homebrew/bin/gh", "/usr/local/bin/gh", "gh"] } else { &["gh"] };
    programs.iter().find_map(|program| {
        let output = command(program).args(["auth", "token"]).stdin(Stdio::null()).output().ok()?;
        let token = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        (output.status.success() && !token.is_empty()).then_some(token)
    })
}

fn token() -> Option<String> {
    let mut cached = TOKEN.lock().ok()?;
    cached.get_or_insert_with(|| saved_token().or_else(gh_token)).clone()
}

/// Saves a token from Settings, or removes it if empty.
pub fn save_token(token: &str) -> Result<(), String> {
    #[cfg(any(windows, target_os = "macos"))]
    {
        let entry = keychain().ok_or("The system's password store isn't available.")?;
        let token = token.trim();
        if token.is_empty() {
            match entry.delete_credential() {
                Ok(()) | Err(keyring::Error::NoEntry) => {}
                Err(error) => return Err(error.to_string()),
            }
        } else {
            entry.set_password(token).map_err(|error| error.to_string())?;
        }
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = token;
        Err("Saving a token isn't available on this system. Sign in with the gh tool instead.".to_owned())
    }
    #[cfg(any(windows, target_os = "macos"))]
    {
        if let Ok(mut cached) = TOKEN.lock() {
            *cached = None;
        }
        Ok(())
    }
}

/// How this app is signed in, for Settings.
pub fn sign_in_status() -> &'static str {
    if saved_token().is_some() {
        "Signed in with a saved token."
    } else if gh_token().is_some() {
        "Signed in through GitHub's gh tool."
    } else {
        "Not signed in. Public repositories still work."
    }
}

// ------------------------------------------------------------------------------------------------
// Talking to GitHub

fn config_text(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Runs one request. Returns the status and body; with `save_to`, the body goes to that file.
fn request(url: &str, accept: &str, save_to: Option<&Path>) -> Result<(u16, String), String> {
    request_as(url, accept, save_to, true)
}

/// A published release: its tag, such as `v0.2.0`, and the files that come with it.
#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub tag: String,
    pub files: Vec<ReleaseFile>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReleaseFile {
    pub name: String,
    pub address: String,
    /// What GitHub worked out from the file's contents, such as `sha256:9f86d0...`.
    pub digest: Option<String>,
    pub size: u64,
}

/// The newest published release of a repository, or nothing when it has none that anyone can
/// see. Asked without signing in, so it says nothing about who asks.
pub fn latest_release(repo: &str) -> Result<Option<Release>, String> {
    let (status, body) = request_as(&format!("{API}/repos/{repo}/releases/latest"), "application/vnd.github+json", None, false)?;
    if status != 200 {
        return Ok(None);
    }
    read_release(&body)
}

/// A release from GitHub's answer. A file without a name or an address is left out.
pub fn read_release(body: &str) -> Result<Option<Release>, String> {
    let answer: serde_json::Value = serde_json::from_str(body).map_err(|_| "GitHub's answer couldn't be read.".to_owned())?;
    let text = |value: &serde_json::Value, name: &str| value.get(name).and_then(|found| found.as_str()).map(str::to_owned);
    let files = answer.get("assets").and_then(|files| files.as_array()).into_iter().flatten().filter_map(|file| {
        Some(ReleaseFile {
            name: text(file, "name")?,
            address: text(file, "browser_download_url")?,
            digest: text(file, "digest"),
            size: file.get("size").and_then(|size| size.as_u64()).unwrap_or(0),
        })
    });
    Ok(text(&answer, "tag_name").map(|tag| Release { tag, files: files.collect() }))
}

fn request_as(url: &str, accept: &str, save_to: Option<&Path>, signed_in: bool) -> Result<(u16, String), String> {
    let program = if cfg!(windows) { "curl.exe" } else { "curl" };
    let mut child = command(program)
        .args(["--silent", "--show-error", "--location", "--max-time", "30", "--config", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| "This needs the curl program, which wasn't found.".to_owned())?;
    let mut config = format!(
        "url = {}\nheader = {}\nheader = \"User-Agent: Waypoint\"\nheader = \"X-GitHub-Api-Version: 2022-11-28\"\nwrite-out = \"\\n%{{http_code}}\"\n",
        config_text(url),
        config_text(&format!("Accept: {accept}")),
    );
    if let Some(token) = signed_in.then(token).flatten() {
        config.push_str(&format!("header = {}\n", config_text(&format!("Authorization: Bearer {token}"))));
    }
    if let Some(file) = save_to {
        config.push_str(&format!("output = {}\n", config_text(&file.to_string_lossy())));
    }
    if let Some(mut input) = child.stdin.take() {
        input.write_all(config.as_bytes()).map_err(|error| error.to_string())?;
    }
    let output = child.wait_with_output().map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err("Couldn't reach GitHub. Check your internet connection.".to_owned());
    }
    let text = String::from_utf8_lossy(&output.stdout);
    split_status(&text).ok_or_else(|| "GitHub's answer couldn't be read.".to_owned())
}

/// The status code is written on the last line, after the body.
fn split_status(text: &str) -> Option<(u16, String)> {
    let (body, code) = text.rsplit_once('\n')?;
    Some((code.trim().parse().ok()?, body.to_owned()))
}

fn describe_status(status: u16) -> String {
    match status {
        401 => "GitHub didn't accept the sign-in. Check it under Settings, GitHub.".to_owned(),
        403 | 429 => "GitHub is limiting requests. Sign in under Settings, GitHub, or try again in a while.".to_owned(),
        404 => "That wasn't found on GitHub, or it needs you to sign in. See Settings, GitHub.".to_owned(),
        409 => "That repository is empty.".to_owned(),
        other => format!("GitHub answered with error {other}."),
    }
}

#[derive(serde::Deserialize)]
struct Repo {
    full_name: String,
    /// In kilobytes.
    #[serde(default)]
    size: u64,
    pushed_at: Option<String>,
}

#[derive(serde::Deserialize)]
struct Item {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    size: u64,
}

fn parse_time(text: &str) -> Option<SystemTime> {
    chrono::DateTime::parse_from_rfc3339(text).ok().map(SystemTime::from)
}

fn repo_entries(body: &str, owner_shown: bool) -> Result<Vec<Entry>, String> {
    let repos: Vec<Repo> = serde_json::from_str(body).map_err(|error| error.to_string())?;
    Ok(repos
        .into_iter()
        .map(|repo| {
            let name = if owner_shown { repo.full_name.clone() } else { repo.full_name.rsplit('/').next().unwrap_or_default().to_owned() };
            let path = PathBuf::from(format!("{ROOT}{}", repo.full_name));
            let mut entry = Entry::virtual_item(name, path, true, Kind::Folder);
            entry.size = repo.size.saturating_mul(1024);
            entry.modified = repo.pushed_at.as_deref().and_then(parse_time);
            entry
        })
        .collect())
}

fn item_entries(body: &str, parent: &[String]) -> Result<Vec<Entry>, String> {
    let items: Vec<Item> = serde_json::from_str(body).map_err(|_| "That's a file rather than a folder.".to_owned())?;
    Ok(items
        .into_iter()
        .map(|item| {
            let mut pieces = parent.to_vec();
            pieces.push(item.name.clone());
            let is_dir = item.kind == "dir";
            let kind = fsops::kind_of(&item.name.to_lowercase(), is_dir);
            let mut entry = Entry::virtual_item(item.name, path_of(&pieces), is_dir, kind);
            entry.size = item.size;
            entry
        })
        .collect())
}

fn list_repos(base: &str, owner_shown: bool) -> Result<Vec<Entry>, String> {
    let mut entries = Vec::new();
    for page in 1..=MOST_PAGES {
        let url = format!("{base}per_page={PER_PAGE}&page={page}");
        let (status, body) = request(&url, "application/vnd.github+json", None)?;
        if status != 200 {
            return Err(describe_status(status));
        }
        let mut found = repo_entries(&body, owner_shown)?;
        let last = found.len() < PER_PAGE;
        entries.append(&mut found);
        if last {
            break;
        }
    }
    Ok(entries)
}

#[derive(serde::Deserialize)]
struct Branch {
    name: String,
}

#[derive(serde::Deserialize)]
struct RepoInfo {
    default_branch: String,
}

/// A repository's default branch, and all its branch names with the default first.
pub fn branches(owner: &str, repo: &str) -> Result<(String, Vec<String>), String> {
    let base = format!("{API}/repos/{}/{}", crate::network::percent_encode(owner), crate::network::percent_encode(repo));
    let (status, body) = request(&base, "application/vnd.github+json", None)?;
    if status != 200 {
        return Err(describe_status(status));
    }
    let info: RepoInfo = serde_json::from_str(&body).map_err(|error| error.to_string())?;
    let mut names = Vec::new();
    for page in 1..=MOST_PAGES {
        let (status, body) = request(&format!("{base}/branches?per_page={PER_PAGE}&page={page}"), "application/vnd.github+json", None)?;
        if status != 200 {
            return Err(describe_status(status));
        }
        let found: Vec<Branch> = serde_json::from_str(&body).map_err(|error| error.to_string())?;
        let last = found.len() < PER_PAGE;
        names.extend(found.into_iter().map(|branch| branch.name));
        if last {
            break;
        }
    }
    names.sort_by(|a, b| (*b == info.default_branch).cmp(&(*a == info.default_branch)).then_with(|| fsops::natural_cmp(a, b)));
    Ok((info.default_branch, names))
}

fn list_inside(parts: &[String]) -> Result<Vec<Entry>, String> {
    let url = contents_url(parts);
    let (status, body) = request(&url, "application/vnd.github+json", None)?;
    if status != 200 {
        return Err(describe_status(status));
    }
    item_entries(&body, parts)
}

/// Lists a `github:` place, from a background thread.
pub fn list(dir: &Path, tx: &Sender<ListMsg>) {
    let parts = parts(dir);
    let listed = match parts.as_slice() {
        [] if token().is_none() => Err("Sign in under Settings, GitHub to see your repositories. Public ones still open if you type github:owner in the path bar.".to_owned()),
        [] => list_repos(&format!("{API}/user/repos?sort=pushed&"), true),
        [owner] => list_repos(&format!("{API}/users/{}/repos?sort=pushed&", crate::network::percent_encode(owner)), false),
        _ => list_inside(&parts),
    };
    let _ = match listed {
        Ok(entries) => {
            let _ = tx.send(ListMsg::Batch(entries));
            tx.send(ListMsg::Done(None))
        }
        Err(message) => tx.send(ListMsg::Done(Some(message))),
    };
}

/// Fetches a file into the temporary folder and returns where it landed.
pub fn download(path: &Path) -> Result<PathBuf, String> {
    let parts = parts(path);
    if parts.len() < 3 {
        return Err("That isn't a file.".to_owned());
    }
    let mut target = std::env::temp_dir().join("waypoint-github");
    target.extend(&parts);
    if let Some(folder) = target.parent() {
        std::fs::create_dir_all(folder).map_err(|error| error.to_string())?;
    }
    let url = contents_url(&parts);
    let (status, _) = request(&url, "application/vnd.github.raw+json", Some(&target))?;
    if status == 200 {
        Ok(target)
    } else {
        Err(describe_status(status))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(text: &str) -> PathBuf {
        PathBuf::from(text)
    }

    #[test]
    fn a_release_is_read_with_its_files() {
        let body = r#"{"tag_name":"v0.4.0","assets":[
            {"name":"a.exe","browser_download_url":"https://github.com/a.exe","digest":"sha256:ab","size":12},
            {"name":"b.dmg","browser_download_url":"https://github.com/b.dmg","digest":null},
            {"name":"no address"}]}"#;
        let release = read_release(body).unwrap().unwrap();
        assert_eq!(release.tag, "v0.4.0");
        assert_eq!(
            release.files,
            [
                ReleaseFile { name: "a.exe".into(), address: "https://github.com/a.exe".into(), digest: Some("sha256:ab".into()), size: 12 },
                ReleaseFile { name: "b.dmg".into(), address: "https://github.com/b.dmg".into(), digest: None, size: 0 },
            ]
        );
        assert_eq!(read_release("{}"), Ok(None));
        assert!(read_release("<html>").is_err());
    }

    #[test]
    fn paths_go_up_one_level_at_a_time() {
        assert_eq!(parent(&path("github:a/b/c")), Some(path("github:a/b")));
        assert_eq!(parent(&path("github:a")), Some(path("github:")));
        assert_eq!(parent(&path("github:")), None);
        assert_eq!(title(&path("github:a/b")), "b");
        assert_eq!(title(&path("github:")), "GitHub");
    }

    #[test]
    fn only_github_paths_count() {
        assert!(is_github(&path("github:")));
        assert!(is_github(&path("github:a/b")));
        assert!(!is_github(&path("/home/github:a")));
        assert!(!is_github(&path("computer:")));
    }

    #[test]
    fn the_path_bar_has_a_piece_for_each_level() {
        let crumbs = crumbs(&path("github:a/b/c"));
        assert_eq!(crumbs.len(), 4);
        assert_eq!(crumbs[0].0, "GitHub");
        assert_eq!(crumbs[2], ("b".to_owned(), path("github:a/b")));
    }

    #[test]
    fn links_lead_to_the_website() {
        assert_eq!(web_url(&path("github:"), true), "https://github.com");
        assert_eq!(web_url(&path("github:a/b"), true), "https://github.com/a/b");
        assert_eq!(web_url(&path("github:a/b/src"), true), "https://github.com/a/b/tree/HEAD/src");
        assert_eq!(web_url(&path("github:a/b/my file.rs"), false), "https://github.com/a/b/blob/HEAD/my%20file.rs");
    }

    #[test]
    fn typed_links_become_places() {
        assert_eq!(from_text("github:a/b"), Some(path("github:a/b")));
        assert_eq!(from_text("https://github.com/a/b"), Some(path("github:a/b")));
        assert_eq!(from_text("https://github.com/a/b.git"), Some(path("github:a/b")));
        assert_eq!(from_text("https://github.com/a/b/tree/main/src/ui"), Some(path("github:a/b@main/src/ui")));
        assert_eq!(from_text("https://github.com/a/b/blob/HEAD/x.rs"), Some(path("github:a/b/x.rs")));
        assert_eq!(from_text("https://github.community"), None);
        assert_eq!(from_text("/some/folder"), None);
    }

    #[test]
    fn a_branch_travels_with_the_path() {
        let here = path("github:me/tool@feature%2Fnew/src");
        assert_eq!(repo_of(&here), Some(("me".to_owned(), "tool".to_owned(), Some("feature/new".to_owned()))));
        assert_eq!(repo_of(&path("github:me/tool")), Some(("me".to_owned(), "tool".to_owned(), None)));
        assert_eq!(repo_of(&path("github:me")), None);
        assert_eq!(repo_of(&path(r"C:\Users\me\Documents")), None, "an ordinary folder isn't a repository");
        assert_eq!(on_branch(&here, Some("main")), path("github:me/tool@main/src"));
        assert_eq!(on_branch(&here, None), path("github:me/tool/src"));
        assert_eq!(contents_url(&parts(&here)), "https://api.github.com/repos/me/tool/contents/src?ref=feature%2Fnew");
        assert_eq!(contents_url(&parts(&path("github:me/tool/src"))), "https://api.github.com/repos/me/tool/contents/src");
        assert_eq!(web_url(&here, true), "https://github.com/me/tool/tree/feature%2Fnew/src");
        assert_eq!(crumbs(&here)[2].0, "tool (feature/new)");
        assert_eq!(title(&path("github:me/tool@dev")), "tool (dev)");
    }

    /// Asks GitHub for a public repository's branches, so it needs the internet.
    #[test]
    #[ignore = "uses the internet"]
    fn a_public_repositorys_branches_can_be_listed() {
        let (default, names) = branches("rust-lang", "rust").unwrap();
        assert_eq!(default, "main");
        assert_eq!(names[0], "main");
    }

    #[test]
    fn the_status_is_read_off_the_last_line() {
        assert_eq!(split_status("{\"a\":1}\n200"), Some((200, "{\"a\":1}".to_owned())));
        assert_eq!(split_status("line one\nline two\n404"), Some((404, "line one\nline two".to_owned())));
        assert_eq!(split_status("no status"), None);
    }

    #[test]
    fn config_text_cant_break_out_of_its_quotes() {
        assert_eq!(config_text(r#"a"b\c"#), r#""a\"b\\c""#);
    }

    #[test]
    fn repositories_are_read_from_githubs_answer() {
        let body = r#"[{"full_name":"me/tool","size":2,"pushed_at":"2026-01-02T03:04:05Z","extra":1}]"#;
        let mine = repo_entries(body, true).unwrap();
        assert_eq!(mine[0].name, "me/tool");
        assert_eq!(mine[0].path, path("github:me/tool"));
        assert_eq!(mine[0].size, 2048);
        assert!(mine[0].is_dir);
        assert!(mine[0].modified.is_some());
        assert_eq!(repo_entries(body, false).unwrap()[0].name, "tool");
    }

    #[test]
    fn folders_and_files_are_read_from_githubs_answer() {
        let body = r#"[{"name":"src","type":"dir","size":0},{"name":"a.rs","type":"file","size":9}]"#;
        let parent = vec!["me".to_owned(), "tool".to_owned()];
        let items = item_entries(body, &parent).unwrap();
        assert!(items[0].is_dir);
        assert_eq!(items[0].path, path("github:me/tool/src"));
        assert!(!items[1].is_dir);
        assert_eq!(items[1].size, 9);
        assert!(item_entries(r#"{"name":"a.rs","type":"file"}"#, &parent).is_err());
    }

    /// Fetches a public file, so it needs the internet.
    #[test]
    #[ignore = "uses the internet"]
    fn a_public_file_can_be_fetched() {
        let file = download(&path("github:rust-lang/rust/README.md")).unwrap();
        assert!(std::fs::read_to_string(file).unwrap().contains("Rust"));
        assert!(download(&path("github:rust-lang/rust/no-such-file-here")).is_err());
    }

    /// Fetches a public repository, so it needs the internet.
    #[test]
    #[ignore = "uses the internet"]
    fn a_public_repository_can_be_listed() {
        let (tx, rx) = std::sync::mpsc::channel();
        list(&path("github:rust-lang/rust"), &tx);
        assert!(matches!(rx.recv().unwrap(), ListMsg::Batch(entries) if entries.iter().any(|entry| entry.name == "src")));
    }
}
