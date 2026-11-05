//! Reads a Mac `.DS_Store` file, as far as needed to learn where Finder says each item in the Trash
//! came from (its "Put Back" records, `ptbL` for the folder and `ptbN` for the name).
//!
//! The layout: a buddy-allocated file of blocks, whose table of contents names a B-tree ("DSDB")
//! of records. Each record is a file name, a four-letter field code, a four-letter type and a value.
//! Anything unexpected ends the reading with an error, and nothing is ever written.

// Only a Mac has a Trash with these notes; elsewhere it's kept for its tests.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

use std::collections::HashMap;
use std::path::PathBuf;

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn take(&mut self, count: usize) -> Result<&[u8], String> {
        let end = self.at.checked_add(count).filter(|end| *end <= self.data.len()).ok_or("The .DS_Store file ends too soon.")?;
        let piece = &self.data[self.at..end];
        self.at = end;
        Ok(piece)
    }

    fn u32(&mut self) -> Result<u32, String> {
        let bytes = self.take(4)?;
        Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn utf16(&mut self, units: usize) -> Result<String, String> {
        let bytes = self.take(units.checked_mul(2).ok_or("A name is too long.")?)?;
        let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|pair| u16::from_be_bytes(*pair)).collect();
        String::from_utf16(&units).map_err(|_| "A name isn't readable text.".to_owned())
    }
}

/// One value from a record. Only text is kept; other kinds are skipped over.
enum Value {
    Text(String),
    Other,
}

struct Store<'a> {
    data: &'a [u8],
    offsets: Vec<u32>,
}

impl Store<'_> {
    /// Where a block's contents start. Addresses carry the block's size in their low five bits.
    fn block(&self, number: u32) -> Result<Reader<'_>, String> {
        let address = *self.offsets.get(number as usize).ok_or("A block is missing from the .DS_Store file.")?;
        let start = (address & !0x1f) as usize + 4;
        if start >= self.data.len() {
            return Err("A block lies past the end of the .DS_Store file.".into());
        }
        Ok(Reader { data: self.data, at: start })
    }
}

fn read_record(reader: &mut Reader) -> Result<(String, [u8; 4], Value), String> {
    let name_length = reader.u32()? as usize;
    let name = reader.utf16(name_length)?;
    let code: [u8; 4] = reader.take(4)?.try_into().map_err(|_| "Bad field code.")?;
    let kind: [u8; 4] = reader.take(4)?.try_into().map_err(|_| "Bad field type.")?;
    let value = match &kind {
        b"bool" => {
            reader.take(1)?;
            Value::Other
        }
        b"long" | b"shor" | b"type" => {
            reader.take(4)?;
            Value::Other
        }
        b"comp" | b"dutc" => {
            reader.take(8)?;
            Value::Other
        }
        b"blob" => {
            let length = reader.u32()? as usize;
            reader.take(length)?;
            Value::Other
        }
        b"ustr" => {
            let length = reader.u32()? as usize;
            Value::Text(reader.utf16(length)?)
        }
        _ => return Err(format!("Unknown field type {:?}.", String::from_utf8_lossy(&kind))),
    };
    Ok((name, code, value))
}

/// Visits every record in the tree below `node`, in order.
fn walk(store: &Store, node: u32, depth: usize, visit: &mut dyn FnMut(String, [u8; 4], Value)) -> Result<(), String> {
    if depth > 32 {
        return Err("The .DS_Store tree is too deep.".into());
    }
    let mut reader = store.block(node)?;
    let last_child = reader.u32()?;
    let count = reader.u32()?;
    for _ in 0..count {
        if last_child != 0 {
            let child = reader.u32()?;
            walk(store, child, depth + 1, visit)?;
        }
        let (name, code, value) = read_record(&mut reader)?;
        visit(name, code, value);
    }
    if last_child != 0 {
        walk(store, last_child, depth + 1, visit)?;
    }
    Ok(())
}

/// For each item named in the Trash, where it was before: its folder from the top of its drive,
/// and its name there.
pub fn put_back_records(data: &[u8]) -> Result<HashMap<String, (String, String)>, String> {
    let mut reader = Reader { data, at: 0 };
    if reader.u32()? != 1 || reader.take(4)? != b"Bud1" {
        return Err("That isn't a .DS_Store file.".into());
    }
    let root_offset = reader.u32()? as usize;
    let mut reader = Reader { data, at: root_offset + 4 };
    let count = reader.u32()? as usize;
    reader.u32()?;
    let padded = count.div_ceil(256) * 256;
    let mut offsets = Vec::with_capacity(count);
    for index in 0..padded {
        let value = reader.u32()?;
        if index < count {
            offsets.push(value);
        }
    }
    let mut directory = None;
    let entries = reader.u32()?;
    for _ in 0..entries {
        let length = reader.take(1)?[0] as usize;
        let name = reader.take(length)?.to_vec();
        let value = reader.u32()?;
        if name == b"DSDB" {
            directory = Some(value);
        }
    }
    let store = Store { data, offsets };
    let mut header = store.block(directory.ok_or("The .DS_Store file has no records.")?)?;
    let root = header.u32()?;
    let mut folders: HashMap<String, String> = HashMap::new();
    let mut names: HashMap<String, String> = HashMap::new();
    walk(&store, root, 0, &mut |name, code, value| {
        if let Value::Text(text) = value {
            match &code {
                b"ptbL" => {
                    folders.insert(name, text);
                }
                b"ptbN" => {
                    names.insert(name, text);
                }
                _ => {}
            }
        }
    })?;
    Ok(folders
        .into_iter()
        .map(|(item, folder)| {
            let original = names.remove(&item).unwrap_or_else(|| item.clone());
            (item, (folder, original))
        })
        .collect())
}

/// The full path something in the home Trash came from, given its Put Back record.
pub fn original_path(folder: &str, name: &str) -> PathBuf {
    PathBuf::from("/").join(folder.trim_start_matches('/')).join(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_be_bytes).collect()
    }

    fn record(name: &str, code: &[u8; 4], text: &str) -> Vec<u8> {
        let mut out = (name.encode_utf16().count() as u32).to_be_bytes().to_vec();
        out.extend(utf16(name));
        out.extend(code);
        out.extend(b"ustr");
        out.extend((text.encode_utf16().count() as u32).to_be_bytes());
        out.extend(utf16(text));
        out
    }

    /// A small .DS_Store laid out as Finder does: header, a root block of offsets and contents,
    /// the DSDB header block, and one leaf of records.
    fn store_with(records: &[Vec<u8>], extra: &[u8]) -> Vec<u8> {
        let mut leaf = 0u32.to_be_bytes().to_vec();
        leaf.extend((records.len() as u32).to_be_bytes());
        for record in records {
            leaf.extend(record);
        }
        leaf.extend(extra);
        // Blocks at fixed places, each a power of two in size, counted from byte 4.
        let (root_at, dsdb_at, leaf_at) = (0x20u32, 0x1400u32, 0x1800u32);
        let mut file = vec![0u8; 0x4000];
        file[0..4].copy_from_slice(&1u32.to_be_bytes());
        file[4..8].copy_from_slice(b"Bud1");
        file[8..12].copy_from_slice(&root_at.to_be_bytes());
        let mut root = 3u32.to_be_bytes().to_vec();
        root.extend(0u32.to_be_bytes());
        root.extend((root_at | 0x0b).to_be_bytes());
        root.extend((dsdb_at | 0x05).to_be_bytes());
        root.extend((leaf_at | 0x0c).to_be_bytes());
        root.extend(vec![0u8; 253 * 4]);
        root.extend(1u32.to_be_bytes());
        root.push(4);
        root.extend(b"DSDB");
        root.extend(1u32.to_be_bytes());
        let mut dsdb = 2u32.to_be_bytes().to_vec();
        dsdb.extend([0u32, records.len() as u32, 1, 0x1000].iter().flat_map(|value| value.to_be_bytes()));
        let mut put = |at: u32, bytes: &[u8]| file[at as usize + 4..at as usize + 4 + bytes.len()].copy_from_slice(bytes);
        put(root_at, &root);
        put(dsdb_at, &dsdb);
        put(leaf_at, &leaf);
        file
    }

    #[test]
    fn put_back_records_are_read() {
        let records = [
            record("Report.pdf", b"ptbL", "Users/me/Documents/"),
            record("Report.pdf", b"ptbN", "Report.pdf"),
            record("photo 10.12.03.jpg", b"ptbL", "Users/me/Desktop/"),
            record("photo 10.12.03.jpg", b"ptbN", "photo.jpg"),
        ];
        let found = put_back_records(&store_with(&records, &[])).unwrap();
        assert_eq!(found["Report.pdf"], ("Users/me/Documents/".to_owned(), "Report.pdf".to_owned()));
        assert_eq!(found["photo 10.12.03.jpg"].1, "photo.jpg");
        assert_eq!(original_path("Users/me/Desktop/", "photo.jpg"), PathBuf::from("/Users/me/Desktop/photo.jpg"));
    }

    #[test]
    fn other_fields_are_stepped_over() {
        let mut blob = (".".encode_utf16().count() as u32).to_be_bytes().to_vec();
        blob.extend(utf16("."));
        blob.extend(b"vSrnlong");
        blob.extend(1u32.to_be_bytes());
        let records = [blob, record("a.txt", b"ptbL", "Users/me/")];
        let found = put_back_records(&store_with(&records, &[])).unwrap();
        assert_eq!(found["a.txt"], ("Users/me/".to_owned(), "a.txt".to_owned()));
    }

    #[test]
    fn damaged_files_are_refused_not_misread() {
        assert!(put_back_records(b"not a store").is_err());
        let mut broken = store_with(&[record("a.txt", b"ptbL", "Users/me/")], &[]);
        broken.truncate(0x1810);
        assert!(put_back_records(&broken).is_err());
    }
}
