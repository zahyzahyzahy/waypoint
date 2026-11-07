//! How a folder is shown: its view mode, columns, sorting and groups.

use std::borrow::Cow;
use chrono::{Datelike, Duration, Months, NaiveDate};

use crate::fsops::{self, Entry, FolderOrder, SortKey};

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum ViewMode {
    Details,
    Tree,
    List,
    Medium,
    Large,
    Huge,
}

/// How far one press of zoom moves along the scale.
pub const ZOOM_STEP: f32 = 0.055;
/// Up to here the zoom slider only stops at whole views; above it, it moves freely.
pub const ZOOM_SNAP_BELOW: f32 = 0.3;
pub const ZOOM_SNAP_STEP: f32 = 0.1;

/// Where a dragged zoom slider lands.
pub fn snap_zoom(zoom: f32) -> f32 {
    if zoom <= ZOOM_SNAP_BELOW {
        (zoom / ZOOM_SNAP_STEP).round() * ZOOM_SNAP_STEP
    } else {
        zoom
    }
}

impl ViewMode {
    /// Lays items out in a grid rather than as rows with columns.
    /// Where this view sits on the zoom scale from 0 to 1.
    pub fn zoom(self) -> f32 {
        match self {
            ViewMode::Details => 0.0,
            ViewMode::Tree => 0.1,
            ViewMode::List => 0.2,
            ViewMode::Medium => 0.3,
            ViewMode::Large => 0.65,
            ViewMode::Huge => 1.0,
        }
    }

    /// The view a position on the zoom scale falls in.
    pub fn at_zoom(zoom: f32) -> ViewMode {
        if zoom < 0.1 {
            ViewMode::Details
        } else if zoom < 0.2 {
            ViewMode::Tree
        } else if zoom < 0.3 {
            ViewMode::List
        } else if zoom < 0.65 {
            ViewMode::Medium
        } else if zoom < 1.0 {
            ViewMode::Large
        } else {
            ViewMode::Huge
        }
    }

    pub fn is_grid(self) -> bool {
        matches!(self, ViewMode::Medium | ViewMode::Large | ViewMode::Huge)
    }

    pub fn has_columns(self) -> bool {
        matches!(self, ViewMode::Details | ViewMode::Tree)
    }

    pub fn label(self) -> &'static str {
        match self {
            ViewMode::Details => "Details",
            ViewMode::Tree => "Tree",
            ViewMode::List => "List",
            ViewMode::Medium => "Medium icons",
            ViewMode::Large => "Large icons",
            ViewMode::Huge => "Extra large icons",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum ColumnKind {
    Name,
    Modified,
    Created,
    Accessed,
    Kind,
    Size,
    Folders,
    Files,
    Items,
    Location,
    Deleted,
    Original,
    FreeSpace,
    FileSystem,
    PercentFull,
    VolumeUsage,
    FolderUsage,
}

/// Columns anyone can add to a normal folder's listing.
pub const OPTIONAL_COLUMNS: &[ColumnKind] = &[
    ColumnKind::Modified,
    ColumnKind::Created,
    ColumnKind::Accessed,
    ColumnKind::Kind,
    ColumnKind::Size,
    ColumnKind::Folders,
    ColumnKind::Files,
    ColumnKind::Items,
    ColumnKind::FolderUsage,
    ColumnKind::VolumeUsage,
];

impl ColumnKind {
    pub fn label(self) -> &'static str {
        match self {
            ColumnKind::Name => "Name",
            ColumnKind::Modified => "Date modified",
            ColumnKind::Created => "Date created",
            ColumnKind::Accessed => "Date accessed",
            ColumnKind::Kind => "Type",
            ColumnKind::Size => "Size",
            ColumnKind::Folders => "Folders",
            ColumnKind::Files => "Files",
            ColumnKind::Items => "Items",
            ColumnKind::Location => "Location",
            ColumnKind::Deleted => "Date deleted",
            ColumnKind::Original => "Original location",
            ColumnKind::FreeSpace => "Free space",
            ColumnKind::FileSystem => "File system",
            ColumnKind::PercentFull => "Full",
            ColumnKind::VolumeUsage => "Share of drive",
            ColumnKind::FolderUsage => "Share of folder",
        }
    }

    /// Its share of the list's width. Name takes whatever is left.
    pub fn default_width(self) -> f32 {
        match self {
            ColumnKind::Name => 0.0,
            ColumnKind::Modified | ColumnKind::Created | ColumnKind::Accessed | ColumnKind::Deleted => 0.15,
            ColumnKind::Kind | ColumnKind::FileSystem | ColumnKind::Size | ColumnKind::FreeSpace => 0.10,
            ColumnKind::Folders | ColumnKind::Files => 0.075,
            ColumnKind::Items => 0.15,
            ColumnKind::Location => 0.25,
            ColumnKind::Original => 0.40,
            ColumnKind::VolumeUsage | ColumnKind::FolderUsage => 0.15,
            ColumnKind::PercentFull => 0.40,
        }
    }

    pub fn right_aligned(self) -> bool {
        matches!(self, ColumnKind::Size | ColumnKind::FreeSpace)
    }

    pub fn sort_key(self) -> SortKey {
        match self {
            ColumnKind::Name | ColumnKind::Location => SortKey::Name,
            ColumnKind::Modified => SortKey::Modified,
            ColumnKind::Created => SortKey::Created,
            ColumnKind::Accessed => SortKey::Accessed,
            ColumnKind::Kind => SortKey::Kind,
            ColumnKind::Size | ColumnKind::VolumeUsage | ColumnKind::FolderUsage => SortKey::Size,
            ColumnKind::Folders | ColumnKind::Files | ColumnKind::Items => SortKey::Items,
            ColumnKind::Deleted => SortKey::Deleted,
            ColumnKind::Original => SortKey::Original,
            ColumnKind::FreeSpace => SortKey::FreeSpace,
            ColumnKind::FileSystem => SortKey::FileSystem,
            ColumnKind::PercentFull => SortKey::PercentFull,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub struct Column {
    pub kind: ColumnKind,
    /// A share of the list's width. Anything above 1 is a width in points from an older save.
    pub width: f32,
}

fn columns_of(kinds: &[ColumnKind]) -> Vec<Column> {
    kinds.iter().map(|&kind| Column { kind, width: kind.default_width() }).collect()
}

pub fn default_columns() -> Vec<Column> {
    columns_of(&[ColumnKind::Name, ColumnKind::Kind, ColumnKind::Modified, ColumnKind::Folders, ColumnKind::Files, ColumnKind::Size])
}

pub fn drive_columns() -> Vec<Column> {
    columns_of(&[ColumnKind::Name, ColumnKind::Kind, ColumnKind::FileSystem, ColumnKind::FreeSpace, ColumnKind::Size, ColumnKind::PercentFull])
}

pub fn trash_columns() -> Vec<Column> {
    columns_of(&[ColumnKind::Name, ColumnKind::Original, ColumnKind::Kind, ColumnKind::Size, ColumnKind::Deleted])
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum GroupKey {
    None,
    Name,
    Size,
    Modified,
    Created,
    Accessed,
    Kind,
    Items,
    Deleted,
    Original,
    FreeSpace,
    FileSystem,
    PercentFull,
}

#[derive(Clone, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub struct ViewSettings {
    pub mode: ViewMode,
    pub sort: SortKey,
    pub ascending: bool,
    pub folder_order: FolderOrder,
    pub group: GroupKey,
    pub columns: Vec<Column>,
    pub show_folders: bool,
    pub show_files: bool,
    /// Position on the zoom scale from 0 to 1, which also decides the view.
    #[serde(alias = "icon_zoom")]
    pub content_zoom: f32,
}

impl Default for ViewSettings {
    fn default() -> Self {
        ViewSettings {
            mode: ViewMode::Details,
            sort: SortKey::Name,
            ascending: true,
            folder_order: FolderOrder::First,
            group: GroupKey::None,
            columns: default_columns(),
            show_folders: true,
            show_files: true,
            content_zoom: 0.0,
        }
    }
}

const KB: u64 = 1024;
const MB: u64 = 1024 * KB;
const GB: u64 = 1024 * MB;

/// Each test runs in turn, so a date in the future counts as today and weeks start on Monday.
fn date_bucket(day: NaiveDate, today: NaiveDate) -> (i64, &'static str) {
    let monday = today - Duration::days(i64::from(today.weekday().num_days_from_monday()));
    let month_start = today.with_day(1).unwrap_or(today);
    let last_month_start = month_start.checked_sub_months(Months::new(1)).unwrap_or(month_start);
    let year_start = today.with_ordinal(1).unwrap_or(today);
    let last_year_start = year_start.checked_sub_months(Months::new(12)).unwrap_or(year_start);
    if day >= today {
        (0, "Today")
    } else if day >= today - Duration::days(1) {
        (1, "Yesterday")
    } else if day >= monday {
        (2, "This week")
    } else if day >= monday - Duration::days(7) {
        (3, "Last week")
    } else if day >= month_start {
        (4, "This month")
    } else if day >= last_month_start {
        (5, "Last month")
    } else if day >= year_start {
        (6, "This year")
    } else if day >= last_year_start {
        (7, "Last year")
    } else {
        (8, "Older")
    }
}

#[cfg(test)]
fn date_group(time: Option<std::time::SystemTime>, today: NaiveDate) -> (i64, Cow<'static, str>) {
    date_group_at(time, today, *chrono::Local::now().offset())
}

/// The same, with the time zone's offset worked out once for many items: asking the system for
/// each one's local time is what made grouping by date slow. (Across a change to or from summer time an
/// item from the other season may land an hour off, which only matters right at midnight.)
fn date_group_at(time: Option<std::time::SystemTime>, today: NaiveDate, offset: chrono::FixedOffset) -> (i64, Cow<'static, str>) {
    let Some(time) = time else { return (9, Cow::Borrowed("No date")) };
    let date = chrono::DateTime::<chrono::Utc>::from(time).with_timezone(&offset);
    let (rank, label) = date_bucket(date.date_naive(), today);
    (rank, Cow::Borrowed(label))
}

/// Which group an item belongs to, and where that group sits among the others. Most labels are
/// fixed text, which costs nothing per item.
#[cfg(test)]
pub fn group_of(entry: &Entry, key: GroupKey, today: NaiveDate) -> (i64, Cow<'static, str>) {
    group_of_at(entry, key, today, *chrono::Local::now().offset())
}

/// The same, with the local time zone's offset given (it's the same for every item in a list).
pub fn group_of_at(entry: &Entry, key: GroupKey, today: NaiveDate, offset: chrono::FixedOffset) -> (i64, Cow<'static, str>) {
    let date_group = |time, today| date_group_at(time, today, offset);
    let bucket = |rank: i64, label: &'static str| (rank, Cow::Borrowed(label));
    match key {
        GroupKey::None => bucket(0, ""),
        GroupKey::Name => match entry.name.bytes().next().map(|b| b.to_ascii_uppercase()) {
            Some(b'0'..=b'9') => bucket(0, "0 to 9"),
            Some(b'A'..=b'H') => bucket(1, "A to H"),
            Some(b'I'..=b'P') => bucket(2, "I to P"),
            Some(b'Q'..=b'Z') => bucket(3, "Q to Z"),
            _ => bucket(4, "Other"),
        },
        GroupKey::Size => {
            if entry.is_dir && entry.stats.is_none() && entry.drive.is_none() {
                return bucket(9, "Not known yet");
            }
            match entry.effective_size() {
                0 => bucket(0, "Empty"),
                s if s < 16 * KB => bucket(1, "Very small (under 16 KB)"),
                s if s < MB => bucket(2, "Small (under 1 MB)"),
                s if s < 128 * MB => bucket(3, "Medium (under 128 MB)"),
                s if s < GB => bucket(4, "Large (under 1 GB)"),
                s if s < 4 * GB => bucket(5, "Very large (under 4 GB)"),
                _ => bucket(6, "Enormous (4 GB and over)"),
            }
        }
        GroupKey::Modified => date_group(entry.modified, today),
        GroupKey::Created => date_group(entry.created, today),
        GroupKey::Accessed => date_group(entry.accessed, today),
        GroupKey::Deleted => date_group(entry.deleted, today),
        GroupKey::Kind => {
            if entry.is_dir {
                bucket(0, "Folders")
            } else if entry.extension().is_empty() {
                bucket(2, "No extension")
            } else {
                (1, Cow::Owned(format!("{} files", entry.extension().to_uppercase())))
            }
        }
        GroupKey::Items => {
            if entry.stats.is_none() {
                return bucket(9, "Not a folder, or not known yet");
            }
            match entry.item_count() {
                0 => bucket(0, "Empty"),
                n if n < 10 => bucket(1, "A few (under 10)"),
                n if n < 100 => bucket(2, "Dozens (under 100)"),
                n if n < 1000 => bucket(3, "Hundreds"),
                n if n < 10000 => bucket(4, "Thousands"),
                n if n < 100000 => bucket(5, "Tens of thousands"),
                n if n < 1000000 => bucket(6, "Hundreds of thousands"),
                _ => bucket(7, "Millions"),
            }
        }
        GroupKey::Original => (0, entry.original.clone().map_or(Cow::Borrowed("Unknown"), Cow::Owned)),
        GroupKey::FreeSpace => match &entry.drive {
            Some(drive) => {
                let tens = 100u64.saturating_sub(drive.percent_full()) / 10 * 10;
                (tens as i64, Cow::Owned(format!("{tens}% or more free")))
            }
            None => bucket(999, "Unknown"),
        },
        GroupKey::FileSystem => (0, entry.drive.as_ref().map_or(Cow::Borrowed("Unknown"), |d| Cow::Owned(d.file_system.clone()))),
        GroupKey::PercentFull => match &entry.drive {
            Some(drive) => {
                let tens = drive.percent_full() / 10 * 10;
                (tens as i64, Cow::Owned(format!("{tens}% or more full")))
            }
            None => bucket(999, "Unknown"),
        },
    }
}

/// What a column shows when there's nothing to count.
const NOTHING: &str = "--";

fn count_text(count: u64) -> String {
    if count == 0 {
        NOTHING.to_owned()
    } else {
        fsops::format_count(count)
    }
}

/// The text a column shows for an item. Share-of bars are drawn separately.
pub fn cell_text(entry: &Entry, kind: ColumnKind) -> String {
    match kind {
        ColumnKind::Name => entry.name.clone(),
        ColumnKind::Modified => fsops::format_date(entry.modified),
        ColumnKind::Created => fsops::format_date(entry.created),
        ColumnKind::Accessed => fsops::format_date(entry.accessed),
        ColumnKind::Deleted => fsops::format_date(entry.deleted),
        ColumnKind::Kind => entry.kind_label(),
        ColumnKind::Size => {
            if entry.is_dir && entry.drive.is_none() && entry.effective_size() == 0 {
                NOTHING.to_owned()
            } else {
                let size = fsops::format_size(entry.effective_size());
                if entry.stats.is_some_and(|s| s.unreadable > 0) { format!("~{size}") } else { size }
            }
        }
        ColumnKind::Folders => count_text(entry.stats.map_or(0, |s| s.folders)),
        ColumnKind::Files => count_text(entry.stats.map_or(0, |s| s.files)),
        ColumnKind::Items => count_text(entry.stats.map_or(0, |s| s.files + s.folders)),
        ColumnKind::Location => match &entry.location {
            Some(location) if location.is_empty() => ".".to_owned(),
            Some(location) => location.clone(),
            None => String::new(),
        },
        ColumnKind::Original => entry.original.clone().unwrap_or_default(),
        ColumnKind::FreeSpace => entry.drive.as_ref().map_or_else(String::new, |d| fsops::format_size(d.free)),
        ColumnKind::FileSystem => entry.drive.as_ref().map_or_else(String::new, |d| d.file_system.clone()),
        ColumnKind::PercentFull | ColumnKind::VolumeUsage | ColumnKind::FolderUsage => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fsops::Kind;
    use std::path::PathBuf;
    use std::time::{Duration, SystemTime};

    fn file(name: &str, size: u64) -> Entry {
        let mut entry = Entry::virtual_item(name.to_owned(), PathBuf::from(name), false, Kind::Other);
        entry.size = size;
        entry
    }

    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 11, 5).unwrap() // A Thursday.
    }

    #[test]
    fn size_groups_follow_the_size() {
        assert_eq!(group_of(&file("a", 0), GroupKey::Size, today()).1, "Empty");
        assert_eq!(group_of(&file("a", 5 * KB), GroupKey::Size, today()).0, 1);
        assert_eq!(group_of(&file("a", 5 * GB), GroupKey::Size, today()).0, 6);
    }

    #[test]
    fn a_folder_of_unknown_size_says_so() {
        let folder = Entry::virtual_item("f".to_owned(), PathBuf::from("f"), true, Kind::Folder);
        assert_eq!(group_of(&folder, GroupKey::Size, today()).1, "Not known yet");
        assert_eq!(cell_text(&folder, ColumnKind::Size), "--");
        assert_eq!(cell_text(&folder, ColumnKind::Files), "--");
    }

    #[test]
    fn name_groups_go_by_first_letter() {
        assert_eq!(group_of(&file("Zebra", 0), GroupKey::Name, today()).1, "Q to Z");
        assert_eq!(group_of(&file("9lives", 0), GroupKey::Name, today()).1, "0 to 9");
        assert_eq!(group_of(&file("_x", 0), GroupKey::Name, today()).1, "Other");
    }

    #[test]
    fn date_groups_read_naturally() {
        let now = SystemTime::now();
        let today_here: NaiveDate = chrono::DateTime::<chrono::Local>::from(now).date_naive();
        let days = |n: u64| Some(now - Duration::from_secs(n * 86_400));
        assert_eq!(date_group(days(0), today_here).1, "Today");
        assert_eq!(date_group(days(1), today_here).1, "Yesterday");
        assert_eq!(date_group(days(800), today_here).1, "Older");
        assert_eq!(date_group(None, today_here).1, "No date");
    }

    #[test]
    fn date_groups_follow_the_ladder() {
        let day = |m: u32, d: u32| NaiveDate::from_ymd_opt(2026, m, d).unwrap();
        let bucket = |date: NaiveDate| date_bucket(date, today()).1;
        assert_eq!(bucket(day(11, 6)), "Today");
        assert_eq!(bucket(day(11, 5)), "Today");
        assert_eq!(bucket(day(11, 4)), "Yesterday");
        assert_eq!(bucket(day(11, 2)), "This week");
        assert_eq!(bucket(day(11, 1)), "Last week");
        assert_eq!(bucket(day(10, 26)), "Last week");
        assert_eq!(bucket(day(10, 25)), "Last month");
        assert_eq!(bucket(day(9, 30)), "This year");
        assert_eq!(bucket(NaiveDate::from_ymd_opt(2025, 1, 1).unwrap()), "Last year");
        assert_eq!(bucket(NaiveDate::from_ymd_opt(2024, 12, 31).unwrap()), "Older");
    }

    #[test]
    fn a_date_early_in_january_can_be_last_month() {
        let january = NaiveDate::from_ymd_opt(2026, 1, 20).unwrap(); // A Tuesday.
        assert_eq!(date_bucket(NaiveDate::from_ymd_opt(2025, 12, 10).unwrap(), january).1, "Last month");
    }

    #[test]
    fn the_zoom_scale_passes_through_every_view() {
        for mode in [ViewMode::Details, ViewMode::Tree, ViewMode::List, ViewMode::Medium, ViewMode::Large, ViewMode::Huge] {
            assert_eq!(ViewMode::at_zoom(mode.zoom()), mode);
        }
        assert_eq!(ViewMode::at_zoom(0.3 - ZOOM_STEP), ViewMode::List);
        assert_eq!(ViewMode::at_zoom(snap_zoom(0.04)), ViewMode::Details);
        assert_eq!(ViewMode::at_zoom(snap_zoom(0.12)), ViewMode::Tree);
        assert_eq!(ViewMode::at_zoom(snap_zoom(0.22)), ViewMode::List);
        assert_eq!(ViewMode::at_zoom(snap_zoom(0.27)), ViewMode::Medium);
        assert_eq!(snap_zoom(0.5), 0.5);
    }

    #[test]
    fn type_groups_use_the_extension() {
        assert_eq!(group_of(&file("a.PNG", 0), GroupKey::Kind, today()).1, "PNG files");
        assert_eq!(group_of(&file("README", 0), GroupKey::Kind, today()).1, "No extension");
    }
}
