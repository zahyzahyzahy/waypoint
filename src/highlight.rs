//! A small syntax highlighter for the inspector. Each family of languages has a hand-written
//! tokenizer that works a line at a time, carrying what it needs (an open comment or string) from
//! one line to the next. Every boundary it makes falls on an ASCII character or a line's end, so
//! the spans are always valid places to cut a string.

/// What a stretch of text is, which decides its colour.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Tok {
    Plain,
    Keyword,
    Type,
    /// `true`, `null` and the like.
    Literal,
    Str,
    Num,
    Comment,
    Func,
    /// Preprocessor lines, macros, decorators.
    Macro,
    Tag,
    Attr,
    /// A key in JSON, YAML, TOML or a CSS property.
    Key,
    Heading,
    Punct,
}

/// A coloured stretch of one line, in bytes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Span {
    pub start: u32,
    pub end: u32,
    pub tok: Tok,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    Rust,
    C,
    Cpp,
    JavaScript,
    TypeScript,
    Python,
    Go,
    Java,
    CSharp,
    Shell,
    PowerShell,
    Html,
    Xml,
    Css,
    Json,
    Yaml,
    Toml,
    Ini,
    Sql,
    Markdown,
}

/// Lines longer than this are only coloured up to here; the rest stays plain.
pub const MAX_HIGHLIGHT_LINE: usize = 4096;

/// The language a file is written in, from its name.
pub fn lang_for(name: &str) -> Option<Lang> {
    let lower = name.to_ascii_lowercase();
    match lower.as_str() {
        "cargo.lock" | "pipfile" | "poetry.lock" => return Some(Lang::Toml),
        "dockerfile" | "makefile" | ".bashrc" | ".zshrc" | ".profile" | ".bash_profile" => return Some(Lang::Shell),
        ".gitconfig" | ".editorconfig" | "desktop.ini" => return Some(Lang::Ini),
        _ => {}
    }
    let (stem, extension) = lower.rsplit_once('.')?;
    if stem.is_empty() && !matches!(extension, "babelrc" | "eslintrc") {
        return None;
    }
    Some(match extension {
        "rs" => Lang::Rust,
        "c" | "h" => Lang::C,
        "cpp" | "cc" | "cxx" | "hpp" | "hh" | "hxx" | "m" | "mm" => Lang::Cpp,
        "js" | "mjs" | "cjs" | "jsx" => Lang::JavaScript,
        "ts" | "tsx" | "mts" | "cts" => Lang::TypeScript,
        "py" | "pyw" | "pyi" => Lang::Python,
        "go" => Lang::Go,
        "java" => Lang::Java,
        "cs" => Lang::CSharp,
        "sh" | "bash" | "zsh" | "fish" | "command" => Lang::Shell,
        "ps1" | "psm1" | "psd1" => Lang::PowerShell,
        "html" | "htm" | "xhtml" | "vue" | "svelte" => Lang::Html,
        "xml" | "svg" | "plist" | "xaml" | "csproj" | "props" | "targets" | "xsd" | "xsl" | "rss" | "atom" | "storyboard" => Lang::Xml,
        "css" | "scss" | "less" => Lang::Css,
        "json" | "jsonc" | "json5" | "geojson" | "webmanifest" | "har" | "ipynb" | "babelrc" | "eslintrc" => Lang::Json,
        "yaml" | "yml" => Lang::Yaml,
        "toml" => Lang::Toml,
        "ini" | "cfg" | "conf" | "properties" | "reg" | "inf" => Lang::Ini,
        "sql" => Lang::Sql,
        "md" | "markdown" | "mdown" | "mkd" => Lang::Markdown,
        _ => return None,
    })
}

pub fn lang_name(lang: Lang) -> &'static str {
    match lang {
        Lang::Rust => "Rust",
        Lang::C => "C",
        Lang::Cpp => "C++",
        Lang::JavaScript => "JavaScript",
        Lang::TypeScript => "TypeScript",
        Lang::Python => "Python",
        Lang::Go => "Go",
        Lang::Java => "Java",
        Lang::CSharp => "C#",
        Lang::Shell => "Shell script",
        Lang::PowerShell => "PowerShell",
        Lang::Html => "HTML",
        Lang::Xml => "XML",
        Lang::Css => "CSS",
        Lang::Json => "JSON",
        Lang::Yaml => "YAML",
        Lang::Toml => "TOML",
        Lang::Ini => "Settings file",
        Lang::Sql => "SQL",
        Lang::Markdown => "Markdown",
    }
}

/// Colours every line. The result has one list of spans per line; anything not covered is plain.
pub fn highlight(lines: &[String], lang: Lang) -> Vec<Vec<Span>> {
    let mut state = State::default();
    lines
        .iter()
        .map(|line| {
            let mut cut = line.len().min(MAX_HIGHLIGHT_LINE);
            while !line.is_char_boundary(cut) {
                cut -= 1;
            }
            let mut out = Out::default();
            highlight_line(&line.as_bytes()[..cut], lang, &mut state, &mut out);
            out.spans
        })
        .collect()
}

/// What's still open at the end of a line.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
struct State {
    mode: Mode,
    /// Nesting of block comments (Rust), or of braces (CSS).
    depth: u16,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Mode {
    #[default]
    Normal,
    BlockComment,
    /// A string that carries on over the line's end, ended by this quote (three of it if `triple`).
    Str { quote: u8, triple: bool },
    /// A Rust raw string with this many `#`s.
    RawStr(u8),
    /// Inside a markup tag, between its name and `>`.
    InTag,
    /// Inside a Markdown code block.
    Fence,
}

#[derive(Default)]
struct Out {
    spans: Vec<Span>,
}

impl Out {
    fn push(&mut self, start: usize, end: usize, tok: Tok) {
        if end <= start || tok == Tok::Plain {
            return;
        }
        if let Some(last) = self.spans.last_mut() {
            if last.tok == tok && last.end as usize == start {
                last.end = end as u32;
                return;
            }
        }
        self.spans.push(Span { start: start as u32, end: end as u32, tok });
    }
}

fn highlight_line(line: &[u8], lang: Lang, state: &mut State, out: &mut Out) {
    match lang {
        Lang::Html | Lang::Xml => markup_line(line, state, out),
        Lang::Css => css_line(line, state, out),
        Lang::Json => json_line(line, out),
        Lang::Yaml => yaml_line(line, out),
        Lang::Toml | Lang::Ini => toml_line(line, lang == Lang::Ini, state, out),
        Lang::Markdown => markdown_line(line, state, out),
        _ => code_line(line, syntax(lang), state, out),
    }
}

fn is_ident_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_' || byte >= 0x80
}

fn is_ident(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80
}

fn ident_end(line: &[u8], mut at: usize) -> usize {
    while at < line.len() && is_ident(line[at]) {
        at += 1;
    }
    at
}

/// Reads a number starting at `start`: digits, a prefix such as `0x`, a fraction, an exponent and
/// a suffix such as `u32` or `f`.
fn number_end(line: &[u8], start: usize) -> usize {
    let mut at = start;
    let hex = line.get(at) == Some(&b'0') && matches!(line.get(at + 1), Some(b'x' | b'X'));
    while at < line.len() {
        let byte = line[at];
        let exponent_sign = !hex && matches!(byte, b'+' | b'-') && at > start && matches!(line[at - 1], b'e' | b'E');
        if byte.is_ascii_alphanumeric() || byte == b'_' || exponent_sign || (byte == b'.' && line.get(at + 1).is_some_and(u8::is_ascii_digit)) {
            at += 1;
        } else {
            break;
        }
    }
    // Never stop inside a character that isn't ASCII.
    while at < line.len() && line[at] >= 0x80 {
        at += 1;
    }
    at
}

/// Where a quoted string that started just before `at` ends: just past the closing quote, or `None`
/// if the line ends first. A backslash escapes the next character when `escapes` is set.
fn string_end(line: &[u8], mut at: usize, quote: u8, escapes: bool) -> Option<usize> {
    while at < line.len() {
        let byte = line[at];
        if escapes && byte == b'\\' {
            // The escaped character may be more than one byte; skip only the backslash if so.
            at += if line.get(at + 1).is_some_and(u8::is_ascii) { 2 } else { 1 };
            continue;
        }
        if byte == quote {
            return Some(at + 1);
        }
        at += 1;
    }
    None
}

fn find(line: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || from > line.len() {
        return None;
    }
    line[from..].windows(needle.len()).position(|window| window == needle).map(|found| from + found)
}

fn next_non_space(line: &[u8], mut at: usize) -> Option<u8> {
    while at < line.len() && line[at].is_ascii_whitespace() {
        at += 1;
    }
    line.get(at).copied()
}

// ------------------------------------------------------------------------------------------------
// Languages that look like C: most of them

struct Syntax {
    line_comments: &'static [&'static str],
    block: Option<(&'static str, &'static str)>,
    nested_comments: bool,
    keywords: &'static [&'static str],
    types: &'static [&'static str],
    literals: &'static [&'static str],
    /// Names starting with a capital are types (Rust, Java, C#, TypeScript).
    caps_are_types: bool,
    ignore_case: bool,
    /// Quotes whose strings can carry on to the next line.
    multiline_quotes: &'static [u8],
    quotes: &'static [u8],
    /// Quotes inside which a backslash is just a backslash.
    raw_quotes: &'static [u8],
    triple_quotes: bool,
    /// `'a` is a lifetime unless it closes like `'a'`.
    lifetimes: bool,
    /// A `#` at the start of a line begins a preprocessor line.
    preprocessor: bool,
    /// `$name` is a variable.
    dollar_variables: bool,
    /// `name!` is a macro.
    bang_macros: bool,
    /// `@name` is a decorator or annotation.
    decorators: bool,
    /// `r"…"`, `r#"…"#` raw strings.
    raw_strings: bool,
    /// `@"…"` strings without escapes.
    verbatim_strings: bool,
    /// Calls are coloured as functions.
    calls: bool,
}

const BASE: Syntax = Syntax {
    line_comments: &["//"],
    block: Some(("/*", "*/")),
    nested_comments: false,
    keywords: &[],
    types: &[],
    literals: &["true", "false", "null"],
    caps_are_types: false,
    ignore_case: false,
    multiline_quotes: &[],
    quotes: b"\"'",
    raw_quotes: &[],
    triple_quotes: false,
    lifetimes: false,
    preprocessor: false,
    dollar_variables: false,
    bang_macros: false,
    decorators: false,
    raw_strings: false,
    verbatim_strings: false,
    calls: true,
};

const RUST: Syntax = Syntax {
    nested_comments: true,
    keywords: &[
        "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern", "fn", "for", "if", "impl", "in",
        "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return", "self", "static", "struct", "super", "trait", "type",
        "unsafe", "use", "where", "while", "yield",
    ],
    types: &[
        "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize", "f32", "f64", "bool", "char", "str",
    ],
    literals: &["true", "false"],
    caps_are_types: true,
    multiline_quotes: b"\"",
    quotes: b"\"",
    lifetimes: true,
    bang_macros: true,
    raw_strings: true,
    ..BASE
};

const C: Syntax = Syntax {
    keywords: &[
        "auto", "break", "case", "const", "continue", "default", "do", "else", "enum", "extern", "for", "goto", "if", "inline",
        "register", "restrict", "return", "sizeof", "static", "struct", "switch", "typedef", "union", "volatile", "while",
    ],
    types: &[
        "char", "double", "float", "int", "long", "short", "signed", "unsigned", "void", "bool", "size_t", "uint8_t", "uint16_t", "uint32_t",
        "uint64_t", "int8_t", "int16_t", "int32_t", "int64_t",
    ],
    literals: &["true", "false", "NULL"],
    preprocessor: true,
    ..BASE
};

const CPP: Syntax = Syntax {
    keywords: &[
        "auto", "break", "case", "catch", "class", "const", "constexpr", "const_cast", "continue", "decltype", "default", "delete", "do",
        "dynamic_cast", "else", "enum", "explicit", "extern", "final", "for", "friend", "goto", "if", "inline", "mutable", "namespace",
        "new", "noexcept", "operator", "override", "private", "protected", "public", "register", "reinterpret_cast", "return",
        "sizeof", "static", "static_cast", "struct", "switch", "template", "this", "throw", "try", "typedef", "typename", "union",
        "using", "virtual", "volatile", "while",
    ],
    types: &["bool", "char", "double", "float", "int", "long", "short", "signed", "unsigned", "void", "size_t", "wchar_t"],
    literals: &["true", "false", "nullptr", "NULL"],
    preprocessor: true,
    ..BASE
};

const JAVASCRIPT: Syntax = Syntax {
    keywords: &[
        "async", "await", "break", "case", "catch", "class", "const", "continue", "debugger", "default", "delete", "do", "else", "export",
        "extends", "finally", "for", "from", "function", "get", "if", "import", "in", "instanceof", "let", "new", "of", "return", "set",
        "static", "super", "switch", "this", "throw", "try", "typeof", "var", "void", "while", "with", "yield",
    ],
    literals: &["true", "false", "null", "undefined", "NaN", "Infinity"],
    multiline_quotes: b"`",
    quotes: b"\"'`",
    ..BASE
};

const TYPESCRIPT: Syntax = Syntax {
    keywords: &[
        "abstract", "as", "async", "await", "break", "case", "catch", "class", "const", "continue", "debugger", "declare", "default",
        "delete", "do", "else", "enum", "export", "extends", "finally", "for", "from", "function", "get", "if", "implements", "import",
        "in", "instanceof", "interface", "is", "keyof", "let", "namespace", "new", "of", "private", "protected", "public", "readonly",
        "return", "set", "static", "super", "switch", "this", "throw", "try", "type", "typeof", "var", "void", "while", "yield",
    ],
    types: &["any", "boolean", "never", "number", "object", "string", "symbol", "unknown", "bigint"],
    caps_are_types: true,
    decorators: true,
    ..JAVASCRIPT
};

const PYTHON: Syntax = Syntax {
    line_comments: &["#"],
    block: None,
    keywords: &[
        "and", "as", "assert", "async", "await", "break", "case", "class", "continue", "def", "del", "elif", "else", "except", "finally",
        "for", "from", "global", "if", "import", "in", "is", "lambda", "match", "nonlocal", "not", "or", "pass", "raise", "return", "try",
        "while", "with", "yield",
    ],
    types: &["int", "float", "str", "bool", "list", "dict", "set", "tuple", "bytes", "object"],
    literals: &["True", "False", "None"],
    triple_quotes: true,
    decorators: true,
    ..BASE
};

const GO: Syntax = Syntax {
    keywords: &[
        "break", "case", "chan", "const", "continue", "default", "defer", "else", "fallthrough", "for", "func", "go", "goto", "if",
        "import", "interface", "map", "package", "range", "return", "select", "struct", "switch", "type", "var",
    ],
    types: &[
        "any", "bool", "byte", "complex64", "complex128", "error", "float32", "float64", "int", "int8", "int16", "int32", "int64", "rune",
        "string", "uint", "uint8", "uint16", "uint32", "uint64", "uintptr",
    ],
    literals: &["true", "false", "nil", "iota"],
    multiline_quotes: b"`",
    quotes: b"\"'`",
    raw_quotes: b"`",
    ..BASE
};

const JAVA: Syntax = Syntax {
    keywords: &[
        "abstract", "assert", "break", "case", "catch", "class", "continue", "default", "do", "else", "enum", "extends", "final",
        "finally", "for", "if", "implements", "import", "instanceof", "interface", "native", "new", "package", "permits", "private",
        "protected", "public", "record", "return", "sealed", "static", "super", "switch", "synchronized", "this", "throw", "throws",
        "transient", "try", "var", "volatile", "while", "yield",
    ],
    types: &["boolean", "byte", "char", "double", "float", "int", "long", "short", "void"],
    caps_are_types: true,
    decorators: true,
    ..BASE
};

const CSHARP: Syntax = Syntax {
    keywords: &[
        "abstract", "as", "async", "await", "base", "break", "case", "catch", "checked", "class", "const", "continue", "default",
        "delegate", "do", "else", "enum", "event", "explicit", "extern", "finally", "fixed", "for", "foreach", "get", "goto", "if",
        "implicit", "in", "init", "interface", "internal", "is", "lock", "namespace", "new", "operator", "out", "override", "params",
        "private", "protected", "public", "readonly", "record", "ref", "return", "sealed", "set", "sizeof", "stackalloc", "static",
        "struct", "switch", "this", "throw", "try", "typeof", "unchecked", "unsafe", "using", "var", "virtual", "volatile", "when",
        "where", "while", "yield",
    ],
    types: &[
        "bool", "byte", "char", "decimal", "double", "dynamic", "float", "int", "long", "nint", "nuint", "object", "sbyte", "short",
        "string", "uint", "ulong", "ushort", "void",
    ],
    caps_are_types: true,
    preprocessor: true,
    verbatim_strings: true,
    ..BASE
};

const SHELL: Syntax = Syntax {
    line_comments: &["#"],
    block: None,
    keywords: &[
        "if", "then", "else", "elif", "fi", "case", "esac", "for", "while", "until", "do", "done", "in", "function", "select", "return",
        "exit", "local", "export", "readonly", "declare", "unset", "shift", "break", "continue", "source", "alias", "set",
    ],
    literals: &["true", "false"],
    multiline_quotes: b"\"'",
    raw_quotes: b"'",
    dollar_variables: true,
    calls: false,
    ..BASE
};

const POWERSHELL: Syntax = Syntax {
    line_comments: &["#"],
    block: Some(("<#", "#>")),
    keywords: &[
        "begin", "break", "catch", "class", "continue", "data", "do", "dynamicparam", "else", "elseif", "end", "enum", "exit", "filter",
        "finally", "for", "foreach", "from", "function", "if", "in", "param", "process", "return", "switch", "throw", "trap", "try",
        "until", "using", "while",
    ],
    literals: &["$true", "$false", "$null"],
    ignore_case: true,
    multiline_quotes: b"\"'",
    raw_quotes: b"'",
    dollar_variables: true,
    calls: false,
    ..BASE
};

const SQL: Syntax = Syntax {
    line_comments: &["--"],
    keywords: &[
        "add", "all", "alter", "and", "as", "asc", "begin", "between", "by", "case", "check", "column", "commit", "constraint", "create",
        "default", "delete", "desc", "distinct", "drop", "else", "end", "exists", "foreign", "from", "full", "group", "having", "if", "in",
        "index", "inner", "insert", "into", "is", "join", "key", "left", "like", "limit", "not", "offset", "on", "or", "order", "outer",
        "primary", "references", "returning", "right", "rollback", "select", "set", "table", "then", "transaction", "union", "unique",
        "update", "values", "view", "when", "where", "with",
    ],
    types: &[
        "bigint", "blob", "bool", "boolean", "char", "date", "datetime", "decimal", "double", "float", "int", "integer", "numeric", "real",
        "smallint", "text", "timestamp", "varchar",
    ],
    literals: &["true", "false", "null"],
    ignore_case: true,
    quotes: b"'\"`",
    calls: false,
    ..BASE
};

fn syntax(lang: Lang) -> &'static Syntax {
    match lang {
        Lang::Rust => &RUST,
        Lang::C => &C,
        Lang::Cpp => &CPP,
        Lang::JavaScript => &JAVASCRIPT,
        Lang::TypeScript => &TYPESCRIPT,
        Lang::Python => &PYTHON,
        Lang::Go => &GO,
        Lang::Java => &JAVA,
        Lang::CSharp => &CSHARP,
        Lang::Shell => &SHELL,
        Lang::PowerShell => &POWERSHELL,
        Lang::Sql => &SQL,
        _ => &BASE,
    }
}

fn word_in(word: &[u8], list: &[&str], ignore_case: bool) -> bool {
    list.iter().any(|item| if ignore_case { item.as_bytes().eq_ignore_ascii_case(word) } else { item.as_bytes() == word })
}

/// Carries on with a block comment from `at` to its end, or the line's end. Returns where the line
/// continues after the comment, if it closed.
fn block_comment(line: &[u8], at: usize, syntax: &Syntax, state: &mut State) -> Option<usize> {
    let (open, close) = syntax.block.unwrap_or(("/*", "*/"));
    let mut index = at;
    while index < line.len() {
        if syntax.nested_comments && line[index..].starts_with(open.as_bytes()) {
            state.depth = state.depth.saturating_add(1);
            index += open.len();
        } else if line[index..].starts_with(close.as_bytes()) {
            index += close.len();
            state.depth = state.depth.saturating_sub(1);
            if state.depth == 0 {
                state.mode = Mode::Normal;
                return Some(index);
            }
        } else {
            index += 1;
        }
    }
    None
}

/// Carries on with a string that began earlier; returns where it ends, if on this line.
fn string_close(line: &[u8], at: usize, syntax: &Syntax, state: &mut State) -> Option<usize> {
    let end = match state.mode {
        Mode::Str { quote, triple: true } => find(line, at, &[quote; 3]).map(|found| found + 3),
        Mode::Str { quote, triple: false } => string_end(line, at, quote, !syntax.raw_quotes.contains(&quote)),
        Mode::RawStr(hashes) => {
            let mut closing = vec![b'"'];
            closing.extend(std::iter::repeat_n(b'#', hashes as usize));
            find(line, at, &closing).map(|found| found + closing.len())
        }
        _ => Some(at),
    };
    if end.is_some() {
        state.mode = Mode::Normal;
    }
    end
}

fn code_line(line: &[u8], syntax: &Syntax, state: &mut State, out: &mut Out) {
    let mut at = 0;
    match state.mode {
        Mode::BlockComment => {
            let Some(next) = block_comment(line, 0, syntax, state) else {
                out.push(0, line.len(), Tok::Comment);
                return;
            };
            out.push(0, next, Tok::Comment);
            at = next;
        }
        Mode::Str { .. } | Mode::RawStr(_) => {
            let Some(next) = string_close(line, 0, syntax, state) else {
                out.push(0, line.len(), Tok::Str);
                return;
            };
            out.push(0, next, Tok::Str);
            at = next;
        }
        _ => {}
    }
    if syntax.preprocessor && at == 0 && line.iter().find(|byte| !byte.is_ascii_whitespace()) == Some(&b'#') {
        out.push(0, line.len(), Tok::Macro);
        return;
    }
    while at < line.len() {
        let byte = line[at];
        let rest = &line[at..];
        let opens_block = syntax.block.is_some_and(|(open, _)| rest.starts_with(open.as_bytes()));
        if let Some(comment) = syntax.line_comments.iter().find(|comment| rest.starts_with(comment.as_bytes())) {
            // In a shell, `#` only starts a comment at the start of a word.
            let word_start = !syntax.dollar_variables || !comment.starts_with('#') || at == 0 || line[at - 1].is_ascii_whitespace();
            if word_start && !opens_block {
                out.push(at, line.len(), Tok::Comment);
                return;
            }
        }
        if let (true, Some((open, _))) = (opens_block, syntax.block) {
            state.mode = Mode::BlockComment;
            state.depth = 1;
            match block_comment(line, at + open.len(), syntax, state) {
                Some(next) => {
                    out.push(at, next, Tok::Comment);
                    at = next;
                    continue;
                }
                None => {
                    out.push(at, line.len(), Tok::Comment);
                    return;
                }
            }
        }
        if syntax.raw_strings && byte == b'r' && (at == 0 || !is_ident(line[at - 1])) {
            let hashes = rest[1..].iter().take_while(|&&b| b == b'#').count();
            if rest.get(1 + hashes) == Some(&b'"') && hashes < 256 {
                state.mode = Mode::RawStr(hashes as u8);
                match string_close(line, at + 2 + hashes, syntax, state) {
                    Some(next) => {
                        out.push(at, next, Tok::Str);
                        at = next;
                        continue;
                    }
                    None => {
                        out.push(at, line.len(), Tok::Str);
                        return;
                    }
                }
            }
        }
        if syntax.verbatim_strings && byte == b'@' && rest.get(1) == Some(&b'"') {
            let end = verbatim_end(line, at + 2).unwrap_or(line.len());
            out.push(at, end, Tok::Str);
            at = end;
            continue;
        }
        if syntax.lifetimes && byte == b'\'' {
            // 'x' or '\n' is a character; 'a on its own is a lifetime.
            let closes = match rest.get(1) {
                Some(b'\\') => string_end(line, at + 1, b'\'', true).filter(|end| end - at <= 12),
                Some(_) => {
                    let text = match std::str::from_utf8(&rest[1..]) {
                        Ok(text) => text,
                        Err(error) => std::str::from_utf8(&rest[1..1 + error.valid_up_to()]).unwrap_or(""),
                    };
                    let first = text.chars().next().map_or(1, char::len_utf8);
                    (rest.get(1 + first) == Some(&b'\'')).then_some(at + 2 + first)
                }
                None => None,
            };
            if let Some(end) = closes {
                out.push(at, end, Tok::Str);
                at = end;
            } else {
                let end = ident_end(line, at + 1);
                out.push(at, end, Tok::Type);
                at = end.max(at + 1);
            }
            continue;
        }
        if syntax.quotes.contains(&byte) {
            if syntax.triple_quotes && rest.starts_with(&[byte; 3]) {
                match find(line, at + 3, &[byte; 3]) {
                    Some(end) => {
                        out.push(at, end + 3, Tok::Str);
                        at = end + 3;
                    }
                    None => {
                        state.mode = Mode::Str { quote: byte, triple: true };
                        out.push(at, line.len(), Tok::Str);
                        return;
                    }
                }
                continue;
            }
            match string_end(line, at + 1, byte, !syntax.raw_quotes.contains(&byte)) {
                Some(end) => {
                    out.push(at, end, Tok::Str);
                    at = end;
                }
                None => {
                    if syntax.multiline_quotes.contains(&byte) {
                        state.mode = Mode::Str { quote: byte, triple: false };
                    }
                    out.push(at, line.len(), Tok::Str);
                    return;
                }
            }
            continue;
        }
        if syntax.dollar_variables && byte == b'$' {
            let end = if rest.get(1) == Some(&b'{') {
                find(line, at, b"}").map_or(line.len(), |found| found + 1)
            } else {
                ident_end(line, at + 1)
            };
            if end > at + 1 {
                let tok = if word_in(&line[at..end], syntax.literals, true) { Tok::Literal } else { Tok::Attr };
                out.push(at, end, tok);
                at = end;
            } else {
                at += 1;
            }
            continue;
        }
        if syntax.decorators && byte == b'@' && rest.get(1).is_some_and(|&b| is_ident_start(b)) {
            let end = ident_end(line, at + 1);
            out.push(at, end, Tok::Macro);
            at = end;
            continue;
        }
        let starts_number = byte.is_ascii_digit() || (byte == b'.' && rest.get(1).is_some_and(u8::is_ascii_digit) && (at == 0 || line[at - 1] != b'.'));
        if starts_number && (at == 0 || !is_ident(line[at - 1])) {
            let end = number_end(line, at);
            out.push(at, end, Tok::Num);
            at = end;
            continue;
        }
        if is_ident_start(byte) {
            let end = ident_end(line, at);
            let word = &line[at..end];
            let tok = if word_in(word, syntax.keywords, syntax.ignore_case) {
                Tok::Keyword
            } else if word_in(word, syntax.literals, syntax.ignore_case) {
                Tok::Literal
            } else if word_in(word, syntax.types, syntax.ignore_case) {
                Tok::Type
            } else if syntax.bang_macros && line.get(end) == Some(&b'!') && line.get(end + 1) != Some(&b'=') {
                out.push(at, end + 1, Tok::Macro);
                at = end + 1;
                continue;
            } else if syntax.caps_are_types && word[0].is_ascii_uppercase() {
                Tok::Type
            } else if syntax.calls && next_non_space(line, end) == Some(b'(') {
                Tok::Func
            } else {
                Tok::Plain
            };
            out.push(at, end, tok);
            at = end;
            continue;
        }
        at += 1;
    }
}

/// The end of a C# `@"…"` string, where `""` is a quote inside it.
fn verbatim_end(line: &[u8], mut at: usize) -> Option<usize> {
    while at < line.len() {
        if line[at] == b'"' {
            if line.get(at + 1) == Some(&b'"') {
                at += 2;
                continue;
            }
            return Some(at + 1);
        }
        at += 1;
    }
    None
}

// ------------------------------------------------------------------------------------------------
// HTML and XML

fn markup_line(line: &[u8], state: &mut State, out: &mut Out) {
    let mut at = 0;
    while at < line.len() {
        match state.mode {
            Mode::BlockComment => {
                let end = find(line, at, b"-->").map(|found| found + 3);
                out.push(at, end.unwrap_or(line.len()), Tok::Comment);
                match end {
                    Some(end) => {
                        state.mode = Mode::Normal;
                        at = end;
                    }
                    None => return,
                }
            }
            Mode::InTag => {
                let byte = line[at];
                if byte == b'>' || line[at..].starts_with(b"/>") || line[at..].starts_with(b"?>") {
                    let width = if byte == b'>' { 1 } else { 2 };
                    out.push(at, at + width, Tok::Tag);
                    at += width;
                    state.mode = Mode::Normal;
                } else if byte == b'"' || byte == b'\'' {
                    let end = string_end(line, at + 1, byte, false).unwrap_or(line.len());
                    out.push(at, end, Tok::Str);
                    at = end;
                } else if is_ident_start(byte) {
                    let mut end = at;
                    while end < line.len() && (is_ident(line[end]) || matches!(line[end], b'-' | b':' | b'.')) {
                        end += 1;
                    }
                    out.push(at, end, Tok::Attr);
                    at = end;
                } else {
                    at += 1;
                }
            }
            _ => {
                let rest = &line[at..];
                if rest.starts_with(b"<!--") {
                    state.mode = Mode::BlockComment;
                    out.push(at, at + 4, Tok::Comment);
                    at += 4;
                } else if rest.starts_with(b"<![CDATA[") {
                    let end = find(line, at, b"]]>").map_or(line.len(), |found| found + 3);
                    out.push(at, end, Tok::Str);
                    at = end;
                } else if rest.first() == Some(&b'<') && rest.get(1).is_some_and(|&b| is_ident_start(b) || matches!(b, b'/' | b'!' | b'?')) {
                    let mut end = at + 1;
                    while end < line.len() && (is_ident(line[end]) || matches!(line[end], b'-' | b':' | b'.' | b'/' | b'!' | b'?')) {
                        end += 1;
                    }
                    out.push(at, end, Tok::Tag);
                    state.mode = Mode::InTag;
                    at = end;
                } else if rest.first() == Some(&b'&') {
                    match rest.iter().take(12).position(|&b| b == b';') {
                        Some(semicolon) if semicolon > 1 && rest[1..semicolon].iter().all(|b| b.is_ascii_alphanumeric() || *b == b'#') => {
                            out.push(at, at + semicolon + 1, Tok::Literal);
                            at += semicolon + 1;
                        }
                        _ => at += 1,
                    }
                } else {
                    at += 1;
                }
            }
        }
    }
}

// ------------------------------------------------------------------------------------------------
// CSS

fn css_line(line: &[u8], state: &mut State, out: &mut Out) {
    let mut at = 0;
    if state.mode == Mode::BlockComment {
        let end = find(line, 0, b"*/").map(|found| found + 2);
        out.push(0, end.unwrap_or(line.len()), Tok::Comment);
        match end {
            Some(end) => {
                state.mode = Mode::Normal;
                at = end;
            }
            None => return,
        }
    }
    while at < line.len() {
        let byte = line[at];
        let rest = &line[at..];
        if rest.starts_with(b"/*") {
            match find(line, at + 2, b"*/") {
                Some(end) => {
                    out.push(at, end + 2, Tok::Comment);
                    at = end + 2;
                }
                None => {
                    state.mode = Mode::BlockComment;
                    out.push(at, line.len(), Tok::Comment);
                    return;
                }
            }
            continue;
        }
        if rest.starts_with(b"//") {
            out.push(at, line.len(), Tok::Comment);
            return;
        }
        match byte {
            b'{' => {
                state.depth = state.depth.saturating_add(1);
                at += 1;
            }
            b'}' => {
                state.depth = state.depth.saturating_sub(1);
                at += 1;
            }
            b'"' | b'\'' => {
                let end = string_end(line, at + 1, byte, true).unwrap_or(line.len());
                out.push(at, end, Tok::Str);
                at = end;
            }
            b'@' => {
                let end = css_word_end(line, at + 1);
                out.push(at, end, Tok::Keyword);
                at = end;
            }
            b'#' if state.depth > 0 => {
                let end = css_word_end(line, at + 1);
                out.push(at, end, Tok::Num);
                at = end;
            }
            b'0'..=b'9' => {
                let mut end = number_end(line, at);
                if line.get(end) == Some(&b'%') {
                    end += 1;
                }
                out.push(at, end, Tok::Num);
                at = end;
            }
            b'.' | b'#' | b':' if state.depth == 0 => {
                let end = css_word_end(line, at + 1);
                out.push(at, end, Tok::Tag);
                at = end;
            }
            _ if is_ident_start(byte) || byte == b'-' => {
                let end = css_word_end(line, at);
                let tok = if state.depth == 0 {
                    Tok::Tag
                } else if next_non_space(line, end) == Some(b':') {
                    Tok::Key
                } else if next_non_space(line, end) == Some(b'(') {
                    Tok::Func
                } else {
                    Tok::Plain
                };
                out.push(at, end, tok);
                at = end.max(at + 1);
            }
            _ => at += 1,
        }
    }
}

fn css_word_end(line: &[u8], mut at: usize) -> usize {
    while at < line.len() && (is_ident(line[at]) || line[at] == b'-') {
        at += 1;
    }
    at
}

// ------------------------------------------------------------------------------------------------
// JSON, YAML, TOML and Markdown

fn json_line(line: &[u8], out: &mut Out) {
    let mut at = 0;
    while at < line.len() {
        let byte = line[at];
        if byte == b'"' {
            let end = string_end(line, at + 1, b'"', true).unwrap_or(line.len());
            let tok = if next_non_space(line, end) == Some(b':') { Tok::Key } else { Tok::Str };
            out.push(at, end, tok);
            at = end;
        } else if byte == b'-' || byte.is_ascii_digit() {
            let end = number_end(line, at + 1);
            out.push(at, end, Tok::Num);
            at = end;
        } else if is_ident_start(byte) {
            let end = ident_end(line, at);
            if matches!(&line[at..end], b"true" | b"false" | b"null") {
                out.push(at, end, Tok::Literal);
            }
            at = end;
        } else if line[at..].starts_with(b"//") {
            out.push(at, line.len(), Tok::Comment);
            return;
        } else {
            if matches!(byte, b'{' | b'}' | b'[' | b']') {
                out.push(at, at + 1, Tok::Punct);
            }
            at += 1;
        }
    }
}

/// A plain value in YAML or TOML: a number, a date, a literal, or nothing special.
fn scalar_tok(word: &[u8], yaml: bool) -> Tok {
    let trimmed = word.trim_ascii();
    if trimmed.is_empty() {
        return Tok::Plain;
    }
    let lower = trimmed.to_ascii_lowercase();
    let literal = matches!(lower.as_slice(), b"true" | b"false" | b"null" | b"~" | b"inf" | b"nan" | b"+inf" | b"-inf")
        || (yaml && matches!(lower.as_slice(), b"yes" | b"no" | b"on" | b"off"));
    if literal {
        return Tok::Literal;
    }
    let numeric = trimmed.iter().all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'+' | b'_' | b':' | b'e' | b'E' | b'x' | b'T' | b'Z'))
        && trimmed.iter().any(u8::is_ascii_digit)
        && (trimmed[0].is_ascii_digit() || matches!(trimmed[0], b'-' | b'+' | b'.'));
    if numeric {
        Tok::Num
    } else {
        Tok::Plain
    }
}

/// Where a `#` comment starts in YAML or TOML, outside quotes and at the start of a word.
fn hash_comment(line: &[u8], from: usize, also_semicolon: bool) -> Option<usize> {
    let mut at = from;
    let mut quote = None;
    while at < line.len() {
        let byte = line[at];
        match quote {
            Some(b'"') if byte == b'\\' => at += 1,
            Some(open) if byte == open => quote = None,
            Some(_) => {}
            None if byte == b'"' || byte == b'\'' => quote = Some(byte),
            None if (byte == b'#' || (also_semicolon && byte == b';')) && (at == 0 || line[at - 1].is_ascii_whitespace()) => return Some(at),
            None => {}
        }
        at += 1;
    }
    None
}

/// Colours a value: quoted strings, then plain words.
fn value_tokens(line: &[u8], from: usize, to: usize, yaml: bool, out: &mut Out) {
    let mut at = from;
    while at < to {
        let byte = line[at];
        if byte == b'"' || byte == b'\'' {
            let end = string_end(&line[..to], at + 1, byte, byte == b'"').unwrap_or(to);
            out.push(at, end, Tok::Str);
            at = end;
        } else if yaml && matches!(byte, b'&' | b'*' | b'!') && (at == from || line[at - 1].is_ascii_whitespace()) {
            let mut end = at + 1;
            while end < to && !line[end].is_ascii_whitespace() {
                end += 1;
            }
            out.push(at, end, if byte == b'!' { Tok::Type } else { Tok::Attr });
            at = end;
        } else if matches!(byte, b'[' | b']' | b'{' | b'}' | b',') {
            out.push(at, at + 1, Tok::Punct);
            at += 1;
        } else if byte.is_ascii_whitespace() {
            at += 1;
        } else {
            let mut end = at;
            while end < to && !matches!(line[end], b',' | b']' | b'}') && !(line[end].is_ascii_whitespace() && !yaml) {
                end += 1;
            }
            out.push(at, end, scalar_tok(&line[at..end], yaml));
            at = end.max(at + 1);
        }
    }
}

fn yaml_line(line: &[u8], out: &mut Out) {
    let comment = hash_comment(line, 0, false);
    let to = comment.unwrap_or(line.len());
    let mut at = 0;
    while at < to && line[at].is_ascii_whitespace() {
        at += 1;
    }
    if line[at..to].starts_with(b"---") || line[at..to].starts_with(b"...") {
        out.push(at, at + 3, Tok::Punct);
        at += 3;
    }
    while at < to && line[at] == b'-' && (at + 1 == to || line[at + 1].is_ascii_whitespace()) {
        out.push(at, at + 1, Tok::Punct);
        at += 1;
        while at < to && line[at].is_ascii_whitespace() {
            at += 1;
        }
    }
    // A key ends at a colon followed by a space or the line's end.
    let key_end = if at < to && matches!(line[at], b'"' | b'\'') {
        string_end(&line[..to], at + 1, line[at], line[at] == b'"').filter(|&end| line.get(end) == Some(&b':'))
    } else {
        (at..to).find(|&index| line[index] == b':' && (index + 1 == to || line[index + 1].is_ascii_whitespace()))
    };
    if let Some(end) = key_end {
        out.push(at, end, Tok::Key);
        at = end + 1;
    }
    value_tokens(line, at, to, true, out);
    if let Some(start) = comment {
        out.push(start, line.len(), Tok::Comment);
    }
}

fn toml_line(line: &[u8], ini: bool, state: &mut State, out: &mut Out) {
    let mut at = 0;
    if let Mode::Str { quote, .. } = state.mode {
        match find(line, 0, &[quote; 3]) {
            Some(end) => {
                out.push(0, end + 3, Tok::Str);
                state.mode = Mode::Normal;
                at = end + 3;
            }
            None => {
                out.push(0, line.len(), Tok::Str);
                return;
            }
        }
    }
    let comment = hash_comment(line, at, ini);
    let to = comment.unwrap_or(line.len());
    while at < to && line[at].is_ascii_whitespace() {
        at += 1;
    }
    if at < to && line[at] == b'[' {
        out.push(at, to, Tok::Heading);
    } else if let Some(equals) = (at..to).find(|&index| line[index] == b'=' || (ini && line[index] == b':')) {
        out.push(at, equals, Tok::Key);
        let mut value = equals + 1;
        while value < to && line[value].is_ascii_whitespace() {
            value += 1;
        }
        let triple = b"\"'".iter().copied().find(|&quote| !ini && line[value..to].starts_with(&[quote; 3]));
        if let Some(quote) = triple {
            match find(line, value + 3, &[quote; 3]) {
                Some(end) => out.push(value, end + 3, Tok::Str),
                None => {
                    state.mode = Mode::Str { quote, triple: true };
                    out.push(value, line.len(), Tok::Str);
                    return;
                }
            }
        } else if ini {
            let tok = if line.get(value) == Some(&b'"') { Tok::Str } else { scalar_tok(&line[value..to], false) };
            out.push(value, to, tok);
        } else {
            value_tokens(line, value, to, false, out);
        }
    }
    if let Some(start) = comment {
        out.push(start, line.len(), Tok::Comment);
    }
}

fn markdown_line(line: &[u8], state: &mut State, out: &mut Out) {
    let indent = line.iter().take_while(|b| **b == b' ').count();
    let rest = &line[indent..];
    if rest.starts_with(b"```") || rest.starts_with(b"~~~") {
        state.mode = if state.mode == Mode::Fence { Mode::Normal } else { Mode::Fence };
        out.push(0, line.len(), Tok::Punct);
        return;
    }
    if state.mode == Mode::Fence {
        out.push(0, line.len(), Tok::Str);
        return;
    }
    let hashes = rest.iter().take_while(|&&b| b == b'#').count();
    if (1..=6).contains(&hashes) && (rest.len() == hashes || rest[hashes] == b' ') && indent < 4 {
        out.push(0, line.len(), Tok::Heading);
        return;
    }
    if rest.first() == Some(&b'>') {
        out.push(0, line.len(), Tok::Comment);
        return;
    }
    let mut at = indent;
    let marker = match rest {
        [b'-' | b'*' | b'+', b' ', ..] => 1,
        _ => {
            let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
            if digits > 0 && rest.get(digits) == Some(&b'.') && rest.get(digits + 1) == Some(&b' ') {
                digits + 1
            } else {
                0
            }
        }
    };
    if marker > 0 {
        out.push(at, at + marker, Tok::Punct);
        at += marker;
    }
    while at < line.len() {
        match line[at] {
            b'`' => {
                let end = string_end(line, at + 1, b'`', false).unwrap_or(line.len());
                out.push(at, end, Tok::Str);
                at = end;
            }
            b'[' => match (find(line, at, b"]("), find(line, at, b")")) {
                (Some(middle), Some(close)) if middle < close => {
                    out.push(at, middle + 1, Tok::Key);
                    out.push(middle + 1, close + 1, Tok::Attr);
                    at = close + 1;
                }
                _ => at += 1,
            },
            b'*' | b'_' if line.get(at + 1) == Some(&line[at]) => {
                out.push(at, at + 2, Tok::Punct);
                at += 2;
            }
            _ => at += 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Found = Vec<Vec<(String, Tok)>>;

    fn tokens(lang: Lang, text: &str) -> Found {
        let lines: Vec<String> = text.lines().map(str::to_owned).collect();
        highlight(&lines, lang)
            .into_iter()
            .zip(&lines)
            .map(|(spans, line)| spans.iter().map(|span| (line[span.start as usize..span.end as usize].to_owned(), span.tok)).collect())
            .collect()
    }

    fn has(found: &Found, text: &str, tok: Tok) -> bool {
        found.iter().flatten().any(|(t, k)| t == text && *k == tok)
    }

    const ALL: [Lang; 20] = [
        Lang::Rust,
        Lang::C,
        Lang::Cpp,
        Lang::JavaScript,
        Lang::TypeScript,
        Lang::Python,
        Lang::Go,
        Lang::Java,
        Lang::CSharp,
        Lang::Shell,
        Lang::PowerShell,
        Lang::Html,
        Lang::Xml,
        Lang::Css,
        Lang::Json,
        Lang::Yaml,
        Lang::Toml,
        Lang::Ini,
        Lang::Sql,
        Lang::Markdown,
    ];

    #[test]
    fn languages_come_from_names() {
        assert_eq!(lang_for("main.rs"), Some(Lang::Rust));
        assert_eq!(lang_for("App.TSX"), Some(Lang::TypeScript));
        assert_eq!(lang_for("Cargo.lock"), Some(Lang::Toml));
        assert_eq!(lang_for("Dockerfile"), Some(Lang::Shell));
        assert_eq!(lang_for(".eslintrc"), Some(Lang::Json));
        assert_eq!(lang_for(".rs"), None);
        assert_eq!(lang_for("notes.txt"), None);
        assert_eq!(lang_for("noextension"), None);
    }

    #[test]
    fn rust_keywords_strings_comments_and_lifetimes() {
        let found = tokens(Lang::Rust, "fn main<'a>(x: &'a str) -> u32 {\n    let s = \"hi \\\" there\"; // note\n    println!(\"{}\", 0x1F + 2.5e-3); 'c'\n}");
        assert!(has(&found, "fn", Tok::Keyword));
        assert!(has(&found, "'a", Tok::Type));
        assert!(has(&found, "u32", Tok::Type));
        assert!(has(&found, "\"hi \\\" there\"", Tok::Str));
        assert!(has(&found, "// note", Tok::Comment));
        assert!(has(&found, "println!", Tok::Macro));
        assert!(has(&found, "0x1F", Tok::Num));
        assert!(has(&found, "2.5e-3", Tok::Num));
        assert!(has(&found, "'c'", Tok::Str));
        assert!(has(&tokens(Lang::Rust, "run (1)"), "run", Tok::Func));
        let range = tokens(Lang::Rust, "for i in 0..10 {}");
        assert!(has(&range, "0", Tok::Num) && has(&range, "10", Tok::Num));
    }

    #[test]
    fn comments_and_strings_carry_over_lines() {
        let found = tokens(Lang::Rust, "a /* one\nstill /* nested */ in\nout */ b\nr#\"raw\nend\"# c");
        assert_eq!(found[1], vec![("still /* nested */ in".to_owned(), Tok::Comment)]);
        assert_eq!(found[2][0], ("out */".to_owned(), Tok::Comment));
        assert_eq!(found[3], vec![("r#\"raw".to_owned(), Tok::Str)]);
        assert_eq!(found[4][0], ("end\"#".to_owned(), Tok::Str));
        let python = tokens(Lang::Python, "x = \"\"\"doc\nmore\n\"\"\" # done\n@decorator\ndef f(): return None");
        assert_eq!(python[1], vec![("more".to_owned(), Tok::Str)]);
        assert!(has(&python, "# done", Tok::Comment));
        assert!(has(&python, "@decorator", Tok::Macro));
        assert!(has(&python, "None", Tok::Literal));
        let js = tokens(Lang::JavaScript, "const t = `a\nb` + 1;");
        assert_eq!(js[1][0], ("b`".to_owned(), Tok::Str));
        assert!(has(&js, "1", Tok::Num));
    }

    #[test]
    fn c_preprocessor_go_java_csharp_shell_and_sql() {
        assert!(has(&tokens(Lang::C, "#include <stdio.h>\nint x;"), "#include <stdio.h>", Tok::Macro));
        assert!(has(&tokens(Lang::Go, "func main() { var s string = `raw\\` }"), "`raw\\`", Tok::Str));
        assert!(has(&tokens(Lang::Java, "@Override public void run() {}"), "@Override", Tok::Macro));
        assert!(has(&tokens(Lang::CSharp, "var p = @\"C:\\dir\"\"x\";"), "@\"C:\\dir\"\"x\"", Tok::Str));
        let shell = tokens(Lang::Shell, "if [ \"$HOME\" ]; then echo ${PATH} # hi\nfi\nurl=a#b");
        assert!(has(&shell, "if", Tok::Keyword));
        assert!(has(&shell, "${PATH}", Tok::Attr));
        assert!(has(&shell, "# hi", Tok::Comment));
        assert!(!shell[2].iter().any(|(_, tok)| *tok == Tok::Comment));
        let powershell = tokens(Lang::PowerShell, "<# block\n#> $x = $TRUE");
        assert!(has(&powershell, "<# block", Tok::Comment));
        assert!(has(&powershell, "$TRUE", Tok::Literal));
        let sql = tokens(Lang::Sql, "SELECT name FROM users WHERE id = 3 -- why");
        assert!(has(&sql, "SELECT", Tok::Keyword));
        assert!(has(&sql, "-- why", Tok::Comment));
        assert!(has(&sql, "3", Tok::Num));
    }

    #[test]
    fn markup_css_and_data_formats() {
        let html = tokens(Lang::Html, "<div class=\"a\"\n  id='b'>x &amp; y<!-- c\nd --></div>");
        assert!(has(&html, "<div", Tok::Tag));
        assert!(has(&html, "class", Tok::Attr));
        assert!(has(&html, "'b'", Tok::Str));
        assert!(has(&html, "&amp;", Tok::Literal));
        assert!(has(&html, "d -->", Tok::Comment));
        let css = tokens(Lang::Css, "a.link:hover { color: #fff; margin: 4px 50%; }");
        assert!(has(&css, "color", Tok::Key));
        assert!(has(&css, "#fff", Tok::Num));
        assert!(has(&css, "4px", Tok::Num));
        assert!(has(&css, "50%", Tok::Num));
        let json = tokens(Lang::Json, "{\"name\": \"x\", \"n\": -1.5e3, \"ok\": true}");
        assert!(has(&json, "\"name\"", Tok::Key));
        assert!(has(&json, "\"x\"", Tok::Str));
        assert!(has(&json, "-1.5e3", Tok::Num));
        assert!(has(&json, "true", Tok::Literal));
        let yaml = tokens(Lang::Yaml, "name: Waypoint # app\n- port: 8080\nlist: [a, \"b\"]");
        assert!(has(&yaml, "name", Tok::Key));
        assert!(has(&yaml, "# app", Tok::Comment));
        assert!(has(&yaml, "8080", Tok::Num));
        assert!(has(&yaml, "\"b\"", Tok::Str));
        let toml = tokens(Lang::Toml, "[package]\nname = \"waypoint\" # x\ndoc = '''\nlong\n'''\nn = 3");
        assert!(has(&toml, "[package]", Tok::Heading));
        assert!(has(&toml, "name ", Tok::Key));
        assert_eq!(toml[3], vec![("long".to_owned(), Tok::Str)]);
        assert!(has(&toml, "3", Tok::Num));
        let md = tokens(Lang::Markdown, "# Title\n- item `code` [link](http://x)\n```\nlet x\n```");
        assert!(has(&md, "# Title", Tok::Heading));
        assert!(has(&md, "`code`", Tok::Str));
        assert!(has(&md, "(http://x)", Tok::Attr));
        assert_eq!(md[3], vec![("let x".to_owned(), Tok::Str)]);
    }

    #[test]
    fn spans_stay_on_character_boundaries_and_long_lines_are_capped() {
        let text = "let é = \"ünïcode\\é\"; // ✓ done\nfn 名前() {} 5é\n'é' '\u{1F600}' '\\é";
        let lines: Vec<String> = text.lines().map(str::to_owned).collect();
        for lang in ALL {
            for (spans, line) in highlight(&lines, lang).iter().zip(&lines) {
                for span in spans {
                    assert!(span.start < span.end && span.end as usize <= line.len());
                    assert!(line.is_char_boundary(span.start as usize) && line.is_char_boundary(span.end as usize), "{lang:?} {line}");
                }
            }
        }
        let long = vec![format!("\"{}", "é".repeat(MAX_HIGHLIGHT_LINE))];
        let spans = &highlight(&long, Lang::Rust)[0];
        assert!(!spans.is_empty() && spans.iter().all(|span| span.end as usize <= MAX_HIGHLIGHT_LINE));
    }

    #[test]
    fn garbage_never_panics_or_overlaps() {
        let mut seed = 7u32;
        let chars: Vec<char> = "\"'`/*#<>-!{}[]:=\\$@r \n\tx1.é;&".chars().collect();
        let mut text = String::new();
        for _ in 0..20_000 {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            text.push(chars[(seed >> 16) as usize % chars.len()]);
        }
        let lines: Vec<String> = text.lines().map(str::to_owned).collect();
        for lang in ALL {
            for (spans, line) in highlight(&lines, lang).iter().zip(&lines) {
                assert!(spans.windows(2).all(|pair| pair[0].end <= pair[1].start), "{lang:?} overlaps in {line:?}");
                assert!(spans.iter().all(|span| line.is_char_boundary(span.start as usize) && line.is_char_boundary(span.end as usize)));
            }
        }
    }
}
