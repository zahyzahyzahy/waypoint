//! The words in office documents, for the search index: Word, Excel and PowerPoint files, and
//! their OpenDocument cousins. Each is a ZIP of XML, so only the parts holding the text are
//! unpacked, never more than `MOST_XML` bytes of them, and the tags are dropped. Nothing in a
//! document is ever run, and pictures, macros and embedded files are never looked at.

use std::path::Path;

/// Endings of the documents whose words can be read.
pub const DOCUMENT_ENDINGS: &[&str] = &["docx", "docm", "xlsx", "xlsm", "pptx", "pptm", "odt", "ods", "odp"];

/// At most this much XML is unpacked from one document, however small it claims to be, so a
/// document made to unpack into gigabytes costs nothing.
const MOST_XML: u64 = 8 << 20;

/// The most slides read from one presentation.
const MOST_SLIDES: usize = 500;

/// Which parts of a document hold its words.
fn wanted_part(ending: &str, name: &str) -> bool {
    match ending {
        "docx" | "docm" => name == "word/document.xml" || name.starts_with("word/footnotes") || name.starts_with("word/endnotes"),
        // Cell text is kept once, in the shared strings; numbers aren't words worth finding.
        "xlsx" | "xlsm" => name == "xl/sharedStrings.xml",
        "pptx" | "pptm" => name.starts_with("ppt/slides/slide") && name.ends_with(".xml") && !name.contains("/_rels/"),
        "odt" | "ods" | "odp" => name == "content.xml",
        _ => false,
    }
}

/// The words of a document, at most `most` bytes of them, or None if it can't be read or isn't
/// one of [`DOCUMENT_ENDINGS`].
pub fn document_text(path: &Path, most: usize) -> Option<String> {
    let ending = path.extension()?.to_str()?.to_ascii_lowercase();
    if !DOCUMENT_ENDINGS.contains(&ending.as_str()) {
        return None;
    }
    let mut parts = crate::archive::zip_parts(path, &|name| wanted_part(&ending, name), MOST_SLIDES, MOST_XML).ok()?;
    if parts.is_empty() {
        return None;
    }
    // Slides in the order they're numbered, not the order the ZIP happens to keep them in.
    parts.sort_by(|a, b| crate::fsops::natural_cmp(&a.0, &b.0));
    let mut text = String::new();
    for (_, xml) in &parts {
        words_of_xml(&String::from_utf8_lossy(xml), &mut text, most);
        if text.len() >= most {
            break;
        }
    }
    Some(text)
}

/// Tags after which a word ends: paragraphs, line breaks, tabs, cells and shared strings. Word
/// splits a word over several runs when its formatting changes, so other tags join what's
/// either side of them.
fn ends_a_word(tag: &str) -> bool {
    let local = tag.rsplit(':').next().unwrap_or(tag);
    matches!(local, "p" | "br" | "tab" | "cr" | "h" | "s" | "line-break" | "si" | "tc" | "table-cell" | "list-item")
}

/// Tags whose text isn't the document's words: field codes, deleted text and the like.
fn hidden_text(tag: &str) -> bool {
    matches!(tag, "w:instrText" | "w:delText" | "w:fldData" | "office:annotation" | "office:binary-data")
}

/// Adds the text between `xml`'s tags to `out`, entities decoded, until `out` holds `most` bytes.
fn words_of_xml(xml: &str, out: &mut String, most: usize) {
    let mut rest = xml;
    let mut hidden: Option<String> = None;
    let space = |out: &mut String| {
        if !out.is_empty() && !out.ends_with(' ') {
            out.push(' ');
        }
    };
    while !rest.is_empty() && out.len() < most {
        let Some(open) = rest.find('<') else {
            if hidden.is_none() {
                push_decoded(rest, out, most);
            }
            break;
        };
        if hidden.is_none() {
            push_decoded(&rest[..open], out, most);
        }
        rest = &rest[open..];
        // Comments and CDATA sections end with their own marks; anything else at the next '>'.
        let end = if rest.starts_with("<!--") {
            rest.find("-->").map(|at| at + 3)
        } else if let Some(body) = rest.strip_prefix("<![CDATA[") {
            if let Some(at) = body.find("]]>") {
                if hidden.is_none() {
                    push_decoded(&body[..at].replace('&', "&amp;"), out, most);
                }
                Some(9 + at + 3)
            } else {
                None
            }
        } else {
            rest.find('>').map(|at| at + 1)
        };
        let Some(end) = end else { break };
        let tag = &rest[..end];
        rest = &rest[end..];
        let closing = tag.starts_with("</");
        let self_closing = tag.ends_with("/>");
        let name: String = tag.trim_start_matches(['<', '/']).chars().take_while(|c| !c.is_whitespace() && *c != '>' && *c != '/').collect();
        match &hidden {
            Some(open) if closing && *open == name => hidden = None,
            Some(_) => {}
            None if !closing && !self_closing && hidden_text(&name) => hidden = Some(name),
            None if ends_a_word(&name) && (closing || self_closing) => space(out),
            None => {}
        }
    }
    if out.len() > most {
        let mut cut = most;
        while !out.is_char_boundary(cut) {
            cut -= 1;
        }
        out.truncate(cut);
    }
}

/// Text with XML's entities turned back into characters. One that isn't understood is kept as
/// it's written.
fn push_decoded(text: &str, out: &mut String, most: usize) {
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        if out.len() >= most {
            return;
        }
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        // Looked for byte by byte: the twelfth byte may be inside a letter such as 語.
        let Some(semi) = rest.bytes().take(12).position(|byte| byte == b';') else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..semi];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => entity
                .strip_prefix("#x")
                .or_else(|| entity.strip_prefix("#X"))
                .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                .or_else(|| entity.strip_prefix('#').and_then(|dec| dec.parse().ok()))
                .and_then(char::from_u32),
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &rest[semi + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn words(xml: &str) -> String {
        let mut out = String::new();
        words_of_xml(xml, &mut out, 1 << 20);
        out
    }

    #[test]
    fn runs_join_and_paragraphs_part() {
        let xml = r#"<?xml version="1.0"?><w:document><w:body><w:p><w:r><w:t>Hel</w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>lo</w:t></w:r><w:r><w:tab/><w:t xml:space="preserve">world</w:t></w:r></w:p><w:p><w:r><w:t>Next</w:t></w:r></w:p></w:body></w:document>"#;
        assert_eq!(words(xml).trim(), "Hello world Next");
    }

    #[test]
    fn entities_comments_and_field_codes() {
        assert_eq!(words("<a:t>Fish &amp; chips &lt;3 &#233;t&#xE9; &bogus; &</a:t>").trim(), "Fish & chips <3 été &bogus; &");
        assert_eq!(words("<w:p><w:t>kept</w:t><!-- <w:t>not</w:t> --><w:instrText> PAGE </w:instrText><w:delText>gone</w:delText></w:p>").trim(), "kept");
        assert_eq!(words("<t><![CDATA[a < b & c]]></t>").trim(), "a < b & c");
    }

    #[test]
    fn damaged_xml_never_panics_and_stays_within_bounds() {
        for xml in ["<", "<w:t", "&#xFFFFFFFF;", "<!-- never closed", "<![CDATA[open", "text & more", "<a></b></c>", "é<é>é"] {
            let _ = words(xml);
        }
        // An ampersand followed by letters of more than one byte, where twelve bytes on is mid-letter.
        assert_eq!(words("<t>&amp;日本語のテキスト</t>"), "&日本語のテキスト");
        assert_eq!(words("<t>A & ééééééé</t>"), "A & ééééééé");
        let mut out = String::new();
        words_of_xml(&"<p>ééééé</p>".repeat(1000), &mut out, 101);
        assert!(out.len() <= 101 && out.is_char_boundary(out.len()));
    }

    /// A document made the way an office program lays one out: a ZIP of these parts.
    fn make_zip(path: &Path, parts: &[(&str, &str)]) {
        let work = path.with_extension("parts");
        let _ = fs::remove_dir_all(&work);
        let mut tops = Vec::new();
        for (name, body) in parts {
            let file = work.join(name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, body).unwrap();
            let top = work.join(name.split('/').next().unwrap());
            if !tops.contains(&top) {
                tops.push(top);
            }
        }
        let made = crate::archive::create_zip(&tops, &work, &std::sync::atomic::AtomicBool::new(false)).unwrap();
        fs::rename(made, path).unwrap();
        fs::remove_dir_all(&work).unwrap();
    }

    #[test]
    fn documents_give_their_words() {
        let dir = std::env::temp_dir().join(format!("waypoint-doctext-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let docx = dir.join("Report.DOCX");
        make_zip(&docx, &[("[Content_Types].xml", "<Types/>"), ("word/document.xml", "<w:document><w:p><w:t>Quarterly budget</w:t></w:p></w:document>"), ("word/media/image1.png", "not text")]);
        assert_eq!(document_text(&docx, 1000).unwrap().trim(), "Quarterly budget");

        let pptx = dir.join("talk.pptx");
        make_zip(&pptx, &[("ppt/slides/slide10.xml", "<a:p><a:t>ten</a:t></a:p>"), ("ppt/slides/slide2.xml", "<a:p><a:t>two</a:t></a:p>"), ("ppt/slides/_rels/slide2.xml.rels", "<r>rels</r>")]);
        assert_eq!(document_text(&pptx, 1000).unwrap().trim(), "two ten", "slides in their order, links left out");

        let xlsx = dir.join("sheet.xlsx");
        make_zip(&xlsx, &[("xl/sharedStrings.xml", "<sst><si><t>Name</t></si><si><t>Total</t></si></sst>")]);
        assert_eq!(document_text(&xlsx, 1000).unwrap().trim(), "Name Total");

        let odt = dir.join("letter.odt");
        make_zip(&odt, &[("content.xml", "<office:text><text:p>Dear <text:span>Sam</text:span></text:p></office:text>")]);
        assert_eq!(document_text(&odt, 1000).unwrap().trim(), "Dear Sam");

        let fake = dir.join("fake.docx");
        fs::write(&fake, "just text, not a zip").unwrap();
        assert!(document_text(&fake, 1000).is_none());
        assert!(document_text(&dir.join("notes.txt"), 1000).is_none());
        let _ = fs::remove_dir_all(&dir);
    }
}
