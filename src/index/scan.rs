//! Reading the disk into the index: whole folders the first time, then only what changed.
//!
//! The disk is read with no lock held; the index is locked only to put in what was read, a batch
//! at a time, so searching carries on while indexing runs. Links are never followed.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::{Instant, SystemTime};

use super::store::{below, fold, is_within, same_place, stamp_of, ChildNames, Index, Item, DIR, HIDDEN, LINK, NO_TIME, ROOT, SYSTEM};
use crate::fsguard::{Seen, MOST_DEPTH};
use crate::fsops;

/// Files with these endings are plain text worth looking inside.
const TEXT_ENDINGS: &[&str] = &[
    "txt", "md", "markdown", "csv", "tsv", "json", "xml", "yaml", "yml", "toml", "ini", "cfg", "conf", "log", "rs", "c", "h", "cpp", "hpp", "cs", "js",
    "ts", "jsx", "tsx", "py", "go", "java", "rb", "php", "swift", "kt", "sh", "ps1", "bat", "html", "htm", "css", "scss", "sql", "lua", "r", "tex", "rst",
    "org", "srt", "vtt",
];
/// Bigger documents are left out of content search. Only their text parts are unpacked, so a big
/// one is mostly pictures and costs little more to read than a small one.
pub const LARGEST_DOCUMENT: u64 = 64 << 20;
/// Bigger text files are left out of content search.
pub const LARGEST_TEXT_FILE: u64 = 256 * 1024;
/// How much of each text file is kept.
const TEXT_KEPT: usize = 64 * 1024;
/// All text kept, at most, so content search can't take over the memory.
pub const MOST_TEXT: usize = 256 << 20;
/// Roughly how many items are read before they're put in the index together.
const BATCH: usize = 3000;
/// A folder holding more than this has many changes in it looked up by name together.
const MANY_CHILDREN: usize = 64;
/// The longest path taken as a chosen folder.
const LONGEST_ROOT: usize = 32_767;

/// Whether a path from the settings can be a chosen folder: a whole path with nothing odd in it.
/// A hand-edited settings file could hold anything, and an empty path would hold every other.
fn usable_root(root: &Path) -> bool {
    let len = root.as_os_str().len();
    len > 0 && len <= LONGEST_ROOT && root.is_absolute() && !root.to_string_lossy().contains('\0')
}

/// What to index and what to leave out.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Config {
    pub roots: Vec<PathBuf>,
    /// Folder names (any folder called this) or full paths, case folded.
    pub exclude_folders: Vec<String>,
    /// Endings without the dot, case folded.
    pub exclude_extensions: Vec<String>,
    pub contents: bool,
    /// Where the index itself is kept, which is never indexed.
    pub own_folder: Option<PathBuf>,
}

impl Config {
    pub fn new(roots: &[PathBuf], folders: &[String], extensions: &[String], contents: bool, own_folder: Option<PathBuf>) -> Config {
        let clean = |list: &[String], trim: &[char]| {
            let mut out: Vec<String> = list.iter().map(|text| fold(text.trim().trim_start_matches(trim))).filter(|text| !text.is_empty()).collect();
            out.sort();
            out.dedup();
            out
        };
        // A folder inside another chosen one is indexed with it already.
        let mut kept: Vec<PathBuf> = Vec::new();
        for root in roots.iter().filter(|root| usable_root(root)) {
            if !kept.iter().any(|other| is_within(root, other)) {
                kept.retain(|other| !is_within(other, root));
                kept.push(root.clone());
            }
        }
        Config { roots: kept, exclude_folders: clean(folders, &[]), exclude_extensions: clean(extensions, &['.', '*']), contents, own_folder }
    }

    /// Changes to these mean the index has to be built again.
    pub fn settings_key(&self) -> String {
        format!("folders={};extensions={};contents={}", self.exclude_folders.join("|"), self.exclude_extensions.join("|"), self.contents)
    }

    pub fn skips_folder(&self, path: &Path, folded_name: &str) -> bool {
        if self.own_folder.as_deref().is_some_and(|own| is_within(path, own)) || fsops::left_out_of_search(path) {
            return true;
        }
        self.exclude_folders.iter().any(|rule| {
            if rule.contains(['/', '\\']) {
                // A whole path leaves out that folder. Part of one, such as .local/share/Trash,
                // leaves out any folder whose path ends that way.
                let folded = fold(&path.to_string_lossy());
                let (path, rule) = (Path::new(&folded), Path::new(rule));
                if rule.has_root() {
                    path.starts_with(rule)
                } else {
                    path.ends_with(rule)
                }
            } else {
                rule == folded_name
            }
        })
    }

    pub fn skips_file(&self, folded_name: &str) -> bool {
        fsops::extension_of(folded_name).is_some_and(|ext| self.exclude_extensions.iter().any(|skip| skip == ext))
    }

    /// For a change the folder watcher saw: whether it's somewhere left out.
    pub fn skips_path(&self, path: &Path) -> bool {
        let Some(root) = self.roots.iter().filter(|root| is_within(path, root)).max_by_key(|root| root.components().count()) else { return true };
        let Some(rest) = below(path, root) else { return true };
        let mut at = root.clone();
        let parts: Vec<_> = rest.components().collect();
        for (index, part) in parts.iter().enumerate() {
            at.push(part);
            let name = fold(&part.as_os_str().to_string_lossy());
            // The last part may be a file; folders above it are checked as folders.
            if index + 1 < parts.len() && self.skips_folder(&at, &name) {
                return true;
            }
        }
        false
    }

    fn wants_text(&self, folded_name: &str, size: u64) -> bool {
        let Some(ext) = fsops::extension_of(folded_name).filter(|_| self.contents) else { return false };
        (size <= LARGEST_TEXT_FILE && TEXT_ENDINGS.contains(&ext)) || (size <= LARGEST_DOCUMENT && crate::doctext::DOCUMENT_ENDINGS.contains(&ext))
    }
}

/// The start of a file's text, case folded, or None if it doesn't look like text. For an office
/// document, its words. Only a plain
/// file is opened: a link could lead anywhere, a pipe would never answer, and a file kept online
/// would be downloaded just to be read.
pub fn read_text(path: &Path) -> Option<Box<str>> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() || kept_elsewhere(&meta) {
        return None;
    }
    if let Some(text) = crate::doctext::document_text(path, TEXT_KEPT) {
        return Some(fold(&text).into_boxed_str());
    }
    if path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| crate::doctext::DOCUMENT_ENDINGS.contains(&ext.to_ascii_lowercase().as_str())) {
        // A document that can't be read isn't looked at as text: it's a ZIP.
        return None;
    }
let mut bytes = Vec::with_capacity(4096);
    fs::File::open(path).ok()?.take(TEXT_KEPT as u64).read_to_end(&mut bytes).ok()?;
    if bytes.iter().take(8192).any(|&byte| byte == 0) {
        return None;
    }
    Some(fold(&String::from_utf8_lossy(&bytes)).into_boxed_str())
}

/// A file whose data isn't on this computer, such as one OneDrive or iCloud keeps online only.
pub fn kept_elsewhere(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const OFFLINE: u32 = 0x1000;
        const RECALL_ON_OPEN: u32 = 0x4_0000;
        const RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
        meta.file_attributes() & (OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS) != 0
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt;
        const SF_DATALESS: u32 = 0x4000_0000;
        meta.st_flags() & SF_DATALESS != 0
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = meta;
        false
    }
}

pub fn item_from(name: String, meta: &fs::Metadata) -> Item {
    let link = meta.file_type().is_symlink();
    let is_dir = meta.is_dir() && !link;
    let mut flags = if is_dir { DIR } else { 0 };
    if link {
        flags |= LINK;
    }
    if fsops::is_hidden(&name, meta) {
        flags |= HIDDEN;
    }
    if fsops::is_system(meta) {
        flags |= SYSTEM;
    }
    Item { size: if is_dir { 0 } else { meta.len() }, modified: stamp_of(meta.modified().ok()), flags, name }
}

/// One thing in a folder that's been read.
struct Found {
    item: Item,
    /// A folder to go into: not a link, not left out and not seen before.
    walk: bool,
}

/// Something still to do.
enum Work {
    /// A folder new to the index, with the time it had when it was found: everything in it is
    /// added, and then it's given that time.
    Scan(u32, PathBuf, usize, i64),
    /// A folder already in the index: read again only if it changed since.
    Check(u32, PathBuf, usize),
    /// A text file whose words are wanted.
    Text(u32, PathBuf),
}

enum Outcome {
    Scan(u32, PathBuf, usize, i64, Option<Vec<Found>>),
    Gone(u32),
    Same(u32, PathBuf, usize),
    Changed(u32, PathBuf, usize, i64, Option<Vec<Found>>),
    Text(u32, Option<Box<str>>),
}

pub struct Indexer {
    pub data: Arc<RwLock<Index>>,
    pub config: Config,
    queue: VecDeque<Work>,
    seen: Seen,
    /// Chosen folders reached through a link, so changes the watcher reports under their real
    /// path are found (a Mac's /tmp and /var, say).
    aliases: crate::fsguard::LinkAliases,
    pub dirty: bool,
    pub changed_at: Option<(Instant, SystemTime)>,
    /// A look at everything is under way, until there's nothing left to do.
    full_check: bool,
    /// Another was asked for meanwhile, so one more starts when this one's done.
    check_again: bool,
    /// The look under way reads every folder, not only those whose time changed: at start and when
    /// a drive comes back, when anything may have changed unseen.
    thorough: bool,
}

impl Indexer {
    pub fn new(data: Arc<RwLock<Index>>, config: Config) -> Indexer {
        Indexer { data, config, queue: VecDeque::new(), seen: Seen::default(), aliases: Default::default(), dirty: false, changed_at: None, full_check: false, check_again: false, thorough: false }
    }

    fn read(&self) -> RwLockReadGuard<'_, Index> {
        self.data.read().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn write(&self) -> RwLockWriteGuard<'_, Index> {
        self.data.write().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn changed(&mut self) {
        self.dirty = true;
        self.changed_at = Some((Instant::now(), SystemTime::now()));
    }

    pub fn busy(&self) -> bool {
        !self.queue.is_empty()
    }

    /// Folders still waiting to be read.
    pub fn waiting(&self) -> usize {
        self.queue.len()
    }

    /// Makes the index's chosen folders match the settings: new ones are read in full, ones no
    /// longer wanted are dropped, and the rest are checked for anything that changed while
    /// Waypoint wasn't watching.
    pub fn sync_roots(&mut self) {
        self.queue.clear();
        self.seen = Seen::default();
        self.aliases = crate::fsguard::LinkAliases::for_paths(&self.config.roots);
        let key = self.config.settings_key();
        // The drives are looked at before the index is locked: one that's stopped answering can
        // take a minute, and every search would wait for the lock. The chosen folder itself may be
        // a link; it was chosen, so it's followed.
        let wanted: Vec<(PathBuf, Option<fs::Metadata>)> = self.config.roots.iter().map(|path| (path.clone(), fs::metadata(path).ok().filter(fs::Metadata::is_dir))).collect();
        let mut index = self.write();
        let before = index.generation();
        let new_key = index.settings_key != key;
        index.settings_key = key;
        let unwanted: Vec<u32> = index.roots.iter().filter(|root| !wanted.iter().any(|(path, _)| *path == root.path)).map(|root| root.item).collect();
        for item in unwanted {
            index.remove_tree(item);
        }
        let mut work = Vec::new();
        for (path, meta) in wanted {
            let online = meta.is_some();
            match index.roots.iter().position(|root| root.path == path) {
                Some(at) => {
                    index.set_online(at, online);
                    if online {
                        work.push(Work::Check(index.roots[at].item, path, 0));
                    }
                }
                None => {
                    // Its time is only kept once it's been read, so a first reading that's cut
                    // short is finished another time.
                    let Some(id) = index.add_root(&path, NO_TIME, online) else { continue };
                    if online {
                        work.push(Work::Scan(id, path, 0, stamp_of(meta.and_then(|meta| meta.modified().ok()))));
                    }
                }
            }
        }
        let changed = new_key || index.generation() != before;
        drop(index);
        self.queue.extend(work);
        // Everything is looked at, which is a full check.
        self.full_check = self.busy();
        self.thorough = self.full_check;
        self.check_again = false;
        if changed {
            self.changed();
        }
    }

    /// Throws everything away and reads it all again.
    pub fn rebuild(&mut self) {
        *self.write() = Index::default();
        self.sync_roots();
    }

    /// Looks again at every connected chosen folder for changes, as after the watcher lost track.
    /// If that's already happening, it's done once more afterwards rather than twice at once.
    pub fn check_everything(&mut self) {
        if self.full_check {
            self.check_again = true;
            return;
        }
        let roots: Vec<(u32, PathBuf)> = self.read().roots.iter().filter(|root| root.online).map(|root| (root.item, root.path.clone())).collect();
        self.full_check = !roots.is_empty();
        // Folders moved since the last look are read again, not taken for ones already seen.
        self.seen = Seen::default();
        for (item, path) in roots {
            self.queue.push_back(Work::Check(item, path, 0));
        }
    }

    /// Notices drives that went away or came back. Ones that came back are checked for changes.
    /// Gives back the chosen folders whose state changed, with whether they're there now.
    pub fn check_roots(&mut self) -> Vec<(PathBuf, bool)> {
        let roots: Vec<(usize, PathBuf, bool)> = self.read().roots.iter().enumerate().map(|(at, root)| (at, root.path.clone(), root.online)).collect();
        let mut changes = Vec::new();
        for (at, path, was) in roots {
            let now = fs::metadata(&path).is_ok_and(|meta| meta.is_dir());
            if now != was {
                let mut index = self.write();
                if index.roots.get(at).is_some_and(|root| root.path == path) {
                    index.set_online(at, now);
                    let item = index.roots[at].item;
                    drop(index);
                    if now {
                        // It may be back through a different link.
                        self.aliases = crate::fsguard::LinkAliases::for_paths(&self.config.roots);
                        // Anything may have changed while it was away (or it may be another drive
                        // at the same place), so it's read through, not only looked at.
                        self.full_check = true;
                        self.thorough = true;
                        self.queue.push_back(Work::Check(item, path.clone(), 0));
                    }
                    changes.push((path, now));
                }
            }
        }
        if !changes.is_empty() {
            self.changed();
        }
        changes
    }

    /// Reads a folder. None if it can't be read, which leaves what's known of it alone.
    fn read_folder(&mut self, path: &Path, depth: usize) -> Option<Vec<Found>> {
        let read = fs::read_dir(path).ok()?;
        let mut found = Vec::new();
        for entry in read.flatten() {
            // Neither of these follows a link.
            let Ok(meta) = entry.metadata() else { continue };
            let name = entry.file_name().to_string_lossy().into_owned();
            let folded = fold(&name);
            let item = item_from(name, &meta);
            let walk = if item.flags & DIR != 0 {
                let child = entry.path();
                if self.config.skips_folder(&child, &folded) {
                    continue;
                }
                depth + 1 < MOST_DEPTH && self.seen.first_folder(&child, &meta)
            } else {
                if self.config.skips_file(&folded) {
                    continue;
                }
                false
            };
            found.push(Found { item, walk });
        }
        Some(found)
    }

    /// Does the next batch of work. Gives back whether there's more.
    pub fn step(&mut self) -> bool {
        let mut outcomes = Vec::new();
        let mut read = 0;
        while read < BATCH {
            let Some(work) = self.queue.pop_front() else { break };
            let outcome = match work {
                Work::Scan(id, path, depth, modified) => {
                    let found = self.read_folder(&path, depth);
                    read += found.as_ref().map_or(1, Vec::len);
                    Outcome::Scan(id, path, depth, modified, found)
                }
                Work::Check(id, path, depth) => {
                    let (known, stored) = {
                        let index = self.read();
                        (index.is_live(id), if index.is_live(id) { Some((index.modified_of(id), index.flags(id) & ROOT != 0)) } else { None })
                    };
                    let Some((stored, is_root)) = stored.filter(|_| known) else { continue };
                    let meta = if is_root { fs::metadata(&path) } else { fs::symlink_metadata(&path) };
                    read += 1;
                    match meta {
                        Err(_) => Outcome::Gone(id),
                        Ok(meta) if !meta.is_dir() || meta.file_type().is_symlink() && !is_root => Outcome::Gone(id),
                        Ok(meta) => {
                            let now = stamp_of(meta.modified().ok());
                            // A file edited in place doesn't change its folder's time, so a thorough
                            // check (at start, or when a drive comes back) reads every folder; between
                            // those the watcher says what changed. After the watcher lost track, only
                            // folders whose time changed are read, as that can happen often.
                            if now == stored && !self.thorough {
                                Outcome::Same(id, path, depth)
                            } else {
                                let found = self.read_folder(&path, depth);
                                read += found.as_ref().map_or(0, Vec::len);
                                Outcome::Changed(id, path, depth, now, found)
                            }
                        }
                    }
                }
                Work::Text(id, path) => {
                    read += 20;
                    // A reader that goes wrong on a strange file costs that file its words, never the index.
                    Outcome::Text(id, std::panic::catch_unwind(|| read_text(&path)).ok().flatten())
                }
            };
            outcomes.push(outcome);
        }
        if !outcomes.is_empty() {
            let (mut more, mut tidy) = (Vec::new(), Vec::new());
            let mut index = self.write();
            let before = index.generation();
            for outcome in outcomes {
                self.apply(&mut index, outcome, &mut more, &mut tidy);
            }
            index.tidy_children(tidy);
            // Looking without finding anything new isn't a change: nothing needs saving, and
            // collections needn't search again.
            let changed = index.generation() != before;
            drop(index);
            self.queue.extend(more);
            if changed {
                self.changed();
            }
        }
        if self.queue.is_empty() {
            self.full_check = false;
            self.thorough = false;
            if std::mem::take(&mut self.check_again) {
                self.check_everything();
            }
        }
        self.busy()
    }

    /// Runs until there's nothing left to do; for tests and for small folders.
    #[cfg(test)]
    pub fn finish(&mut self) {
        while self.step() {}
    }

    fn wants_text(&self, index: &Index, item: &Item) -> bool {
        item.flags & (DIR | LINK) == 0 && index.content_bytes < MOST_TEXT && self.config.wants_text(&fold(&item.name), item.size)
    }

    fn add_found(&self, index: &mut Index, parent: u32, path: &Path, depth: usize, found: &Found, more: &mut Vec<Work>) -> Option<u32> {
        let id = index.add(parent, &found.item)?;
        let child = path.join(&found.item.name);
        if found.walk {
            // A folder's time is only kept once what's in it has been read. Should that never
            // happen, because the reading was cut short or failed, the next check reads it then.
            index.set_modified(id, NO_TIME);
            more.push(Work::Scan(id, child, depth + 1, found.item.modified));
        } else if self.wants_text(index, &found.item) {
            more.push(Work::Text(id, child));
        }
        Some(id)
    }

    /// Puts in what was read. Removed items stay listed in their folders until the folders in
    /// `tidy` are tidied, once for the whole batch.
    fn apply(&self, index: &mut Index, outcome: Outcome, more: &mut Vec<Work>, tidy: &mut Vec<u32>) {
        match outcome {
            Outcome::Scan(id, path, depth, modified, Some(found)) => {
                if !index.is_live(id) {
                    return;
                }
                // The watcher may have put some of this in already. A folder with nothing in it
                // yet, as almost every one read for the first time is, needn't be looked through.
                let known: Option<ChildNames> = (!index.children_of(id).is_empty()).then(|| index.child_names(id));
                for found in &found {
                    if known.as_ref().is_none_or(|known| known.get(index, &found.item.name).is_none()) {
                        self.add_found(index, id, &path, depth, found, more);
                    }
                }
                index.set_modified(id, modified);
            }
            // It couldn't be read, so it keeps no time and is tried again at the next check.
            Outcome::Scan(..) => {}
            Outcome::Gone(id) => {
                if index.flags(id) & ROOT != 0 {
                    // A drive that's gone keeps everything; it's only marked as not there.
                    if let Some(at) = index.roots.iter().position(|root| root.item == id) {
                        index.set_online(at, false);
                    }
                } else {
                    tidy.extend(index.remove_tree_later(id));
                }
            }
            Outcome::Same(id, path, depth) => {
                for &child in index.children_of(id) {
                    if index.flags(child) & (DIR | LINK) == DIR {
                        more.push(Work::Check(child, path.join(index.name(child)), depth + 1));
                    }
                }
            }
            Outcome::Changed(id, path, depth, modified, Some(found)) => {
                if !index.is_live(id) {
                    return;
                }
                let mut known: HashMap<String, u32> = index.children_of(id).iter().filter(|&&child| index.is_live(child)).map(|&child| (index.name(child).to_owned(), child)).collect();
                for found in &found {
                    match known.remove(&found.item.name) {
                        Some(child) if index.flags(child) & (DIR | LINK) == found.item.flags & (DIR | LINK) => {
                            let is_dir = found.item.flags & DIR != 0;
                            let edited = index.size_of(child) != found.item.size || index.modified_of(child) != found.item.modified;
                            // A folder's own time is only brought up to date once it's been read.
                            index.update(child, &found.item, is_dir);
                            if is_dir {
                                more.push(Work::Check(child, path.join(&found.item.name), depth + 1));
                            } else if edited && self.wants_text(index, &found.item) {
                                more.push(Work::Text(child, path.join(&found.item.name)));
                            }
                        }
                        Some(child) => {
                            tidy.extend(index.remove_tree_later(child));
                            self.add_found(index, id, &path, depth, found, more);
                        }
                        None => {
                            self.add_found(index, id, &path, depth, found, more);
                        }
                    }
                }
                for (_, gone) in known {
                    tidy.extend(index.remove_tree_later(gone));
                }
                index.set_modified(id, modified);
            }
            Outcome::Changed(..) => {}
            Outcome::Text(id, text) => {
                if index.is_live(id) && (index.content_bytes < MOST_TEXT || text.is_none()) {
                    index.set_content(id, text);
                }
            }
        }
    }

    /// Takes in what the folder watcher saw: things made, renamed, changed and removed. Each path
    /// is looked at as it is now, so it doesn't matter which of those it was.
    pub fn apply_changes(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        let mut paths: Vec<PathBuf> = paths.into_iter().map(|path| self.aliases.shown(path)).collect::<HashSet<_>>().into_iter().filter(|path| !self.config.skips_path(path)).collect();
        if paths.is_empty() {
            return;
        }
        // Folders before what's in them.
        paths.sort_by_key(|path| path.components().count());
        let looked: Vec<(PathBuf, Option<Item>)> = paths
            .into_iter()
            .map(|path| {
                let item = fs::symlink_metadata(&path).ok().map(|meta| item_from(path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(), &meta));
                (path, item)
            })
            .collect();
        let (mut more, mut tidy) = (Vec::new(), Vec::new());
        // Thousands of changes in one big folder are looked up together, not one by one.
        let mut lookups: HashMap<u32, ChildNames> = HashMap::new();
        let mut folders: HashMap<PathBuf, u32> = HashMap::new();
        let mut index = self.write();
        let before = index.generation();
        for (path, item) in looked {
            let Some(root_at) = index.root_for(&path) else { continue };
            let root = index.roots[root_at].clone();
            if same_place(&path, &root.path) {
                if root.online {
                    more.push(Work::Check(root.item, path, 0));
                }
                continue;
            }
            let (Some(parent_path), Some(name)) = (path.parent(), path.file_name()) else { continue };
            let parent = match folders.get(parent_path).copied().filter(|&id| index.is_live(id)) {
                Some(id) => id,
                None => {
                    let Some(id) = index.find(parent_path) else { continue };
                    folders.insert(parent_path.to_path_buf(), id);
                    id
                }
            };
            let name = name.to_string_lossy().into_owned();
            let existing = if index.children_of(parent).len() > MANY_CHILDREN {
                lookups.entry(parent).or_insert_with(|| index.child_names(parent)).get(&index, &name)
            } else {
                index.child_named(parent, &name)
            };
            let depth = path.components().count().saturating_sub(root.path.components().count());
            match (existing, item) {
                (Some(id), None) => tidy.extend(index.remove_tree_later(id)),
                (Some(id), Some(item)) if index.name(id) == name && index.flags(id) & (DIR | LINK) == item.flags & (DIR | LINK) => {
                    let is_dir = item.flags & DIR != 0;
                    let edited = index.size_of(id) != item.size || index.modified_of(id) != item.modified;
                    index.update(id, &item, is_dir);
                    if !is_dir && edited && self.wants_text(&index, &item) {
                        more.push(Work::Text(id, path));
                    }
                }
                (existing, Some(item)) => {
                    if let Some(id) = existing {
                        tidy.extend(index.remove_tree_later(id));
                    }
                    let folded = fold(&item.name);
                    let is_dir = item.flags & DIR != 0;
                    if (is_dir && self.config.skips_folder(&path, &folded)) || (!is_dir && self.config.skips_file(&folded)) {
                        continue;
                    }
                    let found = Found { walk: is_dir && depth < MOST_DEPTH, item };
                    if let Some(id) = self.add_found(&mut index, parent, parent_path, depth.saturating_sub(1), &found, &mut more) {
                        if let Some(names) = lookups.get_mut(&parent) {
                            names.insert(&index, id);
                        }
                    }
                }
                (None, None) => {}
            }
        }
        index.tidy_children(tidy);
        let changed = index.generation() != before;
        drop(index);
        self.queue.extend(more);
        if changed {
            self.changed();
        }
    }
}
