//! Reads what's known about sound and video files without playing them: length, format and tags
//! (ID3 for MP3, Vorbis comments for FLAC and Ogg, RIFF INFO for WAV, iTunes-style tags for MP4
//! and M4A), and embedded cover art. The files can't be trusted, so every read is bounded and every
//! length is checked before it's used; bad data gives less information, never a crash.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaInfo {
    pub format: String,
    pub codec: Option<String>,
    /// In seconds.
    pub duration: Option<f64>,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub year: Option<String>,
    pub track: Option<String>,
    pub genre: Option<String>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u16>,
    pub bits: Option<u16>,
    /// In kilobits a second.
    pub bitrate: Option<u32>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub frame_rate: Option<f64>,
    pub has_artwork: bool,
}

/// The most read of any tag, comment block or box.
const MAX_TAG: usize = 16 * 1024 * 1024;
/// The most frames of a tag stepped through when leaving out its pictures.
const MOST_FRAMES: usize = 4096;
const MAX_ARTWORK: usize = 16 * 1024 * 1024;
const MAX_TEXT: usize = 4096;
/// How far past the tags to look for the first MPEG frame.
const MPEG_SEARCH: usize = 64 * 1024;

/// What can be learned about a sound or video file, or `None` if it isn't one this understands.
pub fn read_info(path: &Path) -> Option<MediaInfo> {
    let mut file = std::fs::File::open(path).ok()?;
    let length = file.metadata().ok()?.len();
    probe(&mut file, length, false).map(|(info, _)| info)
}

/// The cover picture inside a sound file, as the bytes of a JPEG or PNG.
pub fn artwork(path: &Path) -> Option<Vec<u8>> {
    let mut file = std::fs::File::open(path).ok()?;
    let length = file.metadata().ok()?.len();
    probe(&mut file, length, true).and_then(|(_, art)| art)
}

/// Reads `want` bytes at `offset`, or fewer if the file ends; never more than `cap`.
fn read_at<R: Read + Seek>(reader: &mut R, offset: u64, want: u64, cap: usize) -> Option<Vec<u8>> {
    reader.seek(SeekFrom::Start(offset)).ok()?;
    let want = want.min(cap as u64);
    let mut bytes = Vec::with_capacity(want.min(1 << 20) as usize);
    reader.take(want).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

fn be16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn be24(bytes: &[u8], at: usize) -> Option<u32> {
    let b = bytes.get(at..at + 3)?;
    Some(u32::from(b[0]) << 16 | u32::from(b[1]) << 8 | u32::from(b[2]))
}

fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn be64(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(bytes.get(at..at + 8)?.try_into().ok()?))
}

fn le16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn le32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn le64(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(bytes.get(at..at + 8)?.try_into().ok()?))
}

/// Four bytes of seven bits each, as ID3 stores sizes.
fn synchsafe(bytes: &[u8], at: usize) -> Option<u32> {
    let b = bytes.get(at..at + 4)?;
    if b.iter().any(|byte| byte & 0x80 != 0) {
        return None;
    }
    Some(u32::from(b[0]) << 21 | u32::from(b[1]) << 14 | u32::from(b[2]) << 7 | u32::from(b[3]))
}

/// Text from a tag: trimmed, cut to a sensible length, and `None` if empty.
fn clean(text: &str) -> Option<String> {
    let text = text.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    if text.is_empty() {
        return None;
    }
    Some(text.chars().take(MAX_TEXT).filter(|c| !c.is_control() || *c == '\n').collect())
}

fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| char::from(b)).collect()
}

/// Looks at the first bytes to tell what the file is, whatever it's called.
fn probe<R: Read + Seek>(reader: &mut R, length: u64, want_art: bool) -> Option<(MediaInfo, Option<Vec<u8>>)> {
    let head = read_at(reader, 0, 12, 12)?;
    if head.len() < 4 {
        return None;
    }
    let mut art = None;
    let mut info = MediaInfo::default();
    if head.starts_with(b"fLaC") {
        flac(reader, 0, length, want_art, &mut info, &mut art);
    } else if head.starts_with(b"RIFF") && head.get(8..12) == Some(b"WAVE") {
        wav(reader, length, want_art, &mut info, &mut art);
    } else if head.get(4..8) == Some(b"ftyp") {
        mp4(reader, length, want_art, &mut info, &mut art);
    } else if head.starts_with(b"OggS") {
        ogg(reader, length, &mut info)?;
    } else if head.starts_with(b"ID3") || mpeg_frame(&head).is_some() {
        mp3(reader, length, want_art, &mut info, &mut art)?;
    } else {
        return None;
    }
    Some((info, art))
}

// ------------------------------------------------------------------------------------------------
// ID3 tags

#[derive(Debug, Default, PartialEq)]
pub struct Tags {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub year: Option<String>,
    pub track: Option<String>,
    pub genre: Option<String>,
    /// The length in milliseconds, if the tag says.
    pub length_ms: Option<u64>,
    pub has_picture: bool,
    pub picture: Option<Vec<u8>>,
}

impl Tags {
    fn fill(self, info: &mut MediaInfo, art: &mut Option<Vec<u8>>) {
        info.title = info.title.take().or(self.title);
        info.artist = info.artist.take().or(self.artist);
        info.album = info.album.take().or(self.album);
        info.year = info.year.take().or(self.year);
        info.track = info.track.take().or(self.track);
        info.genre = info.genre.take().or(self.genre);
        info.has_artwork |= self.has_picture;
        if art.is_none() {
            *art = self.picture;
        }
    }

    fn set(&mut self, key: &str, value: &str) {
        let slot = match key.to_ascii_uppercase().as_str() {
            "TITLE" | "INAM" => &mut self.title,
            "ARTIST" | "IART" => &mut self.artist,
            "ALBUM" | "IPRD" => &mut self.album,
            "DATE" | "YEAR" | "ICRD" => &mut self.year,
            "TRACKNUMBER" | "ITRK" | "IPRT" => &mut self.track,
            "GENRE" | "IGNR" => &mut self.genre,
            _ => return,
        };
        if slot.is_none() {
            *slot = clean(value);
        }
    }
}

/// The 80 genres numbered by ID3v1.
const GENRES: [&str; 80] = [
    "Blues", "Classic Rock", "Country", "Dance", "Disco", "Funk", "Grunge", "Hip-Hop", "Jazz", "Metal", "New Age", "Oldies", "Other",
    "Pop", "R&B", "Rap", "Reggae", "Rock", "Techno", "Industrial", "Alternative", "Ska", "Death Metal", "Pranks", "Soundtrack",
    "Euro-Techno", "Ambient", "Trip-Hop", "Vocal", "Jazz+Funk", "Fusion", "Trance", "Classical", "Instrumental", "Acid", "House",
    "Game", "Sound Clip", "Gospel", "Noise", "Alternative Rock", "Bass", "Soul", "Punk", "Space", "Meditative", "Instrumental Pop",
    "Instrumental Rock", "Ethnic", "Gothic", "Darkwave", "Techno-Industrial", "Electronic", "Pop-Folk", "Eurodance", "Dream",
    "Southern Rock", "Comedy", "Cult", "Gangsta", "Top 40", "Christian Rap", "Pop/Funk", "Jungle", "Native American", "Cabaret",
    "New Wave", "Psychedelic", "Rave", "Showtunes", "Trailer", "Lo-Fi", "Tribal", "Acid Punk", "Acid Jazz", "Polka", "Retro",
    "Musical", "Rock & Roll", "Hard Rock",
];

/// A genre as ID3 writes it: a name, a number, or `(number)` with or without a name after.
fn genre_name(text: &str) -> Option<String> {
    let text = text.trim();
    let number = text.strip_prefix('(').and_then(|rest| rest.split_once(')')).map_or(text, |(number, after)| {
        if after.trim().is_empty() {
            number
        } else {
            after
        }
    });
    match number.parse::<usize>() {
        Ok(index) => GENRES.get(index).map(|name| (*name).to_owned()),
        Err(_) => clean(number),
    }
}

/// Undoes ID3's "unsynchronisation", which puts a zero after every 0xFF.
fn unsynchronise(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut previous = 0u8;
    for &byte in bytes {
        if !(previous == 0xFF && byte == 0) {
            out.push(byte);
        }
        previous = byte;
    }
    out
}

/// Decodes ID3 text in one of its four encodings. Several values separated by nulls are joined.
fn id3_text(encoding: u8, bytes: &[u8]) -> String {
    let parts: Vec<String> = match encoding {
        1 | 2 => {
            let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|pair| u16::from_be_bytes(*pair)).collect();
            let mut values = Vec::new();
            // A byte order mark says which way round the bytes are. Without one, encoding 2 is
            // big-endian, and encoding 1 is most often written little-endian.
            let mut little = encoding == 1;
            for value in units.split(|&unit| unit == 0) {
                let value = match value.first() {
                    Some(0xFFFE) => {
                        little = true;
                        &value[1..]
                    }
                    Some(0xFEFF) => {
                        little = false;
                        &value[1..]
                    }
                    _ => value,
                };
                let value: Vec<u16> = if little { value.iter().map(|unit| unit.swap_bytes()).collect() } else { value.to_vec() };
                values.push(String::from_utf16_lossy(&value));
            }
            values
        }
        3 => bytes.split(|&b| b == 0).map(|part| String::from_utf8_lossy(part).into_owned()).collect(),
        _ => bytes.split(|&b| b == 0).map(latin1).collect(),
    };
    parts.iter().map(|part| part.trim()).filter(|part| !part.is_empty()).collect::<Vec<_>>().join(", ")
}

/// Where a null-terminated string in this encoding ends, and where what follows it starts.
fn terminated(encoding: u8, bytes: &[u8], from: usize) -> Option<(usize, usize)> {
    if matches!(encoding, 1 | 2) {
        let mut at = from;
        while at + 1 < bytes.len() {
            if bytes[at] == 0 && bytes[at + 1] == 0 {
                return Some((at, at + 2));
            }
            at += 2;
        }
        None
    } else {
        bytes.get(from..)?.iter().position(|&b| b == 0).map(|found| (from + found, from + found + 1))
    }
}

/// The picture in an APIC (or, in ID3v2.2, PIC) frame: its type and its bytes.
fn id3_picture(data: &[u8], old: bool) -> Option<(u8, &[u8])> {
    let encoding = *data.first()?;
    let after_format = if old { 4 } else { terminated(0, data, 1)?.1 };
    let kind = *data.get(after_format)?;
    let (_, start) = terminated(encoding, data, after_format + 1)?;
    let picture = data.get(start..)?;
    (!picture.is_empty()).then_some((kind, picture))
}

/// The size of the ID3v2 frame whose header starts at `at`.
fn id3_frame_size(major: u8, body: &[u8], at: usize) -> Option<usize> {
    Some(match major {
        2 => be24(body, at + 3)? as usize,
        3 => be32(body, at + 4)? as usize,
        // Some programs write plain sizes in version 4 too.
        _ => synchsafe(body, at + 4).map_or_else(|| be32(body, at + 4), Some)? as usize,
    })
}

/// The ID3v2 tag at the start of a file, read a frame at a time and leaving out every frame but
/// the text ones, so a big cover picture costs nothing to step over. Gives the smaller tag, which
/// [`parse_id3v2`] reads as usual, and whether a picture was passed over. `None` for a tag that
/// can't be stepped through like this (one unsynchronised as a whole); it's then read whole.
fn id3_without_pictures<R: Read + Seek>(reader: &mut R, head: &[u8]) -> Option<(Vec<u8>, bool)> {
    let (major, flags) = (*head.get(3)?, *head.get(5)?);
    if !(2..=4).contains(&major) || (flags & 0x80 != 0 && major < 4) {
        return None;
    }
    let end = 10 + u64::from(synchsafe(head, 6)?);
    let mut tag = head.get(..10)?.to_vec();
    let mut at = 10u64;
    if flags & 0x40 != 0 && major >= 3 {
        let start = read_at(reader, 10, 4, 4)?;
        let extended = if major == 3 { u64::from(be32(&start, 0)?) + 4 } else { u64::from(synchsafe(&start, 0)?) };
        tag.extend(read_at(reader, 10, extended.min(end - 10), 64 * 1024)?);
        at += extended;
    }
    let header = if major == 2 { 6 } else { 10 };
    let mut picture = false;
    // A tag made of millions of tiny frames is stepped through only so far: real ones have tens.
    let mut frames = 0;
    while at + header <= end && frames < MOST_FRAMES && tag.len() < MAX_TAG {
        frames += 1;
        let frame = read_at(reader, at, header, header as usize)?;
        if frame.len() < header as usize {
            break;
        }
        let id = &frame[..if major == 2 { 3 } else { 4 }];
        if !id.iter().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) {
            break;
        }
        let size = id3_frame_size(major, &frame, 0)? as u64;
        let next = at + header + size;
        if next > end {
            break;
        }
        if matches!(id, b"APIC" | b"PIC") {
            picture = true;
        } else if id[0] == b'T' && size <= 64 * 1024 {
            tag.extend(frame);
            tag.extend(read_at(reader, at + header, size, 64 * 1024)?);
        }
        at = next;
    }
    let body = (tag.len() - 10) as u32;
    tag[6..10].copy_from_slice(&[(body >> 21) as u8 & 0x7F, (body >> 14) as u8 & 0x7F, (body >> 7) as u8 & 0x7F, body as u8 & 0x7F]);
    Some((tag, picture))
}

/// Reads an ID3v2 tag from its first byte; returns what it holds and the tag's whole length.
/// `bytes` may be cut short, in which case whatever frames fit are read.
pub fn parse_id3v2(bytes: &[u8], want_picture: bool) -> Option<(Tags, usize)> {
    if !bytes.starts_with(b"ID3") || bytes.len() < 10 {
        return None;
    }
    let major = bytes[3];
    if !(2..=4).contains(&major) {
        return None;
    }
    let flags = bytes[5];
    let size = synchsafe(bytes, 6)? as usize;
    let total = 10 + size + if major == 4 && flags & 0x10 != 0 { 10 } else { 0 };
    let raw = &bytes[10..bytes.len().min(10 + size)];
    let unsynced;
    let mut body: &[u8] = raw;
    if flags & 0x80 != 0 && major < 4 {
        unsynced = unsynchronise(raw);
        body = &unsynced;
    }
    let mut at = 0;
    if flags & 0x40 != 0 && major >= 3 {
        let extended = if major == 3 { be32(body, 0)? as usize + 4 } else { synchsafe(body, 0)? as usize };
        at = extended.min(body.len());
    }
    let mut tags = Tags::default();
    let mut best_picture: Option<(u8, Vec<u8>)> = None;
    let header = if major == 2 { 6 } else { 10 };
    while at + header <= body.len() {
        let id = &body[at..at + if major == 2 { 3 } else { 4 }];
        if !id.iter().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) {
            break;
        }
        let size = id3_frame_size(major, body, at)?;
        let frame_flags = if major == 2 { 0 } else { be16(body, at + 8)? };
        let start = at + header;
        let Some(end) = start.checked_add(size).filter(|&end| end <= body.len()) else { break };
        at = end;
        let mut data: &[u8] = &body[start..end];
        let owned;
        match major {
            3 => {
                if frame_flags & 0x00C0 != 0 {
                    continue;
                }
                if frame_flags & 0x0020 != 0 {
                    data = data.get(1..).unwrap_or(&[]);
                }
            }
            4 => {
                if frame_flags & 0x000C != 0 {
                    continue;
                }
                if frame_flags & 0x0001 != 0 {
                    data = data.get(4..).unwrap_or(&[]);
                }
                if frame_flags & 0x0002 != 0 || flags & 0x80 != 0 {
                    owned = unsynchronise(data);
                    data = &owned;
                }
            }
            _ => {}
        }
        let Some((&encoding, text)) = data.split_first() else { continue };
        let value = || clean(&id3_text(encoding, text));
        match std::str::from_utf8(id).unwrap_or("") {
            "TIT2" | "TT2" => tags.title = tags.title.take().or_else(value),
            "TPE1" | "TP1" => tags.artist = tags.artist.take().or_else(value),
            "TALB" | "TAL" => tags.album = tags.album.take().or_else(value),
            "TYER" | "TYE" | "TDRC" => tags.year = tags.year.take().or_else(value),
            "TRCK" | "TRK" => tags.track = tags.track.take().or_else(value),
            "TCON" | "TCO" => tags.genre = tags.genre.take().or_else(|| value().and_then(|text| genre_name(&text))),
            "TLEN" | "TLE" => tags.length_ms = value().and_then(|text| text.parse().ok()).filter(|&ms| ms > 0),
            kind @ ("APIC" | "PIC") => {
                if let Some((picture_type, picture)) = id3_picture(data, kind == "PIC") {
                    tags.has_picture = true;
                    // The front cover is type 3; otherwise the first picture will do.
                    let better = best_picture.as_ref().is_none_or(|(held, _)| *held != 3 && picture_type == 3);
                    if want_picture && better && picture.len() <= MAX_ARTWORK {
                        best_picture = Some((picture_type, picture.to_vec()));
                    }
                }
            }
            _ => {}
        }
    }
    tags.picture = best_picture.map(|(_, picture)| picture);
    Some((tags, total))
}

/// Reads the 128-byte ID3v1 tag at the end of an MP3.
pub fn parse_id3v1(bytes: &[u8]) -> Option<Tags> {
    if bytes.len() != 128 || !bytes.starts_with(b"TAG") {
        return None;
    }
    let field = |range: std::ops::Range<usize>| clean(&latin1(bytes[range].split(|&b| b == 0).next().unwrap_or(&[])));
    let track = (bytes[125] == 0 && bytes[126] != 0).then(|| bytes[126].to_string());
    Some(Tags {
        title: field(3..33),
        artist: field(33..63),
        album: field(63..93),
        year: field(93..97),
        track,
        genre: GENRES.get(bytes[127] as usize).map(|name| (*name).to_owned()),
        ..Tags::default()
    })
}

// ------------------------------------------------------------------------------------------------
// MP3

#[derive(Clone, Copy, Debug, PartialEq)]
struct Frame {
    /// 10 for MPEG-1, 20 for MPEG-2, 25 for MPEG-2.5.
    version: u8,
    layer: u8,
    bitrate: u32,
    sample_rate: u32,
    mono: bool,
    size: usize,
    samples: u32,
}

/// Reads an MPEG audio frame header from the first four bytes.
fn mpeg_frame(bytes: &[u8]) -> Option<Frame> {
    let h = bytes.get(..4)?;
    if h[0] != 0xFF || h[1] & 0xE0 != 0xE0 {
        return None;
    }
    let version = match (h[1] >> 3) & 3 {
        0 => 25,
        2 => 20,
        3 => 10,
        _ => return None,
    };
    let layer = match (h[1] >> 1) & 3 {
        1 => 3,
        2 => 2,
        3 => 1,
        _ => return None,
    };
    let bitrate_index = (h[2] >> 4) as usize;
    let rate_index = ((h[2] >> 2) & 3) as usize;
    if bitrate_index == 0 || bitrate_index == 15 || rate_index == 3 {
        return None;
    }
    const V1: [[u32; 14]; 3] = [
        [32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448],
        [32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384],
        [32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320],
    ];
    const V2: [[u32; 14]; 2] = [
        [32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256],
        [8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160],
    ];
    let bitrate = if version == 10 { V1[layer as usize - 1][bitrate_index - 1] } else { V2[(layer != 1) as usize][bitrate_index - 1] };
    let base = [44100, 48000, 32000][rate_index];
    let sample_rate = match version {
        10 => base,
        20 => base / 2,
        _ => base / 4,
    };
    let padding = u32::from((h[2] >> 1) & 1);
    let samples = match (layer, version) {
        (1, _) => 384,
        (2, _) | (3, 10) => 1152,
        _ => 576,
    };
    let size = if layer == 1 { (12 * bitrate * 1000 / sample_rate + padding) * 4 } else { samples / 8 * bitrate * 1000 / sample_rate + padding };
    Some(Frame { version, layer, bitrate, sample_rate, mono: h[3] >> 6 == 3, size: size as usize, samples })
}

fn mp3<R: Read + Seek>(reader: &mut R, length: u64, want_art: bool, info: &mut MediaInfo, art: &mut Option<Vec<u8>>) -> Option<()> {
    let mut audio_start = 0u64;
    let mut length_ms = None;
    let head = read_at(reader, 0, 10, 10)?;
    if head.starts_with(b"ID3") {
        let size = synchsafe(&head, 6).unwrap_or(0) as u64 + 10;
        // Without the cover wanted, only the text frames are read, not a picture of many megabytes.
        let parsed = match (!want_art).then(|| id3_without_pictures(reader, &head)).flatten() {
            Some((tag, picture)) => parse_id3v2(&tag, false).map(|(mut tags, _)| {
                tags.has_picture |= picture;
                let footer = if head[3] == 4 && head[5] & 0x10 != 0 { 10 } else { 0 };
                (tags, size as usize + footer)
            }),
            None => parse_id3v2(&read_at(reader, 0, size, MAX_TAG)?, want_art),
        };
        if let Some((tags, total)) = parsed {
            length_ms = tags.length_ms;
            tags.fill(info, art);
            audio_start = total as u64;
        }
        if read_at(reader, audio_start, 4, 4).as_deref() == Some(b"fLaC") {
            flac(reader, audio_start, length, want_art, info, art);
            return Some(());
        }
    }
    let tail = if length >= 128 { read_at(reader, length - 128, 128, 128) } else { None };
    let v1 = tail.as_deref().and_then(parse_id3v1);
    let audio_end = if v1.is_some() { length - 128 } else { length };
    if let Some(tags) = v1 {
        tags.fill(info, art);
    }
    let search = read_at(reader, audio_start, MPEG_SEARCH as u64, MPEG_SEARCH)?;
    // A real frame is followed by another; a stray 0xFF in the data isn't.
    let found = (0..search.len().saturating_sub(4)).find_map(|at| {
        let frame = mpeg_frame(&search[at..])?;
        match search.get(at + frame.size..) {
            Some(next) if next.len() >= 4 => mpeg_frame(next).is_some_and(|n| n.version == frame.version && n.layer == frame.layer).then_some((at, frame)),
            _ => Some((at, frame)),
        }
    });
    let Some((offset, frame)) = found else {
        if info.title.is_some() || info.artist.is_some() {
            info.format = "MP3".to_owned();
            return Some(());
        }
        return None;
    };
    info.format = format!("MP3 (MPEG-{} Layer {})", match frame.version {
        10 => "1",
        20 => "2",
        _ => "2.5",
    }, ["I", "II", "III"][frame.layer as usize - 1]);
    info.sample_rate = Some(frame.sample_rate);
    info.channels = Some(if frame.mono { 1 } else { 2 });
    let side = match (frame.version == 10, frame.mono) {
        (true, false) => 32,
        (true, true) | (false, false) => 17,
        (false, true) => 9,
    };
    let body = &search[offset..];
    let xing = [4 + side, 4 + 32].into_iter().find(|&at| matches!(body.get(at..at + 4), Some(b"Xing" | b"Info")));
    let audio_bytes = audio_end.saturating_sub(audio_start + offset as u64);
    if let Some(at) = xing {
        let flags = be32(body, at + 4).unwrap_or(0);
        let frames = if flags & 1 != 0 { be32(body, at + 8) } else { None };
        let bytes = if flags & 2 != 0 { be32(body, at + 8 + if flags & 1 != 0 { 4 } else { 0 }) } else { None };
        if let Some(frames) = frames.filter(|&frames| frames > 0) {
            let seconds = f64::from(frames) * f64::from(frame.samples) / f64::from(frame.sample_rate);
            info.duration = Some(seconds);
            let bytes = bytes.map_or(audio_bytes, u64::from);
            info.bitrate = Some((bytes as f64 * 8.0 / seconds / 1000.0).round() as u32);
        }
    } else if body.get(36..40) == Some(b"VBRI") {
        if let (Some(bytes), Some(frames)) = (be32(body, 46), be32(body, 50).filter(|&frames| frames > 0)) {
            let seconds = f64::from(frames) * f64::from(frame.samples) / f64::from(frame.sample_rate);
            info.duration = Some(seconds);
            info.bitrate = Some((f64::from(bytes) * 8.0 / seconds / 1000.0).round() as u32);
        }
    }
    if info.duration.is_none() {
        info.bitrate = Some(frame.bitrate);
        info.duration = length_ms.map(|ms| ms as f64 / 1000.0).or(Some(audio_bytes as f64 * 8.0 / (f64::from(frame.bitrate) * 1000.0)));
    }
    Some(())
}

// ------------------------------------------------------------------------------------------------
// FLAC, Ogg and their Vorbis comments

/// Reads a Vorbis comment block: a vendor string, then `KEY=value` lines.
fn vorbis_comments(bytes: &[u8], tags: &mut Tags) {
    let Some(vendor) = le32(bytes, 0) else { return };
    let mut at = 4usize.saturating_add(vendor as usize);
    let Some(count) = le32(bytes, at) else { return };
    at += 4;
    for _ in 0..count.min(10_000) {
        let Some(size) = le32(bytes, at) else { return };
        let start = at + 4;
        let Some(entry) = start.checked_add(size as usize).and_then(|end| bytes.get(start..end)) else { return };
        at = start + size as usize;
        let entry = String::from_utf8_lossy(entry);
        if let Some((key, value)) = entry.split_once('=') {
            tags.set(key, value);
        }
    }
}

fn flac<R: Read + Seek>(reader: &mut R, start: u64, length: u64, want_art: bool, info: &mut MediaInfo, art: &mut Option<Vec<u8>>) {
    info.format = "FLAC".to_owned();
    let mut tags = Tags::default();
    let mut at = start + 4;
    for _ in 0..128 {
        let Some(header) = read_at(reader, at, 4, 4).filter(|h| h.len() == 4) else { break };
        let last = header[0] & 0x80 != 0;
        let kind = header[0] & 0x7F;
        let size = u64::from(be24(&header, 1).unwrap_or(0));
        let body = at + 4;
        match kind {
            0 => {
                if let Some(block) = read_at(reader, body, size, 64).filter(|b| b.len() >= 18) {
                    let rate = u32::from(block[10]) << 12 | u32::from(block[11]) << 4 | u32::from(block[12]) >> 4;
                    let channels = u16::from((block[12] >> 1) & 7) + 1;
                    let bits = u16::from((block[12] & 1) << 4 | block[13] >> 4) + 1;
                    let samples = u64::from(block[13] & 0x0F) << 32 | u64::from(be32(&block, 14).unwrap_or(0));
                    if rate > 0 {
                        info.sample_rate = Some(rate);
                        info.channels = Some(channels);
                        info.bits = Some(bits);
                        if samples > 0 {
                            let seconds = samples as f64 / f64::from(rate);
                            info.duration = Some(seconds);
                            info.bitrate = Some((length as f64 * 8.0 / seconds / 1000.0).round() as u32);
                        }
                    }
                }
            }
            4 => {
                if let Some(block) = read_at(reader, body, size, MAX_TAG) {
                    vorbis_comments(&block, &mut tags);
                }
            }
            6 => {
                tags.has_picture = true;
                if want_art && art.is_none() && size as usize <= MAX_ARTWORK + 4096 {
                    if let Some(block) = read_at(reader, body, size, MAX_ARTWORK + 4096) {
                        *art = flac_picture(&block);
                    }
                }
            }
            _ => {}
        }
        at = body + size;
        if last || at >= length {
            break;
        }
    }
    tags.fill(info, art);
}

/// The picture in a FLAC PICTURE block.
fn flac_picture(block: &[u8]) -> Option<Vec<u8>> {
    let mime = be32(block, 4)? as usize;
    let description_at = 8usize.checked_add(mime)?;
    let description = be32(block, description_at)? as usize;
    let size_at = description_at.checked_add(4 + description + 16)?;
    let size = be32(block, size_at)? as usize;
    let start = size_at + 4;
    block.get(start..start.checked_add(size)?).filter(|picture| !picture.is_empty()).map(<[u8]>::to_vec)
}

fn ogg<R: Read + Seek>(reader: &mut R, length: u64, info: &mut MediaInfo) -> Option<()> {
    let start = read_at(reader, 0, 64 * 1024, 64 * 1024)?;
    let find = |needle: &[u8]| start.windows(needle.len()).position(|window| window == needle);
    let mut tags = Tags::default();
    let (rate, skip) = if let Some(at) = find(b"\x01vorbis") {
        info.format = "Ogg Vorbis".to_owned();
        info.channels = start.get(at + 11).map(|&c| u16::from(c));
        let rate = le32(&start, at + 12)?;
        info.bitrate = le32(&start, at + 20).filter(|&bps| bps > 0 && bps < 10_000_000).map(|bps| bps / 1000);
        if let Some(comments) = find(b"\x03vorbis") {
            vorbis_comments(&start[comments + 7..], &mut tags);
        }
        (rate, 0)
    } else if let Some(at) = find(b"OpusHead") {
        info.format = "Ogg Opus".to_owned();
        info.channels = start.get(at + 9).map(|&c| u16::from(c));
        let skip = le16(&start, at + 10).unwrap_or(0);
        if let Some(comments) = find(b"OpusTags") {
            vorbis_comments(&start[comments + 8..], &mut tags);
        }
        // Opus always counts in 48 kHz, whatever rate the source had.
        (48_000, u64::from(skip))
    } else {
        info.format = "Ogg".to_owned();
        return Some(());
    };
    info.sample_rate = Some(rate).filter(|&rate| rate > 0);
    // The last page says how many samples came before its end.
    let tail_start = length.saturating_sub(64 * 1024);
    let tail = read_at(reader, tail_start, 64 * 1024, 64 * 1024)?;
    let last = tail.windows(4).rposition(|window| window == b"OggS");
    if let (Some(at), Some(rate)) = (last, info.sample_rate) {
        if let Some(granule) = le64(&tail, at + 6).filter(|&g| g != u64::MAX) {
            let seconds = granule.saturating_sub(skip) as f64 / f64::from(rate);
            info.duration = Some(seconds).filter(|s| *s > 0.0);
        }
    }
    let mut none = None;
    tags.fill(info, &mut none);
    Some(())
}

// ------------------------------------------------------------------------------------------------
// WAV

fn wav<R: Read + Seek>(reader: &mut R, length: u64, want_art: bool, info: &mut MediaInfo, art: &mut Option<Vec<u8>>) {
    info.format = "WAV".to_owned();
    let mut tags = Tags::default();
    let mut byte_rate = 0u32;
    let mut data_size = None;
    let mut at = 12u64;
    for _ in 0..512 {
        let Some(header) = read_at(reader, at, 8, 8).filter(|h| h.len() == 8) else { break };
        let size = u64::from(le32(&header, 4).unwrap_or(0));
        let body = at + 8;
        match &header[..4] {
            b"fmt " => {
                if let Some(chunk) = read_at(reader, body, size, 64).filter(|c| c.len() >= 16) {
                    let format = le16(&chunk, 0).unwrap_or(0);
                    info.format = match format {
                        1 => "WAV (PCM)",
                        3 => "WAV (floating point)",
                        0xFFFE => "WAV (extensible)",
                        0x55 => "WAV (MP3)",
                        _ => "WAV",
                    }
                    .to_owned();
                    info.channels = le16(&chunk, 2).filter(|&c| c > 0);
                    info.sample_rate = le32(&chunk, 4).filter(|&r| r > 0);
                    byte_rate = le32(&chunk, 8).unwrap_or(0);
                    info.bits = le16(&chunk, 14).filter(|&b| b > 0);
                    if byte_rate > 0 {
                        info.bitrate = Some((u64::from(byte_rate) * 8 / 1000) as u32);
                    }
                }
            }
            b"data" => {
                // A recording that was cut off can say 0 or more than there is.
                let left = length.saturating_sub(body);
                data_size = Some(if size == 0 || size == 0xFFFF_FFFF || size > left { left } else { size });
            }
            b"LIST" => {
                if let Some(chunk) = read_at(reader, body, size, 64 * 1024).filter(|c| c.starts_with(b"INFO")) {
                    let mut inner = 4;
                    while let (Some(id), Some(item)) = (chunk.get(inner..inner + 4), le32(&chunk, inner + 4)) {
                        let start = inner + 8;
                        let Some(text) = start.checked_add(item as usize).and_then(|end| chunk.get(start..end)) else { break };
                        let key = String::from_utf8_lossy(id).into_owned();
                        let value = String::from_utf8_lossy(text.split(|&b| b == 0).next().unwrap_or(&[])).into_owned();
                        tags.set(&key, &value);
                        inner = start + item as usize + (item as usize & 1);
                    }
                }
            }
            b"id3 " | b"ID3 " => {
                if let Some((found, _)) = read_at(reader, body, size, MAX_TAG).and_then(|chunk| parse_id3v2(&chunk, want_art)) {
                    found.fill(info, art);
                }
            }
            _ => {}
        }
        at = body + size + (size & 1);
        if at >= length {
            break;
        }
    }
    if let (Some(size), true) = (data_size, byte_rate > 0) {
        info.duration = Some(size as f64 / f64::from(byte_rate));
    }
    tags.fill(info, art);
}

// ------------------------------------------------------------------------------------------------
// MP4, M4A and QuickTime

#[derive(Default)]
struct Track {
    handler: [u8; 4],
    timescale: u32,
    width: Option<u32>,
    height: Option<u32>,
    codec: Option<[u8; 4]>,
    channels: Option<u16>,
    bits: Option<u16>,
    sample_rate: Option<u32>,
    /// Samples counted and their total length, from the table of sample times.
    samples: (u64, u64),
}

struct Walk<'a> {
    info: &'a mut MediaInfo,
    tags: Tags,
    art: Option<Vec<u8>>,
    want_art: bool,
    track: Track,
    timescale: u32,
    duration: u64,
    boxes: usize,
}

fn codec_name(code: &[u8; 4]) -> String {
    match code {
        b"avc1" | b"avc3" => "H.264".to_owned(),
        b"hvc1" | b"hev1" => "HEVC (H.265)".to_owned(),
        b"av01" => "AV1".to_owned(),
        b"vp09" => "VP9".to_owned(),
        b"mp4v" => "MPEG-4 Visual".to_owned(),
        b"mp4a" => "AAC".to_owned(),
        b"alac" => "Apple Lossless".to_owned(),
        b"ac-3" => "AC-3".to_owned(),
        b"ec-3" => "E-AC-3".to_owned(),
        b"Opus" => "Opus".to_owned(),
        b"fLaC" => "FLAC".to_owned(),
        b".mp3" => "MP3".to_owned(),
        b"apcn" | b"apch" | b"apcs" | b"apco" | b"ap4h" => "ProRes".to_owned(),
        other => String::from_utf8_lossy(other).trim().to_owned(),
    }
}

/// The header of the box at `at`: its type, where its contents start, and where it ends.
fn box_header<R: Read + Seek>(reader: &mut R, at: u64, end: u64) -> Option<([u8; 4], u64, u64)> {
    let header = read_at(reader, at, 16, 16)?;
    let kind: [u8; 4] = header.get(4..8)?.try_into().ok()?;
    let (size, body) = match be32(&header, 0)? {
        0 => (end - at, at + 8),
        1 => (be64(&header, 8)?, at + 16),
        size => (u64::from(size), at + 8),
    };
    let finish = at.checked_add(size)?;
    (size >= body - at && finish <= end).then_some((kind, body, finish))
}

fn mp4<R: Read + Seek>(reader: &mut R, length: u64, want_art: bool, info: &mut MediaInfo, art: &mut Option<Vec<u8>>) {
    let brand = read_at(reader, 8, 4, 4).unwrap_or_default();
    info.format = match brand.as_slice() {
        b"M4A " | b"M4B " | b"M4P " => "MPEG-4 audio",
        b"qt  " => "QuickTime movie",
        b"3gp4" | b"3gp5" | b"3gp6" | b"3g2a" => "3GPP",
        _ => "MPEG-4",
    }
    .to_owned();
    let mut walk = Walk { info, tags: Tags::default(), art: None, want_art, track: Track::default(), timescale: 0, duration: 0, boxes: 0 };
    walk_boxes(reader, 0, length, 0, &mut walk);
    if walk.timescale > 0 && walk.duration > 0 && walk.duration != u64::MAX && walk.duration != u64::from(u32::MAX) {
        let seconds = walk.duration as f64 / f64::from(walk.timescale);
        walk.info.duration = Some(seconds);
        walk.info.bitrate = Some((length as f64 * 8.0 / seconds / 1000.0).round() as u32);
    }
    let Walk { tags, art: found, .. } = walk;
    *art = found;
    tags.fill(info, art);
}

fn walk_boxes<R: Read + Seek>(reader: &mut R, start: u64, end: u64, depth: usize, walk: &mut Walk) {
    let mut at = start;
    while at + 8 <= end && walk.boxes < 20_000 && depth < 16 {
        walk.boxes += 1;
        let Some((kind, body, finish)) = box_header(reader, at, end) else { return };
        at = finish;
        let size = finish - body;
        match &kind {
            b"moov" | b"mdia" | b"minf" | b"stbl" | b"udta" | b"ilst" => walk_boxes(reader, body, finish, depth + 1, walk),
            b"trak" => {
                walk.track = Track::default();
                walk_boxes(reader, body, finish, depth + 1, walk);
                finish_track(walk);
            }
            b"meta" => {
                // QuickTime's meta has no version field before its contents; MP4's does.
                let peek = read_at(reader, body, 8, 8).unwrap_or_default();
                let skip = if peek.get(4..8) == Some(b"hdlr") { 0 } else { 4 };
                walk_boxes(reader, body + skip, finish, depth + 1, walk);
            }
            b"mvhd" => {
                if let Some(data) = read_at(reader, body, size, 32) {
                    let (timescale, duration) = if data.first() == Some(&1) {
                        (be32(&data, 20), be64(&data, 24))
                    } else {
                        (be32(&data, 12), be32(&data, 16).map(u64::from))
                    };
                    walk.timescale = timescale.unwrap_or(0);
                    walk.duration = duration.unwrap_or(0);
                }
            }
            b"tkhd" => {
                if let Some(data) = read_at(reader, body, size, 96) {
                    let at = if data.first() == Some(&1) { 88 } else { 76 };
                    walk.track.width = be32(&data, at).map(|w| w >> 16).filter(|&w| w > 0);
                    walk.track.height = be32(&data, at + 4).map(|h| h >> 16).filter(|&h| h > 0);
                }
            }
            b"mdhd" => {
                if let Some(data) = read_at(reader, body, size, 32) {
                    walk.track.timescale = if data.first() == Some(&1) { be32(&data, 20) } else { be32(&data, 12) }.unwrap_or(0);
                }
            }
            b"hdlr" => {
                if let Some(handler) = read_at(reader, body, size, 12).and_then(|data| data.get(8..12).and_then(|h| h.try_into().ok())) {
                    walk.track.handler = handler;
                }
            }
            b"stsd" => {
                if let Some(data) = read_at(reader, body, size, 64) {
                    walk.track.codec = data.get(12..16).and_then(|code| code.try_into().ok());
                    if walk.track.handler == *b"vide" {
                        walk.track.width = be16(&data, 40).map(u32::from).filter(|&w| w > 0).or(walk.track.width);
                        walk.track.height = be16(&data, 42).map(u32::from).filter(|&h| h > 0).or(walk.track.height);
                    } else if walk.track.handler == *b"soun" {
                        walk.track.channels = be16(&data, 32).filter(|&c| c > 0);
                        walk.track.bits = be16(&data, 34).filter(|&b| b > 0);
                        walk.track.sample_rate = be32(&data, 40).map(|rate| rate >> 16).filter(|&r| r > 0);
                    }
                }
            }
            b"stts" => {
                if let Some(data) = read_at(reader, body, size, 64 * 1024) {
                    let entries = be32(&data, 4).unwrap_or(0) as usize;
                    let (mut count, mut total) = (0u64, 0u64);
                    for entry in 0..entries.min((data.len().saturating_sub(8)) / 8) {
                        let samples = u64::from(be32(&data, 8 + entry * 8).unwrap_or(0));
                        count = count.saturating_add(samples);
                        total = total.saturating_add(samples * u64::from(be32(&data, 12 + entry * 8).unwrap_or(0)));
                    }
                    walk.track.samples = (count, total);
                }
            }
            _ if depth > 0 && walk_in_ilst(&kind) => {
                // A cover that isn't wanted only needs its first bytes, to know it's there.
                let cap = match &kind {
                    b"covr" if walk.want_art => MAX_ARTWORK + 64,
                    b"covr" => 64,
                    _ => MAX_TEXT + 64,
                };
                if let Some(data) = read_at(reader, body, size, cap) {
                    ilst_item(&kind, &data, walk);
                }
            }
            _ => {}
        }
    }
}

fn walk_in_ilst(kind: &[u8; 4]) -> bool {
    kind[0] == 0xA9 || matches!(kind, b"trkn" | b"covr" | b"gnre" | b"aART")
}

/// One item of the iTunes-style tag list: a `data` box with a type, a locale and the value.
fn ilst_item(kind: &[u8; 4], data: &[u8], walk: &mut Walk) {
    let Some(size) = be32(data, 0) else { return };
    if data.get(4..8) != Some(b"data") || size < 16 {
        return;
    }
    let Some(value) = data.get(16..(size as usize).min(data.len())) else { return };
    let text = || String::from_utf8_lossy(value).into_owned();
    match kind {
        [0xA9, b'n', b'a', b'm'] => walk.tags.set("TITLE", &text()),
        [0xA9, b'A', b'R', b'T'] => walk.tags.set("ARTIST", &text()),
        b"aART" => walk.tags.set("ARTIST", &text()),
        [0xA9, b'a', b'l', b'b'] => walk.tags.set("ALBUM", &text()),
        [0xA9, b'd', b'a', b'y'] => walk.tags.set("DATE", &text()),
        [0xA9, b'g', b'e', b'n'] => walk.tags.set("GENRE", &text()),
        b"gnre" => {
            if let Some(name) = be16(value, 0).and_then(|n| GENRES.get(usize::from(n).wrapping_sub(1))) {
                walk.tags.set("GENRE", name);
            }
        }
        b"trkn" => {
            if let Some(track) = be16(value, 2).filter(|&t| t > 0) {
                walk.tags.set("TRACKNUMBER", &track.to_string());
            }
        }
        b"covr" => {
            walk.tags.has_picture = true;
            if walk.want_art && walk.art.is_none() && !value.is_empty() {
                walk.art = Some(value.to_vec());
            }
        }
        _ => {}
    }
}

/// Keeps what a finished track says about the picture or the sound.
fn finish_track(walk: &mut Walk) {
    let track = std::mem::take(&mut walk.track);
    let info = &mut *walk.info;
    match &track.handler {
        b"vide" if info.width.is_none() => {
            info.width = track.width;
            info.height = track.height;
            info.codec = match (track.codec.as_ref().map(codec_name), info.codec.take()) {
                (Some(video), Some(sound)) => Some(format!("{video}, {sound}")),
                (video, sound) => video.or(sound),
            };
            let (count, total) = track.samples;
            if count > 1 && total > 0 && track.timescale > 0 {
                let rate = count as f64 * f64::from(track.timescale) / total as f64;
                info.frame_rate = Some(rate).filter(|rate| (0.5..=1000.0).contains(rate));
            }
        }
        b"soun" if info.sample_rate.is_none() => {
            info.sample_rate = track.sample_rate.or(Some(track.timescale).filter(|&t| t > 0));
            info.channels = track.channels;
            info.bits = track.bits.filter(|_| track.codec.as_ref() != Some(b"mp4a"));
            let codec = track.codec.as_ref().map(codec_name);
            if info.codec.is_none() {
                info.codec = codec;
            } else if let Some(codec) = codec {
                info.codec = Some(format!("{}, {codec}", info.codec.take().unwrap_or_default()));
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn probe_bytes(bytes: &[u8], want_art: bool) -> Option<(MediaInfo, Option<Vec<u8>>)> {
        probe(&mut Cursor::new(bytes.to_vec()), bytes.len() as u64, want_art)
    }

    fn safe(n: u32) -> [u8; 4] {
        [(n >> 21) as u8 & 0x7F, (n >> 14) as u8 & 0x7F, (n >> 7) as u8 & 0x7F, n as u8 & 0x7F]
    }

    fn frame(id: &str, data: &[u8], major: u8) -> Vec<u8> {
        let mut out = id.as_bytes().to_vec();
        match major {
            2 => out.extend_from_slice(&(data.len() as u32).to_be_bytes()[1..]),
            3 => out.extend_from_slice(&(data.len() as u32).to_be_bytes()),
            _ => out.extend_from_slice(&safe(data.len() as u32)),
        }
        if major > 2 {
            out.extend_from_slice(&[0, 0]);
        }
        out.extend_from_slice(data);
        out
    }

    fn id3(major: u8, flags: u8, frames: &[Vec<u8>]) -> Vec<u8> {
        let body = frames.concat();
        let mut out = b"ID3".to_vec();
        out.extend_from_slice(&[major, 0, flags]);
        out.extend_from_slice(&safe(body.len() as u32 + 16));
        out.extend(body);
        out.extend([0u8; 16]);
        out
    }

    fn text(encoding: u8, value: &str) -> Vec<u8> {
        let mut out = vec![encoding];
        match encoding {
            1 => {
                out.extend_from_slice(&[0xFF, 0xFE]);
                out.extend(value.encode_utf16().flat_map(u16::to_le_bytes));
            }
            2 => out.extend(value.encode_utf16().flat_map(u16::to_be_bytes)),
            3 => out.extend_from_slice(value.as_bytes()),
            _ => out.extend(value.chars().map(|c| c as u8)),
        }
        out
    }

    fn picture() -> Vec<u8> {
        let mut data = vec![0u8];
        data.extend_from_slice(b"image/png\0");
        data.push(3);
        data.extend_from_slice(b"cover\0");
        data.extend_from_slice(b"\x89PNG-bytes");
        data
    }

    /// MPEG-1 Layer III, 128 kbit/s, 44.1 kHz, stereo: 417 bytes a frame.
    fn mpeg_frames(count: usize, xing_frames: Option<u32>) -> Vec<u8> {
        let mut out = Vec::new();
        for index in 0..count {
            let mut frame = vec![0u8; 417];
            frame[..4].copy_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
            if let (0, Some(frames)) = (index, xing_frames) {
                frame[36..40].copy_from_slice(b"Xing");
                frame[40..44].copy_from_slice(&1u32.to_be_bytes());
                frame[44..48].copy_from_slice(&frames.to_be_bytes());
            }
            out.extend(frame);
        }
        out
    }

    fn mp4_box(kind: &[u8], content: &[u8]) -> Vec<u8> {
        let mut out = ((content.len() + 8) as u32).to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(content);
        out
    }

    fn sample_mp4() -> Vec<u8> {
        let mut mvhd = vec![0u8; 100];
        mvhd[12..16].copy_from_slice(&1000u32.to_be_bytes());
        mvhd[16..20].copy_from_slice(&5000u32.to_be_bytes());
        let mut tkhd = vec![0u8; 84];
        tkhd[76..80].copy_from_slice(&(1920u32 << 16).to_be_bytes());
        tkhd[80..84].copy_from_slice(&(1080u32 << 16).to_be_bytes());
        let mut mdhd = vec![0u8; 24];
        mdhd[12..16].copy_from_slice(&30_000u32.to_be_bytes());
        let mut hdlr = vec![0u8; 24];
        hdlr[8..12].copy_from_slice(b"vide");
        let mut stsd = vec![0u8; 8 + 86];
        stsd[4..8].copy_from_slice(&1u32.to_be_bytes());
        stsd[8..12].copy_from_slice(&86u32.to_be_bytes());
        stsd[12..16].copy_from_slice(b"avc1");
        stsd[40..42].copy_from_slice(&1920u16.to_be_bytes());
        stsd[42..44].copy_from_slice(&1080u16.to_be_bytes());
        let mut stts = vec![0u8; 16];
        stts[4..8].copy_from_slice(&1u32.to_be_bytes());
        stts[8..12].copy_from_slice(&150u32.to_be_bytes());
        stts[12..16].copy_from_slice(&1000u32.to_be_bytes());
        let stbl = mp4_box(b"stbl", &[mp4_box(b"stsd", &stsd), mp4_box(b"stts", &stts)].concat());
        let mdia = mp4_box(b"mdia", &[mp4_box(b"mdhd", &mdhd), mp4_box(b"hdlr", &hdlr), mp4_box(b"minf", &stbl)].concat());
        let trak = mp4_box(b"trak", &[mp4_box(b"tkhd", &tkhd), mdia].concat());
        let mut data = vec![0, 0, 0, 1, 0, 0, 0, 0];
        data.extend_from_slice(b"Clip");
        let title = mp4_box(&[0xA9, b'n', b'a', b'm'], &mp4_box(b"data", &data));
        let mut cover_data = vec![0, 0, 0, 13, 0, 0, 0, 0];
        cover_data.extend_from_slice(b"JPEGDATA");
        let cover = mp4_box(b"covr", &mp4_box(b"data", &cover_data));
        let meta = mp4_box(b"meta", &[vec![0u8; 4], mp4_box(b"hdlr", &hdlr), mp4_box(b"ilst", &[title, cover].concat())].concat());
        let moov = mp4_box(b"moov", &[mp4_box(b"mvhd", &mvhd), trak, mp4_box(b"udta", &meta)].concat());
        [mp4_box(b"ftyp", b"isom\0\0\0\0isom"), mp4_box(b"mdat", &[0u8; 64]), moov].concat()
    }

    fn sample_wav(data_size: u32, actual: usize) -> Vec<u8> {
        let mut fmt = Vec::new();
        fmt.extend_from_slice(&1u16.to_le_bytes());
        fmt.extend_from_slice(&2u16.to_le_bytes());
        fmt.extend_from_slice(&44_100u32.to_le_bytes());
        fmt.extend_from_slice(&176_400u32.to_le_bytes());
        fmt.extend_from_slice(&4u16.to_le_bytes());
        fmt.extend_from_slice(&16u16.to_le_bytes());
        let mut info = b"INFO".to_vec();
        info.extend_from_slice(b"INAM");
        info.extend_from_slice(&7u32.to_le_bytes());
        info.extend_from_slice(b"Take 1\0\0");
        let chunk = |id: &[u8], body: &[u8], size: u32| [id, &size.to_le_bytes(), body].concat();
        let body = [chunk(b"fmt ", &fmt, 16), chunk(b"LIST", &info, info.len() as u32), chunk(b"data", &vec![0u8; actual], data_size)].concat();
        [b"RIFF".as_slice(), &((body.len() + 4) as u32).to_le_bytes(), b"WAVE", &body].concat()
    }

    fn sample_flac() -> Vec<u8> {
        let mut info = vec![0u8; 34];
        let packed: u64 = (44_100u64 << 44) | (1 << 41) | (15 << 36) | 441_000;
        info[10..18].copy_from_slice(&packed.to_be_bytes());
        let mut comments = Vec::new();
        comments.extend_from_slice(&3u32.to_le_bytes());
        comments.extend_from_slice(b"ref");
        comments.extend_from_slice(&2u32.to_le_bytes());
        for entry in ["TITLE=Flac song", "artist=Someone"] {
            comments.extend_from_slice(&(entry.len() as u32).to_le_bytes());
            comments.extend_from_slice(entry.as_bytes());
        }
        let mut picture = Vec::new();
        picture.extend_from_slice(&3u32.to_be_bytes());
        picture.extend_from_slice(&9u32.to_be_bytes());
        picture.extend_from_slice(b"image/png");
        picture.extend_from_slice(&0u32.to_be_bytes());
        picture.extend_from_slice(&[0u8; 16]);
        picture.extend_from_slice(&4u32.to_be_bytes());
        picture.extend_from_slice(b"PNG!");
        let block = |kind: u8, body: &[u8]| [&[kind], &(body.len() as u32).to_be_bytes()[1..], body].concat();
        [b"fLaC".to_vec(), block(0, &info), block(4, &comments), block(0x86, &picture), vec![0xFF, 0xF8, 0, 0]].concat()
    }

    fn sample_ogg() -> Vec<u8> {
        let mut out = b"OggS".to_vec();
        out.extend_from_slice(&[0u8; 24]);
        out.extend_from_slice(b"\x01vorbis");
        out.extend_from_slice(&0u32.to_le_bytes());
        out.push(2);
        out.extend_from_slice(&48_000u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&128_000u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(b"\x03vorbis");
        out.extend_from_slice(&1u32.to_le_bytes());
        out.push(b'v');
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&14u32.to_le_bytes());
        out.extend_from_slice(b"TITLE=Ogg song");
        out.extend_from_slice(&[0u8; 100]);
        out.extend_from_slice(b"OggS\0\x04");
        out.extend_from_slice(&96_000u64.to_le_bytes());
        out.extend_from_slice(&[0u8; 20]);
        out
    }

    #[test]
    fn id3v23_text_encodings_and_picture() {
        let tag = id3(3, 0, &[
            frame("TIT2", &text(0, "Song"), 3),
            frame("TPE1", &text(1, "Ärtist"), 3),
            frame("TALB", &text(3, "Album ✓"), 3),
            frame("TYER", &text(0, "2024"), 3),
            frame("TRCK", &text(0, "3/12"), 3),
            frame("TCON", &text(0, "(13)"), 3),
            frame("APIC", &picture(), 3),
        ]);
        let (tags, total) = parse_id3v2(&tag, true).unwrap();
        assert_eq!(total, tag.len());
        assert_eq!(tags.title.as_deref(), Some("Song"));
        assert_eq!(tags.artist.as_deref(), Some("Ärtist"));
        assert_eq!(tags.album.as_deref(), Some("Album ✓"));
        assert_eq!(tags.year.as_deref(), Some("2024"));
        assert_eq!(tags.track.as_deref(), Some("3/12"));
        assert_eq!(tags.genre.as_deref(), Some("Pop"));
        assert_eq!(tags.picture.as_deref(), Some(b"\x89PNG-bytes".as_slice()));
        let (without, _) = parse_id3v2(&tag, false).unwrap();
        assert!(without.has_picture && without.picture.is_none());
    }

    /// Counts the bytes read through it.
    struct Counted<R> {
        inner: R,
        read: usize,
    }

    impl<R: Read> Read for Counted<R> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let count = self.inner.read(buf)?;
            self.read += count;
            Ok(count)
        }
    }

    impl<R: Seek> Seek for Counted<R> {
        fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
            self.inner.seek(pos)
        }
    }

    /// Reading a sound's details steps over its cover rather than reading it, yet still knows
    /// it's there, and finds the text after it and where the sound starts.
    #[test]
    fn details_skip_a_big_cover() {
        let mut big = picture();
        big.resize(4 * 1024 * 1024, 0xAB);
        for major in [2u8, 3, 4] {
            let (title, artist, pic) = if major == 2 { ("TT2", "TP1", "PIC") } else { ("TIT2", "TPE1", "APIC") };
            let mut cover = big.clone();
            if major == 2 {
                cover.splice(1..11, b"PNG".iter().copied());
            }
            let tag = id3(major, 0, &[frame(title, &text(0, "Before"), major), frame(pic, &cover, major), frame(artist, &text(0, "After"), major)]);
            let mut file = tag.clone();
            file.extend(mpeg_frames(20, None));
            let mut counted = Counted { inner: Cursor::new(file.clone()), read: 0 };
            let (info, art) = probe(&mut counted, file.len() as u64, false).unwrap();
            assert!(counted.read < 256 * 1024, "version {major} read {} bytes", counted.read);
            assert!(art.is_none() && info.has_artwork, "version {major}");
            assert_eq!((info.title.as_deref(), info.artist.as_deref()), (Some("Before"), Some("After")), "version {major}");
            let (whole, art) = probe_bytes(&file, true).unwrap();
            assert!(art.is_some());
            assert_eq!((whole.duration, whole.bitrate, whole.title), (info.duration, info.bitrate, info.title));
        }
        // A tag unsynchronised as a whole is still read the old way.
        let tag = id3(3, 0x80, &[frame("TIT2", &text(0, "Whole"), 3)]);
        let mut file = tag;
        file.extend(mpeg_frames(5, None));
        assert_eq!(probe_bytes(&file, false).unwrap().0.title.as_deref(), Some("Whole"));
        // So is one with an extended header, cut short, or damaged, without panicking.
        let tag = id3(4, 0x40, &[vec![0, 0, 0, 6, 1, 0], frame("TIT2", &text(3, "Extended"), 4), frame("APIC", &picture(), 4)]);
        let (info, _) = probe_bytes(&[tag.clone(), mpeg_frames(5, None)].concat(), false).unwrap();
        assert_eq!((info.title.as_deref(), info.has_artwork), (Some("Extended"), true));
        for cut in 0..tag.len() {
            let _ = probe_bytes(&tag[..cut], false);
        }
    }

    #[test]
    fn id3v24_v22_and_unsynchronised_tags() {
        let tag = id3(4, 0, &[frame("TIT2", &text(3, "One\0Two"), 4), frame("TDRC", &text(2, "1999"), 4), frame("TCON", &text(0, "Jazz"), 4)]);
        let (tags, _) = parse_id3v2(&tag, false).unwrap();
        assert_eq!(tags.title.as_deref(), Some("One, Two"));
        assert_eq!(tags.year.as_deref(), Some("1999"));
        assert_eq!(tags.genre.as_deref(), Some("Jazz"));
        let mut pic = vec![0u8];
        pic.extend_from_slice(b"JPG");
        pic.extend_from_slice(&[3, 0]);
        pic.extend_from_slice(b"old-picture");
        let old = id3(2, 0, &[frame("TT2", &text(0, "Old"), 2), frame("TP1", &text(0, "Band"), 2), frame("PIC", &pic, 2)]);
        let (tags, _) = parse_id3v2(&old, true).unwrap();
        assert_eq!((tags.title.as_deref(), tags.artist.as_deref()), (Some("Old"), Some("Band")));
        assert_eq!(tags.picture.as_deref(), Some(b"old-picture".as_slice()));
        // Unsynchronised: every 0xFF is followed by a 0 that isn't really there.
        let frames = frame("TIT2", &[0, b'A', 0xFF, b'B'], 3);
        let mut stuffed = Vec::new();
        for &byte in &frames {
            stuffed.push(byte);
            if byte == 0xFF {
                stuffed.push(0);
            }
        }
        let tag = id3(3, 0x80, &[stuffed]);
        let (tags, _) = parse_id3v2(&tag, false).unwrap();
        assert_eq!(tags.title.as_deref(), Some("A\u{FF}B"));
        assert!(parse_id3v2(b"ID3\x05\0\0\0\0\0\0", false).is_none());
        assert!(parse_id3v2(b"ID3\x03\0\0\x80\0\0\0", false).is_none());
    }

    #[test]
    fn truncated_and_damaged_tags_never_panic() {
        let tag = id3(3, 0x40, &[vec![0, 0, 0, 6, 0, 0, 0, 0, 0, 0], frame("TIT2", &text(1, "Title"), 3), frame("APIC", &picture(), 3)]);
        for cut in 0..tag.len() {
            let _ = parse_id3v2(&tag[..cut], true);
        }
        let mut seed = 11u32;
        for _ in 0..2000 {
            let mut damaged = tag.clone();
            for _ in 0..4 {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                let at = 3 + (seed >> 8) as usize % (damaged.len() - 3);
                damaged[at] = (seed >> 3) as u8;
            }
            let _ = parse_id3v2(&damaged, true);
        }
        let mut half = id3(3, 0, &[frame("TIT2", &text(0, "Kept"), 3), frame("TALB", &text(0, "Lost album name"), 3)]);
        half.truncate(half.len() - 24);
        let (tags, _) = parse_id3v2(&half, false).unwrap();
        assert_eq!((tags.title.as_deref(), tags.album), (Some("Kept"), None));
        assert_eq!(id3_text(1, &[0xFF]), "");
        assert!(id3_picture(&[0], false).is_none());
    }

    #[test]
    fn id3v1_at_the_end() {
        let mut tail = vec![0u8; 128];
        tail[..3].copy_from_slice(b"TAG");
        tail[3..8].copy_from_slice(b"Tune ");
        tail[33..39].copy_from_slice(b"Singer");
        tail[93..97].copy_from_slice(b"1987");
        tail[126] = 7;
        tail[127] = 17;
        let tags = parse_id3v1(&tail).unwrap();
        assert_eq!(tags.title.as_deref(), Some("Tune"));
        assert_eq!(tags.artist.as_deref(), Some("Singer"));
        assert_eq!(tags.album, None);
        assert_eq!(tags.year.as_deref(), Some("1987"));
        assert_eq!(tags.track.as_deref(), Some("7"));
        assert_eq!(tags.genre.as_deref(), Some("Rock"));
        assert!(parse_id3v1(&tail[..100]).is_none());
        let mut file = id3(3, 0, &[frame("TIT2", &text(0, "From v2"), 3)]);
        file.extend(mpeg_frames(10, None));
        file.extend(&tail);
        let (info, _) = probe_bytes(&file, false).unwrap();
        assert_eq!((info.title.as_deref(), info.artist.as_deref()), (Some("From v2"), Some("Singer")));
    }

    #[test]
    fn mp3_length_from_frames_or_a_xing_header() {
        let mut file = id3(3, 0, &[frame("TIT2", &text(0, "x"), 3), frame("APIC", &picture(), 3)]);
        file.extend(mpeg_frames(100, None));
        let (info, art) = probe_bytes(&file, true).unwrap();
        assert_eq!(info.format, "MP3 (MPEG-1 Layer III)");
        assert_eq!((info.sample_rate, info.channels, info.bitrate), (Some(44_100), Some(2), Some(128)));
        assert!((info.duration.unwrap() - 100.0 * 1152.0 / 44_100.0).abs() < 0.05);
        assert!(info.has_artwork && art.is_some());
        let (vbr, _) = probe_bytes(&mpeg_frames(5, Some(1000)), false).unwrap();
        assert!((vbr.duration.unwrap() - 1000.0 * 1152.0 / 44_100.0).abs() < 0.01);
        assert!(probe_bytes(b"\xFF\xFB\x90", false).is_none());
        assert!(probe_bytes(b"plain text, not sound", false).is_none());
    }

    #[test]
    fn wav_flac_ogg_and_mp4() {
        let (wav, _) = probe_bytes(&sample_wav(176_400, 176_400), false).unwrap();
        assert_eq!(wav.format, "WAV (PCM)");
        assert_eq!((wav.channels, wav.sample_rate, wav.bits, wav.bitrate), (Some(2), Some(44_100), Some(16), Some(1411)));
        assert_eq!(wav.duration, Some(1.0));
        assert_eq!(wav.title.as_deref(), Some("Take 1"));
        let (cut, _) = probe_bytes(&sample_wav(u32::MAX, 88_200), false).unwrap();
        assert_eq!(cut.duration, Some(0.5));

        let (flac, art) = probe_bytes(&sample_flac(), true).unwrap();
        assert_eq!(flac.format, "FLAC");
        assert_eq!((flac.sample_rate, flac.channels, flac.bits), (Some(44_100), Some(2), Some(16)));
        assert_eq!(flac.duration, Some(10.0));
        assert_eq!((flac.title.as_deref(), flac.artist.as_deref()), (Some("Flac song"), Some("Someone")));
        assert_eq!(art.as_deref(), Some(b"PNG!".as_slice()));

        let (ogg, _) = probe_bytes(&sample_ogg(), false).unwrap();
        assert_eq!(ogg.format, "Ogg Vorbis");
        assert_eq!((ogg.sample_rate, ogg.channels, ogg.bitrate), (Some(48_000), Some(2), Some(128)));
        assert_eq!(ogg.duration, Some(2.0));
        assert_eq!(ogg.title.as_deref(), Some("Ogg song"));

        let (mp4, art) = probe_bytes(&sample_mp4(), true).unwrap();
        assert_eq!(mp4.format, "MPEG-4");
        assert_eq!(mp4.duration, Some(5.0));
        assert_eq!((mp4.width, mp4.height), (Some(1920), Some(1080)));
        assert_eq!(mp4.codec.as_deref(), Some("H.264"));
        assert_eq!(mp4.frame_rate, Some(30.0));
        assert_eq!(mp4.title.as_deref(), Some("Clip"));
        assert_eq!(art.as_deref(), Some(b"JPEGDATA".as_slice()));
    }

    #[test]
    fn cut_and_damaged_files_never_panic() {
        let samples = [sample_mp4(), sample_flac(), sample_wav(176_400, 400), sample_ogg(), {
            let mut mp3 = id3(4, 0x10, &[frame("TIT2", &text(1, "x"), 4)]);
            mp3.extend(mpeg_frames(3, Some(9)));
            mp3
        }];
        let mut seed = 5u32;
        for sample in &samples {
            for cut in (0..sample.len()).step_by(3) {
                let _ = probe_bytes(&sample[..cut], true);
            }
            for _ in 0..300 {
                let mut damaged = sample.clone();
                for _ in 0..6 {
                    seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                    let at = 4 + (seed >> 8) as usize % (damaged.len() - 4);
                    damaged[at] = (seed >> 2) as u8;
                }
                let _ = probe_bytes(&damaged, true);
            }
        }
    }

    #[test]
    fn reads_real_files_from_disk() {
        let folder = std::env::temp_dir().join(format!("waypoint-media-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("tone.flac");
        std::fs::write(&path, sample_flac()).unwrap();
        assert_eq!(read_info(&path).unwrap().duration, Some(10.0));
        assert_eq!(artwork(&path).as_deref(), Some(b"PNG!".as_slice()));
        assert!(read_info(&folder.join("missing.mp3")).is_none());
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
