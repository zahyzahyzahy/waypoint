//! The index itself: every name kept side by side in memory so millions can be looked through at
//! once, and the file it's saved in.
//!
//! Each item has a number. A folder always has a smaller number than anything inside it, which lets
//! a search work out "somewhere inside" in one pass from the start. Removed items leave a gap that
//! is closed up when the index is saved.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::fsops::fold_char;

/// The parent of something at the top: a folder or drive chosen for indexing.
pub const NONE: u32 = u32::MAX;

pub const DIR: u8 = 1;
pub const REMOVED: u8 = 2;
pub const ROOT: u8 = 4;
pub const HIDDEN: u8 = 8;
pub const LINK: u8 = 16;
pub const SYSTEM: u8 = 32;

/// When something was last changed isn't known.
pub const NO_TIME: i64 = i64::MIN;

/// A folder or drive chosen for indexing.
#[derive(Clone, Debug, PartialEq)]
pub struct Root {
    pub path: PathBuf,
    pub item: u32,
    /// The drive is there. Items on one that isn't stay in the index.
    pub online: bool,
}

/// What's known about one file or folder, read from the disk.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub name: String,
    pub size: u64,
    pub modified: i64,
    pub flags: u8,
}

#[derive(Default)]
pub struct Index {
    pub roots: Vec<Root>,
    pub(super) parent: Vec<u32>,
    pub(super) start: Vec<u32>,
    pub(super) len: Vec<u16>,
    /// Every name one after another, each followed by a zero, which no name can hold.
    pub(super) names: String,
    /// The same with case folded. Folding never changes a character's length, so both share places.
    pub(super) folded: String,
    pub(super) size: Vec<u64>,
    pub(super) modified: Vec<i64>,
    pub(super) flags: Vec<u8>,
    pub(super) children: HashMap<u32, Vec<u32>>,
    /// The text of small text files, case folded, when contents are indexed.
    pub(super) contents: HashMap<u32, Box<str>>,
    pub(super) content_bytes: usize,
    removed: usize,
    /// Goes up with every change, so whoever changed things can tell whether anything did.
    generation: u64,
    /// Says which settings built this index, so different exclusions mean building it again.
    pub settings_key: String,
}

/// Windows and Mac disks usually ignore case, so paths and names are compared that way there.
pub const IGNORES_CASE: bool = cfg!(any(windows, target_os = "macos"));

/// What's left of `path` below `root`, if it's inside it (or is it). Case is ignored where the
/// disks usually ignore it.
pub fn below<'a>(path: &'a Path, root: &Path) -> Option<&'a Path> {
    if !IGNORES_CASE {
        return path.strip_prefix(root).ok();
    }
    let mut rest = path.components();
    for part in root.components() {
        let other = rest.next()?;
        if other != part && fold(&other.as_os_str().to_string_lossy()) != fold(&part.as_os_str().to_string_lossy()) {
            return None;
        }
    }
    Some(rest.as_path())
}

/// Whether `path` is `root` or somewhere inside it.
pub fn is_within(path: &Path, root: &Path) -> bool {
    below(path, root).is_some()
}

/// Whether two paths name the same place.
pub fn same_place(a: &Path, b: &Path) -> bool {
    below(a, b).is_some_and(|rest| rest.as_os_str().is_empty())
}

/// A name that's safe to put on the end of a folder's path: one part, never `..` or a whole path.
pub fn fits_as_name(name: &str) -> bool {
    let separators: &[char] = if cfg!(windows) { &['/', '\\', ':', '\0'] } else { &['/', '\0'] };
    !name.is_empty() && name != "." && name != ".." && !name.contains(separators)
}

/// The names directly inside one folder, for looking up many at once rather than one by one.
pub struct ChildNames {
    exact: HashMap<String, u32>,
    folded: HashMap<String, u32>,
}

impl ChildNames {
    /// The item with this name, accepting other case where disks usually ignore it.
    pub fn get(&self, index: &Index, name: &str) -> Option<u32> {
        let live = |id: &&u32| index.is_live(**id);
        if let Some(&id) = self.exact.get(name).filter(live) {
            return Some(id);
        }
        if IGNORES_CASE {
            return self.folded.get(&fold(name)).filter(live).copied();
        }
        None
    }

    pub fn insert(&mut self, index: &Index, id: u32) {
        self.exact.insert(index.name(id).to_owned(), id);
        if IGNORES_CASE {
            self.folded.insert(index.folded_name(id).to_owned(), id);
        }
    }
}

/// Folds case the way the rest of Waypoint does when matching.
pub fn fold(text: &str) -> String {
    let folded: String = text.chars().map(fold_char).collect();
    // Folding keeps every character's length, but a name must never be misplaced if that changed.
    if folded.len() == text.len() {
        folded
    } else {
        text.to_ascii_lowercase()
    }
}

/// Milliseconds since 1970, which is how times are kept.
pub fn stamp_of(time: Option<std::time::SystemTime>) -> i64 {
    let Some(time) = time else { return NO_TIME };
    match time.duration_since(std::time::UNIX_EPOCH) {
        Ok(after) => after.as_millis() as i64,
        Err(before) => -(before.duration().as_millis() as i64),
    }
}

pub fn time_of(seconds: i64) -> Option<std::time::SystemTime> {
    use std::time::{Duration, UNIX_EPOCH};
    match seconds {
        NO_TIME => None,
        s if s >= 0 => UNIX_EPOCH.checked_add(Duration::from_millis(s as u64)),
        s => UNIX_EPOCH.checked_sub(Duration::from_millis(s.unsigned_abs())),
    }
}

impl Index {
    /// Every place a number can go, including removed items.
    pub fn slots(&self) -> usize {
        self.parent.len()
    }

    /// Files and folders indexed, not counting the chosen folders themselves.
    pub fn live(&self) -> usize {
        self.slots().saturating_sub(self.removed).saturating_sub(self.roots.len())
    }

    pub fn removed(&self) -> usize {
        self.removed
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn is_live(&self, id: u32) -> bool {
        self.flags.get(id as usize).is_some_and(|flags| flags & REMOVED == 0)
    }

    pub fn flags(&self, id: u32) -> u8 {
        self.flags[id as usize]
    }

    pub fn name(&self, id: u32) -> &str {
        let at = self.start[id as usize] as usize;
        &self.names[at..at + self.len[id as usize] as usize]
    }

    pub fn folded_name(&self, id: u32) -> &str {
        let at = self.start[id as usize] as usize;
        &self.folded[at..at + self.len[id as usize] as usize]
    }

    pub fn size_of(&self, id: u32) -> u64 {
        self.size[id as usize]
    }

    pub fn modified_of(&self, id: u32) -> i64 {
        self.modified[id as usize]
    }

    pub fn content_of(&self, id: u32) -> Option<&str> {
        self.contents.get(&id).map(|text| &**text)
    }

    /// Adds an item inside a folder already in the index, and gives back its number.
    pub fn add(&mut self, parent: u32, item: &Item) -> Option<u32> {
        let id = self.slots() as u32;
        if parent != NONE && (parent >= id || !self.is_live(parent)) {
            return None;
        }
        // A name can't hold a zero, and none is anywhere near this long; both are kept out anyway.
        if item.name.is_empty() || item.name.len() > u16::MAX as usize || item.name.contains('\0') {
            return None;
        }
        self.start.push(self.names.len() as u32);
        self.len.push(item.name.len() as u16);
        self.names.push_str(&item.name);
        self.names.push('\0');
        self.folded.push_str(&fold(&item.name));
        self.folded.push('\0');
        self.parent.push(parent);
        self.size.push(item.size);
        self.modified.push(item.modified);
        self.flags.push(item.flags & !REMOVED);
        if parent != NONE {
            self.children.entry(parent).or_default().push(id);
        }
        self.generation += 1;
        Some(id)
    }

    /// Adds a folder or drive to index, which shows its whole path as its name. None if the path
    /// can't be a name, which settings that were checked never give.
    pub fn add_root(&mut self, path: &Path, modified: i64, online: bool) -> Option<u32> {
        let item = Item { name: path.to_string_lossy().into_owned(), size: 0, modified, flags: DIR | ROOT };
        let id = self.add(NONE, &item)?;
        self.roots.push(Root { path: path.to_path_buf(), item: id, online });
        Some(id)
    }

    pub fn update(&mut self, id: u32, item: &Item, keep_time: bool) {
        let at = id as usize;
        let flags = (self.flags[at] & ROOT) | (item.flags & !(REMOVED | ROOT));
        let modified = if keep_time { self.modified[at] } else { item.modified };
        if (self.size[at], self.modified[at], self.flags[at]) != (item.size, modified, flags) {
            (self.size[at], self.modified[at], self.flags[at]) = (item.size, modified, flags);
            self.generation += 1;
        }
    }

    pub fn set_modified(&mut self, id: u32, modified: i64) {
        if self.modified[id as usize] != modified {
            self.modified[id as usize] = modified;
            self.generation += 1;
        }
    }

    /// Marks a chosen folder as there or not.
    pub fn set_online(&mut self, at: usize, online: bool) {
        if let Some(root) = self.roots.get_mut(at).filter(|root| root.online != online) {
            root.online = online;
            self.generation += 1;
        }
    }

    pub fn set_content(&mut self, id: u32, text: Option<Box<str>>) {
        if self.contents.get(&id) == text.as_ref() {
            return;
        }
        if let Some(old) = self.contents.remove(&id) {
            self.content_bytes -= old.len();
        }
        if let Some(text) = text {
            self.content_bytes += text.len();
            self.contents.insert(id, text);
        }
        self.generation += 1;
    }

    pub fn children_of(&self, id: u32) -> &[u32] {
        self.children.get(&id).map_or(&[], Vec::as_slice)
    }

    /// The item with this name directly inside a folder. Windows and Mac disks usually ignore case,
    /// so there a name in other case is accepted when there's no exact one. This goes through the
    /// folder one by one; `child_names` is for looking up many names.
    pub fn child_named(&self, parent: u32, name: &str) -> Option<u32> {
        let children = self.children_of(parent);
        if let Some(&exact) = children.iter().find(|&&child| self.is_live(child) && self.name(child) == name) {
            return Some(exact);
        }
        if IGNORES_CASE {
            let folded = fold(name);
            return children.iter().copied().find(|&child| self.is_live(child) && self.folded_name(child) == folded);
        }
        None
    }

    /// Everything directly inside a folder by name, for looking up many names at once.
    pub fn child_names(&self, parent: u32) -> ChildNames {
        let children = self.children_of(parent);
        let mut names = ChildNames { exact: HashMap::with_capacity(children.len()), folded: HashMap::new() };
        if IGNORES_CASE {
            names.folded.reserve(children.len());
        }
        // From the end, so of names that differ only in case the first is kept, as `child_named` finds.
        for &child in children.iter().rev().filter(|&&child| self.is_live(child)) {
            names.insert(self, child);
        }
        names
    }

    /// The chosen folder a path is in, if any: the deepest one, should they overlap.
    pub fn root_for(&self, path: &Path) -> Option<usize> {
        self.roots.iter().enumerate().filter(|(_, root)| is_within(path, &root.path)).max_by_key(|(_, root)| root.path.components().count()).map(|(at, _)| at)
    }

    /// Finds a path's item, if it's indexed.
    pub fn find(&self, path: &Path) -> Option<u32> {
        let root = &self.roots[self.root_for(path)?];
        let rest = below(path, &root.path)?;
        let mut at = root.item;
        for part in rest.components() {
            at = self.child_named(at, &part.as_os_str().to_string_lossy())?;
        }
        self.is_live(at).then_some(at)
    }

    /// The full path of an item.
    pub fn path(&self, id: u32) -> PathBuf {
        let mut parts = Vec::new();
        let mut at = id;
        while self.flags[at as usize] & ROOT == 0 {
            parts.push(self.name(at));
            at = self.parent[at as usize];
            if at == NONE {
                break;
            }
        }
        let mut path = if at == NONE { PathBuf::new() } else { PathBuf::from(self.name(at)) };
        for part in parts.iter().rev() {
            path.push(part);
        }
        path
    }

    /// The chosen folder an item is in.
    pub fn root_item_of(&self, id: u32) -> u32 {
        let mut at = id;
        while self.flags[at as usize] & ROOT == 0 && self.parent[at as usize] != NONE {
            at = self.parent[at as usize];
        }
        at
    }

    /// Removes an item and everything inside it.
    pub fn remove_tree(&mut self, id: u32) {
        if let Some(parent) = self.remove_tree_later(id) {
            self.tidy_children([parent]);
        }
    }

    /// Removes an item and everything inside it, but leaves it listed in its folder until
    /// `tidy_children` is given the folder this gives back: removing thousands from one folder one
    /// at a time would otherwise go through the folder's whole list each time. Lookups by name
    /// already pass over removed items.
    pub fn remove_tree_later(&mut self, id: u32) -> Option<u32> {
        if !self.is_live(id) {
            return None;
        }
        let parent = self.parent[id as usize];
        let mut stack = vec![id];
        while let Some(at) = stack.pop() {
            if self.flags[at as usize] & REMOVED != 0 {
                continue;
            }
            self.flags[at as usize] |= REMOVED;
            self.removed += 1;
            self.set_content(at, None);
            if let Some(inside) = self.children.remove(&at) {
                stack.extend(inside);
            }
        }
        if self.flags[id as usize] & ROOT != 0 {
            // A chosen folder that's gone from the settings no longer counts as one.
            self.roots.retain(|root| root.item != id);
        }
        self.generation += 1;
        Some(parent)
    }

    /// Takes removed items out of these folders' lists, once for each folder.
    pub fn tidy_children(&mut self, parents: impl IntoIterator<Item = u32>) {
        let flags = &self.flags;
        for parent in parents.into_iter().collect::<HashSet<u32>>() {
            if let Some(children) = self.children.get_mut(&parent) {
                children.retain(|&child| flags[child as usize] & REMOVED == 0);
            }
        }
    }

    /// The same index with the gaps left by removed items closed up.
    pub fn compacted(&self) -> Index {
        let mut out = Index { settings_key: self.settings_key.clone(), ..Index::default() };
        let mut new_id = vec![NONE; self.slots()];
        for old in 0..self.slots() as u32 {
            if !self.is_live(old) {
                continue;
            }
            let parent = self.parent[old as usize];
            let parent = if parent == NONE { NONE } else { new_id[parent as usize] };
            if parent == NONE && self.flags[old as usize] & ROOT == 0 {
                continue;
            }
            let item = Item { name: self.name(old).to_owned(), size: self.size[old as usize], modified: self.modified[old as usize], flags: self.flags[old as usize] };
            if let Some(id) = out.add(parent, &item) {
                new_id[old as usize] = id;
                if let Some(text) = self.contents.get(&old) {
                    out.set_content(id, Some(text.clone()));
                }
            }
        }
        for root in &self.roots {
            let item = new_id[root.item as usize];
            if item != NONE {
                out.roots.push(Root { path: root.path.clone(), item, online: root.online });
            }
        }
        out
    }
}

// ------------------------------------------------------------------------------------------------
// Saving and reading back

const MAGIC: &[u8; 8] = b"WPINDEX\0";
pub const VERSION: u32 = 1;
/// No saved index is anywhere near this big; a header claiming more is damaged.
const LARGEST_BODY: u64 = 8 << 30;

fn put_varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push((value as u8) | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

fn put_text(out: &mut Vec<u8>, text: &str) {
    put_varint(out, text.len() as u64);
    out.extend_from_slice(text.as_bytes());
}

/// Reads the saved form back, refusing anything that doesn't add up rather than trusting it.
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn byte(&mut self) -> Result<u8, String> {
        let byte = *self.bytes.get(self.at).ok_or("it ends too soon")?;
        self.at += 1;
        Ok(byte)
    }

    fn varint(&mut self) -> Result<u64, String> {
        let mut value = 0u64;
        for shift in (0..64).step_by(7) {
            let byte = self.byte()?;
            value |= u64::from(byte & 0x7F) << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err("a number in it is too long".into())
    }

    fn text(&mut self) -> Result<&'a str, String> {
        let len = self.varint()? as usize;
        let end = self.at.checked_add(len).filter(|end| *end <= self.bytes.len()).ok_or("a name runs past the end")?;
        let text = std::str::from_utf8(&self.bytes[self.at..end]).map_err(|_| "a name isn't readable text")?;
        self.at = end;
        Ok(text)
    }
}

fn zigzag(value: i64) -> u64 {
    ((value << 1) ^ (value >> 63)) as u64
}

fn unzigzag(value: u64) -> i64 {
    ((value >> 1) as i64) ^ -((value & 1) as i64)
}

impl Index {
    /// The saved form, before it's compressed. Removed items are left out.
    pub fn encode(&self) -> Vec<u8> {
        let tidy = if self.removed > 0 { Some(self.compacted()) } else { None };
        let index = tidy.as_ref().unwrap_or(self);
        let mut out = Vec::with_capacity(index.names.len() + index.slots() * 8);
        put_text(&mut out, &index.settings_key);
        put_varint(&mut out, index.roots.len() as u64);
        for root in &index.roots {
            put_text(&mut out, &root.path.to_string_lossy());
            put_varint(&mut out, u64::from(root.item));
            out.push(u8::from(root.online));
        }
        put_varint(&mut out, index.slots() as u64);
        for id in 0..index.slots() as u32 {
            let parent = index.parent[id as usize];
            // Parents always come first, so how far back the parent is stays small.
            put_varint(&mut out, if parent == NONE { 0 } else { u64::from(id - parent) });
            put_text(&mut out, index.name(id));
            put_varint(&mut out, index.size[id as usize]);
            put_varint(&mut out, zigzag(index.modified[id as usize]));
            out.push(index.flags[id as usize]);
        }
        let mut texts: Vec<(&u32, &Box<str>)> = index.contents.iter().collect();
        texts.sort_unstable_by_key(|(id, _)| **id);
        put_varint(&mut out, texts.len() as u64);
        for (id, text) in texts {
            put_varint(&mut out, u64::from(*id));
            put_text(&mut out, text);
        }
        out
    }

    pub fn decode(body: &[u8]) -> Result<Index, String> {
        let mut read = Reader { bytes: body, at: 0 };
        let mut index = Index { settings_key: read.text()?.to_owned(), ..Index::default() };
        let root_count = read.varint()?;
        if root_count > 10_000 {
            return Err("it claims too many chosen folders".into());
        }
        let mut roots: Vec<Root> = Vec::new();
        for _ in 0..root_count {
            let path = PathBuf::from(read.text()?);
            let item = u32::try_from(read.varint()?).map_err(|_| "a root number is too big")?;
            let online = read.byte()? != 0;
            if !path.has_root() || roots.iter().any(|root| root.item == item || root.path == path) {
                return Err("a chosen folder is listed twice or isn't a whole path".into());
            }
            roots.push(Root { path, item, online });
        }
        let count = read.varint()?;
        if count > u64::from(u32::MAX - 1) || count as usize > body.len() {
            return Err("it claims more items than it holds".into());
        }
        for id in 0..count as u32 {
            let back = read.varint()?;
            let parent = if back == 0 { NONE } else { id.checked_sub(u32::try_from(back).map_err(|_| "a parent is out of range")?).ok_or("a parent is out of range")? };
            let name = read.text()?;
            let size = read.varint()?;
            let modified = unzigzag(read.varint()?);
            let flags = read.byte()?;
            if parent != NONE && index.flags[parent as usize] & DIR == 0 {
                return Err("something is inside a file".into());
            }
            if (parent == NONE) != (flags & ROOT != 0) {
                return Err("a top folder is out of place".into());
            }
            // Each name goes on the end of its folder's path, so it must be one name and no more.
            if parent != NONE && !fits_as_name(name) {
                return Err("a name in it isn't a proper name".into());
            }
            let item = Item { name: name.to_owned(), size, modified, flags };
            if index.add(parent, &item) != Some(id) {
                return Err("an item couldn't be placed".into());
            }
        }
        let texts = read.varint()?;
        for _ in 0..texts {
            let id = u32::try_from(read.varint()?).map_err(|_| "a text belongs to nothing")?;
            let text = read.text()?;
            if !index.is_live(id) {
                return Err("a text belongs to nothing".into());
            }
            index.set_content(id, Some(text.into()));
        }
        if read.at != body.len() {
            return Err("there's more after the end".into());
        }
        for root in &roots {
            if !index.is_live(root.item) || index.flags[root.item as usize] & ROOT == 0 || *index.name(root.item) != *root.path.to_string_lossy() {
                return Err("a chosen folder is missing".into());
            }
        }
        // Every top folder must be a chosen one, or what's in it would show under a made-up path.
        if index.flags.iter().filter(|&&flags| flags & ROOT != 0).count() != roots.len() {
            return Err("a top folder isn't a chosen one".into());
        }
        index.roots = roots;
        Ok(index)
    }

    pub fn load(file: &Path) -> Result<Index, String> {
        let bytes = fs::read(file).map_err(|error| crate::fsops::describe_error(&error))?;
        let body = unpack(&bytes)?;
        Index::decode(&body)
    }
}

/// Saves to a new file beside the old one, then swaps it in, so a cut-off save never leaves a
/// broken index behind. The old one stays until the new one is complete.
pub fn write_file(file: &Path, body: &[u8]) -> io::Result<()> {
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut packed = Vec::with_capacity(body.len() / 3 + 64);
    packed.extend_from_slice(MAGIC);
    packed.extend_from_slice(&VERSION.to_le_bytes());
    packed.extend_from_slice(&crc32fast::hash(body).to_le_bytes());
    packed.extend_from_slice(&(body.len() as u64).to_le_bytes());
    let mut encoder = flate2::write::DeflateEncoder::new(packed, flate2::Compression::fast());
    encoder.write_all(body)?;
    let packed = encoder.finish()?;

    let temporary = temporary_for(file);
    let written = (|| {
        let mut out = fs::File::create(&temporary)?;
        out.write_all(&packed)?;
        out.sync_all()
    })();
    if let Err(error) = written {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    // This is Waypoint's own file, so replacing it is the point; the swap itself is all or nothing.
    fs::rename(&temporary, file).inspect_err(|_| {
        let _ = fs::remove_file(&temporary);
    })
}

/// Saves never share a temporary file, even when an index that was turned off is still finishing
/// its last save as a new one starts.
static SAVES: AtomicU64 = AtomicU64::new(0);

fn temporary_for(file: &Path) -> PathBuf {
    file.with_extension(format!("new-{}-{}", std::process::id(), SAVES.fetch_add(1, Ordering::Relaxed)))
}

/// A temporary file older than this is from a save that never finished.
const LEFTOVER_AGE: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// Whether a file name is one of `temporary_for`'s from another run of Waypoint.
fn is_leftover(name: &str, file: &Path) -> bool {
    let Some(stem) = file.file_stem().and_then(|stem| stem.to_str()) else { return false };
    let Some(rest) = name.strip_prefix(stem).and_then(|rest| rest.strip_prefix(".new-")) else { return false };
    let numbers: Vec<&str> = rest.split('-').collect();
    let all_numbers = numbers.len() <= 2 && numbers.iter().all(|number| !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()));
    all_numbers && numbers[0].parse::<u32>().is_ok_and(|pid| pid != std::process::id())
}

/// Removes temporary files left behind when Waypoint stopped partway through a save. Only its own
/// kind, from another run, and only once they've sat untouched a while, in case another copy of
/// Waypoint is saving right now.
pub fn clear_leftovers(file: &Path) {
    clear_leftovers_older_than(file, LEFTOVER_AGE);
}

pub(super) fn clear_leftovers_older_than(file: &Path, age: std::time::Duration) {
    let Some(dir) = file.parent() else { return };
    let Ok(read) = fs::read_dir(dir) else { return };
    for entry in read.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str().filter(|name| is_leftover(name, file)) else { continue };
        let Ok(meta) = entry.metadata() else { continue };
        let old = meta.modified().ok().and_then(|when| when.elapsed().ok()).is_some_and(|since| since >= age);
        if meta.is_file() && old {
            let _ = fs::remove_file(dir.join(name));
        }
    }
}

/// Deflate never makes anything smaller than about a thousandth of its size.
const MOST_SHRINKING: u64 = 1032;

fn unpack(bytes: &[u8]) -> Result<Vec<u8>, String> {
    if bytes.len() < 24 || &bytes[..8] != MAGIC {
        return Err("it isn't a Waypoint index".into());
    }
    let number = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().expect("four bytes"));
    let version = number(8);
    if version != VERSION {
        return Err(format!("it was made by a different version ({version})"));
    }
    let crc = number(12);
    let len = u64::from_le_bytes(bytes[16..24].try_into().expect("eight bytes"));
    let packed = &bytes[24..];
    if len > LARGEST_BODY || len > (packed.len() as u64).saturating_mul(MOST_SHRINKING).saturating_add(64) {
        return Err("its size is unbelievable".into());
    }
    // Room is made as the text arrives, never all at once on the header's say-so, and running out
    // of memory is a reason to build the index again rather than to stop Waypoint.
    let too_big = |_| "it's too big to read".to_owned();
    let mut body: Vec<u8> = Vec::new();
    body.try_reserve(len.min(packed.len() as u64 * 4) as usize).map_err(too_big)?;
    let mut decoder = flate2::read::DeflateDecoder::new(packed).take(len + 1);
    let mut chunk = vec![0u8; 256 * 1024];
    loop {
        let got = match decoder.read(&mut chunk) {
            Ok(0) => break,
            Ok(got) => got,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Err("it's damaged".into()),
        };
        body.try_reserve(got).map_err(too_big)?;
        body.extend_from_slice(&chunk[..got]);
    }
    if body.len() as u64 != len || crc32fast::hash(&body) != crc {
        return Err("it's damaged".into());
    }
    Ok(body)
}
