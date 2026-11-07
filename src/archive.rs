//! ZIP and TAR archives (plain, .tar.gz or .tgz) browsed like folders, extracted, and made.
//!
//! A place inside an archive is just the archive's path with more after it, such as
//! `C:\Downloads\photos.zip\2024\beach.jpg`. Only the archive's table of contents is read to list
//! it, and kept while the archive is unchanged. Nothing is ever written inside an archive.
//! Extraction refuses any name that would land outside the folder it's extracting to.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::fsops::{self, describe_error, Entry};

const STOPPED: &str = "Stopped.";

/// The most items one extraction may make.
pub const MOST_ITEMS: usize = 200_000;
/// More than this many times bigger unpacked than packed, and over `BOMB_FLOOR`, is treated as a
/// "zip bomb" made to fill a disk, and refused.
pub const MOST_EXPANSION: u64 = 1000;
pub const BOMB_FLOOR: u64 = 1 << 30;

/// Whether an extraction may go ahead: not too many items, not suspiciously expanding, and not
/// more than the destination has room for.
pub fn check_plan(items: usize, unpacked: u64, packed: u64, free: Option<u64>) -> Result<(), String> {
    if items > MOST_ITEMS {
        return Err(format!("That would make {items} items, more than the {MOST_ITEMS} Waypoint allows in one extraction."));
    }
    if unpacked > BOMB_FLOOR && unpacked / packed.max(1) > MOST_EXPANSION {
        return Err(format!("It would unpack to {}, over {MOST_EXPANSION} times its own size, which is how archives made to fill a disk look. Nothing was extracted.", fsops::format_size(unpacked)));
    }
    if let Some(free) = free {
        if unpacked > free {
            return Err(format!("It needs {} and only {} is free there. Nothing was extracted.", fsops::format_size(unpacked), fsops::format_size(free)));
        }
    }
    Ok(())
}

pub fn is_archive_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    [".zip", ".tar", ".tgz", ".tar.gz"].iter().any(|ending| lower.ends_with(ending) && lower.len() > ending.len())
}

fn is_gzipped(path: &Path) -> bool {
    let lower = path.to_string_lossy().to_lowercase();
    lower.ends_with(".tgz") || lower.ends_with(".tar.gz")
}

fn is_zip(path: &Path) -> bool {
    path.to_string_lossy().to_lowercase().ends_with(".zip")
}

/// An archive file on disk, as opposed to a folder that happens to be named like one.
pub fn is_archive_file(path: &Path) -> bool {
    path.file_name().is_some_and(|name| is_archive_name(&name.to_string_lossy())) && path.is_file()
}

/// For a place inside an archive: the archive and the path inside it, with `/` between levels.
/// Worked out from the name alone, so it costs nothing to ask.
pub fn split(path: &Path) -> Option<(PathBuf, String)> {
    let mut archive = PathBuf::new();
    let mut parts = path.components();
    while let Some(part) = parts.next() {
        archive.push(part);
        if let Component::Normal(name) = part {
            if is_archive_name(&name.to_string_lossy()) {
                let inner: Vec<String> = parts.map(|part| part.as_os_str().to_string_lossy().into_owned()).collect();
                return (!inner.is_empty()).then(|| (archive, inner.join("/")));
            }
        }
    }
    None
}

pub fn inside(path: &Path) -> bool {
    split(path).is_some()
}

#[derive(Clone, Debug)]
struct Item {
    /// With `/` between levels and no `/` at either end.
    name: String,
    is_dir: bool,
    size: u64,
    modified: Option<SystemTime>,
    /// For a ZIP: the local header's offset, the compressed size, the method and the checksum.
    zip: Option<(u64, u64, u16, u32)>,
}

struct Catalog {
    items: Vec<Item>,
}

/// Each archive's table of contents, with the time and size it was read at.
type Catalogs = Mutex<HashMap<PathBuf, (SystemTime, u64, Arc<Catalog>)>>;

fn catalogs() -> &'static Catalogs {
    static CATALOGS: OnceLock<Catalogs> = OnceLock::new();
    CATALOGS.get_or_init(Default::default)
}

const MOST_CATALOGS: usize = 8;

/// The archive's table of contents, read once while the file is unchanged.
fn catalog(archive: &Path) -> Result<Arc<Catalog>, String> {
    let meta = fs::metadata(archive).map_err(|e| describe_error(&e))?;
    let stamp = (meta.modified().unwrap_or(UNIX_EPOCH), meta.len());
    if let Some((time, size, catalog)) = catalogs().lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(archive) {
        if (*time, *size) == stamp {
            return Ok(catalog.clone());
        }
    }
    let items = if is_zip(archive) { read_zip(archive)? } else { read_tar(archive)? };
    let catalog = Arc::new(Catalog { items });
    let mut kept = catalogs().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    // Only the last few archives looked at are kept: a big one's contents can take many megabytes.
    if kept.len() >= MOST_CATALOGS {
        kept.clear();
    }
    kept.insert(archive.to_path_buf(), (stamp.0, stamp.1, catalog.clone()));
    Ok(catalog)
}

/// Whether a name inside an archive can be shown as one item. A badly made archive can hold names
/// such as "C:" or "..", which joined to a path would point outside it, at the real disk.
fn plain_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..") && !name.contains(['\\', ':', '\0'])
}

/// The items directly inside `inner` ("" for the top), including folders only implied by names.
pub fn list(archive: &Path, inner: &str) -> Result<Vec<Entry>, String> {
    let catalog = catalog(archive)?;
    let prefix = if inner.is_empty() { String::new() } else { format!("{inner}/") };
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut entries: Vec<Entry> = Vec::new();
    let base = if inner.is_empty() { archive.to_path_buf() } else { archive.join(inner.replace('/', std::path::MAIN_SEPARATOR_STR)) };
    for item in &catalog.items {
        let Some(rest) = item.name.strip_prefix(&prefix) else { continue };
        if rest.is_empty() {
            continue;
        }
        let (name, deeper) = match rest.split_once('/') {
            Some((first, _)) => (first, true),
            None => (rest, false),
        };
        if !plain_name(name) {
            continue;
        }
        let is_dir = deeper || item.is_dir;
        if let Some(&at) = seen.get(name) {
            if !deeper && !item.is_dir {
                continue;
            }
            entries[at].is_dir = true;
            continue;
        }
        let kind = fsops::kind_of(&name.to_lowercase(), is_dir);
        let mut entry = Entry::virtual_item(name.to_owned(), base.join(name), is_dir, kind);
        if !deeper {
            entry.size = item.size;
            entry.modified = item.modified;
        }
        seen.insert(name.to_owned(), entries.len());
        entries.push(entry);
    }
    if entries.is_empty() && !inner.is_empty() && !catalog.items.iter().any(|item| item.name == inner) {
        return Err("That isn't in the archive.".into());
    }
    Ok(entries)
}

/// Handles listing a place inside an archive, or an archive itself. False for anything else.
pub fn list_place(dir: &Path, tx: &std::sync::mpsc::Sender<fsops::ListMsg>) -> bool {
    let (archive, inner) = match split(dir) {
        Some(found) => found,
        None if is_archive_file(dir) => (dir.to_path_buf(), String::new()),
        None => return false,
    };
    let _ = match list(&archive, &inner) {
        Ok(entries) => {
            let _ = tx.send(fsops::ListMsg::Batch(entries));
            tx.send(fsops::ListMsg::Done(None))
        }
        Err(message) => tx.send(fsops::ListMsg::Done(Some(message))),
    };
    true
}

// ------------------------------------------------------------------------------------------------
// Reading ZIP files

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap())
}

fn dos_time(time: u16, date: u16) -> Option<SystemTime> {
    use chrono::TimeZone;
    let day = chrono::NaiveDate::from_ymd_opt(1980 + i32::from(date >> 9), u32::from((date >> 5) & 15), u32::from(date & 31))?;
    let moment = day.and_hms_opt(u32::from(time >> 11), u32::from((time >> 5) & 63), u32::from(time & 31) * 2)?;
    let local = chrono::Local.from_local_datetime(&moment).earliest()?;
    let seconds = u64::try_from(local.timestamp()).ok()?;
    Some(UNIX_EPOCH + Duration::from_secs(seconds))
}

// On a Mac, Compress uses the system's own tool, which keeps Mac details; this writer serves elsewhere.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn to_dos_time(time: SystemTime) -> (u16, u16) {
    use chrono::{Datelike, Timelike};
    let local: chrono::DateTime<chrono::Local> = time.into();
    if local.year() < 1980 {
        return (0, (1 << 5) | 1);
    }
    let date = (((local.year() - 1980) as u16) << 9) | ((local.month() as u16) << 5) | local.day() as u16;
    let clock = ((local.hour() as u16) << 11) | ((local.minute() as u16) << 5) | (local.second() as u16 / 2);
    (clock, date)
}

fn read_zip(path: &Path) -> Result<Vec<Item>, String> {
    let bad = || "That ZIP file is damaged or isn't really a ZIP file.".to_owned();
    let mut file = fs::File::open(path).map_err(|e| describe_error(&e))?;
    let length = file.metadata().map_err(|e| describe_error(&e))?.len();
    let tail_length = length.min(65_557 + 20);
    file.seek(SeekFrom::Start(length - tail_length)).map_err(|e| describe_error(&e))?;
    let mut tail = vec![0u8; tail_length as usize];
    file.read_exact(&mut tail).map_err(|e| describe_error(&e))?;
    let end = (0..tail.len().saturating_sub(21)).rev().find(|&at| u32_at(&tail, at) == 0x0605_4b50).ok_or_else(bad)?;
    let (mut count, mut size, mut offset) = (u64::from(u16_at(&tail, end + 10)), u64::from(u32_at(&tail, end + 12)), u64::from(u32_at(&tail, end + 16)));
    // ZIP64: the real numbers are in a second record, found through a locator just before.
    if (count == 0xFFFF || offset == 0xFFFF_FFFF) && end >= 20 && u32_at(&tail, end - 20) == 0x0706_4b50 {
        let at = u64_at(&tail, end - 12);
        let mut record = [0u8; 56];
        file.seek(SeekFrom::Start(at)).map_err(|e| describe_error(&e))?;
        file.read_exact(&mut record).map_err(|e| describe_error(&e))?;
        if u32_at(&record, 0) != 0x0606_4b50 {
            return Err(bad());
        }
        (count, size, offset) = (u64_at(&record, 32), u64_at(&record, 40), u64_at(&record, 48));
    }
    if offset.checked_add(size).is_none_or(|end| end > length) || size > 512 << 20 {
        return Err(bad());
    }
    let mut directory = vec![0u8; size as usize];
    file.seek(SeekFrom::Start(offset)).map_err(|e| describe_error(&e))?;
    file.read_exact(&mut directory).map_err(|e| describe_error(&e))?;
    let mut items = Vec::with_capacity(count.min(1 << 20) as usize);
    let mut at = 0;
    while items.len() < count as usize && at + 46 <= directory.len() {
        if u32_at(&directory, at) != 0x0201_4b50 {
            return Err(bad());
        }
        let flags = u16_at(&directory, at + 8);
        let method = u16_at(&directory, at + 10);
        let (time, date) = (u16_at(&directory, at + 12), u16_at(&directory, at + 14));
        let crc = u32_at(&directory, at + 16);
        let mut packed = u64::from(u32_at(&directory, at + 20));
        let mut size = u64::from(u32_at(&directory, at + 24));
        let (name_length, extra_length, comment_length) = (usize::from(u16_at(&directory, at + 28)), usize::from(u16_at(&directory, at + 30)), usize::from(u16_at(&directory, at + 32)));
        let mut local = u64::from(u32_at(&directory, at + 42));
        let name_end = at + 46 + name_length;
        let extra_end = name_end + extra_length;
        if extra_end + comment_length > directory.len() {
            return Err(bad());
        }
        let raw = &directory[at + 46..name_end];
        // Bit 11 marks UTF-8 names; older tools wrote the DOS character set, read here as best can be.
        let name = if flags & 0x800 != 0 { String::from_utf8_lossy(raw).into_owned() } else { raw.iter().map(|&byte| byte as char).collect() };
        let mut extra = &directory[name_end..extra_end];
        while extra.len() >= 4 {
            let (id, length) = (u16_at(extra, 0), usize::from(u16_at(extra, 2)));
            let body = &extra[4..(4 + length).min(extra.len())];
            if id == 0x0001 {
                let mut fields = body.as_chunks::<8>().0.iter().map(|chunk| u64::from_le_bytes(*chunk));
                if size == 0xFFFF_FFFF {
                    size = fields.next().unwrap_or(size);
                }
                if packed == 0xFFFF_FFFF {
                    packed = fields.next().unwrap_or(packed);
                }
                if local == 0xFFFF_FFFF {
                    local = fields.next().unwrap_or(local);
                }
            }
            extra = &extra[(4 + length).min(extra.len())..];
        }
        let name = name.replace('\\', "/");
        let is_dir = name.ends_with('/');
        let name = name.trim_matches('/').to_owned();
        if !name.is_empty() {
            let encrypted = flags & 1 != 0;
            items.push(Item { name, is_dir, size, modified: dos_time(time, date), zip: Some((local, packed, if encrypted { u16::MAX } else { method }, crc)) });
        }
        at = extra_end + comment_length;
    }
    Ok(items)
}

/// The unpacked bytes of the files in a ZIP whose names `wanted` picks, at most `most_parts` of
/// them and `most_bytes` in all, however much they claim to hold. For reading the text inside
/// documents that are ZIPs; the table of contents isn't kept, as it is for browsing.
pub fn zip_parts(path: &Path, wanted: &dyn Fn(&str) -> bool, most_parts: usize, most_bytes: u64) -> Result<Vec<(String, Vec<u8>)>, String> {
    // Documents are ZIPs under other names, so it's the first bytes that tell.
    let mut file = fs::File::open(path).map_err(|e| describe_error(&e))?;
    let mut magic = [0u8; 4];
    if file.read_exact(&mut magic).is_err() || magic != *b"PK\x03\x04" {
        return Err("That isn't a ZIP file.".into());
    }
    let items = read_zip(path)?;
    let mut parts = Vec::new();
    let mut left = most_bytes;
    for item in items.iter().filter(|item| !item.is_dir && wanted(&item.name)).take(most_parts) {
        if left == 0 {
            break;
        }
        let mut bytes = Vec::new();
        // A part that can't be opened is passed over; the others may still be fine.
        let Ok(reader) = zip_reader(&mut file, item) else { continue };
        let read = reader.take(left).read_to_end(&mut bytes);
        // What was unpacked counts against the limit even when it ended in damage, and damage
        // ends the look: a file made of many parts that each unpack a lot and then break must
        // cost no more than one that's whole. Whatever was read before it is still kept.
        left = left.saturating_sub(bytes.len() as u64);
        if read.is_err() {
            break;
        }
        // The checksum tells a part damaged without breaking the unpacking.
        if crc32fast::hash(&bytes) != item.zip.map_or(0, |(_, _, _, crc)| crc) && (bytes.len() as u64) == item.size {
            continue;
        }
        parts.push((item.name.clone(), bytes));
    }
    Ok(parts)
}

/// The bytes of one ZIP entry, checked against its checksum as they're read.
fn zip_reader<'a>(file: &'a mut fs::File, item: &Item) -> Result<Box<dyn Read + 'a>, String> {
    let (local, packed, method, _) = item.zip.ok_or("Not a ZIP entry.")?;
    let mut header = [0u8; 30];
    file.seek(SeekFrom::Start(local)).map_err(|e| describe_error(&e))?;
    file.read_exact(&mut header).map_err(|e| describe_error(&e))?;
    if u32_at(&header, 0) != 0x0403_4b50 {
        return Err("That ZIP file is damaged.".into());
    }
    let skip = u64::from(u16_at(&header, 26)) + u64::from(u16_at(&header, 28));
    file.seek(SeekFrom::Current(skip as i64)).map_err(|e| describe_error(&e))?;
    let limited = Read::take(file, packed);
    match method {
        0 => Ok(Box::new(limited)),
        8 => Ok(Box::new(flate2::read::DeflateDecoder::new(limited))),
        u16::MAX => Err("It's protected with a password, which Waypoint can't open.".into()),
        _ => Err("It's packed in a way Waypoint can't unpack.".into()),
    }
}

// ------------------------------------------------------------------------------------------------
// Reading TAR files

struct TarHeader {
    name: String,
    kind: u8,
    size: u64,
    modified: Option<SystemTime>,
}

fn octal(field: &[u8]) -> u64 {
    // Big numbers are stored as plain binary, marked by the top bit.
    if field.first().is_some_and(|byte| byte & 0x80 != 0) {
        return field[1..].iter().fold(0u64, |total, &byte| (total << 8) | u64::from(byte));
    }
    field.iter().filter(|byte| (b'0'..=b'7').contains(byte)).fold(0u64, |total, &byte| total * 8 + u64::from(byte - b'0'))
}

/// A TAR entry's modified time. Times before 1970 are written in binary as negative numbers by GNU
/// tar; those, and any time too far off to hold, are simply left unknown.
fn tar_time(field: &[u8]) -> Option<SystemTime> {
    if field.first() == Some(&0xff) {
        return None;
    }
    UNIX_EPOCH.checked_add(Duration::from_secs(octal(field)))
}

fn text(field: &[u8]) -> String {
    let end = field.iter().position(|&byte| byte == 0).unwrap_or(field.len());
    String::from_utf8_lossy(&field[..end]).into_owned()
}

fn open_tar(path: &Path) -> Result<Box<dyn Read>, String> {
    let file = io::BufReader::new(fs::File::open(path).map_err(|e| describe_error(&e))?);
    Ok(if is_gzipped(path) { Box::new(flate2::read::MultiGzDecoder::new(file)) } else { Box::new(file) })
}

/// Goes through a TAR stream entry by entry. Long names (GNU and PAX) are put together; links
/// and other special entries are skipped.
fn walk_tar(reader: &mut dyn Read, stop: &AtomicBool, on_entry: &mut dyn FnMut(&TarHeader, &mut dyn Read) -> Result<(), String>) -> Result<(), String> {
    let mut block = [0u8; 512];
    let mut long_name: Option<String> = None;
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err(STOPPED.into());
        }
        match reader.read_exact(&mut block) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(error) => return Err(describe_error(&error)),
        }
        if block.iter().all(|&byte| byte == 0) {
            return Ok(());
        }
        let size = octal(&block[124..136]);
        let kind = block[156];
        let mut name = text(&block[0..100]);
        if &block[257..262] == b"ustar" {
            let prefix = text(&block[345..500]);
            if !prefix.is_empty() {
                name = format!("{prefix}/{name}");
            }
        }
        if let Some(long) = long_name.take() {
            name = long;
        }
        let header = TarHeader { name: name.replace('\\', "/"), kind, size, modified: tar_time(&block[136..148]) };
        let mut data = Read::take(&mut *reader, size);
        match kind {
            b'L' | b'x' => {
                let mut body = Vec::new();
                data.read_to_end(&mut body).map_err(|e| describe_error(&e))?;
                long_name = if kind == b'L' {
                    Some(text(&body))
                } else {
                    String::from_utf8_lossy(&body).lines().find_map(|line| line.split_once(' ').and_then(|(_, record)| record.strip_prefix("path=")).map(str::to_owned))
                };
            }
            b'0' | 0 | b'7' | b'5' => on_entry(&header, &mut data)?,
            _ => {}
        }
        io::copy(&mut data, &mut io::sink()).map_err(|e| describe_error(&e))?;
        let padding = (512 - size % 512) % 512;
        io::copy(&mut Read::take(&mut *reader, padding), &mut io::sink()).map_err(|e| describe_error(&e))?;
    }
}

fn read_tar(path: &Path) -> Result<Vec<Item>, String> {
    let mut reader = open_tar(path)?;
    let mut items = Vec::new();
    let packed = fs::metadata(path).map_or(1, |meta| meta.len()).max(1);
    let mut unpacked = 0u64;
    walk_tar(&mut reader, &AtomicBool::new(false), &mut |header, _| {
        // A gzipped archive is only read through to list it, so a bomb is stopped here too.
        unpacked = unpacked.saturating_add(header.size);
        if items.len() >= MOST_ITEMS || (unpacked > BOMB_FLOOR && unpacked / packed > MOST_EXPANSION) {
            return Err("That archive unpacks to far more than its size, or holds too many items, so it isn't opened.".to_owned());
        }
        let name = header.name.trim_matches('/').trim_start_matches("./").to_owned();
        if !name.is_empty() {
            items.push(Item { name, is_dir: header.kind == b'5', size: header.size, modified: header.modified, zip: None });
        }
        Ok(())
    })?;
    Ok(items)
}

// ------------------------------------------------------------------------------------------------
// Extracting

/// Where an archive name lands below `folder`, or None if it would land anywhere else: names
/// that climb out with `..`, start from the top of a drive, or name a drive are all refused.
pub fn safe_target(folder: &Path, name: &str) -> Option<PathBuf> {
    let mut target = folder.to_path_buf();
    let mut any = false;
    for part in name.split(['/', '\\']) {
        if cfg!(windows) && is_reserved_on_windows(part) {
            return None;
        }
        match part {
            "" | "." => continue,
            ".." => return None,
            part if part.contains(':') || part.contains('\0') => return None,
            part => {
                target.push(part);
                any = true;
            }
        }
    }
    (any && !name.starts_with('/') && !name.starts_with('\\')).then_some(target)
}

/// Names Windows keeps for devices, or can't keep as written (a trailing dot or space).
fn is_reserved_on_windows(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or(part).trim_end().to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT")) && stem.len() == 4 && stem.as_bytes()[3].is_ascii_digit());
    device || (part != "." && part != ".." && (part.ends_with('.') || part.ends_with(' ')))
}

/// Writes one file under a temporary name and gives it its name only once it's whole.
/// `done` is told of each piece written, and says whether to go on (false when stopped).
fn write_file(target: &Path, data: &mut dyn Read, modified: Option<SystemTime>, done: &mut dyn FnMut(u64) -> bool) -> io::Result<()> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    let partial = fsops::partial_path(target);
    let _active = fsops::Active::new(&partial);
    let written = (|| -> io::Result<()> {
        let mut out = fs::OpenOptions::new().write(true).create_new(true).open(&partial)?;
        let mut piece = vec![0u8; 1 << 20];
        loop {
            let read = match data.read(&mut piece) {
                Ok(read) => read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            };
            if read == 0 {
                break;
            }
            out.write_all(&piece[..read])?;
            if !done(read as u64) {
                return Err(io::Error::other(STOPPED));
            }
        }
        if let Some(modified) = modified {
            let _ = out.set_modified(modified);
        }
        Ok(())
    })();
    let placed = written.and_then(|()| crate::fsguard::place_new(&partial, target));
    if placed.is_err() {
        let _ = fs::remove_file(&partial);
    }
    placed
}

/// Checks a ZIP entry's bytes against its checksum while they pass through.
struct Checked<'a> {
    inner: Box<dyn Read + 'a>,
    hasher: crc32fast::Hasher,
    expected: u32,
    /// What the archive says it unpacks to; more than this is refused, however it's packed.
    size: u64,
    seen: u64,
}

impl Read for Checked<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(buf)?;
        self.seen += read as u64;
        if self.seen > self.size {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "a file in the archive unpacks to more than it says"));
        }
        self.hasher.update(&buf[..read]);
        if read == 0 && !buf.is_empty() && self.hasher.clone().finalize() != self.expected {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "a file in the archive is damaged (its checksum doesn't match)"));
        }
        Ok(read)
    }
}

/// Extracts what's at `inner` (a file, a folder, or "" for everything) into `dest`, under its own
/// name made free if taken. Returns where it went. Partly extracted results are taken away again.
pub fn extract(archive: &Path, inner: &str, dest: &Path, stop: &AtomicBool, done: &mut dyn FnMut(u64) -> bool) -> Result<PathBuf, String> {
    let catalog = catalog(archive)?;
    let leaf = if inner.is_empty() {
        let name = archive.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let lower = name.to_lowercase();
        let cut = [".tar.gz", ".tgz", ".zip", ".tar"].iter().find(|ending| lower.ends_with(*ending)).map_or(0, |ending| ending.len());
        name[..name.len() - cut].to_owned()
    } else {
        inner.rsplit('/').next().unwrap_or(inner).to_owned()
    };
    let single = catalog.items.iter().find(|item| item.name == inner && !item.is_dir).cloned();
    let top = fsops::copy_path(dest, std::ffi::OsStr::new(&leaf), single.is_none());
    let prefix = if inner.is_empty() { String::new() } else { format!("{inner}/") };
    // For a single file, its own name; for a folder, everything below it, kept in place.
    let place = |name: &str| -> Option<Option<PathBuf>> {
        if single.is_some() {
            return (name == inner).then(|| Some(top.clone()));
        }
        let rest = name.strip_prefix(&prefix)?;
        Some(safe_target(&top, rest))
    };
    // Checked before anything is written.
    let chosen: Vec<&Item> = catalog.items.iter().filter(|item| place(&item.name).is_some()).collect();
    let unpacked: u64 = chosen.iter().map(|item| item.size).sum();
    let packed = fs::metadata(archive).map_or(1, |meta| meta.len());
    check_plan(chosen.len(), unpacked, packed, crate::fsextra::free_space(dest))?;
    // Only what this extraction made is ever taken away again: never something that took the name
    // meanwhile.
    let made = std::cell::Cell::new(false);
    // Inside its own new folder, a name the archive holds twice (as appended TARs do) is written
    // again by the later entry, and one the disk can't keep apart from another ("Read.me" and
    // "READ.ME" on Windows or a Mac) goes under a free name, rather than failing everything.
    let mut written: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    let mut put = |target: &Path, data: &mut dyn Read, modified: Option<SystemTime>, done: &mut dyn FnMut(u64) -> bool| -> Result<(), String> {
        let stopped = |error: io::Error| if error.kind() == io::ErrorKind::Other && error.to_string() == STOPPED { STOPPED.to_owned() } else { describe_error(&error) };
        if single.is_some() {
            write_file(target, data, modified, done).map_err(stopped)?;
            made.set(true);
            return Ok(());
        }
        let mut target = target.to_path_buf();
        if fs::symlink_metadata(&target).is_ok() {
            if written.contains(&target) && fs::symlink_metadata(&target).is_ok_and(|meta| meta.is_file()) {
                fs::remove_file(&target).map_err(|e| describe_error(&e))?;
            } else {
                let parent = target.parent().unwrap_or(&top).to_path_buf();
                target = fsops::copy_path(&parent, target.file_name().unwrap_or_default(), false);
            }
        }
        write_file(&target, data, modified, done).map_err(stopped)?;
        written.insert(target);
        Ok(())
    };
    let outcome = (|| -> Result<(), String> {
        if single.is_none() {
            fs::create_dir(&top).map_err(|e| describe_error(&e))?;
            made.set(true);
        }
        let mut refused = Vec::new();
        if is_zip(archive) {
            let mut file = fs::File::open(archive).map_err(|e| describe_error(&e))?;
            for item in &catalog.items {
                if stop.load(Ordering::Relaxed) {
                    return Err(STOPPED.into());
                }
                let Some(target) = place(&item.name) else { continue };
                let Some(target) = target else {
                    refused.push(item.name.clone());
                    continue;
                };
                if item.is_dir {
                    fs::create_dir_all(&target).map_err(|e| describe_error(&e))?;
                    continue;
                }
                let crc = item.zip.map_or(0, |zip| zip.3);
                let mut data = Checked { inner: zip_reader(&mut file, item)?, hasher: crc32fast::Hasher::new(), expected: crc, size: item.size, seen: 0 };
                put(&target, &mut data, item.modified, done).map_err(|error| if error == STOPPED { error } else { format!("{}: {error}", item.name) })?;
            }
        } else {
            let mut reader = open_tar(archive)?;
            walk_tar(&mut reader, stop, &mut |header, data| {
                let name = header.name.trim_matches('/').trim_start_matches("./");
                let Some(target) = place(name) else { return Ok(()) };
                let Some(target) = target else {
                    refused.push(name.to_owned());
                    return Ok(());
                };
                if header.kind == b'5' {
                    return fs::create_dir_all(&target).map_err(|e| describe_error(&e));
                }
                put(&target, data, header.modified, done).map_err(|error| if error == STOPPED { error } else { format!("{name}: {error}") })
            })?;
        }
        if !refused.is_empty() {
            return Err(format!("{} items have names that would land outside the folder, such as \"{}\", so nothing was kept.", refused.len(), refused[0]));
        }
        Ok(())
    })();
    if let Err(error) = outcome {
        if made.get() {
            fsops::remove_unfinished(&top);
        }
        return Err(error);
    }
    Ok(top)
}

/// A copy of a file inside an archive in the temporary folder, for opening or previewing it.
pub fn local_copy(path: &Path) -> Result<PathBuf, String> {
    let (archive, inner) = split(path).ok_or("That isn't inside an archive.")?;
    if !catalog(&archive)?.items.iter().any(|item| item.name == inner && !item.is_dir) {
        return Err("Only files are copied out for opening.".into());
    }
    let stamp = fs::metadata(&archive).ok().and_then(|meta| meta.modified().ok()).and_then(|time| time.duration_since(UNIX_EPOCH).ok()).map_or(0, |time| time.as_secs());
    let mut key = crate::hashing::Sha256::default();
    key.update(archive.to_string_lossy().as_bytes());
    key.update(&stamp.to_le_bytes());
    let folder = std::env::temp_dir().join("waypoint-archives").join(&crate::hashing::hex(&key.finish())[..16]);
    let leaf = inner.rsplit('/').next().unwrap_or(&inner);
    let target = folder.join(inner.replace('/', "_"));
    if target.is_file() {
        return Ok(target);
    }
    fs::create_dir_all(&folder).map_err(|e| describe_error(&e))?;
    let made = extract(&archive, &inner, &folder, &AtomicBool::new(false), &mut |_| true)?;
    if made.file_name().is_some_and(|name| name.to_string_lossy() == leaf) && made != target {
        let _ = fs::rename(&made, &target);
        return Ok(if target.exists() { target } else { made });
    }
    Ok(made)
}

// ------------------------------------------------------------------------------------------------
// Making ZIP files

#[cfg_attr(target_os = "macos", allow(dead_code))]
fn gather(base: &Path, path: &Path, out: &mut Vec<(String, PathBuf, bool)>, depth: usize) {
    let Ok(meta) = fs::symlink_metadata(path) else { return };
    if meta.file_type().is_symlink() || fsops::is_leftover_name(&path.file_name().unwrap_or_default().to_string_lossy()) {
        return;
    }
    let name = path.strip_prefix(base).unwrap_or(path).components().map(|part| part.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/");
    if meta.is_dir() {
        out.push((format!("{name}/"), path.to_path_buf(), true));
        if depth < crate::fsguard::MOST_DEPTH {
            let mut children: Vec<PathBuf> = fs::read_dir(path).map(|read| read.flatten().map(|item| item.path()).collect()).unwrap_or_default();
            children.sort();
            for child in children {
                gather(base, &child, out, depth + 1);
            }
        }
    } else {
        out.push((name, path.to_path_buf(), false));
    }
}

/// Makes a ZIP of these items in `folder`, named after the one item or "Archive.zip". Written
/// under a temporary name, and given its name only once it's whole.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub fn create_zip(paths: &[PathBuf], folder: &Path, stop: &AtomicBool) -> Result<PathBuf, String> {
    let name = match paths {
        [one] => format!("{}.zip", one.file_name().unwrap_or_default().to_string_lossy()),
        _ => "Archive.zip".to_owned(),
    };
    let target = fsops::copy_path(folder, std::ffi::OsStr::new(&name), false);
    let mut entries = Vec::new();
    for path in paths {
        gather(path.parent().unwrap_or(folder), path, &mut entries, 0);
    }
    if entries.len() > 0xFFFF {
        return Err("That's more than 65,535 items, which a plain ZIP file can't hold.".into());
    }
    let partial = fsops::partial_path(&target);
    let _active = fsops::Active::new(&partial);
    let too_big = || "That's more than 4 GB, which a plain ZIP file can't hold.".to_owned();
    let written = (|| -> Result<(), String> {
        let mut out = io::BufWriter::new(fs::OpenOptions::new().write(true).create_new(true).open(&partial).map_err(|e| describe_error(&e))?);
        let mut central = Vec::new();
        let mut offset: u64 = 0;
        for (name, path, is_dir) in &entries {
            if stop.load(Ordering::Relaxed) {
                return Err(STOPPED.into());
            }
            let modified = fs::metadata(path).and_then(|meta| meta.modified()).unwrap_or(SystemTime::now());
            let (time, date) = to_dos_time(modified);
            let method: u16 = if *is_dir { 0 } else { 8 };
            let mut header = Vec::with_capacity(30 + name.len());
            header.extend(0x0403_4b50u32.to_le_bytes());
            header.extend(20u16.to_le_bytes());
            header.extend(0x0800u16.to_le_bytes());
            header.extend(method.to_le_bytes());
            header.extend(time.to_le_bytes());
            header.extend(date.to_le_bytes());
            header.extend([0u8; 12]);
            header.extend((name.len() as u16).to_le_bytes());
            header.extend(0u16.to_le_bytes());
            header.extend(name.as_bytes());
            out.write_all(&header).map_err(|e| describe_error(&e))?;
            let (mut crc, mut packed, mut size) = (0u32, 0u64, 0u64);
            if !is_dir {
                let mut source = fs::File::open(path).map_err(|e| format!("{name}: {}", describe_error(&e)))?;
                let mut hasher = crc32fast::Hasher::new();
                let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
                let mut piece = vec![0u8; 1 << 20];
                loop {
                    let read = source.read(&mut piece).map_err(|e| format!("{name}: {}", describe_error(&e)))?;
                    if read == 0 {
                        break;
                    }
                    hasher.update(&piece[..read]);
                    size += read as u64;
                    encoder.write_all(&piece[..read]).map_err(|e| describe_error(&e))?;
                    let ready = std::mem::take(encoder.get_mut());
                    packed += ready.len() as u64;
                    out.write_all(&ready).map_err(|e| describe_error(&e))?;
                }
                let rest = encoder.finish().map_err(|e| describe_error(&e))?;
                packed += rest.len() as u64;
                out.write_all(&rest).map_err(|e| describe_error(&e))?;
                crc = hasher.finalize();
            }
            if size > u64::from(u32::MAX) || packed > u64::from(u32::MAX) || offset > u64::from(u32::MAX) {
                return Err(too_big());
            }
            // The sizes and checksum are only known now, so they go back into the header.
            out.flush().map_err(|e| describe_error(&e))?;
            let file = out.get_mut();
            let here = file.stream_position().map_err(|e| describe_error(&e))?;
            file.seek(SeekFrom::Start(offset + 14)).map_err(|e| describe_error(&e))?;
            let mut fill = Vec::with_capacity(12);
            fill.extend(crc.to_le_bytes());
            fill.extend((packed as u32).to_le_bytes());
            fill.extend((size as u32).to_le_bytes());
            file.write_all(&fill).map_err(|e| describe_error(&e))?;
            file.seek(SeekFrom::Start(here)).map_err(|e| describe_error(&e))?;
            central.extend(0x0201_4b50u32.to_le_bytes());
            central.extend(20u16.to_le_bytes());
            central.extend(20u16.to_le_bytes());
            central.extend(0x0800u16.to_le_bytes());
            central.extend(method.to_le_bytes());
            central.extend(time.to_le_bytes());
            central.extend(date.to_le_bytes());
            central.extend(fill);
            central.extend((name.len() as u16).to_le_bytes());
            central.extend([0u8; 8]);
            central.extend(if *is_dir { 0x10u32 } else { 0 }.to_le_bytes());
            central.extend((offset as u32).to_le_bytes());
            central.extend(name.as_bytes());
            offset = here;
        }
        if offset > u64::from(u32::MAX) {
            return Err(too_big());
        }
        out.write_all(&central).map_err(|e| describe_error(&e))?;
        let mut end = Vec::with_capacity(22);
        end.extend(0x0605_4b50u32.to_le_bytes());
        end.extend([0u8; 4]);
        end.extend((entries.len() as u16).to_le_bytes());
        end.extend((entries.len() as u16).to_le_bytes());
        end.extend((central.len() as u32).to_le_bytes());
        end.extend((offset as u32).to_le_bytes());
        end.extend(0u16.to_le_bytes());
        out.write_all(&end).map_err(|e| describe_error(&e))?;
        out.flush().map_err(|e| describe_error(&e))
    })();
    let placed = written.and_then(|()| crate::fsguard::place_new(&partial, &target).map_err(|e| describe_error(&e)));
    if placed.is_err() {
        let _ = fs::remove_file(&partial);
    }
    placed.map(|()| target)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sandbox(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("waypoint-archive-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn names(entries: &[Entry]) -> Vec<(String, bool)> {
        let mut names: Vec<(String, bool)> = entries.iter().map(|entry| (entry.name.clone(), entry.is_dir)).collect();
        names.sort();
        names
    }

    #[test]
    fn places_inside_archives_are_told_by_their_names() {
        let (archive, inner) = split(Path::new("/home/me/photos.zip/2024/beach.jpg")).unwrap();
        assert_eq!(archive, Path::new("/home/me/photos.zip"));
        assert_eq!(inner, "2024/beach.jpg");
        assert!(split(Path::new("/home/me/photos.zip")).is_none(), "the archive itself is a file");
        assert!(split(Path::new("/home/me/backup.TAR.GZ/x")).is_some());
        assert!(split(Path::new("/home/me/zip/notes.txt")).is_none());
    }

    #[test]
    fn unsafe_names_never_land_outside() {
        let folder = Path::new("out");
        assert_eq!(safe_target(folder, "a/b.txt"), Some(folder.join("a").join("b.txt")));
        assert_eq!(safe_target(folder, "./a.txt"), Some(folder.join("a.txt")));
        for bad in ["../evil.txt", "a/../../evil.txt", "/etc/passwd", "C:/Windows/evil.dll", "\\server\\x", "..\\evil.txt", ""] {
            assert_eq!(safe_target(folder, bad), None, "{bad}");
        }
    }

    #[test]
    fn a_zip_made_here_is_browsed_and_extracted_back_the_same() {
        let dir = sandbox("zip");
        fs::create_dir_all(dir.join("project/src/empty")).unwrap();
        fs::write(dir.join("project/readme.txt"), "hello zip").unwrap();
        let big: Vec<u8> = (0..300_000u32).map(|i| (i % 7) as u8).collect();
        fs::write(dir.join("project/src/data.bin"), &big).unwrap();
        let zip = create_zip(&[dir.join("project")], &dir, &AtomicBool::new(false)).unwrap();
        assert_eq!(zip, dir.join("project.zip"));

        assert_eq!(names(&list(&zip, "").unwrap()), [("project".into(), true)]);
        assert_eq!(names(&list(&zip, "project").unwrap()), [("readme.txt".into(), false), ("src".into(), true)]);
        assert_eq!(names(&list(&zip, "project/src").unwrap()), [("data.bin".into(), false), ("empty".into(), true)]);
        assert!(list(&zip, "nothing/here").is_err());

        let out = dir.join("out");
        fs::create_dir_all(&out).unwrap();
        let folder = extract(&zip, "project", &out, &AtomicBool::new(false), &mut |_| true).unwrap();
        assert_eq!(fs::read_to_string(folder.join("readme.txt")).unwrap(), "hello zip");
        assert_eq!(fs::read(folder.join("src/data.bin")).unwrap(), big);
        assert!(folder.join("src/empty").is_dir());
        let one = extract(&zip, "project/readme.txt", &out, &AtomicBool::new(false), &mut |_| true).unwrap();
        assert_eq!(one, out.join("readme.txt"));
        let copy = local_copy(&zip.join("project").join("readme.txt")).unwrap();
        assert_eq!(fs::read_to_string(copy).unwrap(), "hello zip");
        let _ = fs::remove_dir_all(&dir);
    }

    /// A TAR with a name that climbs out of the folder, as attackers make them.
    fn tar_with(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        for (name, data) in entries {
            let mut header = [0u8; 512];
            header[..name.len()].copy_from_slice(name.as_bytes());
            header[100..108].copy_from_slice(b"0000644\0");
            header[124..136].copy_from_slice(format!("{:011o}\0", data.len()).as_bytes());
            header[136..148].copy_from_slice(b"14000000000\0");
            header[156] = b'0';
            header[257..263].copy_from_slice(b"ustar\0");
            header[148..156].copy_from_slice(b"        ");
            let sum: u32 = header.iter().map(|&byte| u32::from(byte)).sum();
            header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
            out.extend(header);
            out.extend(*data);
            out.extend(vec![0u8; (512 - data.len() % 512) % 512]);
        }
        out.extend([0u8; 1024]);
        out
    }

    #[test]
    fn tar_and_gzipped_tar_are_read_and_dangerous_names_refused() {
        let dir = sandbox("tar");
        let plain = tar_with(&[("docs/a.txt", b"alpha"), ("docs/deep/b.txt", b"beta")]);
        fs::write(dir.join("docs.tar"), &plain).unwrap();
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(&plain).unwrap();
        fs::write(dir.join("docs.tar.gz"), gz.finish().unwrap()).unwrap();
        for archive in ["docs.tar", "docs.tar.gz"] {
            let archive = dir.join(archive);
            assert_eq!(names(&list(&archive, "docs").unwrap()), [("a.txt".into(), false), ("deep".into(), true)]);
            let out = dir.join(format!("out-{}", archive.file_name().unwrap().to_string_lossy()));
            fs::create_dir_all(&out).unwrap();
            let made = extract(&archive, "", &out, &AtomicBool::new(false), &mut |_| true).unwrap();
            assert_eq!(fs::read_to_string(made.join("docs/deep/b.txt")).unwrap(), "beta");
        }

        let evil = tar_with(&[("fine.txt", b"ok"), ("../../escaped.txt", b"gotcha")]);
        fs::write(dir.join("evil.tar"), evil).unwrap();
        let out = dir.join("out-evil");
        fs::create_dir_all(&out).unwrap();
        assert!(extract(&dir.join("evil.tar"), "", &out, &AtomicBool::new(false), &mut |_| true).unwrap_err().contains("outside"));
        assert!(!dir.join("escaped.txt").exists() && !out.parent().unwrap().join("escaped.txt").exists());
        assert_eq!(fs::read_dir(&out).unwrap().count(), 0, "nothing half extracted is left");
        let _ = fs::remove_dir_all(&dir);
    }

    /// GNU tar writes times before 1970 as negative binary numbers; they're left unknown rather
    /// than stopping the listing. A name held twice (an appended TAR) is written by the later
    /// entry, and a Stop inside a file is heard straight away.
    #[test]
    fn odd_tars_are_read_whole_and_stop_is_heard() {
        let dir = sandbox("odd-tar");
        let mut bytes = tar_with(&[("old.txt", b"from 1960"), ("same.txt", b"first"), ("same.txt", b"second")]);
        // The first header's time, as GNU tar writes -315619200 (1960) in base-256.
        bytes[136..148].copy_from_slice(&[0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xed, 0x30, 0x2a, 0x80]);
        let sum: u32 = bytes[..512].iter().enumerate().map(|(at, &byte)| if (148..156).contains(&at) { 32 } else { u32::from(byte) }).sum();
        bytes[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        let tar = dir.join("odd.tar");
        fs::write(&tar, &bytes).unwrap();
        let listed = list(&tar, "").unwrap();
        assert_eq!(listed.iter().find(|entry| entry.name == "old.txt").unwrap().modified, None);
        let out = dir.join("out");
        fs::create_dir_all(&out).unwrap();
        let made = extract(&tar, "", &out, &AtomicBool::new(false), &mut |_| true).unwrap();
        assert_eq!(fs::read_to_string(made.join("same.txt")).unwrap(), "second");
        assert_eq!(fs::read_dir(&made).unwrap().count(), 2);

        let big = tar_with(&[("big.bin", &vec![1u8; 3 << 20])]);
        fs::write(dir.join("big.tar"), big).unwrap();
        let mut pieces = 0;
        let stopped = extract(&dir.join("big.tar"), "", &out, &AtomicBool::new(false), &mut |_| {
            pieces += 1;
            false
        });
        assert_eq!(stopped.unwrap_err(), STOPPED);
        assert_eq!(pieces, 1, "stopped after the first piece");
        assert_eq!(fs::read_dir(&out).unwrap().count(), 1, "only the first extraction is left");
        let _ = fs::remove_dir_all(&dir);
    }

    /// A badly made archive's "C:" or ".." names are never shown as items, since joined to a
    /// path they'd point at the real disk.
    #[test]
    fn names_that_would_leave_the_archive_are_not_listed() {
        for bad in ["C:", "..", ".", "a\\b", ""] {
            assert!(!plain_name(bad), "{bad}");
        }
        assert!(plain_name("report (1).txt"));
    }

    #[test]
    fn bombs_crowds_and_full_disks_are_refused_before_writing() {
        assert!(check_plan(10, 1 << 20, 1 << 10, None).is_ok(), "small and expanding is fine");
        assert!(check_plan(MOST_ITEMS + 1, 1, 1, None).unwrap_err().contains("items"));
        assert!(check_plan(3, 4 << 30, 1 << 20, None).unwrap_err().contains("fill a disk"));
        assert!(check_plan(3, 100, 50, Some(10)).unwrap_err().contains("free"));
        if cfg!(windows) {
            for bad in ["CON", "nul.txt", "LPT1", "folder.", "name "] {
                assert_eq!(safe_target(Path::new("out"), bad), None, "{bad}");
            }
            assert!(safe_target(Path::new("out"), "console.txt").is_some());
        }
    }

    #[test]
    fn a_file_that_unpacks_bigger_than_it_says_is_stopped() {
        let mut checked = Checked { inner: Box::new(io::Cursor::new(vec![7u8; 100])), hasher: crc32fast::Hasher::new(), expected: 0, size: 10, seen: 0 };
        let mut out = Vec::new();
        assert!(io::copy(&mut checked, &mut out).is_err());
    }

    #[test]
    fn a_corrupted_zip_leaves_nothing_behind() {
        let dir = sandbox("corrupt");
        fs::create_dir_all(dir.join("folder")).unwrap();
        fs::write(dir.join("folder/data.txt"), "a long enough line of text to be compressed ".repeat(50)).unwrap();
        let zip = create_zip(&[dir.join("folder")], &dir, &AtomicBool::new(false)).unwrap();
        let mut bytes = fs::read(&zip).unwrap();
        // Damage the packed bytes of the file, just after its header (30 bytes and its name).
        let data = 37 + 30 + "folder/data.txt".len() + 3;
        bytes[data] ^= 0xFF;
        bytes[data + 1] ^= 0xFF;
        fs::write(&zip, &bytes).unwrap();
        let out = dir.join("out");
        fs::create_dir_all(&out).unwrap();
        assert!(extract(&zip, "", &out, &AtomicBool::new(false), &mut |_| true).is_err());
        assert_eq!(fs::read_dir(&out).unwrap().count(), 0, "nothing half extracted is left");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_damaged_zip_is_refused_not_misread() {
        let dir = sandbox("damaged");
        fs::write(dir.join("broken.zip"), b"PK\x03\x04 not really a zip").unwrap();
        assert!(list(&dir.join("broken.zip"), "").is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
