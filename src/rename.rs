//! Find and replace across many names, with a live preview.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use regex::{NoExpand, Regex, RegexBuilder};

use crate::fsextra::{self, RenameSource};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NameScope {
    NameAndExtension,
    NameOnly,
    ExtensionOnly,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TextFormat {
    Keep,
    Lower,
    Upper,
    /// Every Word Starts With A Capital.
    Title,
    /// Only the first letter is a capital.
    Sentence,
}

#[derive(Clone, PartialEq, Debug)]
pub struct FindReplace {
    pub find: String,
    pub replace: String,
    pub regex: bool,
    pub match_case: bool,
    /// Every match in a name rather than only the first.
    pub all: bool,
    pub scope: NameScope,
    pub format: TextFormat,
    /// Fills in `${}` with a counter.
    pub number: bool,
    pub skip_folders: bool,
    pub skip_files: bool,
}

impl Default for FindReplace {
    fn default() -> Self {
        FindReplace {
            find: String::new(),
            replace: String::new(),
            regex: false,
            match_case: false,
            all: true,
            scope: NameScope::NameAndExtension,
            format: TextFormat::Keep,
            number: false,
            skip_folders: false,
            skip_files: false,
        }
    }
}

/// One line of the preview. `new_name` is the same as the old one when nothing changes.
pub struct PreviewRow {
    pub path: PathBuf,
    pub new_name: String,
}

pub struct Preview {
    pub rows: Vec<PreviewRow>,
    /// Only the names that change.
    pub plan: Vec<(PathBuf, String)>,
    pub problem: Option<String>,
}

fn compile(options: &FindReplace) -> Result<Option<Regex>, String> {
    if options.find.is_empty() {
        return Ok(None);
    }
    let pattern = if options.regex { options.find.clone() } else { regex::escape(&options.find) };
    RegexBuilder::new(&pattern)
        .case_insensitive(!options.match_case)
        .size_limit(1 << 20)
        .build()
        .map(Some)
        .map_err(|_| "That search pattern isn't valid yet.".to_owned())
}

/// `${}`, `${start=10}`, `${increment=2}` and `${padding=3}` become a number. Anything else in the
/// braces is left alone, because `${1}` means the first group in a pattern.
fn fill_numbers(text: &str, index: u64) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find("${") {
        out.push_str(&rest[..open]);
        let inner_start = open + 2;
        let Some(close) = rest[inner_start..].find('}') else {
            rest = &rest[open..];
            break;
        };
        let inner = &rest[inner_start..inner_start + close];
        match number_for(inner, index) {
            Some(number) => out.push_str(&number),
            None => out.push_str(&rest[open..=inner_start + close]),
        }
        rest = &rest[inner_start + close + 1..];
    }
    out.push_str(rest);
    out
}

fn number_for(inner: &str, index: u64) -> Option<String> {
    let (mut start, mut increment, mut padding) = (1_u64, 1_u64, 0_usize);
    for part in inner.split(',').map(str::trim).filter(|part| !part.is_empty()) {
        let (name, value) = part.split_once('=')?;
        match name.trim() {
            "start" => start = value.trim().parse().ok()?,
            "increment" => increment = value.trim().parse().ok()?,
            "padding" => padding = value.trim().parse().ok()?,
            _ => return None,
        }
    }
    let number = start.saturating_add(increment.saturating_mul(index));
    Some(format!("{number:0padding$}"))
}

/// `$YYYY`, `$YY`, `$MM`, `$DD`, `$hh`, `$mm` and `$ss` become parts of the date the file was created.
fn fill_dates(text: &str, created: Option<SystemTime>) -> String {
    if !text.contains('$') {
        return text.to_owned();
    }
    let Some(created) = created else { return text.to_owned() };
    let date: chrono::DateTime<chrono::Local> = created.into();
    let mut out = text.to_owned();
    for (token, format) in [("$YYYY", "%Y"), ("$YY", "%y"), ("$MM", "%m"), ("$DD", "%d"), ("$hh", "%H"), ("$mm", "%M"), ("$ss", "%S")] {
        if out.contains(token) {
            out = out.replace(token, &date.format(format).to_string());
        }
    }
    out
}

fn format_text(text: &str, format: TextFormat) -> String {
    match format {
        TextFormat::Keep => text.to_owned(),
        TextFormat::Lower => text.to_lowercase(),
        TextFormat::Upper => text.to_uppercase(),
        TextFormat::Title => {
            let mut out = String::with_capacity(text.len());
            let mut at_start = true;
            for c in text.chars() {
                if at_start {
                    out.extend(c.to_uppercase());
                } else {
                    out.extend(c.to_lowercase());
                }
                at_start = !c.is_alphanumeric() && c != '\'';
            }
            out
        }
        TextFormat::Sentence => {
            let mut chars = text.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars.flat_map(char::to_lowercase)).collect(),
                None => String::new(),
            }
        }
    }
}

fn replace_in(text: &str, pattern: &Regex, replacement: &str, options: &FindReplace) -> String {
    let limit = usize::from(!options.all);
    if options.regex {
        pattern.replacen(text, limit, replacement).into_owned()
    } else {
        pattern.replacen(text, limit, NoExpand(replacement)).into_owned()
    }
}

/// The new name for one item.
fn new_name(path: &Path, pattern: Option<&Regex>, replacement: &str, options: &FindReplace) -> String {
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let stem = path.file_stem().map_or_else(|| name.clone(), |stem| stem.to_string_lossy().into_owned());
    let extension = path.extension().map(|extension| extension.to_string_lossy().into_owned());
    let change = |text: &str| {
        let replaced = pattern.map_or_else(|| text.to_owned(), |pattern| replace_in(text, pattern, replacement, options));
        format_text(&replaced, options.format)
    };
    match options.scope {
        NameScope::NameAndExtension => change(&name),
        NameScope::NameOnly => match extension {
            Some(extension) => format!("{}.{extension}", change(&stem)),
            None => change(&stem),
        },
        NameScope::ExtensionOnly => match extension {
            Some(extension) => {
                let changed = change(&extension);
                if changed.is_empty() { stem } else { format!("{stem}.{changed}") }
            }
            None => name,
        },
    }
}

/// Works out every name. A number only counts up on the items that actually match.
pub fn preview(sources: &[RenameSource], options: &FindReplace) -> Preview {
    let pattern = match compile(options) {
        Ok(pattern) => pattern,
        Err(problem) => return Preview { rows: Vec::new(), plan: Vec::new(), problem: Some(problem) },
    };
    let mut rows = Vec::with_capacity(sources.len());
    let mut plan = Vec::new();
    let mut counter = 0;
    for source in sources {
        let is_dir = source.path.is_dir();
        let old = source.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if (is_dir && options.skip_folders) || (!is_dir && options.skip_files) {
            rows.push(PreviewRow { path: source.path.clone(), new_name: old });
            continue;
        }
        let dated = fill_dates(&options.replace, source.created);
        let replacement = if options.number { fill_numbers(&dated, counter) } else { dated };
        let name = new_name(&source.path, pattern.as_ref(), &replacement, options);
        if name != old {
            counter += 1;
            plan.push((source.path.clone(), name.clone()));
        }
        rows.push(PreviewRow { path: source.path.clone(), new_name: name });
    }
    let problem = fsextra::check_plan(&plan).err();
    Preview { rows, plan, problem }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sandbox(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("waypoint-rename-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sources(dir: &Path, names: &[&str]) -> Vec<RenameSource> {
        names
            .iter()
            .map(|name| {
                let path = dir.join(name);
                std::fs::write(&path, "x").unwrap();
                RenameSource { path, created: None, modified: None }
            })
            .collect()
    }

    fn names(preview: &Preview) -> Vec<String> {
        preview.rows.iter().map(|row| row.new_name.clone()).collect()
    }

    fn opts(find: &str, replace: &str) -> FindReplace {
        FindReplace { find: find.to_owned(), replace: replace.to_owned(), ..FindReplace::default() }
    }

    #[test]
    fn plain_text_is_replaced_and_isnt_treated_as_a_pattern() {
        let dir = sandbox("plain");
        let list = sources(&dir, &["a.b file.txt", "axb file.txt"]);
        let result = preview(&list, &opts("a.b", "$1"));
        assert_eq!(names(&result), ["$1 file.txt", "axb file.txt"]);
        assert_eq!(result.plan.len(), 1);
    }

    #[test]
    fn case_and_first_match_options_are_respected() {
        let dir = sandbox("case");
        let list = sources(&dir, &["Cat cat.txt"]);
        assert_eq!(names(&preview(&list, &opts("cat", "dog"))), ["dog dog.txt"]);
        let exact = FindReplace { match_case: true, ..opts("cat", "dog") };
        assert_eq!(names(&preview(&list, &exact)), ["Cat dog.txt"]);
        let first = FindReplace { all: false, ..opts("cat", "dog") };
        assert_eq!(names(&preview(&list, &first)), ["dog cat.txt"]);
    }

    #[test]
    fn patterns_can_rearrange_groups() {
        let dir = sandbox("regex");
        let list = sources(&dir, &["2026-photo.jpg"]);
        let swap = FindReplace { regex: true, ..opts(r"(\d+)-(\w+)", "${2}_$1") };
        assert_eq!(names(&preview(&list, &swap)), ["photo_2026.jpg"]);
        let broken = FindReplace { regex: true, ..opts("(", "x") };
        assert!(preview(&list, &broken).problem.is_some());
    }

    #[test]
    fn only_the_chosen_part_of_the_name_changes() {
        let dir = sandbox("scope");
        let list = sources(&dir, &["jpg.jpg"]);
        let name_only = FindReplace { scope: NameScope::NameOnly, ..opts("jpg", "x") };
        assert_eq!(names(&preview(&list, &name_only)), ["x.jpg"]);
        let extension = FindReplace { scope: NameScope::ExtensionOnly, ..opts("jpg", "png") };
        assert_eq!(names(&preview(&list, &extension)), ["jpg.png"]);
    }

    #[test]
    fn numbers_count_up_only_on_what_matches() {
        let dir = sandbox("numbers");
        let list = sources(&dir, &["a one.txt", "skip.txt", "a two.txt"]);
        let numbered = FindReplace { number: true, ..opts("a ", "${start=9,padding=2,increment=2} ") };
        assert_eq!(names(&preview(&list, &numbered)), ["09 one.txt", "skip.txt", "11 two.txt"]);
        // ${1} still belongs to the pattern.
        assert_eq!(fill_numbers("${1}", 0), "${1}");
        assert_eq!(fill_numbers("${", 0), "${");
    }

    #[test]
    fn letter_case_can_be_changed_without_searching() {
        let dir = sandbox("format");
        let list = sources(&dir, &["my HOLIDAY photo.jpg"]);
        let title = FindReplace { format: TextFormat::Title, scope: NameScope::NameOnly, ..FindReplace::default() };
        assert_eq!(names(&preview(&list, &title)), ["My Holiday Photo.jpg"]);
        let sentence = FindReplace { format: TextFormat::Sentence, scope: NameScope::NameOnly, ..FindReplace::default() };
        assert_eq!(names(&preview(&list, &sentence)), ["My holiday photo.jpg"]);
        let upper = FindReplace { format: TextFormat::Upper, scope: NameScope::NameOnly, ..FindReplace::default() };
        assert_eq!(names(&preview(&list, &upper)), ["MY HOLIDAY PHOTO.jpg"]);
    }

    #[test]
    fn dates_come_from_when_the_file_was_created() {
        let created = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(86_400 * 366);
        let year = fill_dates("$YYYY-$MM", Some(created));
        assert!(year.starts_with("1971-"), "{year}");
        assert_eq!(fill_dates("$YYYY", None), "$YYYY");
    }

    #[test]
    fn a_clash_with_another_file_stops_the_rename() {
        let dir = sandbox("clash");
        let list = sources(&dir, &["one.txt", "two.txt"]);
        assert!(preview(&list[..1], &opts("one", "two")).problem.is_some());
        // Both changing to the same name.
        assert!(preview(&list, &opts("one|two", "same")).problem.is_none());
        let same = FindReplace { regex: true, ..opts("one|two", "same") };
        assert!(preview(&list, &same).problem.is_some());
        // Swapping is fine, and changing only the letter case isn't a clash.
        let upper = FindReplace { format: TextFormat::Upper, ..FindReplace::default() };
        assert!(preview(&list, &upper).problem.is_none());
    }
}
