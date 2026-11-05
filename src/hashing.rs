//! SHA-256 checksums, checksum files, and finding files with the same contents. All of it is
//! meant for background threads.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering as AtomicOrdering};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::SystemTime;

use eframe::egui;

use crate::fsops::describe_error;

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3,
    0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
    0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208,
    0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

/// SHA-256, as in FIPS 180-4.
pub struct Sha256 {
    state: [u32; 8],
    buffer: [u8; 64],
    filled: usize,
    length: u64,
}

impl Default for Sha256 {
    fn default() -> Self {
        Sha256 {
            state: [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19],
            buffer: [0; 64],
            filled: 0,
            length: 0,
        }
    }
}

impl Sha256 {
    pub fn update(&mut self, mut data: &[u8]) {
        self.length = self.length.wrapping_add(data.len() as u64);
        if self.filled > 0 {
            let take = (64 - self.filled).min(data.len());
            self.buffer[self.filled..self.filled + take].copy_from_slice(&data[..take]);
            self.filled += take;
            data = &data[take..];
            if self.filled < 64 {
                return;
            }
            let block = self.buffer;
            compress(&mut self.state, &block);
            self.filled = 0;
        }
        let (blocks, rest) = data.as_chunks::<64>();
        for block in blocks {
            compress(&mut self.state, block);
        }
        self.buffer[..rest.len()].copy_from_slice(rest);
        self.filled = rest.len();
    }

    pub fn finish(mut self) -> [u8; 32] {
        let bits = self.length.wrapping_mul(8);
        let mut tail = [0u8; 128];
        tail[..self.filled].copy_from_slice(&self.buffer[..self.filled]);
        tail[self.filled] = 0x80;
        let end = if self.filled < 56 { 64 } else { 128 };
        tail[end - 8..end].copy_from_slice(&bits.to_be_bytes());
        for block in tail[..end].as_chunks::<64>().0 {
            compress(&mut self.state, block);
        }
        let mut out = [0u8; 32];
        for (place, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(self.state) {
            *place = word.to_be_bytes();
        }
        out
    }
}

fn compress(state: &mut [u32; 8], block: &[u8; 64]) {
    let mut w = [0u32; 64];
    for (word, bytes) in w.iter_mut().zip(block.as_chunks::<4>().0) {
        *word = u32::from_be_bytes(*bytes);
    }
    for i in 16..64 {
        let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
        let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
    }
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
    for i in 0..64 {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let choose = (e & f) ^ (!e & g);
        let t1 = h.wrapping_add(s1).wrapping_add(choose).wrapping_add(K[i]).wrapping_add(w[i]);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let majority = (a & b) ^ (a & c) ^ (b & c);
        let t2 = s0.wrapping_add(majority);
        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(t1);
        d = c;
        c = b;
        b = a;
        a = t1.wrapping_add(t2);
    }
    for (value, add) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
        *value = value.wrapping_add(add);
    }
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[derive(Default)]
pub struct Counter {
    pub files: AtomicU64,
    pub bytes: AtomicU64,
}

const STOPPED: &str = "Stopped.";
const PIECE: usize = 1 << 20;

/// The SHA-256 of a file's first `limit` bytes, or all of it.
pub fn hash_file(path: &Path, limit: Option<u64>, stop: &AtomicBool, counter: &Counter) -> Result<[u8; 32], String> {
    let mut file = fs::File::open(path).map_err(|e| describe_error(&e))?;
    let mut hasher = Sha256::default();
    let mut piece = vec![0u8; PIECE];
    let mut left = limit.unwrap_or(u64::MAX);
    while left > 0 {
        if stop.load(AtomicOrdering::Relaxed) {
            return Err(STOPPED.into());
        }
        let want = piece.len().min(usize::try_from(left).unwrap_or(usize::MAX));
        let read = match file.read(&mut piece[..want]) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(describe_error(&error)),
        };
        hasher.update(&piece[..read]);
        counter.bytes.fetch_add(read as u64, AtomicOrdering::Relaxed);
        left -= read as u64;
    }
    Ok(hasher.finish())
}

// ------------------------------------------------------------------------------------------------
// Checksum files, in the `sha256sum` layout: the hash, two spaces (or a space and a star), the name.

pub fn checksum_line(hash: &str, name: &str) -> String {
    format!("{hash}  {name}")
}

/// Hashes and names from a checksum file. Lines that aren't a SHA-256 line are skipped.
pub fn parse_checksum_file(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim_end();
            let (hash, rest) = line.split_at_checked(64)?;
            if !hash.chars().all(|c| c.is_ascii_hexdigit()) {
                return None;
            }
            let name = rest.strip_prefix("  ").or_else(|| rest.strip_prefix(" *"))?;
            (!name.is_empty()).then(|| (hash.to_ascii_lowercase(), name.to_owned()))
        })
        .collect()
}

pub fn is_checksum_file(path: &Path) -> bool {
    path.extension().is_some_and(|extension| {
        let extension = extension.to_string_lossy().to_ascii_lowercase();
        extension == "sha256" || extension == "sha256sum"
    })
}

/// Whether what someone pasted is the same checksum, ignoring case and spaces around it.
pub fn same_checksum(pasted: &str, hash: &str) -> bool {
    let pasted: String = pasted.chars().filter(|c| !c.is_whitespace()).collect();
    pasted.eq_ignore_ascii_case(hash)
}

// ------------------------------------------------------------------------------------------------
// Duplicates

#[derive(Clone, Debug)]
pub struct DupFile {
    pub path: PathBuf,
    pub modified: Option<SystemTime>,
}

#[derive(Clone, Debug)]
pub struct Group {
    pub size: u64,
    pub files: Vec<DupFile>,
}

impl Group {
    /// What removing all but one would free.
    pub fn spare(&self) -> u64 {
        self.size * (self.files.len() as u64).saturating_sub(1)
    }
}

/// Files up to this size are fully hashed by the first pass.
const QUICK_BYTES: u64 = 64 << 10;

/// Files with the same contents, found by size, then a hash of the start, then a hash of the
/// whole. Empty files and links are left out. Biggest savings first.
pub fn find_duplicates(roots: &[PathBuf], stop: &AtomicBool, counter: &Counter) -> Result<Vec<Group>, String> {
    let mut by_size: HashMap<u64, Vec<DupFile>> = HashMap::new();
    let mut folders = crate::fsguard::Seen::default();
    let mut pending: Vec<(PathBuf, usize)> = roots.iter().map(|root| (root.clone(), 0)).collect();
    while let Some((dir, depth)) = pending.pop() {
        if stop.load(AtomicOrdering::Relaxed) {
            return Err(STOPPED.into());
        }
        let Ok(read) = fs::read_dir(&dir) else { continue };
        for item in read.flatten() {
            let Ok(meta) = item.metadata() else { continue };
            if meta.file_type().is_symlink() || crate::fsops::is_leftover_name(&item.file_name().to_string_lossy()) {
                continue;
            }
            if meta.is_dir() {
                if depth < crate::fsguard::MOST_DEPTH && folders.first_folder(&item.path(), &meta) {
                    pending.push((item.path(), depth + 1));
                }
            } else if meta.len() > 0 {
                counter.files.fetch_add(1, AtomicOrdering::Relaxed);
                by_size.entry(meta.len()).or_default().push(DupFile { path: item.path(), modified: meta.modified().ok() });
            }
        }
    }
    let mut groups = Vec::new();
    for (size, files) in by_size.into_iter().filter(|(_, files)| files.len() > 1) {
        // Two names for one file (a hard link) aren't two copies: deleting one frees nothing.
        let mut seen = crate::fsguard::Seen::default();
        let files: Vec<DupFile> = files.into_iter().filter(|file| fs::metadata(&file.path).is_ok_and(|meta| seen.first_time(&file.path, &meta))).collect();
        if files.len() < 2 {
            continue;
        }
        for quick in split_by_hash(files, Some(QUICK_BYTES), stop, counter)? {
            let whole = if size <= QUICK_BYTES { vec![quick] } else { split_by_hash(quick, None, stop, counter)? };
            groups.extend(whole.into_iter().map(|files| Group { size, files }));
        }
    }
    for group in &mut groups {
        group.files.sort_by(|a, b| a.path.cmp(&b.path));
    }
    groups.sort_by(|a, b| b.spare().cmp(&a.spare()).then_with(|| a.files[0].path.cmp(&b.files[0].path)));
    Ok(groups)
}

/// Splits files into lists with the same hash, keeping only lists of two or more.
fn split_by_hash(files: Vec<DupFile>, limit: Option<u64>, stop: &AtomicBool, counter: &Counter) -> Result<Vec<Vec<DupFile>>, String> {
    let mut by_hash: HashMap<[u8; 32], Vec<DupFile>> = HashMap::new();
    for file in files {
        match hash_file(&file.path, limit, stop, counter) {
            Ok(hash) => by_hash.entry(hash).or_default().push(file),
            Err(error) if error == STOPPED => return Err(error),
            // Unreadable files simply can't be shown to be duplicates.
            Err(_) => {}
        }
    }
    Ok(by_hash.into_values().filter(|files| files.len() > 1).collect())
}

/// A duplicate search running in the background.
pub struct DupRun {
    pub rx: Receiver<Result<Vec<Group>, String>>,
    pub stop: Arc<AtomicBool>,
    pub counter: Arc<Counter>,
}

impl Drop for DupRun {
    fn drop(&mut self) {
        self.stop.store(true, AtomicOrdering::Relaxed);
    }
}

pub fn spawn_duplicates(roots: Vec<PathBuf>, ctx: egui::Context) -> DupRun {
    let (tx, rx) = std::sync::mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let counter = Arc::new(Counter::default());
    let (halt, count) = (stop.clone(), counter.clone());
    std::thread::spawn(move || {
        let _ = tx.send(find_duplicates(&roots, &halt, &count));
        ctx.request_repaint();
    });
    DupRun { rx, stop, counter }
}

/// Each file's hash or error as it's done, with a stop switch and a count of what's been read.
pub type ChecksumRun = (Receiver<(usize, Result<String, String>)>, Arc<AtomicBool>, Arc<Counter>);

/// Hashes each file in turn, sending (index, hash or error) as each is done.
pub fn spawn_checksums(paths: Vec<PathBuf>, ctx: egui::Context) -> ChecksumRun {
    let (tx, rx) = std::sync::mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let counter = Arc::new(Counter::default());
    let (halt, count) = (stop.clone(), counter.clone());
    std::thread::spawn(move || {
        for (index, path) in paths.iter().enumerate() {
            let outcome = hash_file(path, None, &halt, &count).map(|hash| hex(&hash));
            let stopped = outcome.as_ref().is_err_and(|error| error == STOPPED);
            if tx.send((index, outcome)).is_err() || stopped {
                return;
            }
            ctx.request_repaint();
        }
    });
    (rx, stop, counter)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sha(data: &[u8]) -> String {
        let mut hasher = Sha256::default();
        hasher.update(data);
        hex(&hasher.finish())
    }

    #[test]
    fn sha256_matches_the_standard_examples() {
        assert_eq!(sha(b""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(sha(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(sha(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"), "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1");
        assert_eq!(sha(&vec![b'a'; 1_000_000]), "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0");
    }

    #[test]
    fn feeding_in_pieces_gives_the_same_answer() {
        let data: Vec<u8> = (0..10_000u32).map(|i| (i * 7 % 256) as u8).collect();
        for cut in [0, 1, 55, 56, 63, 64, 65, 127, 128, 9_999] {
            let mut hasher = Sha256::default();
            hasher.update(&data[..cut]);
            hasher.update(&data[cut..]);
            assert_eq!(hex(&hasher.finish()), sha(&data), "cut at {cut}");
        }
    }

    #[test]
    fn checksum_files_are_read_and_written_in_the_usual_layout() {
        let hash = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        let text = format!("{}\n{} *binary.bin\nnot a checksum\n", checksum_line(hash, "empty file.txt"), hash.to_uppercase());
        assert_eq!(parse_checksum_file(&text), [(hash.to_owned(), "empty file.txt".to_owned()), (hash.to_owned(), "binary.bin".to_owned())]);
        assert!(same_checksum(&format!("  {} \n", hash.to_uppercase()), hash));
        assert!(!same_checksum("abc", hash));
        assert!(is_checksum_file(Path::new("release.SHA256")));
    }

    #[test]
    fn duplicates_are_found_by_contents_and_the_biggest_come_first() {
        let root = std::env::temp_dir().join(format!("waypoint-dups-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("sub")).unwrap();
        let big: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let mut almost = big.clone();
        *almost.last_mut().unwrap() ^= 1;
        fs::write(root.join("big.bin"), &big).unwrap();
        fs::write(root.join("sub/big copy.bin"), &big).unwrap();
        fs::write(root.join("sub/almost.bin"), &almost).unwrap();
        fs::write(root.join("a.txt"), "same words").unwrap();
        fs::write(root.join("sub/b.txt"), "same words").unwrap();
        fs::write(root.join("c.txt"), "other word").unwrap();
        fs::write(root.join("empty1"), "").unwrap();
        fs::write(root.join("empty2"), "").unwrap();
        let groups = find_duplicates(std::slice::from_ref(&root), &AtomicBool::new(false), &Counter::default()).unwrap();
        let names: Vec<Vec<String>> = groups.iter().map(|group| group.files.iter().map(|file| file.path.file_name().unwrap().to_string_lossy().into_owned()).collect()).collect();
        assert_eq!(names, [vec!["big.bin", "big copy.bin"], vec!["a.txt", "b.txt"]]);
        assert_eq!(groups[0].spare(), 200_000);
        let _ = fs::remove_dir_all(&root);
    }
}
