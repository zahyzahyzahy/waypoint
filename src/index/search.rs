//! Reading what's typed into the search box, and looking through the index for it.
//!
//! Words must all be found in an item's name or in the names of the folders it's in. Filters narrow
//! things down: `ext:pdf`, `type:image`, `size:>10mb`, `modified:<7d`, `in:C:\Work`, `content:word`,
//! and `-word` leaves out anything with that word. `sort:name` and friends pick the order.

use std::cmp::Ordering;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};

use super::store::{fold, time_of, Index, DIR, HIDDEN, LINK, NONE, NO_TIME, REMOVED, ROOT, SYSTEM};
use crate::fsops::{self, Entry, Kind};

/// Times are kept in milliseconds.
const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;

/// The order results come in.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, serde::Serialize, serde::Deserialize)]
pub enum ResultSort {
    #[default]
    Relevance,
    Name,
    Modified,
    Size,
    Location,
}

pub const RESULT_SORTS: &[(ResultSort, &str)] = &[
    (ResultSort::Relevance, "Best match"),
    (ResultSort::Name, "Name"),
    (ResultSort::Modified, "Date modified, newest first"),
    (ResultSort::Size, "Size, biggest first"),
    (ResultSort::Location, "Location"),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TypeFilter {
    Folder,
    File,
    Kind(Kind),
}

/// What was typed, taken apart.
#[derive(Default, Debug)]
pub struct Query {
    /// Each must be in the name or the folders above it.
    pub words: Vec<String>,
    /// Each must be in the name of a folder above, as `in:photos` asks.
    pub folder_words: Vec<String>,
    pub without: Vec<String>,
    pub extensions: Vec<String>,
    pub types: Vec<TypeFilter>,
    pub smallest: Option<u64>,
    pub largest: Option<u64>,
    pub after: Option<i64>,
    pub before: Option<i64>,
    pub within: Vec<PathBuf>,
    pub content: Vec<String>,
    pub sort: Option<ResultSort>,
    /// Filters that couldn't be understood, to tell the person about.
    pub problems: Vec<String>,
    /// Words past [`MOST_WORDS`], which aren't looked for.
    pub unused_words: usize,
}

/// The most words of each sort (in the name, in folders, left out, in contents) one search looks
/// for. Each is checked against every name, so pasting a page of text mustn't stall a search.
pub const MOST_WORDS: usize = 32;

impl Query {
    /// Nothing typed that would narrow anything down.
    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
            && self.folder_words.is_empty()
            && self.extensions.is_empty()
            && self.types.is_empty()
            && self.smallest.is_none()
            && self.largest.is_none()
            && self.after.is_none()
            && self.before.is_none()
            && self.within.is_empty()
            && self.content.is_empty()
    }
}

/// Splits on spaces, keeping anything in double quotes together.
fn tokens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    for c in text.chars() {
        match c {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => {
                if !current.is_empty() {
                    out.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// A word's pieces, as path separators split it into folder names.
fn pieces(word: &str) -> impl Iterator<Item = String> + '_ {
    word.split(['/', '\\']).filter(|piece| !piece.is_empty()).map(fold)
}

/// `10mb`, `1.5 GB`, `300` (bytes).
fn parse_size(text: &str) -> Option<u64> {
    let text = text.trim().to_ascii_lowercase();
    let digits = text.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(text.len());
    let number: f64 = text[..digits].parse().ok()?;
    let scale: f64 = match text[digits..].trim() {
        "" | "b" => 1.0,
        "k" | "kb" => 1024.0,
        "m" | "mb" => 1024.0 * 1024.0,
        "g" | "gb" => 1024.0 * 1024.0 * 1024.0,
        "t" | "tb" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    Some((number * scale) as u64)
}

/// A comparison at the front of a value: `>10mb`, `<=3d`, `5mb..20mb`.
fn split_comparison(text: &str) -> (&str, &str) {
    for op in [">=", "<=", ">", "<", "="] {
        if let Some(rest) = text.strip_prefix(op) {
            return (op, rest);
        }
    }
    ("", text)
}

fn apply_bounds<T: Copy + Ord>(op: &str, low: T, high: T, smallest: &mut Option<T>, largest: &mut Option<T>, step: impl Fn(T, bool) -> T) {
    let raise = |slot: &mut Option<T>, value: T| *slot = Some(slot.map_or(value, |old| old.max(value)));
    let lower = |slot: &mut Option<T>, value: T| *slot = Some(slot.map_or(value, |old| old.min(value)));
    match op {
        ">" => raise(smallest, step(high, true)),
        ">=" => raise(smallest, low),
        "<" => lower(largest, step(low, false)),
        "<=" => lower(largest, high),
        _ => {
            raise(smallest, low);
            lower(largest, high);
        }
    }
}

/// A length of time back from now, in milliseconds: `7d`, `3h`, `2w`, `6m` (months), `1y`.
fn parse_age(text: &str) -> Option<i64> {
    let digits = text.find(|c: char| !c.is_ascii_digit()).unwrap_or(text.len());
    let number: i64 = text[..digits].parse().ok()?;
    let unit = match &text[digits..] {
        "h" | "hour" | "hours" => HOUR,
        "d" | "day" | "days" => DAY,
        "w" | "week" | "weeks" => 7 * DAY,
        "m" | "mo" | "month" | "months" => 30 * DAY,
        "y" | "year" | "years" => 365 * DAY,
        _ => return None,
    };
    number.checked_mul(unit)
}

/// The start of a day in local time, in milliseconds.
fn local_midnight(date: chrono::NaiveDate) -> Option<i64> {
    use chrono::TimeZone;
    let midnight = date.and_hms_opt(0, 0, 0)?;
    chrono::Local.from_local_datetime(&midnight).earliest().map(|time| time.timestamp_millis())
}

/// Reads `modified:` filters. Ages count back from now, so `<7d` means changed in the last week;
/// dates are days, so `>2024-01-31` means after that day.
fn parse_modified(value: &str, now: i64, query: &mut Query) -> bool {
    let (op, rest) = split_comparison(value);
    let today = chrono::DateTime::from_timestamp_millis(now).map(|time| time.with_timezone(&chrono::Local).date_naive());
    let named_days = match rest {
        "today" => Some(0),
        "yesterday" => Some(1),
        _ => None,
    };
    if let (Some(back), Some(today)) = (named_days, today) {
        let day = today - chrono::Days::new(back);
        let (Some(start), Some(end)) = (local_midnight(day), local_midnight(day + chrono::Days::new(1))) else { return false };
        apply_bounds(op, start, end - 1, &mut query.after, &mut query.before, |t, up| if up { t + 1 } else { t - 1 });
        return true;
    }
    let named_ages = match rest {
        "week" | "thisweek" => Some(7 * DAY),
        "month" | "thismonth" => Some(30 * DAY),
        "year" | "thisyear" => Some(365 * DAY),
        _ => None,
    };
    if let Some(age) = named_ages.or_else(|| parse_age(rest)) {
        let moment = now - age;
        // "Less than a week old" is after a week ago; with no comparison it means the same.
        match op {
            "<" | "<=" | "" | "=" => query.after = Some(query.after.map_or(moment, |old| old.max(moment))),
            _ => query.before = Some(query.before.map_or(moment, |old| old.min(moment))),
        }
        return true;
    }
    let date = chrono::NaiveDate::parse_from_str(rest, "%Y-%m-%d")
        .or_else(|_| chrono::NaiveDate::parse_from_str(&format!("{rest}-01"), "%Y-%m-%d"))
        .or_else(|_| chrono::NaiveDate::parse_from_str(&format!("{rest}-01-01"), "%Y-%m-%d"));
    let Ok(date) = date else { return false };
    // A month or a year on its own covers all of it.
    let end_day = match rest.len() {
        4 => date.with_year_end(),
        7 => date.with_month_end(),
        _ => date,
    };
    let (Some(start), Some(end)) = (local_midnight(date), local_midnight(end_day + chrono::Days::new(1))) else { return false };
    apply_bounds(op, start, end - 1, &mut query.after, &mut query.before, |t, up| if up { t + 1 } else { t - 1 });
    true
}

trait PeriodEnd {
    fn with_year_end(self) -> Self;
    fn with_month_end(self) -> Self;
}

impl PeriodEnd for chrono::NaiveDate {
    fn with_year_end(self) -> Self {
        use chrono::Datelike;
        chrono::NaiveDate::from_ymd_opt(self.year(), 12, 31).unwrap_or(self)
    }

    fn with_month_end(self) -> Self {
        let next = self.checked_add_months(chrono::Months::new(1)).unwrap_or(self);
        next.pred_opt().unwrap_or(self)
    }
}

fn parse_type(value: &str) -> Option<TypeFilter> {
    Some(match value {
        "folder" | "folders" | "dir" | "directory" => TypeFilter::Folder,
        "file" | "files" => TypeFilter::File,
        "image" | "images" | "picture" | "pictures" | "photo" | "photos" => TypeFilter::Kind(Kind::Image),
        "video" | "videos" | "movie" | "movies" => TypeFilter::Kind(Kind::Video),
        "audio" | "music" | "sound" => TypeFilter::Kind(Kind::Audio),
        "archive" | "archives" | "zip" => TypeFilter::Kind(Kind::Archive),
        "document" | "documents" | "doc" | "docs" => TypeFilter::Kind(Kind::Document),
        "code" | "source" => TypeFilter::Kind(Kind::Code),
        "app" | "apps" | "program" | "programs" => TypeFilter::Kind(Kind::App),
        _ => return None,
    })
}

fn parse_sort(value: &str) -> Option<ResultSort> {
    Some(match value {
        "relevance" | "best" | "match" => ResultSort::Relevance,
        "name" => ResultSort::Name,
        "date" | "modified" | "newest" => ResultSort::Modified,
        "size" | "biggest" => ResultSort::Size,
        "location" | "path" | "folder" => ResultSort::Location,
        _ => return None,
    })
}

/// A path typed for `in:`, with `~` meaning the home folder.
fn typed_path(value: &str) -> Option<PathBuf> {
    let path = if let Some(rest) = value.strip_prefix('~') {
        dirs::home_dir()?.join(rest.trim_start_matches(['/', '\\']))
    } else {
        PathBuf::from(value)
    };
    path.is_absolute().then_some(path)
}

/// Takes the search text apart. `now` is in milliseconds, for filters like "changed in the last week".
pub fn parse(text: &str, now: i64) -> Query {
    let mut query = Query::default();
    for token in tokens(text) {
        if let Some(word) = token.strip_prefix('-').filter(|rest| !rest.is_empty() && !rest.contains(':')) {
            query.without.extend(pieces(word));
            continue;
        }
        let Some((key, value)) = token.split_once(':').filter(|(key, value)| key.len() > 1 && !value.is_empty()) else {
            query.words.extend(pieces(&token));
            continue;
        };
        let value_folded = fold(value);
        let understood = match fold(key).as_str() {
            "ext" | "extension" => {
                query.extensions.extend(value_folded.split(',').map(|ext| ext.trim().trim_start_matches('.').to_owned()).filter(|ext| !ext.is_empty()));
                true
            }
            "type" | "kind" | "is" => value_folded.split(',').map(|kind| parse_type(kind.trim()).map(|kind| query.types.push(kind))).all(|found| found.is_some()),
            "size" => {
                let (op, rest) = split_comparison(&value_folded);
                if let Some((low, high)) = rest.split_once("..") {
                    match (parse_size(low), parse_size(high)) {
                        (Some(low), Some(high)) => {
                            apply_bounds(">=", low, low, &mut query.smallest, &mut query.largest, |v, _| v);
                            apply_bounds("<=", high, high, &mut query.smallest, &mut query.largest, |v, _| v);
                            true
                        }
                        _ => false,
                    }
                } else if let Some(size) = parse_size(rest) {
                    // A size on its own means at least that much.
                    let op = if op.is_empty() || op == "=" { ">=" } else { op };
                    apply_bounds(op, size, size, &mut query.smallest, &mut query.largest, |v, up| if up { v.saturating_add(1) } else { v.saturating_sub(1) });
                    true
                } else {
                    false
                }
            }
            "modified" | "date" | "changed" | "dm" => parse_modified(&value_folded, now, &mut query),
            "in" | "path" | "folder" | "under" => {
                match typed_path(value) {
                    Some(path) => query.within.push(path),
                    None => query.folder_words.extend(pieces(value)),
                }
                true
            }
            "content" | "contents" | "text" => {
                query.content.push(value_folded);
                true
            }
            "sort" => parse_sort(&value_folded).map(|sort| query.sort = Some(sort)).is_some(),
            // Not a filter at all: a drive like C: or a name with a colon in it.
            _ => {
                query.words.extend(pieces(&token));
                true
            }
        };
        if !understood {
            query.problems.push(token);
        }
    }
    for words in [&mut query.words, &mut query.folder_words, &mut query.without, &mut query.content] {
        if words.len() > MOST_WORDS {
            query.unused_words += words.len() - MOST_WORDS;
            words.truncate(MOST_WORDS);
        }
    }
    query
}

// ------------------------------------------------------------------------------------------------
// Looking

/// One bit per item.
struct Bits(Vec<u64>);

impl Bits {
    fn new(len: usize) -> Bits {
        Bits(vec![0; len.div_ceil(64)])
    }

    fn set(&mut self, at: usize) {
        self.0[at / 64] |= 1 << (at % 64);
    }

    fn get(&self, at: usize) -> bool {
        self.0[at / 64] & (1 << (at % 64)) != 0
    }
}

fn threads() -> usize {
    std::thread::available_parallelism().map_or(4, |count| count.get()).clamp(1, 16)
}

/// Every item whose folded name holds the word, found by looking through all names at once, split
/// between threads.
fn names_holding(index: &Index, word: &str, stop: &AtomicBool) -> Bits {
    let slots = index.slots();
    let mut bits = Bits::new(slots);
    if slots == 0 || word.is_empty() {
        return bits;
    }
    let pieces = threads().min(slots.div_ceil(50_000)).max(1);
    let per = slots.div_ceil(pieces);
    let found: Vec<Vec<u32>> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..pieces)
            .map(|piece| {
                let first = (piece * per).min(slots);
                let last = ((piece + 1) * per).min(slots);
                scope.spawn(move || {
                    let mut hits = Vec::new();
                    if first >= last {
                        return hits;
                    }
                    let from = index.start[first] as usize;
                    let to = if last < slots { index.start[last] as usize } else { index.folded.len() };
                    let text = &index.folded[from..to];
                    let mut item = first;
                    for (count, (at, _)) in text.match_indices(word).enumerate() {
                        if count % 4096 == 0 && stop.load(AtomicOrdering::Relaxed) {
                            break;
                        }
                        let at = (from + at) as u32;
                        // Hits come in order, so the item they're in only ever moves forward.
                        while item + 1 < last && index.start[item + 1] <= at {
                            item += 1;
                        }
                        if hits.last() != Some(&(item as u32)) {
                            hits.push(item as u32);
                        }
                    }
                    hits
                })
            })
            .collect();
        workers.into_iter().map(|worker| worker.join().unwrap_or_default()).collect()
    });
    for hits in found {
        for id in hits {
            bits.set(id as usize);
        }
    }
    bits
}

/// For each item, whether a folder above it has the word in its name. Parents always come before
/// what's in them, so one pass from the start is enough.
fn folders_holding(index: &Index, names: &Bits) -> Bits {
    let mut above = Bits::new(index.slots());
    for id in 0..index.slots() {
        let parent = index.parent[id];
        if parent != NONE && (names.get(parent as usize) || above.get(parent as usize)) {
            above.set(id);
        }
    }
    above
}

/// Everything inside these folders.
fn inside_of(index: &Index, folders: &[u32]) -> Bits {
    let mut inside = Bits::new(index.slots());
    let mut targets = Bits::new(index.slots());
    for &folder in folders {
        targets.set(folder as usize);
    }
    for id in 0..index.slots() {
        let parent = index.parent[id];
        if parent != NONE && (targets.get(parent as usize) || inside.get(parent as usize)) {
            inside.set(id);
        }
    }
    inside
}

/// Where a word sits in a name, for scoring: its start, or after a space, dot, dash or underscore.
fn word_score(name: &str, word: &str) -> i32 {
    match name.find(word) {
        Some(0) => 160,
        Some(at) if name.as_bytes().get(at - 1).is_some_and(|b| matches!(b, b' ' | b'.' | b'-' | b'_' | b'(' | b'[')) => 130,
        Some(_) => 100,
        None => 10,
    }
}

pub struct Found {
    pub ids: Vec<u32>,
    pub total: usize,
}

/// Every word, as found in names and in the folders above.
struct WordHits {
    names: Bits,
    above: Bits,
}

fn word_hits(index: &Index, words: &[String], stop: &AtomicBool) -> Vec<WordHits> {
    words
        .iter()
        .map(|word| {
            let names = names_holding(index, word, stop);
            let above = folders_holding(index, &names);
            WordHits { names, above }
        })
        .collect()
}

/// Looks through the index. Gives back the best `limit` items in the order asked for, and how many
/// matched in all.
pub fn run(index: &Index, query: &Query, sort: ResultSort, limit: usize, now: i64, stop: &AtomicBool) -> Found {
    let slots = index.slots();
    if query.is_empty() || slots == 0 {
        return Found { ids: Vec::new(), total: 0 };
    }
    let words = word_hits(index, &query.words, stop);
    let folder_words = word_hits(index, &query.folder_words, stop);
    let without = word_hits(index, &query.without, stop);
    let within: Vec<u32> = query.within.iter().filter_map(|path| index.find(path)).collect();
    if !query.within.is_empty() && within.is_empty() {
        return Found { ids: Vec::new(), total: 0 };
    }
    let inside = (!within.is_empty()).then(|| inside_of(index, &within));
    if stop.load(AtomicOrdering::Relaxed) {
        return Found { ids: Vec::new(), total: 0 };
    }
    let exact: String = query.words.join(" ");

    let keep = |id: usize| -> Option<i64> {
        let flags = index.flags[id];
        if flags & (REMOVED | ROOT) != 0 {
            return None;
        }
        let is_dir = flags & DIR != 0;
        let mut score: i64 = 0;
        for hits in &words {
            if !hits.names.get(id) && !hits.above.get(id) {
                return None;
            }
        }
        if folder_words.iter().any(|hits| !hits.above.get(id)) || without.iter().any(|hits| hits.names.get(id) || hits.above.get(id)) {
            return None;
        }
        if inside.as_ref().is_some_and(|inside| !inside.get(id)) {
            return None;
        }
        let name = index.folded_name(id as u32);
        if !query.extensions.is_empty() {
            let ext = if is_dir { None } else { fsops::extension_of(name) };
            if !ext.is_some_and(|ext| query.extensions.iter().any(|wanted| wanted == ext)) {
                return None;
            }
        }
        if !query.types.is_empty() {
            let kind = fsops::kind_of(name, is_dir);
            let fits = |filter: &TypeFilter| match filter {
                TypeFilter::Folder => is_dir,
                TypeFilter::File => !is_dir,
                TypeFilter::Kind(wanted) => kind == *wanted,
            };
            if !query.types.iter().any(fits) {
                return None;
            }
        }
        let size = index.size[id];
        if (query.smallest.is_some() || query.largest.is_some()) && (is_dir || query.smallest.is_some_and(|low| size < low) || query.largest.is_some_and(|high| size > high)) {
            return None;
        }
        let modified = index.modified[id];
        if (query.after.is_some() || query.before.is_some()) && (modified == NO_TIME || query.after.is_some_and(|after| modified < after) || query.before.is_some_and(|before| modified > before)) {
            return None;
        }
        if !query.content.is_empty() {
            let text = index.content_of(id as u32)?;
            if !query.content.iter().all(|word| text.contains(word.as_str())) {
                return None;
            }
        }
        if sort == ResultSort::Relevance {
            for (word, hits) in query.words.iter().zip(&words) {
                score += i64::from(if hits.names.get(id) { word_score(name, word) } else { 10 });
            }
            if !exact.is_empty() && (name == exact || fsops::extension_of(name).is_some_and(|ext| name.len() == exact.len() + ext.len() + 1 && name.starts_with(&exact))) {
                score += 200;
            }
            score -= (name.len() as i64 / 3).min(60);
            if modified != NO_TIME {
                let age = now - modified;
                score += if age < 7 * DAY { 25 } else if age < 30 * DAY { 10 } else { 0 };
            }
        }
        Some(score)
    };

    let pieces = threads().min(slots.div_ceil(100_000)).max(1);
    let per = slots.div_ceil(pieces);
    let mut matched: Vec<(u32, i64)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..pieces)
            .map(|piece| {
                let keep = &keep;
                scope.spawn(move || {
                    let mut out = Vec::new();
                    for id in piece * per..((piece + 1) * per).min(slots) {
                        if id % 65_536 == 0 && stop.load(AtomicOrdering::Relaxed) {
                            break;
                        }
                        if let Some(score) = keep(id) {
                            out.push((id as u32, score));
                        }
                    }
                    out
                })
            })
            .collect();
        workers.into_iter().flat_map(|worker| worker.join().unwrap_or_default()).collect()
    });
    let total = matched.len();

    let ranks = (sort == ResultSort::Location).then(|| folder_ranks(index));
    let compare = |a: &(u32, i64), b: &(u32, i64)| -> Ordering {
        let by_name = || fsops::natural_cmp(index.name(a.0), index.name(b.0));
        match sort {
            ResultSort::Relevance => b.1.cmp(&a.1).then_with(by_name),
            ResultSort::Name => by_name(),
            ResultSort::Modified => index.modified[b.0 as usize].cmp(&index.modified[a.0 as usize]).then_with(by_name),
            ResultSort::Size => index.size[b.0 as usize].cmp(&index.size[a.0 as usize]).then_with(by_name),
            ResultSort::Location => {
                let ranks = ranks.as_ref().expect("worked out for this order");
                let rank = |id: u32| ranks[index.parent[id as usize] as usize];
                rank(a.0).cmp(&rank(b.0)).then_with(by_name)
            }
        }
    };
    // Only the ones shown need to be in order; the rest only need to be after them.
    if matched.len() > limit && limit > 0 {
        matched.select_nth_unstable_by(limit - 1, &compare);
    }
    matched.truncate(limit);
    matched.sort_unstable_by(&compare);
    Found { ids: matched.into_iter().map(|(id, _)| id).collect(), total }
}

/// Every folder's place when all folders are listed by path, for sorting by location.
fn folder_ranks(index: &Index) -> Vec<u32> {
    let mut ranks = vec![u32::MAX; index.slots()];
    let mut next = 0u32;
    let mut roots: Vec<u32> = index.roots.iter().map(|root| root.item).collect();
    roots.sort_by(|&a, &b| fsops::natural_cmp(index.name(a), index.name(b)));
    let mut stack: Vec<u32> = roots.into_iter().rev().collect();
    while let Some(folder) = stack.pop() {
        ranks[folder as usize] = next;
        next += 1;
        let mut inside: Vec<u32> = index.children_of(folder).iter().copied().filter(|&child| index.flags[child as usize] & DIR != 0).collect();
        inside.sort_by(|&a, &b| fsops::natural_cmp(index.name(a), index.name(b)));
        stack.extend(inside.into_iter().rev());
    }
    ranks
}

/// An item as a row for the file list. Items on a drive that isn't connected say so.
pub fn entry_for(index: &Index, id: u32, offline_roots: &[u32]) -> Entry {
    let flags = index.flags[id as usize];
    let path = index.path(id);
    let name = index.name(id).to_owned();
    let is_link = flags & LINK != 0;
    // A link to a folder is settled by `settle_link` once the index is let go, as that asks the disk.
    let is_dir = flags & DIR != 0;
    let kind = fsops::kind_of(index.folded_name(id), is_dir);
    let mut entry = Entry::virtual_item(name, path, is_dir, kind);
    entry.is_link = is_link;
    entry.hidden = flags & HIDDEN != 0;
    entry.system = flags & SYSTEM != 0;
    entry.size = index.size[id as usize];
    entry.modified = time_of(index.modified[id as usize]);
    let parent = index.parent[id as usize];
    let mut location = if parent == NONE { String::new() } else { index.path(parent).to_string_lossy().into_owned() };
    if offline_roots.contains(&index.root_item_of(id)) {
        location.push_str("   (not connected)");
    }
    entry.location = Some(location);
    entry
}

/// A link to a folder opens as that folder, as it does in a listing. This asks the disk, so it's
/// done with the index let go: a link to a drive that's stopped answering holds up only this search.
pub fn settle_link(entry: &mut Entry) {
    if entry.is_link && !entry.is_dir && std::fs::metadata(&entry.path).is_ok_and(|meta| meta.is_dir()) {
        entry.is_dir = true;
        entry.kind = fsops::kind_of(&entry.name.to_lowercase(), true);
    }
}
