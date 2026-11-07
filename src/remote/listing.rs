//! Reading what servers say is in a folder: `ls -l` style lines (FTP and SFTP), Windows servers'
//! FTP lines, and the XML of WebDAV and S3.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::Item;

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];

/// Days from 1970-01-01 to a date (proleptic Gregorian).
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year - era * 400;
    let month = i64::from(month);
    let of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + i64::from(day) - 1;
    let of_era_days = of_era * 365 + of_era / 4 - of_era / 100 + of_year;
    era * 146_097 + of_era_days - 719_468
}

/// A UTC date and time as a moment, if it makes sense.
pub fn moment(year: i64, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> Option<SystemTime> {
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let seconds = days_from_civil(year, month, day) * 86_400 + i64::from(hour) * 3600 + i64::from(minute) * 60 + i64::from(second);
    u64::try_from(seconds).ok().map(|seconds| UNIX_EPOCH + Duration::from_secs(seconds))
}

fn month_of(name: &str) -> Option<u32> {
    let name = name.to_ascii_lowercase();
    MONTHS.iter().position(|month| name.starts_with(month)).map(|at| at as u32 + 1)
}

fn current_year() -> i64 {
    let days = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() / 86_400) as i64;
    // Close enough: only used to give "Nov 7 15:21" a year.
    1970 + (days * 400 / 146_097)
}

/// One line of `ls -l` (most FTP servers, and OpenSSH's sftp), or of a Windows FTP server. None
/// for anything else (totals, blank lines, the folder itself and its parent).
pub fn ls_line(line: &str) -> Option<Item> {
    let line = line.trim_end_matches(['\r', '\n']);
    let fields: Vec<&str> = line.split_whitespace().collect();
    if fields.is_empty() {
        return None;
    }
    // Windows servers: "11-07-26  03:21PM       <DIR>          Projects".
    // Only an exact date ("11-07-26" or "11-07-2026") counts: Unix lines start "-r--r--r--" too.
    let dos_date = |text: &str| {
        let parts: Vec<&str> = text.split('-').collect();
        parts.len() == 3 && parts[0].len() == 2 && parts[1].len() == 2 && matches!(parts[2].len(), 2 | 4) && parts.iter().all(|part| part.bytes().all(|b| b.is_ascii_digit()))
    };
    if dos_date(fields[0]) && fields.len() >= 4 {
        let mut parts = fields[0].split('-').filter_map(|part| part.parse::<i64>().ok());
        let (month, day, year) = (parts.next()?, parts.next()?, parts.next()?);
        let year = if year < 100 { if year < 70 { 2000 + year } else { 1900 + year } } else { year };
        let time = fields[1];
        let (clock, afternoon) = (time.trim_end_matches(|c: char| c.is_ascii_alphabetic()), time.to_ascii_uppercase().ends_with("PM"));
        let (hour, minute) = clock.split_once(':')?;
        let mut hour: u32 = hour.parse().ok()?;
        if afternoon && hour < 12 {
            hour += 12;
        } else if !afternoon && time.to_ascii_uppercase().ends_with("AM") && hour == 12 {
            hour = 0;
        }
        let is_dir = fields[2].eq_ignore_ascii_case("<DIR>");
        let size = if is_dir { 0 } else { fields[2].parse().ok()? };
        let name = rest_after(line, 3)?;
        return named(Item { name, is_dir, size, modified: moment(year, month as u32, day as u32, hour, minute.parse().ok()?, 0), is_link: false });
    }
    if fields.len() < 9 {
        return None;
    }
    let mode = fields[0];
    let kind = mode.chars().next()?;
    if !matches!(kind, '-' | 'd' | 'l') || mode.len() < 10 {
        return None;
    }
    let size: u64 = fields[4].parse().ok()?;
    let month = month_of(fields[5])?;
    let day: u32 = fields[6].parse().ok()?;
    let (year, hour, minute) = match fields[7].split_once(':') {
        Some((hour, minute)) => {
            let mut year = current_year();
            let (hour, minute) = (hour.parse().ok()?, minute.parse().ok()?);
            // "Nov 7 15:21" is within the last six months; a date after today is last year's.
            if moment(year, month, day, hour, minute, 0).is_some_and(|when| when > SystemTime::now() + Duration::from_secs(86_400 * 2)) {
                year -= 1;
            }
            (year, hour, minute)
        }
        None => (fields[7].parse().ok()?, 0, 0),
    };
    let mut name = rest_after(line, 8)?;
    if kind == 'l' {
        if let Some((link, _)) = name.split_once(" -> ") {
            name = link.to_owned();
        }
    }
    named(Item { name, is_dir: kind == 'd', size, modified: moment(year, month, day, hour, minute, 0), is_link: kind == 'l' })
}

fn named(item: Item) -> Option<Item> {
    (!matches!(item.name.as_str(), "" | "." | "..")).then_some(item)
}

/// What's left of a line after its first `count` fields, keeping spaces inside the name.
fn rest_after(line: &str, count: usize) -> Option<String> {
    let mut rest = line.trim_start();
    for _ in 0..count {
        let end = rest.find(char::is_whitespace)?;
        rest = rest[end..].trim_start();
    }
    Some(rest.to_owned())
}

/// The text inside every element called `name` (whatever its namespace prefix) in `xml`.
pub fn elements<'a>(xml: &'a str, name: &str) -> Vec<&'a str> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(open) = xml[at..].find('<').map(|offset| at + offset) {
        let tag_end = match xml[open..].find('>') {
            Some(offset) => open + offset,
            None => break,
        };
        let tag = &xml[open + 1..tag_end];
        at = tag_end + 1;
        if tag.starts_with('/') || tag.starts_with('?') || tag.starts_with('!') {
            continue;
        }
        let tag_name = tag.split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or("");
        let local = tag_name.rsplit(':').next().unwrap_or(tag_name);
        if local != name {
            continue;
        }
        if tag.ends_with('/') {
            found.push("");
            continue;
        }
        // The matching end, by its full name.
        let close = format!("</{tag_name}>");
        if let Some(offset) = xml[at..].find(&close) {
            found.push(&xml[at..at + offset]);
            at += offset + close.len();
        }
    }
    found
}

/// The first such element's text, with XML's escapes undone.
pub fn element(xml: &str, name: &str) -> Option<String> {
    elements(xml, name).first().map(|text| unescape(text.trim()))
}

pub fn unescape(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let Some(end) = rest[..rest.len().min(12)].find(';') else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let name = &rest[1..end];
        let decoded = match name {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "amp" => Some('&'),
            _ => name
                .strip_prefix("#x")
                .or_else(|| name.strip_prefix("#X"))
                .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                .or_else(|| name.strip_prefix('#').and_then(|number| number.parse().ok()))
                .and_then(char::from_u32),
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// "Sat, 07 Nov 2026 15:21:41 GMT", as WebDAV gives times.
pub fn http_date(text: &str) -> Option<SystemTime> {
    let fields: Vec<&str> = text.split_whitespace().collect();
    let [_, day, month, year, clock, ..] = fields.as_slice() else { return None };
    let mut clock = clock.split(':').filter_map(|part| part.parse::<u32>().ok());
    moment(year.parse().ok()?, month_of(month)?, day.parse().ok()?, clock.next()?, clock.next()?, clock.next().unwrap_or(0))
}

/// "2026-11-07T15:21:41.000Z", as S3 gives times.
pub fn iso_date(text: &str) -> Option<SystemTime> {
    let (date, time) = text.split_once('T')?;
    let mut date = date.split('-').filter_map(|part| part.parse::<i64>().ok());
    let mut time = time.trim_end_matches('Z').split([':', '.']).filter_map(|part| part.parse::<u32>().ok());
    moment(date.next()?, date.next()? as u32, date.next()? as u32, time.next()?, time.next()?, time.next().unwrap_or(0))
}

/// Undoes %XX in a WebDAV address.
pub fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' && at + 2 < bytes.len() {
            if let Ok(byte) = u8::from_str_radix(std::str::from_utf8(&bytes[at + 1..at + 3]).unwrap_or(""), 16) {
                out.push(byte);
                at += 3;
                continue;
            }
        }
        out.push(bytes[at]);
        at += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ls_lines_from_unix_and_windows_servers() {
        let file = ls_line("-rw-r--r--    1 1000     1000         2048 Jan 07  2024 my report (v2).pdf").unwrap();
        assert_eq!((file.name.as_str(), file.size, file.is_dir), ("my report (v2).pdf", 2048, false));
        assert_eq!(file.modified, moment(2024, 1, 7, 0, 0, 0));
        let folder = ls_line("drwxr-xr-x 2 1001 users 4096 Nov  7 15:22 Photos").unwrap();
        assert!(folder.is_dir && folder.modified.is_some());
        let link = ls_line("lrwxrwxrwx 1 root root 7 Mar 1 2020 latest -> v2.0").unwrap();
        assert_eq!((link.name.as_str(), link.is_link), ("latest", true));
        assert!(ls_line("total 12").is_none());
        // Read-only items are listed, not taken for a Windows server's lines.
        let locked = ls_line("-r--r--r--    1 1000     1000          512 Mar 03  2025 locked.pdf").unwrap();
        assert_eq!((locked.name.as_str(), locked.size), ("locked.pdf", 512));
        assert!(ls_line("dr-xr-xr-x 2 0 0 4096 Jan 01  2024 system").unwrap().is_dir);
        assert!(ls_line("drwx------ 2 1001 users 4096 Nov  7 15:22 .").is_none());
        let dos = ls_line("11-07-26  03:21PM       <DIR>          Projects 2026").unwrap();
        assert_eq!((dos.name.as_str(), dos.is_dir), ("Projects 2026", true));
        assert_eq!(dos.modified, moment(2026, 11, 7, 15, 21, 0));
        let dos_file = ls_line("01-02-24  12:05AM                 1234 notes.txt").unwrap();
        assert_eq!((dos_file.size, dos_file.modified), (1234, moment(2024, 1, 2, 0, 5, 0)));
    }

    #[test]
    fn xml_and_dates() {
        let xml = r#"<D:multistatus xmlns:D="DAV:"><D:response><D:href>/a%20b/</D:href><lp1:resourcetype><D:collection/></lp1:resourcetype></D:response><D:response><D:href>/x&amp;y.txt</D:href><lp1:getcontentlength>6</lp1:getcontentlength></D:response></D:multistatus>"#;
        let responses = elements(xml, "response");
        assert_eq!(responses.len(), 2);
        assert_eq!(element(responses[0], "href").as_deref(), Some("/a%20b/"));
        assert_eq!(elements(responses[0], "collection"), [""]);
        assert_eq!(element(responses[1], "href").as_deref(), Some("/x&y.txt"));
        assert_eq!(percent_decode("/a%20b/%C3%A9"), "/a b/é");
        assert_eq!(unescape("&#34;x&#x26;y&amp;z & w"), "\"x&y&z & w");
        assert_eq!(http_date("Sat, 07 Nov 2026 15:21:41 GMT"), moment(2026, 11, 7, 15, 21, 41));
        assert_eq!(iso_date("2026-11-07T15:21:41.000Z"), moment(2026, 11, 7, 15, 21, 41));
        assert_eq!(moment(1970, 1, 1, 0, 0, 0), Some(UNIX_EPOCH));
        assert_eq!(moment(2000, 3, 1, 0, 0, 0), Some(UNIX_EPOCH + Duration::from_secs(951_868_800)));
    }
}
