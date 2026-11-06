//! Reads CSV and TSV files into a table for the inspector. It streams the file and stops after a
//! set number of rows or bytes, so a huge file costs no more than a small one. Quoted fields may
//! hold delimiters, doubled quotes and line breaks; rows of the wrong length are padded or widen
//! the table rather than being refused.

use std::cmp::Ordering;
use std::io::{self, Read};

pub const MAX_ROWS: usize = 10_000;
pub const MAX_BYTES: u64 = 32 * 1024 * 1024;
pub const MAX_COLUMNS: usize = 256;
/// Bytes kept of any one cell.
const MAX_FIELD: usize = 4096;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cut {
    /// There were more rows than are read.
    Rows,
    /// The file was bigger than is read.
    Bytes,
}

#[derive(Debug, Default)]
pub struct Table {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
    /// Columns where every filled cell is a number, which sort as numbers.
    pub numeric: Vec<bool>,
    pub delimiter: u8,
    pub cut: Option<Cut>,
    /// Rows with more or fewer fields than the header.
    pub ragged: usize,
    /// Some columns past the limit were left out.
    pub columns_cut: bool,
    /// The file ended inside a quoted field.
    pub unclosed_quote: bool,
}

/// The delimiter to use: a tab for `.tsv`, otherwise whichever of `, ; tab |` the first line has
/// most of, outside quotes.
pub fn delimiter_for(name: &str, start: &[u8]) -> u8 {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".tsv") || lower.ends_with(".tab") {
        return b'\t';
    }
    let mut counts = [0usize; 4];
    let candidates = *b",;\t|";
    let mut quoted = false;
    for &byte in start.iter().take(64 * 1024) {
        match byte {
            b'"' => quoted = !quoted,
            b'\n' if !quoted => break,
            _ if !quoted => {
                if let Some(at) = candidates.iter().position(|&c| c == byte) {
                    counts[at] += 1;
                }
            }
            _ => {}
        }
    }
    let best = (0..4).max_by_key(|&at| (counts[at], std::cmp::Reverse(at))).unwrap_or(0);
    if counts[best] == 0 {
        b','
    } else {
        candidates[best]
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Start,
    Unquoted,
    Quoted,
    /// A quote inside a quoted field: either the end of it, or the first of a doubled quote.
    QuoteInQuoted,
}

struct Builder {
    table: Table,
    record: Vec<String>,
    field: Vec<u8>,
    field_cut: bool,
    max_rows: usize,
    /// How many fields the header had, which rows are compared with.
    header_width: usize,
    /// The row limit was reached; anything more means the table is cut short.
    full: bool,
}

impl Builder {
    fn end_field(&mut self) {
        let mut text = String::from_utf8_lossy(&self.field).into_owned();
        if self.field_cut {
            text.push('…');
        }
        self.field.clear();
        self.field_cut = false;
        if self.record.len() < MAX_COLUMNS {
            self.record.push(text);
        } else {
            self.table.columns_cut = true;
        }
    }

    fn end_record(&mut self) {
        let record = std::mem::take(&mut self.record);
        // A blank line isn't a row.
        if record.len() == 1 && record[0].is_empty() {
            return;
        }
        if self.table.headers.is_empty() {
            self.header_width = record.len();
            self.table.headers = record;
            return;
        }
        if record.len() != self.header_width {
            self.table.ragged += 1;
        }
        while self.table.headers.len() < record.len() {
            let number = self.table.headers.len() + 1;
            self.table.headers.push(format!("Column {number}"));
        }
        self.table.rows.push(record);
        if self.table.rows.len() >= self.max_rows {
            self.full = true;
        }
    }

    fn push_byte(&mut self, byte: u8) {
        if self.field.len() < MAX_FIELD {
            self.field.push(byte);
        } else {
            self.field_cut = true;
        }
    }
}

/// Reads a table, stopping after `max_rows` rows or `max_bytes` bytes. `keep_going` is asked now
/// and then, so a read nobody wants any more can stop early.
pub fn read(mut reader: impl Read, delimiter: u8, max_rows: usize, max_bytes: u64, keep_going: &dyn Fn() -> bool) -> io::Result<Table> {
    let mut builder = Builder {
        table: Table { delimiter, ..Table::default() },
        record: Vec::new(),
        field: Vec::new(),
        field_cut: false,
        max_rows: max_rows.max(1),
        header_width: 0,
        full: false,
    };
    let mut state = Field::Start;
    let mut buffer = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    let mut first = true;
    // A record just ended at a carriage return, so a line feed straight after is part of the same
    // break. A lone carriage return ends a record too, as in files from old Macs.
    let mut after_cr = false;
    'reading: loop {
        if !keep_going() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "no longer wanted"));
        }
        let room = (max_bytes - total).min(buffer.len() as u64) as usize;
        if room == 0 {
            if matches!(reader.read(&mut [0u8; 1]), Ok(0)) {
                break;
            }
            // Whatever was half read is dropped, rather than shown cut in two.
            builder.table.cut = Some(Cut::Bytes);
            builder.record.clear();
            builder.field.clear();
            state = Field::Start;
            break;
        }
        let count = match reader.read(&mut buffer[..room]) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        total += count as u64;
        let mut chunk = &buffer[..count];
        if first {
            chunk = chunk.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(chunk);
            first = false;
        }
        for &byte in chunk {
            if std::mem::take(&mut after_cr) && byte == b'\n' {
                continue;
            }
            if builder.full && state == Field::Start && builder.record.is_empty() && !matches!(byte, b'\r' | b'\n') {
                builder.table.cut = Some(Cut::Rows);
                break 'reading;
            }
            state = match (state, byte) {
                (Field::Start, b'"') => Field::Quoted,
                (Field::Start | Field::Unquoted | Field::QuoteInQuoted, b'\r') => {
                    builder.end_field();
                    builder.end_record();
                    after_cr = true;
                    Field::Start
                }
                (Field::Start | Field::Unquoted | Field::QuoteInQuoted, b'\n') => {
                    builder.end_field();
                    builder.end_record();
                    Field::Start
                }
                (Field::Start | Field::Unquoted | Field::QuoteInQuoted, _) if byte == delimiter => {
                    builder.end_field();
                    Field::Start
                }
                (Field::Quoted, b'"') => Field::QuoteInQuoted,
                (Field::Quoted, _) => {
                    builder.push_byte(byte);
                    Field::Quoted
                }
                (Field::QuoteInQuoted, b'"') => {
                    builder.push_byte(b'"');
                    Field::Quoted
                }
                // Text after a closing quote, or a quote in the middle of a plain field: kept as is.
                (Field::Start | Field::Unquoted | Field::QuoteInQuoted, _) => {
                    builder.push_byte(byte);
                    Field::Unquoted
                }
            };
        }
    }
    if state == Field::Quoted {
        builder.table.unclosed_quote = true;
    }
    if state != Field::Start || !builder.field.is_empty() || !builder.record.is_empty() {
        builder.end_field();
        builder.end_record();
    }
    let mut table = builder.table;
    let width = table.headers.len();
    for row in &mut table.rows {
        row.resize(width, String::new());
    }
    table.numeric = (0..width)
        .map(|column| {
            let mut filled = table.rows.iter().map(|row| row[column].trim()).filter(|cell| !cell.is_empty()).peekable();
            filled.peek().is_some() && filled.all(|cell| parse_number(cell).is_some())
        })
        .collect();
    Ok(table)
}

/// A cell as a number, allowing a sign, a currency symbol in front, a `%` after, and commas
/// between groups of three digits.
pub fn parse_number(text: &str) -> Option<f64> {
    let mut text = text.trim();
    let negative = text.starts_with('-');
    if negative || text.starts_with('+') {
        text = &text[1..];
    }
    for symbol in ['$', '€', '£', '¥'] {
        if let Some(rest) = text.strip_prefix(symbol) {
            text = rest;
            break;
        }
    }
    let text = text.strip_suffix('%').unwrap_or(text);
    if text.is_empty() || !text.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
        return None;
    }
    let plain = if text.contains(',') {
        let whole = text.split(['.', 'e', 'E']).next().unwrap_or("");
        let mut groups = whole.split(',');
        let lead = groups.next().unwrap_or("");
        let grouped = (1..=3).contains(&lead.len()) && groups.all(|group| group.len() == 3 && group.bytes().all(|b| b.is_ascii_digit()));
        if !grouped {
            return None;
        }
        text.replace(',', "")
    } else {
        text.to_owned()
    };
    if !plain.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'+' | b'-')) {
        return None;
    }
    let value: f64 = plain.parse().ok()?;
    value.is_finite().then_some(if negative { -value } else { value })
}

/// The rows to show, in order: only those with a cell containing `filter`, sorted by a column
/// if one is chosen. Empty cells always go last.
pub fn order(table: &Table, filter: &str, sort: Option<(usize, bool)>) -> Vec<u32> {
    let needle = filter.trim().to_lowercase();
    let mut rows: Vec<u32> = (0..table.rows.len() as u32)
        .filter(|&at| needle.is_empty() || table.rows[at as usize].iter().any(|cell| cell.to_lowercase().contains(&needle)))
        .collect();
    let Some((column, descending)) = sort.filter(|(column, _)| *column < table.headers.len()) else { return rows };
    let cell = |at: u32| table.rows[at as usize][column].trim();
    let flip = |ordering: Ordering| if descending { ordering.reverse() } else { ordering };
    if table.numeric.get(column).copied().unwrap_or(false) {
        let mut keyed: Vec<(Option<f64>, u32)> = rows.iter().map(|&at| (parse_number(cell(at)), at)).collect();
        keyed.sort_by(|a, b| match (a.0, b.0) {
            (Some(x), Some(y)) => flip(x.total_cmp(&y)),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        });
        rows = keyed.into_iter().map(|(_, at)| at).collect();
    } else {
        let mut keyed: Vec<(String, u32)> = rows.iter().map(|&at| (cell(at).to_lowercase(), at)).collect();
        keyed.sort_by(|a, b| match (a.0.is_empty(), b.0.is_empty()) {
            (false, false) => flip(crate::fsops::natural_cmp(&a.0, &b.0)),
            (false, true) => Ordering::Less,
            (true, false) => Ordering::Greater,
            (true, true) => Ordering::Equal,
        });
        rows = keyed.into_iter().map(|(_, at)| at).collect();
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(text: &str) -> Table {
        read(text.as_bytes(), delimiter_for("x.csv", text.as_bytes()), MAX_ROWS, MAX_BYTES, &|| true).unwrap()
    }

    #[test]
    fn reads_headers_rows_and_quoted_fields() {
        let t = table("name,note,amount\r\n\"Smith, J\",\"said \"\"hi\"\"\nthen left\",12\nLee,,3.5\n\n");
        assert_eq!(t.headers, ["name", "note", "amount"]);
        assert_eq!(t.rows.len(), 2);
        assert_eq!(t.rows[0], ["Smith, J", "said \"hi\"\nthen left", "12"]);
        assert_eq!(t.rows[1], ["Lee", "", "3.5"]);
        assert_eq!(t.numeric, [false, false, true]);
        assert_eq!((t.cut, t.ragged, t.unclosed_quote), (None, 0, false));
    }

    #[test]
    fn line_breaks_of_every_kind_end_rows() {
        let expected = [["1", "2"], ["3", "4"]];
        for text in ["a,b\r1,2\r3,4\r", "a,b\r\n1,2\r\n3,4\r\n", "a,b\n1,2\n3,4", "a,b\r\n1,2\r3,4\n"] {
            let t = table(text);
            assert_eq!(t.headers, ["a", "b"], "{text:?}");
            assert_eq!(t.rows, expected, "{text:?}");
            assert_eq!(t.ragged, 0, "{text:?}");
        }
        // A carriage return inside quotes is part of the cell; a blank line between is no row.
        let t = table("a,b\r\"x\ry\",2\r\r3,4");
        assert_eq!(t.rows, [["x\ry", "2"], ["3", "4"]]);
        let limited = read("a\r1\r2\r3\r".as_bytes(), b',', 2, MAX_BYTES, &|| true).unwrap();
        assert_eq!((limited.rows.len(), limited.cut), (2, Some(Cut::Rows)));
        let exact = read("a\r\n1\r\n2\r\n".as_bytes(), b',', 2, MAX_BYTES, &|| true).unwrap();
        assert_eq!((exact.rows.len(), exact.cut), (2, None));
    }

    #[test]
    fn finds_the_delimiter() {
        assert_eq!(delimiter_for("a.tsv", b"a,b,c"), b'\t');
        assert_eq!(delimiter_for("a.csv", b"a;b;c\n1,5;2"), b';');
        assert_eq!(delimiter_for("a.csv", b"\"x;y;z\",b\n"), b',');
        assert_eq!(delimiter_for("a.csv", b"one column"), b',');
        assert_eq!(delimiter_for("a.txt", b"a|b|c"), b'|');
        let t = table("a;b\n1;2\n");
        assert_eq!(t.rows[0], ["1", "2"]);
    }

    #[test]
    fn tolerates_malformed_rows() {
        let t = table("a,b\n1\n1,2,3,4\nx\"y,\"q\"z\n\"open,field\nmore");
        assert_eq!(t.headers, ["a", "b", "Column 3", "Column 4"]);
        assert_eq!(t.rows[0], ["1", "", "", ""]);
        assert_eq!(t.rows[1], ["1", "2", "3", "4"]);
        assert_eq!(t.rows[2][..2], ["x\"y", "qz"]);
        assert_eq!(t.rows[3][0], "open,field\nmore");
        assert!(t.unclosed_quote);
        assert_eq!(t.ragged, 3);
        let empty = table("");
        assert!(empty.headers.is_empty() && empty.rows.is_empty());
        let binary = read(&[0xFFu8, 0, 0xFE, b',', b'\n', 0x80][..], b',', 10, 100, &|| true).unwrap();
        assert_eq!(binary.headers.len(), 2);
    }

    #[test]
    fn stops_at_the_row_and_byte_limits() {
        let mut text = String::from("n,square\n");
        for n in 0..50 {
            text.push_str(&format!("{n},{}\n", n * n));
        }
        let rows = read(text.as_bytes(), b',', 20, MAX_BYTES, &|| true).unwrap();
        assert_eq!((rows.rows.len(), rows.cut), (20, Some(Cut::Rows)));
        let exact = read("a\n1\n2\n".as_bytes(), b',', 2, MAX_BYTES, &|| true).unwrap();
        assert_eq!((exact.rows.len(), exact.cut), (2, None));
        let bytes = read(text.as_bytes(), b',', MAX_ROWS, 40, &|| true).unwrap();
        assert_eq!(bytes.cut, Some(Cut::Bytes));
        assert!(bytes.rows.iter().all(|row| row[1].parse::<u32>().is_ok()));
        assert!(read(text.as_bytes(), b',', MAX_ROWS, MAX_BYTES, &|| false).is_err());
        let wide = format!("{}\n", vec!["c"; MAX_COLUMNS + 10].join(","));
        let wide = table(&wide);
        assert_eq!(wide.headers.len(), MAX_COLUMNS);
        assert!(wide.columns_cut);
        let long = table(&format!("a\n{}\n", "x".repeat(MAX_FIELD * 2)));
        assert_eq!(long.rows[0][0].chars().count(), MAX_FIELD + 1);
    }

    #[test]
    fn detects_numbers() {
        assert_eq!(parse_number(" 42 "), Some(42.0));
        assert_eq!(parse_number("-3.5e2"), Some(-350.0));
        assert_eq!(parse_number("$1,234.50"), Some(1234.5));
        assert_eq!(parse_number("-€5"), Some(-5.0));
        assert_eq!(parse_number("12%"), Some(12.0));
        assert_eq!(parse_number(".5"), Some(0.5));
        assert_eq!(parse_number("1,23"), None);
        assert_eq!(parse_number("12a"), None);
        assert_eq!(parse_number("inf"), None);
        assert_eq!(parse_number("NaN"), None);
        assert_eq!(parse_number(""), None);
        assert_eq!(parse_number("2026-01-05"), None);
        assert_eq!(parse_number("1e999"), None);
    }

    #[test]
    fn sorts_numbers_as_numbers_and_filters() {
        let t = table("item,price\nfile10,10\nfile9,9\nFile100,\nfile2,2.5\n");
        assert_eq!(t.numeric, [false, true]);
        let names = |rows: Vec<u32>| rows.iter().map(|&at| t.rows[at as usize][0].clone()).collect::<Vec<_>>();
        assert_eq!(names(order(&t, "", Some((1, false)))), ["file2", "file9", "file10", "File100"]);
        assert_eq!(names(order(&t, "", Some((1, true)))), ["file10", "file9", "file2", "File100"]);
        assert_eq!(names(order(&t, "", Some((0, false)))), ["file2", "file9", "file10", "File100"]);
        assert_eq!(names(order(&t, "", Some((0, true)))), ["File100", "file10", "file9", "file2"]);
        assert_eq!(names(order(&t, "FILE1", None)), ["file10", "File100"]);
        assert_eq!(order(&t, "", Some((9, false))).len(), 4);
        assert_eq!(names(order(&t, "", None)), ["file10", "file9", "File100", "file2"]);
    }
}
