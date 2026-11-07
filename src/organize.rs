//! Tidying a folder by rules the person writes: which files a rule is for, and where each one
//! goes or what it's called. Nothing here touches a file. A plan shows exactly what would happen,
//! and only once the person presses Apply is it turned into ordinary move and copy jobs, which the
//! Transfers window lists and can undo.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use chrono::{Datelike, Local, NaiveDate, TimeZone, Timelike};

use crate::fsops::{self, Job, JobKind, Kind};

/// The most files one run looks at, so a huge folder can't stall the preview.
pub const MOST_FILES: usize = 50_000;

// ------------------------------------------------------------------------------------------------
// Rules

/// The broad kind of a file, from its extension.
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum FileKind {
    Picture,
    Video,
    Music,
    Document,
    Archive,
    Code,
    App,
    Other,
}

impl FileKind {
    pub const ALL: [FileKind; 8] = [FileKind::Picture, FileKind::Video, FileKind::Music, FileKind::Document, FileKind::Archive, FileKind::Code, FileKind::App, FileKind::Other];

    pub fn of(kind: Kind) -> FileKind {
        match kind {
            Kind::Image => FileKind::Picture,
            Kind::Video => FileKind::Video,
            Kind::Audio => FileKind::Music,
            Kind::Document => FileKind::Document,
            Kind::Archive => FileKind::Archive,
            Kind::Code => FileKind::Code,
            Kind::App => FileKind::App,
            Kind::Folder | Kind::Other => FileKind::Other,
        }
    }

    /// Also what `{kind}` becomes in a folder name.
    pub fn label(self) -> &'static str {
        match self {
            FileKind::Picture => "Pictures",
            FileKind::Video => "Videos",
            FileKind::Music => "Music",
            FileKind::Document => "Documents",
            FileKind::Archive => "Archives",
            FileKind::Code => "Code",
            FileKind::App => "Apps",
            FileKind::Other => "Other",
        }
    }
}

/// What a rule does with the files it matches.
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum RuleAction {
    Move,
    Copy,
    /// A new name in the same folder.
    Rename,
}

impl RuleAction {
    pub fn label(self) -> &'static str {
        match self {
            RuleAction::Move => "Move",
            RuleAction::Copy => "Copy",
            RuleAction::Rename => "Rename",
        }
    }
}

/// One rule. Every condition that's filled in must hold for a file to match; empty ones are
/// ignored. Text is kept as typed, so the editor can show what's wrong with it.
#[derive(Clone, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Rule {
    pub name: String,
    pub enabled: bool,
    /// Names to match, with * for any run of characters and ? for one. Several are separated by ;
    pub pattern: String,
    /// Endings without the dot, separated by commas or spaces.
    pub extensions: String,
    pub kind: Option<FileKind>,
    /// Sizes such as 500 KB or 1.5 GB.
    pub min_size: String,
    pub max_size: String,
    /// Dates as 2026-01-31, or a number of days ago such as 30d. "After" counts from the start of
    /// that day; "before" stops at it.
    pub modified_after: String,
    pub modified_before: String,
    pub created_after: String,
    pub created_before: String,
    /// Only files in this folder or below it.
    pub source: String,
    pub action: RuleAction,
    /// Where moved or copied files go. A relative path is inside the folder being organized.
    /// Can use {year}, {month}, {kind} and the rest.
    pub folder: String,
    /// The new name, such as {name} {date:yyyy-MM-dd}.{ext}. Empty keeps the name.
    pub rename: String,
    /// Folders that don't exist yet are made. Without, those files are left alone.
    pub create_folders: bool,
}

impl Default for Rule {
    fn default() -> Self {
        Rule {
            name: "New rule".to_owned(),
            enabled: true,
            pattern: String::new(),
            extensions: String::new(),
            kind: None,
            min_size: String::new(),
            max_size: String::new(),
            modified_after: String::new(),
            modified_before: String::new(),
            created_after: String::new(),
            created_before: String::new(),
            source: String::new(),
            action: RuleAction::Move,
            folder: String::new(),
            rename: String::new(),
            create_folders: true,
        }
    }
}

/// Ready-made rules to start from.
pub fn presets() -> Vec<Rule> {
    let downloads = dirs::download_dir().map(|dir| dir.to_string_lossy().into_owned()).unwrap_or_default();
    vec![
        Rule { name: "Pictures by month".into(), kind: Some(FileKind::Picture), folder: "Pictures/{year}/{month}".into(), ..Rule::default() },
        Rule { name: "Downloads by type".into(), source: downloads, folder: "{kind}".into(), ..Rule::default() },
        Rule { name: "Screenshots by year".into(), pattern: "Screenshot*; Screen Shot*".into(), kind: Some(FileKind::Picture), folder: "Screenshots/{year}".into(), ..Rule::default() },
        Rule { name: "Old installers".into(), extensions: "exe, msi, dmg, pkg".into(), modified_before: "90d".into(), folder: "Old installers".into(), ..Rule::default() },
        Rule { name: "Date in picture names".into(), kind: Some(FileKind::Picture), action: RuleAction::Rename, rename: "{date:yyyy-MM-dd} {name}.{ext}".into(), ..Rule::default() },
    ]
}

/// A rule turned into something quick to test files against.
struct Compiled {
    patterns: Vec<String>,
    extensions: Vec<String>,
    kind: Option<FileKind>,
    min_size: Option<u64>,
    max_size: Option<u64>,
    modified: (Option<SystemTime>, Option<SystemTime>),
    created: (Option<SystemTime>, Option<SystemTime>),
    source: Option<PathBuf>,
}

impl Rule {
    /// What's wrong with the rule, if anything, in words for the editor.
    pub fn problem(&self, now: SystemTime) -> Option<String> {
        if let Err(problem) = self.compile(now) {
            return Some(problem);
        }
        if self.action != RuleAction::Rename && self.folder.trim().is_empty() {
            return Some(format!("Choose where \"{}\" puts files.", self.name));
        }
        if self.action == RuleAction::Rename && self.rename.trim().is_empty() {
            return Some(format!("Give \"{}\" a new name to use.", self.name));
        }
        let sample = Facts { path: PathBuf::from("example.txt"), name: "example.txt".into(), size: 0, modified: Some(now), created: Some(now), kind: Kind::Document };
        expand(&self.folder, &sample, true).and(expand(&self.rename, &sample, false)).err()
    }

    fn compile(&self, now: SystemTime) -> Result<Compiled, String> {
        let size = |text: &str, which: &str| -> Result<Option<u64>, String> {
            let text = text.trim();
            if text.is_empty() {
                return Ok(None);
            }
            parse_size(text).map(Some).ok_or_else(|| format!("\"{text}\" isn't a size {which} understands. Try 500 KB or 2 GB."))
        };
        let date = |text: &str| -> Result<Option<SystemTime>, String> {
            let text = text.trim();
            if text.is_empty() {
                return Ok(None);
            }
            parse_date(text, now).map(Some).ok_or_else(|| format!("\"{text}\" isn't a date. Try 2026-01-31, or 30d for 30 days ago."))
        };
        let source = self.source.trim();
        Ok(Compiled {
            patterns: split_patterns(&self.pattern),
            extensions: self.extensions.split([',', ' ', ';']).map(|ext| ext.trim().trim_start_matches('.').to_lowercase()).filter(|ext| !ext.is_empty()).collect(),
            kind: self.kind,
            min_size: size(&self.min_size, "the smallest")?,
            max_size: size(&self.max_size, "the largest")?,
            modified: (date(&self.modified_after)?, date(&self.modified_before)?),
            created: (date(&self.created_after)?, date(&self.created_before)?),
            source: (!source.is_empty()).then(|| PathBuf::from(source)),
        })
    }
}

impl Compiled {
    fn matches(&self, file: &Facts) -> bool {
        let in_range = |time: Option<SystemTime>, (after, before): (Option<SystemTime>, Option<SystemTime>)| match time {
            Some(time) => after.is_none_or(|after| time >= after) && before.is_none_or(|before| time < before),
            None => after.is_none() && before.is_none(),
        };
        (self.patterns.is_empty() || self.patterns.iter().any(|pattern| wildcard_match(pattern, &file.name)))
            && (self.extensions.is_empty() || self.extensions.iter().any(|ext| *ext == file.extension()))
            && self.kind.is_none_or(|kind| kind == FileKind::of(file.kind))
            && self.min_size.is_none_or(|min| file.size >= min)
            && self.max_size.is_none_or(|max| file.size <= max)
            && in_range(file.modified, self.modified)
            && in_range(file.created, self.created)
            && self.source.as_deref().is_none_or(|source| file.path.parent().is_some_and(|parent| is_within(parent, source)))
    }
}

// ------------------------------------------------------------------------------------------------
// Matching names, sizes and dates

/// Patterns separated by ; or , with spaces around them ignored. Empty ones are dropped.
pub fn split_patterns(text: &str) -> Vec<String> {
    text.split([';', ',']).map(str::trim).filter(|pattern| !pattern.is_empty()).map(str::to_owned).collect()
}

/// Whether a name fits a pattern, ignoring case: * stands for any run of characters, ? for one.
pub fn wildcard_match(pattern: &str, name: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().map(fsops::fold_char).collect();
    let name: Vec<char> = name.chars().map(fsops::fold_char).collect();
    let (mut p, mut n) = (0, 0);
    // Where the last * was, and how much of the name it had taken, to go back to.
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == name[n]) {
            p += 1;
            n += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some((p, n));
            p += 1;
        } else if let Some((star_at, taken)) = star {
            p = star_at + 1;
            n = taken + 1;
            star = Some((star_at, taken + 1));
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|c| *c == '*')
}

/// Whether a name fits any of the patterns in the text, as typed in a "select by pattern" box.
pub fn matches_any(patterns: &str, name: &str) -> bool {
    split_patterns(patterns).iter().any(|pattern| wildcard_match(pattern, name))
}

/// "500", "500 KB", "1.5gb" and so on, in bytes. KB is 1024 bytes, as sizes are shown here.
pub fn parse_size(text: &str) -> Option<u64> {
    let text = text.trim().to_lowercase().replace(' ', "");
    let split = text.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(text.len());
    let (number, unit) = text.split_at(split);
    let number: f64 = number.parse().ok()?;
    let scale: u64 = match unit {
        "" | "b" | "bytes" => 1,
        "k" | "kb" => 1 << 10,
        "m" | "mb" => 1 << 20,
        "g" | "gb" => 1 << 30,
        "t" | "tb" => 1 << 40,
        _ => return None,
    };
    (number >= 0.0).then_some((number * scale as f64) as u64)
}

/// A day as 2026-01-31 (its start, here), or "30d" for that many days before `now`.
pub fn parse_date(text: &str, now: SystemTime) -> Option<SystemTime> {
    let text = text.trim();
    if let Some(days) = text.strip_suffix(['d', 'D']) {
        let days: u64 = days.trim().parse().ok()?;
        return now.checked_sub(Duration::from_secs(days.checked_mul(86_400)?));
    }
    let day = NaiveDate::parse_from_str(text, "%Y-%m-%d").ok()?;
    let start = Local.from_local_datetime(&day.and_hms_opt(0, 0, 0)?).earliest()?;
    Some(start.into())
}

/// Two paths name the same place, however they're spelled: "./Sorted" and "Sorted", / and \ on
/// Windows, and any case on Windows and Mac disks, which usually ignore it.
fn same_place(a: &Path, b: &Path) -> bool {
    place_parts(a) == place_parts(b)
}

fn place_key(path: &Path) -> String {
    place_parts(path).join("/")
}

/// A path's parts, with "." left out and the drive or share written one way.
fn place_parts(path: &Path) -> Vec<String> {
    let fold = |text: &str| if cfg!(any(windows, target_os = "macos")) { text.to_lowercase() } else { text.to_owned() };
    let text = path.to_string_lossy();
    // Only a verbatim path keeps / as part of a name; anywhere else on Windows it's a separator.
    let text = if cfg!(windows) && !text.starts_with(r"\\?\") { text.replace('/', "\\") } else { text.into_owned() };
    let mut parts = Vec::new();
    for part in Path::new(&text).components() {
        match part {
            Component::CurDir => {}
            Component::RootDir => parts.push(String::new()),
            Component::Prefix(prefix) => parts.push(match prefix.kind() {
                std::path::Prefix::Disk(letter) | std::path::Prefix::VerbatimDisk(letter) => fold(&format!("{}:", letter as char)),
                std::path::Prefix::UNC(server, share) | std::path::Prefix::VerbatimUNC(server, share) => fold(&format!("//{}/{}", server.to_string_lossy(), share.to_string_lossy())),
                _ => fold(&prefix.as_os_str().to_string_lossy()),
            }),
            Component::ParentDir => parts.push("..".to_owned()),
            Component::Normal(name) => parts.push(fold(&name.to_string_lossy())),
        }
    }
    parts
}

/// A folder is `folder` itself or somewhere below it.
fn is_within(path: &Path, folder: &Path) -> bool {
    place_parts(path).starts_with(&place_parts(folder))
}

/// Whether a name already reads the way a rename template would write it for some name, as when
/// "{date:yyyy-MM-dd} {name}.{ext}" has been used on it once, so it isn't renamed again and again.
fn already_named(template: &str, file: &Facts) -> bool {
    // A character no name has, standing in for the old name. A template without the old name in
    // it writes the same name every time, so it needs no help.
    const MARK: char = '\u{E000}';
    let ext = file.written_extension();
    let marked = Facts { name: if ext.is_empty() { MARK.to_string() } else { format!("{MARK}.{ext}") }, ..file.clone() };
    let Ok(shape) = expand(template.trim(), &marked, false) else { return false };
    let shape = shape.trim();
    let pieces: Vec<&str> = shape.split(MARK).collect();
    // Nothing but the old name, as "{name}" alone, which drops the ending: any name fits that
    // shape, so it tells nothing, and the rename is worked out as usual.
    if pieces.len() < 2 || pieces.iter().all(|piece| piece.is_empty()) {
        return false;
    }
    let (first, last) = (pieces[0], pieces[pieces.len() - 1]);
    let name = file.name.as_str();
    if name.len() <= first.len() + last.len() || !name.starts_with(first) || !name.ends_with(last) {
        return false;
    }
    // Anything written between two uses of the old name has to be there too, in order.
    let mut rest = &name[first.len()..name.len() - last.len()];
    for piece in &pieces[1..pieces.len() - 1] {
        match rest.find(piece) {
            Some(at) => rest = &rest[at + piece.len()..],
            None => return false,
        }
    }
    true
}

/// Whether a file that's there already is an earlier copy of this one: the same size, and
/// modified at the same time, give or take the two seconds some disks round to. A link is never
/// taken for a copy, and a small file must hold the same bytes, so a different file of the same
/// name and size isn't mistaken for the backup.
fn same_copy(path: &Path, file: &Facts) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else { return false };
    let close = match (meta.modified().ok(), file.modified) {
        (Some(a), Some(b)) => a.duration_since(b).or_else(|_| b.duration_since(a)).is_ok_and(|gap| gap <= Duration::from_secs(2)),
        _ => false,
    };
    if !(meta.is_file() && meta.len() == file.size && close) {
        return false;
    }
    file.size > SAME_BYTES_UP_TO || fs::read(path).ok().zip(fs::read(&file.path).ok()).is_some_and(|(there, here)| there == here)
}

/// Copies up to this size are compared byte for byte before being taken as made already.
const SAME_BYTES_UP_TO: u64 = 1 << 20;

// ------------------------------------------------------------------------------------------------
// Names from templates

/// What's known about one file.
#[derive(Clone, Debug)]
pub struct Facts {
    pub path: PathBuf,
    pub name: String,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub created: Option<SystemTime>,
    pub kind: Kind,
}

impl Facts {
    fn stem(&self) -> &str {
        match fsops::extension_of(&self.name) {
            Some(ext) => &self.name[..self.name.len() - ext.len() - 1],
            None => &self.name,
        }
    }

    fn extension(&self) -> String {
        fsops::extension_of(&self.name).unwrap_or("").to_lowercase()
    }

    /// The extension as it's written in the name, keeping its case.
    fn written_extension(&self) -> &str {
        fsops::extension_of(&self.name).unwrap_or("")
    }
}

const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

/// A date written out with yyyy, yy, MMMM, MMM, MM, M, dd, d, HH, mm and ss; anything else is
/// kept as it is.
pub fn format_date(time: SystemTime, format: &str) -> String {
    let date: chrono::DateTime<Local> = time.into();
    let chars: Vec<char> = format.chars().collect();
    let mut out = String::new();
    let mut at = 0;
    while at < chars.len() {
        let run = chars[at..].iter().take_while(|c| **c == chars[at]).count();
        let month = date.month0() as usize;
        let piece = match (chars[at], run) {
            ('y', 4..) => Some(format!("{:04}", date.year())),
            ('y', 2 | 3) => Some(format!("{:02}", date.year().rem_euclid(100))),
            ('M', 4..) => Some(MONTHS[month].to_owned()),
            ('M', 3) => Some(MONTHS[month][..3].to_owned()),
            ('M', 2) => Some(format!("{:02}", month + 1)),
            ('M', 1) => Some(format!("{}", month + 1)),
            ('d', 2..) => Some(format!("{:02}", date.day())),
            ('d', 1) => Some(format!("{}", date.day())),
            ('H', 2..) => Some(format!("{:02}", date.hour())),
            ('H', 1) => Some(format!("{}", date.hour())),
            ('m', 2..) => Some(format!("{:02}", date.minute())),
            ('s', 2..) => Some(format!("{:02}", date.second())),
            _ => None,
        };
        match piece {
            Some(piece) => {
                out.push_str(&piece);
                at += run;
            }
            None => {
                out.push(chars[at]);
                at += 1;
            }
        }
    }
    out
}

/// What a template stands for. In a folder template every value is made safe to sit between
/// slashes, so a name can never reach outside the folder it's meant for.
pub fn expand(template: &str, file: &Facts, for_folder: bool) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let Some(close) = rest[open..].find('}') else {
            return Err(format!("A {{ in \"{template}\" isn't closed."));
        };
        let token = &rest[open + 1..open + close];
        rest = &rest[open + close + 1..];
        let (name, format) = token.split_once(':').map_or((token, None), |(name, format)| (name, Some(format)));
        let date = |time: Option<SystemTime>, default: &str| time.map_or_else(|| "undated".to_owned(), |time| format_date(time, format.unwrap_or(default)));
        let value = match name.trim().to_lowercase().as_str() {
            "name" => file.stem().to_owned(),
            "ext" => {
                let ext = file.written_extension();
                // "{name}.{ext}" for a file with no extension is just its name, with no dot.
                if ext.is_empty() && out.ends_with('.') {
                    out.pop();
                }
                ext.to_owned()
            }
            "fullname" => file.name.clone(),
            "kind" => FileKind::of(file.kind).label().to_owned(),
            "parent" => file.path.parent().and_then(Path::file_name).map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(),
            "year" => date(file.modified, "yyyy"),
            "month" => date(file.modified, "MM"),
            "day" => date(file.modified, "dd"),
            "date" | "modified" => date(file.modified, "yyyy-MM-dd"),
            "created" => date(file.created, "yyyy-MM-dd"),
            other => return Err(format!("{{{other}}} isn't something a name can use. Try {{name}}, {{ext}}, {{kind}}, {{year}}, {{month}} or {{date:yyyy-MM-dd}}.")),
        };
        if for_folder {
            out.push_str(&safe_part(&value));
        } else {
            out.push_str(&value);
        }
    }
    out.push_str(rest);
    Ok(out)
}

/// A value that can sit between two slashes: no separators, nothing Windows refuses, and never
/// "." or "..".
fn safe_part(value: &str) -> String {
    let cleaned: String = value.chars().map(|c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() { '-' } else { c }).collect();
    match cleaned.trim() {
        "" => "_".to_owned(),
        "." | ".." => "_".to_owned(),
        trimmed => trimmed.trim_end_matches('.').to_owned(),
    }
}

/// The folder a template names for a file: absolute as written, or inside `base`. Refuses one
/// that climbs out with "..".
pub fn folder_for(template: &str, file: &Facts, base: &Path) -> Result<PathBuf, String> {
    let expanded = expand(template.trim(), file, true)?;
    let path = PathBuf::from(expanded.trim());
    if path.components().any(|part| matches!(part, Component::ParentDir)) {
        return Err("A folder can't use \"..\" to reach outside.".to_owned());
    }
    // Rebuilt from its parts, so the separators are all this system's own.
    let path: PathBuf = path.components().collect();
    Ok(if path.is_absolute() { path } else { base.join(path) })
}

// ------------------------------------------------------------------------------------------------
// Finding the files

/// The files one look at a folder found.
#[derive(Clone, Default, Debug)]
pub struct Scanned {
    pub files: Vec<Facts>,
    /// It stopped at [`MOST_FILES`], so there are more files than these.
    pub cut: bool,
}

/// The files in a folder, and in its subfolders if asked, never following links.
#[cfg(test)]
pub fn scan(dir: &Path, subfolders: bool, hidden: bool) -> Result<Vec<Facts>, String> {
    scan_until(dir, subfolders, hidden, &AtomicBool::new(false)).map(|scanned| scanned.files)
}

/// The files in a folder, and in its subfolders if asked, never following links. Hidden files are
/// left out unless asked for, and so are copies Waypoint left unfinished. Gives up when `stop` is
/// set, as when the person has typed another folder since.
pub fn scan_until(dir: &Path, subfolders: bool, hidden: bool, stop: &AtomicBool) -> Result<Scanned, String> {
    scan_at_most(dir, subfolders, hidden, stop, MOST_FILES)
}

fn scan_at_most(dir: &Path, subfolders: bool, hidden: bool, stop: &AtomicBool, most: usize) -> Result<Scanned, String> {
    let mut found = Vec::new();
    let mut cut = false;
    let mut pending = vec![(dir.to_path_buf(), 0usize)];
    let mut first = true;
    'folders: while let Some((folder, depth)) = pending.pop() {
        if stop.load(Ordering::Relaxed) {
            return Err(STOPPED.to_owned());
        }
        let read = match fs::read_dir(&folder) {
            Ok(read) => read,
            Err(error) if first => return Err(fsops::describe_error(&error)),
            Err(_) => continue,
        };
        first = false;
        for item in read.flatten() {
            let Ok(meta) = item.metadata() else { continue };
            let name = item.file_name().to_string_lossy().into_owned();
            if (!hidden && fsops::is_hidden(&name, &meta)) || fsops::is_leftover_name(&name) {
                continue;
            }
            if meta.is_dir() {
                if subfolders && depth < crate::fsguard::MOST_DEPTH {
                    pending.push((item.path(), depth + 1));
                }
                continue;
            }
            if !meta.is_file() {
                continue;
            }
            // One more than it can take: there are more files than it looks at.
            if found.len() >= most {
                cut = true;
                break 'folders;
            }
            let lower = name.to_lowercase();
            found.push(Facts { path: item.path(), size: meta.len(), modified: meta.modified().ok(), created: meta.created().ok(), kind: fsops::kind_of(&lower, false), name });
        }
    }
    found.sort_by(|a, b| fsops::natural_cmp(&a.path.to_string_lossy(), &b.path.to_string_lossy()));
    Ok(Scanned { files: found, cut })
}

/// What a scan or plan that was given up on says; nobody sees it, as a newer one replaces it.
pub const STOPPED: &str = "Stopped";

// ------------------------------------------------------------------------------------------------
// The plan

/// What will happen to one file.
#[derive(Clone, PartialEq, Debug)]
pub struct Planned {
    pub source: PathBuf,
    pub rule: String,
    pub action: RuleAction,
    /// Where it ends up, name and all.
    pub target: PathBuf,
    /// The name it would have had was taken, so it gets a copy name. Nothing is ever replaced.
    pub collision: bool,
    /// Other rules that match it too. The first one wins.
    pub also: Vec<String>,
    /// Its folder doesn't exist yet and will be made.
    pub new_folder: bool,
}

/// A file a rule matched but that's left as it is, and why.
#[derive(Clone, PartialEq, Debug)]
pub struct Skipped {
    pub source: PathBuf,
    pub rule: String,
    pub why: String,
}

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Plan {
    pub items: Vec<Planned>,
    pub skipped: Vec<Skipped>,
    /// Already where the rule would put them, under the same name.
    pub in_place: usize,
    /// Matched by no enabled rule.
    pub unmatched: usize,
    /// Rules that can't be used as they are, by name, with why.
    pub broken: Vec<(String, String)>,
    pub files: usize,
    /// The folder held more files than one run looks at, so only some were planned.
    pub partial: bool,
}

impl Plan {
    pub fn collisions(&self) -> usize {
        self.items.iter().filter(|item| item.collision).count()
    }

    pub fn conflicts(&self) -> usize {
        self.items.iter().filter(|item| !item.also.is_empty()).count()
    }

    /// "4 to move, 2 to copy, 1 to rename".
    pub fn summary(&self) -> String {
        let count = |action: RuleAction| self.items.iter().filter(|item| item.action == action).count();
        let parts: Vec<String> = [(RuleAction::Move, "to move"), (RuleAction::Copy, "to copy"), (RuleAction::Rename, "to rename")]
            .into_iter()
            .filter_map(|(action, words)| {
                let n = count(action);
                (n > 0).then(|| format!("{n} {words}"))
            })
            .collect();
        if parts.is_empty() {
            "Nothing to do".to_owned()
        } else {
            parts.join(", ")
        }
    }
}

/// Works out what the enabled rules would do with these files, in rule order: the first rule
/// that matches a file decides, and any later ones that match too are noted. A name that's taken,
/// on the disk or by an earlier file in the plan, gets a copy name instead.
#[cfg(test)]
pub fn plan(rules: &[Rule], files: &[Facts], base: &Path, now: SystemTime) -> Plan {
    plan_until(rules, files, base, now, &AtomicBool::new(false)).unwrap_or_default()
}

/// The same, giving up when `stop` is set, since looking at every name it would use can take a
/// while on a slow disk.
pub fn plan_until(rules: &[Rule], files: &[Facts], base: &Path, now: SystemTime, stop: &AtomicBool) -> Result<Plan, String> {
    let mut plan = Plan { files: files.len(), ..Plan::default() };
    let mut usable = Vec::new();
    for rule in rules.iter().filter(|rule| rule.enabled) {
        match rule.problem(now) {
            Some(problem) => plan.broken.push((rule.name.clone(), problem)),
            None => match rule.compile(now) {
                Ok(compiled) => usable.push((rule, compiled)),
                Err(problem) => plan.broken.push((rule.name.clone(), problem)),
            },
        }
    }
    let mut claimed: HashSet<String> = HashSet::new();
    let mut folders_seen: HashSet<String> = HashSet::new();
    for (at, file) in files.iter().enumerate() {
        if at % 256 == 0 && stop.load(Ordering::Relaxed) {
            return Err(STOPPED.to_owned());
        }
        let mut matching = usable.iter().filter(|(_, compiled)| compiled.matches(file));
        let Some((rule, _)) = matching.next() else {
            plan.unmatched += 1;
            continue;
        };
        let also: Vec<String> = matching.map(|(other, _)| other.name.clone()).collect();
        let skip = |plan: &mut Plan, why: String| plan.skipped.push(Skipped { source: file.path.clone(), rule: rule.name.clone(), why });
        let folder = match rule.action {
            RuleAction::Rename => file.path.parent().map(Path::to_path_buf).unwrap_or_default(),
            _ => match folder_for(&rule.folder, file, base) {
                Ok(folder) => folder,
                Err(why) => {
                    skip(&mut plan, why);
                    continue;
                }
            },
        };
        let name = if rule.rename.trim().is_empty() {
            file.name.clone()
        } else {
            match expand(rule.rename.trim(), file, false) {
                Ok(name) => name.trim().to_owned(),
                Err(why) => {
                    skip(&mut plan, why);
                    continue;
                }
            }
        };
        if let Some(why) = fsops::invalid_name_reason(&name).map(str::to_owned).or_else(|| name.contains(['/', '\\']).then(|| "A name can't contain a slash.".to_owned())) {
            skip(&mut plan, format!("\"{name}\": {why}"));
            continue;
        }
        let wanted = folder.join(&name);
        // Already where the rule puts it, under its name or one the rule gave it on an earlier run.
        let in_its_folder = file.path.parent().is_some_and(|parent| same_place(parent, &folder));
        if same_place(&wanted, &file.path) || (in_its_folder && already_named(&rule.rename, file)) {
            plan.in_place += 1;
            continue;
        }
        let exists = |path: &Path| fs::symlink_metadata(path).is_ok();
        let new_folder = !folder.is_dir();
        if new_folder && (exists(&folder) || !rule.create_folders) {
            let why = if exists(&folder) { "Something that isn't a folder has that name." } else { "That folder doesn't exist, and the rule doesn't make folders." };
            skip(&mut plan, format!("{}: {why}", folder.display()));
            continue;
        }
        // Copying a folder's own files into a folder inside it is fine; a file can't go into itself.
        // The file's own place is never taken by the file itself.
        let taken = |path: &Path, claimed: &HashSet<String>| claimed.contains(&place_key(path)) || (exists(path) && !same_place(path, &file.path));
        // A copy rule that ran before left a copy that's still the same; it needn't be made again.
        let copied_before = |path: &Path| rule.action == RuleAction::Copy && same_copy(path, file);
        let mut target = wanted.clone();
        let collision = taken(&target, &claimed);
        if collision && copied_before(&target) {
            plan.in_place += 1;
            continue;
        }
        if collision {
            let (stem, extension) = match fsops::extension_of(&name) {
                Some(ext) => (name[..name.len() - ext.len() - 1].to_owned(), format!(".{ext}")),
                None => (name.clone(), String::new()),
            };
            let mut done = false;
            let free = (0..=fsops::MOST_COPY_NAMES).map(|attempt| folder.join(fsops::copy_name(&stem, &extension, attempt))).find(|candidate| {
                if !taken(candidate, &claimed) {
                    return true;
                }
                done = copied_before(candidate);
                done
            });
            match free {
                _ if done => {
                    plan.in_place += 1;
                    continue;
                }
                Some(free) => target = free,
                None => {
                    skip(&mut plan, format!("Every copy name for \"{name}\" is taken."));
                    continue;
                }
            }
            // A copy name can turn out to be the one it already has.
            if same_place(&target, &file.path) {
                plan.in_place += 1;
                continue;
            }
        }
        claimed.insert(place_key(&target));
        // Only the first file going to a new folder says it will be made.
        let new_folder = new_folder && folders_seen.insert(place_key(&folder));
        plan.items.push(Planned { source: file.path.clone(), rule: rule.name.clone(), action: rule.action, target, collision, also, new_folder });
    }
    Ok(plan)
}

/// The folders to make before the jobs run, in order, parents first.
pub fn folders_to_make(plan: &Plan) -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = plan.items.iter().filter(|item| item.new_folder).filter_map(|item| item.target.parent().map(Path::to_path_buf)).collect();
    folders.sort();
    folders.dedup();
    folders
}

/// The plan as ordinary jobs: one per action and destination folder, each item carrying the name
/// it was planned to get. Renames are moves within the same folder.
pub fn jobs(plan: &Plan) -> Vec<Job> {
    let mut jobs: Vec<Job> = Vec::new();
    // Which job goes to each folder, and which of its sources keep their own names, looked up
    // rather than searched for, as a plan can hold tens of thousands of files.
    let mut job_for: HashMap<(bool, PathBuf), usize> = HashMap::new();
    let mut keeps_name: Vec<Vec<PathBuf>> = Vec::new();
    for item in &plan.items {
        let (Some(dest), Some(name)) = (item.target.parent(), item.target.file_name()) else { continue };
        let kind = if item.action == RuleAction::Copy { JobKind::Copy } else { JobKind::Move };
        let at = *job_for.entry((kind == JobKind::Copy, dest.to_path_buf())).or_insert_with(|| {
            jobs.push(Job::new(kind, Vec::new(), Some(dest.to_path_buf())));
            keeps_name.push(Vec::new());
            jobs.len() - 1
        });
        let job = &mut jobs[at];
        job.sources.push(item.source.clone());
        let name = name.to_string_lossy().into_owned();
        if item.source.file_name().is_none_or(|own| own.to_string_lossy() != name) {
            job.names.push((item.source.clone(), name));
        } else {
            keeps_name[at].push(item.source.clone());
        }
    }
    // A job with no new names still undoes by moving back; giving it every name keeps undo exact.
    for (job, keeping) in jobs.iter_mut().zip(keeps_name) {
        if job.kind == JobKind::Move && !job.names.is_empty() {
            job.names.extend(keeping.into_iter().filter_map(|source| {
                let name = source.file_name()?.to_string_lossy().into_owned();
                Some((source, name))
            }));
        }
    }
    jobs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fsops::Worker;

    /// A fresh folder for one test, removed when the test ends.
    struct Sandbox(PathBuf);

    impl Sandbox {
        fn new(name: &str) -> Sandbox {
            let dir = std::env::temp_dir().join(format!("waypoint-organize-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Sandbox(dir)
        }

        fn file(&self, relative: &str, text: &str) -> PathBuf {
            let path = self.0.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
            path
        }
    }

    impl Drop for Sandbox {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn day(text: &str) -> SystemTime {
        parse_date(text, SystemTime::now()).unwrap() + Duration::from_secs(12 * 3600)
    }

    fn facts(path: &str, size: u64, modified: &str) -> Facts {
        let path = PathBuf::from(path);
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let kind = fsops::kind_of(&name.to_lowercase(), false);
        Facts { path, name, size, modified: Some(day(modified)), created: Some(day(modified)), kind }
    }

    fn rule(name: &str) -> Rule {
        Rule { name: name.into(), folder: "Sorted".into(), ..Rule::default() }
    }

    #[test]
    fn wildcards_match_like_a_shell_ignoring_case() {
        assert!(wildcard_match("*.jpg", "Holiday.JPG"));
        assert!(wildcard_match("IMG_????.png", "img_0042.png"));
        assert!(!wildcard_match("IMG_????.png", "img_42.png"));
        assert!(wildcard_match("*report*2026*", "Q1 report final 2026.pdf"));
        assert!(wildcard_match("a*b*c", "aXbYbZc"));
        assert!(!wildcard_match("*.jpg", "photo.jpeg"));
        assert!(wildcard_match("*", ""));
        assert!(matches_any("*.jpg; *.png", "a.png"));
        assert!(!matches_any("*.jpg; *.png", "a.gif"));
        assert!(!matches_any("", "a.gif"), "no pattern selects nothing");
    }

    #[test]
    fn sizes_and_dates_are_read_as_people_write_them() {
        assert_eq!(parse_size("500"), Some(500));
        assert_eq!(parse_size("2 KB"), Some(2048));
        assert_eq!(parse_size("1.5gb"), Some(3 << 29));
        assert_eq!(parse_size("ten"), None);
        let now = SystemTime::now();
        assert_eq!(parse_date("30d", now), now.checked_sub(Duration::from_secs(30 * 86_400)));
        assert!(parse_date("2026-02-30", now).is_none());
        assert!(parse_date("2026-02-28", now).is_some());
    }

    #[test]
    fn every_condition_must_hold() {
        let now = SystemTime::now();
        let mut photos = Rule { pattern: "IMG*".into(), extensions: "jpg, .PNG".into(), kind: Some(FileKind::Picture), min_size: "1 KB".into(), max_size: "1 MB".into(), modified_after: "2026-01-01".into(), modified_before: "2026-07-01".into(), ..rule("photos") };
        let compiled = photos.compile(now).unwrap();
        assert!(compiled.matches(&facts("/in/IMG_1.png", 4096, "2026-03-01")));
        assert!(!compiled.matches(&facts("/in/DSC_1.png", 4096, "2026-03-01")), "name");
        assert!(!compiled.matches(&facts("/in/IMG_1.gif", 4096, "2026-03-01")), "extension");
        assert!(!compiled.matches(&facts("/in/IMG_1.png", 10, "2026-03-01")), "too small");
        assert!(!compiled.matches(&facts("/in/IMG_1.png", 4 << 20, "2026-03-01")), "too big");
        assert!(!compiled.matches(&facts("/in/IMG_1.png", 4096, "2026-07-01")), "before is exclusive");
        assert!(!compiled.matches(&facts("/in/IMG_1.png", 4096, "2025-12-31")), "too early");
        photos.source = "/in/sub".into();
        let compiled = photos.compile(now).unwrap();
        assert!(!compiled.matches(&facts("/in/IMG_1.png", 4096, "2026-03-01")), "source folder");
        assert!(compiled.matches(&facts("/in/sub/deeper/IMG_1.png", 4096, "2026-03-01")), "below the source folder counts");
        assert!(!compiled.matches(&facts("/in/subway/IMG_1.png", 4096, "2026-03-01")), "a folder that only starts the same doesn't");
        photos.min_size = "lots".into();
        assert!(photos.problem(now).unwrap().contains("lots"));
    }

    #[test]
    fn templates_fill_in_names_dates_and_kinds() {
        let file = facts("/in/Holiday.JPG", 1, "2026-03-07");
        assert_eq!(expand("{name} {date:yyyy-MM-dd}.{ext}", &file, false).unwrap(), "Holiday 2026-03-07.JPG");
        assert_eq!(expand("{kind}/{year}/{month}", &file, true).unwrap(), "Pictures/2026/03");
        assert_eq!(expand("{date:MMMM d, yy}", &file, false).unwrap(), "March 7, 26");
        assert_eq!(expand("{date:MMM}-{parent}", &file, false).unwrap(), "Mar-in");
        let bare = facts("/in/README", 1, "2026-03-07");
        assert_eq!(expand("{name} old.{ext}", &bare, false).unwrap(), "README old", "no dangling dot");
        assert!(expand("{nope}", &file, false).is_err());
        assert!(expand("{name", &file, false).is_err());
        // A value can't climb out of the folder it's meant for.
        let sneaky = Facts { name: "..".into(), ..file.clone() };
        assert_eq!(expand("{fullname}", &sneaky, true).unwrap(), "_");
        assert!(folder_for("../elsewhere", &file, Path::new("/base")).is_err());
        assert_eq!(folder_for("Sorted/{year}", &file, Path::new("/base")).unwrap(), Path::new("/base").join("Sorted/2026"));
    }

    #[test]
    fn the_first_enabled_rule_wins_and_the_others_are_noted() {
        let sandbox = Sandbox::new("order");
        let file = sandbox.file("a.jpg", "x");
        let files = scan(&sandbox.0, false, false).unwrap();
        let rules = vec![
            Rule { enabled: false, ..rule("off") },
            Rule { kind: Some(FileKind::Picture), folder: "Pictures".into(), ..rule("pictures") },
            Rule { extensions: "jpg".into(), folder: "Jpegs".into(), ..rule("jpegs") },
        ];
        let plan = plan(&rules, &files, &sandbox.0, SystemTime::now());
        assert_eq!(plan.items.len(), 1);
        let item = &plan.items[0];
        assert_eq!(item.rule, "pictures");
        assert_eq!(item.also, ["jpegs"], "the disabled rule doesn't count");
        assert_eq!(item.target, sandbox.0.join("Pictures").join("a.jpg"));
        assert!(item.new_folder && !item.collision);
        assert_eq!(plan.conflicts(), 1);
        assert!(file.exists() && !sandbox.0.join("Pictures").exists(), "planning changes nothing");
    }

    #[test]
    fn taken_names_get_copy_names_on_disk_and_within_the_plan() {
        let sandbox = Sandbox::new("collide");
        sandbox.file("in/one/report.txt", "1");
        sandbox.file("in/two/report.txt", "2");
        sandbox.file("in/three/report.txt", "3");
        sandbox.file("out/report.txt", "already here");
        let files = scan(&sandbox.0.join("in"), true, false).unwrap();
        let rules = vec![Rule { folder: sandbox.0.join("out").to_string_lossy().into_owned(), ..rule("all") }];
        let plan = plan(&rules, &files, &sandbox.0, SystemTime::now());
        let targets: HashSet<PathBuf> = plan.items.iter().map(|item| item.target.clone()).collect();
        assert_eq!(targets.len(), 3, "every file gets its own name");
        assert!(!targets.contains(&sandbox.0.join("out/report.txt")), "never the existing file");
        assert_eq!(plan.collisions(), 3);
        assert!(targets.contains(&sandbox.0.join("out").join(fsops::copy_name("report", ".txt", 0))));
    }

    #[test]
    fn files_already_in_place_or_without_a_folder_are_left_alone() {
        let sandbox = Sandbox::new("in-place");
        sandbox.file("Sorted/a.txt", "x");
        sandbox.file("b.txt", "y");
        let files = scan(&sandbox.0, true, false).unwrap();
        let rules = vec![Rule { create_folders: false, folder: "Sorted".into(), ..rule("keep") }];
        let plan = plan(&rules, &files, &sandbox.0, SystemTime::now());
        assert_eq!(plan.in_place, 1);
        assert_eq!(plan.items.len(), 1, "b.txt can go into the folder that's there");
        let rules = vec![Rule { create_folders: false, folder: "Missing".into(), ..rule("nowhere") }];
        let plan = super::plan(&rules, &files, &sandbox.0, SystemTime::now());
        assert!(plan.items.is_empty());
        assert_eq!(plan.skipped.len(), 2);
    }

    #[test]
    fn sorted_files_stay_put_however_the_folder_is_written() {
        let sandbox = Sandbox::new("spelling");
        sandbox.file("Sorted/a.txt", "x");
        sandbox.file("top.txt", "y");
        let files = scan(&sandbox.0.join("Sorted"), false, false).unwrap();
        let base = sandbox.0.to_string_lossy().into_owned();
        let mut spellings = vec!["./Sorted".to_owned(), "Sorted/".to_owned(), "./Sorted/.".to_owned(), format!("{base}/Sorted")];
        if cfg!(any(windows, target_os = "macos")) {
            spellings.push("sorted".to_owned());
        }
        if cfg!(windows) {
            spellings.push(format!("{}\\.\\SORTED\\", base.replace('\\', "/")));
        }
        for folder in spellings {
            let plan = plan(&[Rule { folder: folder.clone(), ..rule("sorted") }], &files, &sandbox.0, SystemTime::now());
            assert!(plan.items.is_empty(), "{folder}: {:?}", plan.items);
            assert_eq!(plan.in_place, 1, "{folder}");
        }
        // "." is the folder being organized itself.
        let top = scan(&sandbox.0, false, false).unwrap();
        let plan = plan(&[Rule { folder: ".".into(), ..rule("here") }], &top, &sandbox.0, SystemTime::now());
        assert!(plan.items.is_empty() && plan.in_place == 1, "{plan:?}");
    }

    #[test]
    fn a_rename_already_made_isnt_made_again() {
        let sandbox = Sandbox::new("rename-again");
        let at = |name: &str| sandbox.0.join(name).to_string_lossy().into_owned();
        let preset = presets().into_iter().find(|rule| rule.action == RuleAction::Rename).unwrap();
        let first = plan(std::slice::from_ref(&preset), &[facts(&at("a.jpg"), 1, "2026-01-01")], &sandbox.0, SystemTime::now());
        assert_eq!(first.items[0].target, sandbox.0.join("2026-01-01 a.jpg"));
        let again = plan(std::slice::from_ref(&preset), &[facts(&at("2026-01-01 a.jpg"), 1, "2026-01-01")], &sandbox.0, SystemTime::now());
        assert!(again.items.is_empty(), "{:?}", again.items);
        assert_eq!(again.in_place, 1);
        // A different date is a different name, so that one is still renamed.
        let other = plan(std::slice::from_ref(&preset), &[facts(&at("2025-05-05 b.jpg"), 1, "2026-01-01")], &sandbox.0, SystemTime::now());
        assert_eq!(other.items[0].target, sandbox.0.join("2026-01-01 2025-05-05 b.jpg"));
        // The same with a move that renames as it goes: once in its folder under its new name, done.
        let moving = Rule { folder: "Pictures".into(), rename: "Trip - {name}.{ext}".into(), ..rule("trip") };
        sandbox.file("Pictures/Trip - a.jpg", "x");
        let plan = plan(&[moving], &[facts(&at("Pictures/Trip - a.jpg"), 1, "2026-01-01")], &sandbox.0, SystemTime::now());
        assert!(plan.items.is_empty() && plan.in_place == 1, "{plan:?}");
    }

    /// "{name}" alone drops the ending; every name fits that shape, so it isn't taken as done.
    #[test]
    fn a_rename_to_the_bare_name_still_drops_the_ending() {
        let sandbox = Sandbox::new("rename-bare");
        let bare = Rule { action: RuleAction::Rename, rename: "{name}".into(), ..rule("bare") };
        let path = sandbox.0.join("report.txt").to_string_lossy().into_owned();
        let plan = plan(&[bare], &[facts(&path, 1, "2026-01-01")], &sandbox.0, SystemTime::now());
        assert_eq!(plan.items.len(), 1, "{plan:?}");
        assert_eq!(plan.items[0].target, sandbox.0.join("report"));
    }

    /// A different file of the same name, size and time isn't taken for the backup, nor is a link.
    #[test]
    fn a_look_alike_isnt_taken_for_a_copy() {
        let sandbox = Sandbox::new("copy-lookalike");
        let song = sandbox.file("song.mp3", "music");
        let other = sandbox.file("Backup/song.mp3", "other");
        let when = SystemTime::now() - Duration::from_secs(3 * 86_400);
        for path in [&song, &other] {
            fs::File::options().write(true).open(path).unwrap().set_modified(when).unwrap();
        }
        let files = scan(&sandbox.0, false, false).unwrap();
        let facts = files.iter().find(|file| file.path == song).unwrap();
        assert!(!same_copy(&other, facts), "the same size and time, but other bytes");
        fs::write(&other, "music").unwrap();
        fs::File::options().write(true).open(&other).unwrap().set_modified(when).unwrap();
        assert!(same_copy(&other, facts));
    }

    #[test]
    fn a_copy_made_before_isnt_made_again() {
        let sandbox = Sandbox::new("copy-again");
        let song = sandbox.file("song.mp3", "music");
        let backup = sandbox.file("Backup/song.mp3", "music");
        let when = SystemTime::now() - Duration::from_secs(3 * 86_400);
        for path in [&song, &backup] {
            fs::File::options().write(true).open(path).unwrap().set_modified(when).unwrap();
        }
        let rules = vec![Rule { action: RuleAction::Copy, kind: Some(FileKind::Music), folder: "Backup".into(), ..rule("music") }];
        let files = scan(&sandbox.0, true, false).unwrap();
        let plan = plan(&rules, &files, &sandbox.0, SystemTime::now());
        assert!(plan.items.is_empty(), "{:?}", plan.items);
        assert_eq!(plan.in_place, 2, "the original is copied already, and the copy is where it belongs");
        // An earlier copy under a copy name counts too.
        fs::rename(&backup, sandbox.0.join("Backup").join(fsops::copy_name("song", ".mp3", 0))).unwrap();
        sandbox.file("Backup/song.mp3", "a different song");
        let files = scan(&sandbox.0, false, false).unwrap();
        let again = super::plan(&rules, &files, &sandbox.0, SystemTime::now());
        assert!(again.items.is_empty(), "{:?}", again.items);
        // A changed original is copied again, under a free name.
        fs::write(&song, "music, remastered").unwrap();
        let files = scan(&sandbox.0, false, false).unwrap();
        let changed = super::plan(&rules, &files, &sandbox.0, SystemTime::now());
        assert_eq!(changed.items.len(), 1);
        assert_eq!(changed.items[0].target, sandbox.0.join("Backup").join(fsops::copy_name("song", ".mp3", 1)));
    }

    #[test]
    fn huge_day_counts_and_slashes_in_folders_are_handled() {
        let now = SystemTime::now();
        assert_eq!(parse_date("300000000000000d", now), None);
        assert_eq!(parse_date("18446744073709551615d", now), None);
        let rule = Rule { modified_before: "300000000000000d".into(), ..rule("huge") };
        assert!(rule.problem(now).is_some(), "said to be wrong, not a panic");
        assert!(is_within(Path::new("/in/sub/./deeper"), Path::new("/in/sub/")));
        assert!(!is_within(Path::new("/in/subway"), Path::new("/in/sub")));
        if cfg!(windows) {
            assert!(is_within(Path::new(r"C:\In\Sub\deeper"), Path::new("c:/in/sub")));
            assert!(same_place(Path::new(r"\\?\C:\in\a.txt"), Path::new("C:/in/a.txt")));
        }
    }

    #[test]
    fn a_scan_cut_short_says_so_and_is_still_in_order() {
        let sandbox = Sandbox::new("cut");
        for name in ["e.txt", "b.txt", "d.txt", "a.txt", "c.txt"] {
            sandbox.file(name, "x");
        }
        let cut = scan_at_most(&sandbox.0, false, false, &AtomicBool::new(false), 3).unwrap();
        assert!(cut.cut);
        assert_eq!(cut.files.len(), 3);
        let names: Vec<&str> = cut.files.iter().map(|file| file.name.as_str()).collect();
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted);
        let whole = scan_at_most(&sandbox.0, false, false, &AtomicBool::new(false), 5).unwrap();
        assert!(!whole.cut && whole.files.len() == 5);
        assert!(scan_until(&sandbox.0, false, false, &AtomicBool::new(true)).is_err(), "a stopped scan gives up");
    }

    #[test]
    fn a_big_plan_becomes_jobs_quickly_with_every_name_kept() {
        let base = PathBuf::from("/in");
        let items: Vec<Planned> = (0..30_000)
            .map(|n| Planned {
                source: base.join(format!("{n}.txt")),
                rule: "r".into(),
                action: RuleAction::Move,
                target: base.join("Out").join(if n % 2 == 0 { format!("{n}.txt") } else { format!("renamed {n}.txt") }),
                collision: false,
                also: Vec::new(),
                new_folder: false,
            })
            .collect();
        let plan = Plan { items, ..Plan::default() };
        let started = std::time::Instant::now();
        let jobs = jobs(&plan);
        assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
        assert_eq!(jobs.len(), 1);
        let job = &jobs[0];
        assert_eq!(job.sources.len(), 30_000);
        assert_eq!(job.names.len(), 30_000, "names for every source, so undo is exact");
        let names = job.wanted_names();
        assert_eq!(names.get(base.join("1.txt").as_path()), Some(&"renamed 1.txt"));
        assert_eq!(names.get(base.join("2.txt").as_path()), Some(&"2.txt"));
    }

    #[test]
    fn broken_rules_are_reported_and_left_out() {
        let rules = vec![Rule { folder: String::new(), ..rule("nowhere") }, Rule { rename: "{bad}".into(), ..rule("bad name") }];
        let plan = plan(&rules, &[facts("/in/a.txt", 1, "2026-01-01")], Path::new("/in"), SystemTime::now());
        assert_eq!(plan.broken.len(), 2);
        assert_eq!(plan.unmatched, 1);
    }

    fn run_jobs(jobs: Vec<Job>) -> Worker {
        let worker = Worker::new(eframe::egui::Context::default());
        let ids: Vec<u64> = jobs.into_iter().map(|job| worker.queue(job)).collect();
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while std::time::Instant::now() < deadline {
            let list = worker.transfers.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if ids.iter().all(|id| list.iter().any(|t| t.id == *id && !t.state.is_active())) {
                break;
            }
            drop(list);
            std::thread::sleep(Duration::from_millis(5));
        }
        worker
    }

    #[test]
    fn applying_moves_renames_and_copies_through_ordinary_jobs_that_undo() {
        let sandbox = Sandbox::new("apply");
        let photo = sandbox.file("trip.jpg", "photo");
        let note = sandbox.file("note.txt", "words");
        let song = sandbox.file("song.mp3", "music");
        let rules = vec![
            Rule { kind: Some(FileKind::Picture), folder: "Pictures/{year}".into(), rename: "{name} copy-free.{ext}".into(), ..rule("pictures") },
            Rule { action: RuleAction::Rename, extensions: "txt".into(), rename: "Note - {name}.{ext}".into(), ..rule("notes") },
            Rule { action: RuleAction::Copy, kind: Some(FileKind::Music), folder: "Backup".into(), ..rule("music") },
        ];
        let files = scan(&sandbox.0, false, false).unwrap();
        let year = format_date(fs::metadata(&photo).unwrap().modified().unwrap(), "yyyy");
        let plan = plan(&rules, &files, &sandbox.0, SystemTime::now());
        assert_eq!(plan.items.len(), 3, "{plan:?}");
        for folder in folders_to_make(&plan) {
            fs::create_dir_all(folder).unwrap();
        }
        let jobs = jobs(&plan);
        assert_eq!(jobs.len(), 3);
        let worker = run_jobs(jobs);
        let moved = sandbox.0.join("Pictures").join(&year).join("trip copy-free.jpg");
        assert_eq!(fs::read_to_string(&moved).unwrap(), "photo");
        assert!(!photo.exists());
        assert_eq!(fs::read_to_string(sandbox.0.join("Note - note.txt")).unwrap(), "words");
        assert!(!note.exists());
        assert_eq!(fs::read_to_string(sandbox.0.join("Backup/song.mp3")).unwrap(), "music");
        assert!(song.exists(), "a copy leaves the original");
        let list = worker.transfers.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        assert!(list.iter().any(|t| t.title.starts_with("Renaming")), "a rename in place says so");
        assert_eq!(list.iter().filter(|t| t.can_undo()).count(), 3, "every job can be undone");
        // Undoing the copy would send its copy to the real trash, so only the moves are undone here.
        let ids: Vec<u64> = list.iter().filter(|t| t.can_undo() && t.kind == JobKind::Move).map(|t| t.id).collect();
        drop(list);
        assert_eq!(ids.len(), 2);
        let undo_ids: Vec<u64> = ids.iter().map(|id| worker.undo(*id).unwrap()).collect();
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while std::time::Instant::now() < deadline && !worker.transfers.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter().filter(|t| undo_ids.contains(&t.id)).all(|t| !t.state.is_active()) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(fs::read_to_string(&photo).unwrap(), "photo", "moved back under its old name");
        assert_eq!(fs::read_to_string(&note).unwrap(), "words", "renamed back");
    }

    #[test]
    fn a_file_that_goes_before_apply_fails_alone() {
        let sandbox = Sandbox::new("vanish");
        let keep = sandbox.file("keep.txt", "1");
        let gone = sandbox.file("gone.txt", "2");
        let files = scan(&sandbox.0, false, false).unwrap();
        let plan = plan(&[rule("all")], &files, &sandbox.0, SystemTime::now());
        fs::remove_file(&gone).unwrap();
        for folder in folders_to_make(&plan) {
            fs::create_dir_all(folder).unwrap();
        }
        let worker = run_jobs(jobs(&plan));
        let list = worker.transfers.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let transfer = &list[0];
        assert_eq!(transfer.state, fsops::TransferState::Failed, "{}", transfer.message);
        assert_eq!(transfer.errors, 1);
        assert!(transfer.failures[0].starts_with("gone.txt"), "{:?}", transfer.failures);
        assert_eq!(transfer.retry.as_ref().map(|job| job.sources.clone()), Some(vec![gone.clone()]), "what failed is offered again");
        assert!(sandbox.0.join("Sorted/keep.txt").exists(), "the rest still moves");
        assert!(!keep.exists());
    }
}
