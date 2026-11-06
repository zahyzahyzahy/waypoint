//! Reads JSON into a flat list of nodes for the inspector's tree. The reader is iterative, so deep
//! nesting can't overflow the stack, and it stops at limits on depth and size. Each node keeps
//! where it is in the text, so copying gives back exactly what the file says.

use std::collections::HashSet;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Object,
    Array,
    Str,
    Num,
    Bool,
    Null,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Key {
    Root,
    Name(String),
    Index(u32),
}

#[derive(Clone, Debug)]
pub struct Node {
    pub depth: u16,
    pub key: Key,
    pub kind: Kind,
    /// What's shown: a string's text (cut short), a number as written, `true`, `null`. Empty for
    /// objects and arrays.
    pub text: String,
    /// The value's place in the text, in bytes.
    pub start: u32,
    pub end: u32,
    /// The node after everything inside this one.
    pub after: u32,
    pub parent: u32,
    pub children: u32,
}

impl Node {
    pub fn is_container(&self) -> bool {
        matches!(self.kind, Kind::Object | Kind::Array)
    }
}

pub struct Doc {
    pub nodes: Vec<Node>,
    pub source: String,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ParseError {
    pub message: String,
    pub offset: usize,
    pub line: usize,
    pub column: usize,
}

pub const MAX_DEPTH: usize = 512;
pub const MAX_NODES: usize = 1_000_000;
/// How much of a string is kept for showing; copying reads the whole of it again.
const MAX_SHOWN: usize = 300;
const MAX_KEY: usize = 1000;

pub fn parse(source: String) -> Result<Doc, ParseError> {
    let nodes = {
        let text = source.strip_prefix('\u{FEFF}').unwrap_or(&source);
        let skipped = source.len() - text.len();
        let mut parser = Parser { bytes: source.as_bytes(), at: skipped, nodes: Vec::new() };
        parser.document().map_err(|(message, offset)| error_at(&source, message, offset))?;
        parser.nodes
    };
    Ok(Doc { nodes, source })
}

fn error_at(source: &str, message: &str, offset: usize) -> ParseError {
    let offset = offset.min(source.len());
    let mut start = offset;
    while !source.is_char_boundary(start) {
        start -= 1;
    }
    let before = &source[..start];
    let line = before.matches('\n').count() + 1;
    let column = before.rsplit('\n').next().map_or(0, |last| last.chars().count()) + 1;
    ParseError { message: message.to_owned(), offset, line, column }
}

type Failure = (&'static str, usize);

struct Parser<'a> {
    bytes: &'a [u8],
    at: usize,
    nodes: Vec<Node>,
}

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    fn skip_space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
    }

    fn fail<T>(&self, message: &'static str) -> Result<T, Failure> {
        Err((message, self.at))
    }

    fn push(&mut self, depth: usize, key: Key, kind: Kind, text: String, start: usize, parent: usize) -> Result<usize, Failure> {
        if self.nodes.len() >= MAX_NODES {
            return Err(("There's too much here to show as a tree", start));
        }
        let index = self.nodes.len();
        self.nodes.push(Node {
            depth: depth as u16,
            key,
            kind,
            text,
            start: start as u32,
            end: self.at as u32,
            after: index as u32 + 1,
            parent: parent as u32,
            children: 0,
        });
        Ok(index)
    }

    fn document(&mut self) -> Result<(), Failure> {
        // Each open object or array: its node, and whether it's an object.
        let mut stack: Vec<(usize, bool)> = Vec::new();
        let mut key = Key::Root;
        loop {
            self.skip_space();
            let start = self.at;
            let depth = stack.len();
            let parent = stack.last().map_or(0, |&(node, _)| node);
            let mut done = true;
            match self.peek() {
                Some(open @ (b'{' | b'[')) => {
                    if depth >= MAX_DEPTH {
                        return self.fail("It's nested too deeply to show");
                    }
                    let object = open == b'{';
                    self.at += 1;
                    let kind = if object { Kind::Object } else { Kind::Array };
                    let node = self.push(depth, std::mem::replace(&mut key, Key::Root), kind, String::new(), start, parent)?;
                    stack.push((node, object));
                    self.skip_space();
                    if self.peek() == Some(if object { b'}' } else { b']' }) {
                        self.at += 1;
                        self.close(node);
                        stack.pop();
                    } else {
                        key = if object { self.object_key()? } else { Key::Index(0) };
                        done = false;
                    }
                }
                Some(b'"') => {
                    let text = self.string(MAX_SHOWN)?;
                    self.push(depth, std::mem::replace(&mut key, Key::Root), Kind::Str, text, start, parent)?;
                }
                Some(b't' | b'f' | b'n') => {
                    let (word, kind) = match self.peek() {
                        Some(b't') => ("true", Kind::Bool),
                        Some(b'f') => ("false", Kind::Bool),
                        _ => ("null", Kind::Null),
                    };
                    if !self.bytes[self.at..].starts_with(word.as_bytes()) {
                        return self.fail("Expected a value");
                    }
                    self.at += word.len();
                    self.push(depth, std::mem::replace(&mut key, Key::Root), kind, word.to_owned(), start, parent)?;
                }
                Some(b'-' | b'0'..=b'9') => {
                    self.number()?;
                    let text = String::from_utf8_lossy(&self.bytes[start..self.at]).into_owned();
                    self.push(depth, std::mem::replace(&mut key, Key::Root), Kind::Num, text, start, parent)?;
                }
                None => return self.fail("The text ends where a value should be"),
                Some(_) => return self.fail("Expected a value"),
            }
            if !done {
                continue;
            }
            // A value is complete: count it, then see what comes next for each open container.
            loop {
                let Some(&(container, object)) = stack.last() else {
                    self.skip_space();
                    if self.at < self.bytes.len() {
                        return self.fail("There's more after the end of the JSON");
                    }
                    return Ok(());
                };
                self.nodes[container].children += 1;
                self.skip_space();
                match self.peek() {
                    Some(b',') => {
                        self.at += 1;
                        key = if object { self.object_key()? } else { Key::Index(self.nodes[container].children) };
                        break;
                    }
                    Some(b'}') if object => {}
                    Some(b']') if !object => {}
                    None => return self.fail(if object { "The text ends inside an object" } else { "The text ends inside a list" }),
                    _ => return self.fail(if object { "Expected , or } in an object" } else { "Expected , or ] in a list" }),
                }
                self.at += 1;
                self.close(container);
                stack.pop();
            }
        }
    }

    fn close(&mut self, node: usize) {
        let after = self.nodes.len() as u32;
        let end = self.at as u32;
        let closed = &mut self.nodes[node];
        closed.end = end;
        closed.after = after;
    }

    fn object_key(&mut self) -> Result<Key, Failure> {
        self.skip_space();
        if self.peek() != Some(b'"') {
            return self.fail("Expected a name in double quotes");
        }
        let name = self.string(MAX_KEY)?;
        self.skip_space();
        if self.peek() != Some(b':') {
            return self.fail("Expected a colon after the name");
        }
        self.at += 1;
        Ok(Key::Name(name))
    }

    /// Reads a string from its opening quote, keeping up to `keep` characters of it.
    fn string(&mut self, keep: usize) -> Result<String, Failure> {
        self.at += 1;
        let mut kept = String::new();
        let mut count = 0;
        let mut add = |c: char, kept: &mut String| {
            if count < keep {
                kept.push(c);
            } else if count == keep {
                kept.push('…');
            }
            count += 1;
        };
        loop {
            let Some(byte) = self.peek() else { return self.fail("The text ends inside a string") };
            match byte {
                b'"' => {
                    self.at += 1;
                    return Ok(kept);
                }
                b'\\' => {
                    let c = self.escape()?;
                    add(c, &mut kept);
                }
                0..=0x1F => return self.fail("A string can't hold a control character or line break"),
                _ => {
                    // The text came from a `str`, so this is the start of a whole character.
                    let rest = &self.bytes[self.at..];
                    let width = utf8_width(byte).min(rest.len());
                    let c = std::str::from_utf8(&rest[..width]).ok().and_then(|s| s.chars().next()).unwrap_or('\u{FFFD}');
                    self.at += width.max(1);
                    add(c, &mut kept);
                }
            }
        }
    }

    fn escape(&mut self) -> Result<char, Failure> {
        self.at += 1;
        let Some(byte) = self.peek() else { return self.fail("The text ends inside a string") };
        self.at += 1;
        Ok(match byte {
            b'"' => '"',
            b'\\' => '\\',
            b'/' => '/',
            b'b' => '\u{8}',
            b'f' => '\u{C}',
            b'n' => '\n',
            b'r' => '\r',
            b't' => '\t',
            b'u' => {
                let high = self.hex4()?;
                if (0xD800..0xDC00).contains(&high) && self.bytes[self.at..].starts_with(b"\\u") {
                    let back = self.at;
                    self.at += 2;
                    let low = self.hex4()?;
                    if (0xDC00..0xE000).contains(&low) {
                        let joined = 0x10000 + ((high - 0xD800) << 10) + (low - 0xDC00);
                        return Ok(char::from_u32(joined).unwrap_or('\u{FFFD}'));
                    }
                    self.at = back;
                }
                char::from_u32(high).unwrap_or('\u{FFFD}')
            }
            _ => {
                self.at -= 1;
                return self.fail("Not a valid escape after a backslash");
            }
        })
    }

    fn hex4(&mut self) -> Result<u32, Failure> {
        let digits = self.bytes.get(self.at..self.at + 4).ok_or(("The text ends inside a \\u escape", self.at))?;
        let text = std::str::from_utf8(digits).map_err(|_| ("Expected four hex digits after \\u", self.at))?;
        let value = u32::from_str_radix(text, 16).map_err(|_| ("Expected four hex digits after \\u", self.at))?;
        if text.starts_with(['+', '-']) {
            return self.fail("Expected four hex digits after \\u");
        }
        self.at += 4;
        Ok(value)
    }

    fn digits(&mut self) -> usize {
        let start = self.at;
        while self.peek().is_some_and(|b| b.is_ascii_digit()) {
            self.at += 1;
        }
        self.at - start
    }

    fn number(&mut self) -> Result<(), Failure> {
        if self.peek() == Some(b'-') {
            self.at += 1;
        }
        match self.peek() {
            Some(b'0') => self.at += 1,
            Some(b'1'..=b'9') => {
                self.digits();
            }
            _ => return self.fail("Not a valid number"),
        }
        if self.peek() == Some(b'.') {
            self.at += 1;
            if self.digits() == 0 {
                return self.fail("Expected digits after the decimal point");
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.at += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.at += 1;
            }
            if self.digits() == 0 {
                return self.fail("Expected digits in the exponent");
            }
        }
        if self.peek().is_some_and(|b| b.is_ascii_alphanumeric() || b == b'.') {
            return self.fail("Not a valid number");
        }
        Ok(())
    }
}

fn utf8_width(first: u8) -> usize {
    match first {
        0xF0.. => 4,
        0xE0.. => 3,
        0xC0.. => 2,
        _ => 1,
    }
}

impl Doc {
    /// What to put on the clipboard for a node: a string's full text, or anything else exactly as
    /// the file has it.
    pub fn copy_value(&self, index: usize) -> String {
        let Some(node) = self.nodes.get(index) else { return String::new() };
        let raw = self.source.get(node.start as usize..node.end as usize).unwrap_or("");
        if node.kind == Kind::Str {
            let mut parser = Parser { bytes: raw.as_bytes(), at: 0, nodes: Vec::new() };
            if let Ok(text) = parser.string(usize::MAX) {
                return text;
            }
        }
        raw.to_owned()
    }

    /// A path to a node, like `$.users[2].name`.
    pub fn path(&self, index: usize) -> String {
        let mut parts = Vec::new();
        let mut at = index;
        while let Some(node) = self.nodes.get(at) {
            match &node.key {
                Key::Root => break,
                Key::Index(number) => parts.push(format!("[{number}]")),
                Key::Name(name) if !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_') => parts.push(format!(".{name}")),
                Key::Name(name) => parts.push(format!("[{}]", serde_json::Value::String(name.clone()))),
            }
            if at == 0 {
                break;
            }
            at = node.parent as usize;
        }
        parts.reverse();
        format!("${}", parts.concat())
    }

    /// The rows to show: every node, except those inside a closed object or array.
    pub fn visible(&self, collapsed: &HashSet<u32>) -> Vec<u32> {
        let mut rows = Vec::new();
        let mut at = 0;
        while at < self.nodes.len() {
            rows.push(at as u32);
            let node = &self.nodes[at];
            at = if node.is_container() && collapsed.contains(&(at as u32)) { (node.after as usize).max(at + 1) } else { at + 1 };
        }
        rows
    }

    /// Which objects and arrays start closed, so a big file opens to a readable outline.
    pub fn starting_collapsed(&self) -> HashSet<u32> {
        let deepest_open = match self.nodes.len() {
            0..=500 => return HashSet::new(),
            501..=20_000 => 1,
            _ => 0,
        };
        self.nodes.iter().enumerate().filter(|(_, node)| node.is_container() && node.depth > deepest_open).map(|(at, _)| at as u32).collect()
    }

    /// Nodes whose name or value contains the text, ignoring letter case.
    pub fn search(&self, needle: &str) -> Vec<u32> {
        let needle = needle.to_lowercase();
        if needle.is_empty() {
            return Vec::new();
        }
        self.nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| {
                let key = match &node.key {
                    Key::Name(name) => name.to_lowercase().contains(&needle),
                    _ => false,
                };
                key || node.text.to_lowercase().contains(&needle)
            })
            .map(|(at, _)| at as u32)
            .collect()
    }

    /// Opens everything holding a node, so it can be seen.
    pub fn reveal(&self, index: usize, collapsed: &mut HashSet<u32>) {
        let mut at = index;
        while at != 0 {
            let Some(node) = self.nodes.get(at) else { return };
            at = node.parent as usize;
            collapsed.remove(&(at as u32));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(text: &str) -> Doc {
        parse(text.to_owned()).expect("valid JSON")
    }

    fn failure(text: &str) -> ParseError {
        parse(text.to_owned()).err().expect("invalid JSON")
    }

    #[test]
    fn builds_a_flat_tree_in_file_order() {
        let doc = doc(r#"{"name": "Way\"point", "tags": [1, -2.5e3, true, null], "empty": {}, "z": []}"#);
        let summary: Vec<(u16, Key, Kind, &str)> = doc.nodes.iter().map(|n| (n.depth, n.key.clone(), n.kind, n.text.as_str())).collect();
        assert_eq!(summary[0], (0, Key::Root, Kind::Object, ""));
        assert_eq!(summary[1], (1, Key::Name("name".into()), Kind::Str, "Way\"point"));
        assert_eq!(summary[2], (1, Key::Name("tags".into()), Kind::Array, ""));
        assert_eq!(summary[3], (2, Key::Index(0), Kind::Num, "1"));
        assert_eq!(summary[4], (2, Key::Index(1), Kind::Num, "-2.5e3"));
        assert_eq!(summary[5], (2, Key::Index(2), Kind::Bool, "true"));
        assert_eq!(summary[6], (2, Key::Index(3), Kind::Null, "null"));
        assert_eq!(summary[7].1, Key::Name("empty".into()));
        assert_eq!(doc.nodes[0].children, 4);
        assert_eq!(doc.nodes[2].children, 4);
        assert_eq!(doc.nodes[2].after, 7);
        assert_eq!(doc.nodes[7].children, 0);
        assert_eq!(doc.nodes[0].after as usize, doc.nodes.len());
        assert_eq!(doc.nodes[5].parent, 2);
    }

    #[test]
    fn collapsing_hides_what_is_inside() {
        let doc = doc(r#"[[1, 2], {"a": [3]}, 4]"#);
        assert_eq!(doc.visible(&HashSet::new()).len(), doc.nodes.len());
        let closed: HashSet<u32> = [1, 4].into_iter().collect();
        assert_eq!(doc.visible(&closed), vec![0, 1, 4, 7]);
        let mut closed: HashSet<u32> = [0, 4, 5].into_iter().collect();
        assert_eq!(doc.visible(&closed), vec![0]);
        doc.reveal(6, &mut closed);
        assert!(closed.is_empty());
    }

    #[test]
    fn copies_values_and_paths() {
        let doc = doc("{\"a b\": {\"list\": [10, \"x\\u00e9\\ud83d\\ude00\\n\"]}}");
        let string = doc.nodes.iter().position(|n| n.kind == Kind::Str).unwrap();
        assert_eq!(doc.copy_value(string), "xé😀\n");
        assert_eq!(doc.path(string), "$[\"a b\"].list[1]");
        assert_eq!(doc.copy_value(1), "{\"list\": [10, \"x\\u00e9\\ud83d\\ude00\\n\"]}");
        assert_eq!(doc.copy_value(99), "");
        assert_eq!(doc.path(0), "$");
    }

    #[test]
    fn searches_names_and_values() {
        let doc = doc(r#"{"City": "Paris", "list": ["paris", "Rome"], "n": 75001}"#);
        assert_eq!(doc.search("PARIS"), vec![1, 3]);
        assert_eq!(doc.search("city"), vec![1]);
        assert_eq!(doc.search("750"), vec![5]);
        assert!(doc.search("").is_empty());
    }

    #[test]
    fn malformed_json_says_where() {
        let error = failure("{\n  \"a\": 1,\n  \"b\": tru\n}");
        assert_eq!((error.line, error.column), (3, 8));
        assert_eq!(error.message, "Expected a value");
        assert_eq!(failure("[1, 2,]").message, "Expected a value");
        assert_eq!(failure("{\"a\" 1}").message, "Expected a colon after the name");
        assert_eq!(failure("{a: 1}").message, "Expected a name in double quotes");
        assert_eq!(failure("[1 2]").message, "Expected , or ] in a list");
        assert_eq!(failure("{\"a\": 1").message, "The text ends inside an object");
        assert_eq!(failure("\"abc").message, "The text ends inside a string");
        assert_eq!(failure("\"a\nb\"").message, "A string can't hold a control character or line break");
        assert_eq!(failure("\"\\x\"").message, "Not a valid escape after a backslash");
        assert_eq!(failure("\"\\u12zz\"").message, "Expected four hex digits after \\u");
        assert_eq!(failure("\"\\u12\"").message, "The text ends inside a \\u escape");
        assert_eq!(failure("01").message, "Not a valid number");
        assert_eq!(failure("1.").message, "Expected digits after the decimal point");
        assert_eq!(failure("1e").message, "Expected digits in the exponent");
        assert_eq!(failure("{} []").message, "There's more after the end of the JSON");
        assert_eq!(failure("").message, "The text ends where a value should be");
        assert_eq!(failure("  ").line, 1);
        let late = failure("[\"é\", ü]");
        assert_eq!((late.line, late.column), (1, 7));
    }

    #[test]
    fn deep_nesting_and_odd_input_never_panic() {
        assert_eq!(failure(&"[".repeat(100_000)).message, "It's nested too deeply to show");
        assert!(parse(format!("{}{}", "[".repeat(MAX_DEPTH), "]".repeat(MAX_DEPTH))).is_ok());
        assert!(parse("\u{FEFF}{\"bom\": 1}".to_owned()).is_ok());
        assert_eq!(doc("\"\\ud800\"").nodes[0].text, "\u{FFFD}");
        assert_eq!(doc("\"\\ud800\\u0041\"").nodes[0].text, "\u{FFFD}A");
        let mut seed = 3u32;
        let pieces = ["{", "}", "[", "]", ",", ":", "\"", "\\", "1", "-", "e", "t", "rue", "n", " ", "é", "\\u"];
        for _ in 0..3000 {
            let mut text = String::new();
            for _ in 0..(seed % 40) {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                text.push_str(pieces[(seed >> 16) as usize % pieces.len()]);
            }
            if let Ok(doc) = parse(text.clone()) {
                for at in 0..doc.nodes.len() {
                    let _ = (doc.copy_value(at), doc.path(at));
                }
            }
        }
    }

    #[test]
    fn long_strings_are_cut_for_showing_only() {
        let long = "x".repeat(1000);
        let doc = doc(&format!("[\"{long}\"]"));
        assert_eq!(doc.nodes[1].text.chars().count(), MAX_SHOWN + 1);
        assert_eq!(doc.copy_value(1), long);
    }

    #[test]
    fn big_documents_start_as_an_outline() {
        let small = doc("[[1], [2]]");
        assert!(small.starting_collapsed().is_empty());
        let items: Vec<String> = (0..600).map(|n| format!("{{\"v\": [{n}]}}")).collect();
        let big = doc(&format!("[{}]", items.join(",")));
        let closed = big.starting_collapsed();
        assert_eq!(closed.len(), 600);
        assert_eq!(big.visible(&closed).len(), 1201);
    }
}
