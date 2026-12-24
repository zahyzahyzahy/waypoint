//! The one way pictures are read: the system's own decoder first, which is quicker, reads what
//! phones and cameras make and puts colours right, and the `image` crate wherever that can't.

use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

use image::{DynamicImage, ImageDecoder, ImageReader, RgbaImage};

#[cfg(target_os = "macos")]
use crate::decode_mac as system;
#[cfg(windows)]
use crate::decode_win as system;
use crate::preview::MAX_IMAGE_FILE;

/// Linux has no decoder of its own to ask.
#[cfg(not(any(windows, target_os = "macos")))]
mod system {
    pub fn system_decode(_path: &std::path::Path, _longest_side: Option<u32>) -> Option<super::Picture> {
        None
    }

    pub fn system_size(_path: &std::path::Path) -> Option<(u32, u32)> {
        None
    }
}

/// The longest side a picture asked for whole may have; a larger one is shrunk to it.
pub(crate) const MAX_SIDE: u32 = crate::sharp::LARGEST_SIDE;

pub struct Picture {
    /// The right way up.
    pub image: RgbaImage,
    /// The file's own size in pixels, the right way up, however small `image` was asked to be.
    pub real: (u32, u32),
}

/// Reads a picture, shrunk so its longest side is at most `longest_side`, or whole. It's slow, so
/// it's for background threads only.
pub fn decode(path: &Path, longest_side: Option<u32>) -> Option<Picture> {
    // Only regular files: opening a Unix pipe or device could wait forever.
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_IMAGE_FILE {
        return None;
    }
    let by_system = if looks_whole(path) { system::system_decode(path, longest_side) } else { None };
    // A damaged HEIC or AVIF comes back with nothing drawn at all, and no word that it failed.
    by_system.filter(|picture| picture.image.pixels().any(|pixel| pixel[3] != 0)).or_else(|| crate_decode(path, longest_side))
}

/// Whether a file is safe to give the system's decoder. The Mac's makes a black picture of a PNG
/// or BMP that's cut off or damaged, as if it were fine, and Windows shows as much of a cut-off
/// GIF as it got, where the `image` crate says it can't be read. So those are checked first, and
/// left to the crate if anything is wrong. Other kinds either fail as they should or are told by
/// what comes back.
fn looks_whole(path: &Path) -> bool {
    let Ok(file) = File::open(path) else { return false };
    let length = file.metadata().map_or(0, |meta| meta.len());
    let mut file = BufReader::with_capacity(64 * 1024, file);
    let Ok(start) = file.fill_buf() else { return false };
    if start.starts_with(PNG_START) {
        file.consume(PNG_START.len());
        return png_is_whole(file).unwrap_or(false);
    }
    if start.starts_with(b"GIF8") {
        return gif_picture_is_whole(file).unwrap_or(false);
    }
    match start {
        // A BMP says how long it is right after its first two letters.
        [b'B', b'M', a, b, c, d, ..] => u64::from(u32::from_le_bytes([*a, *b, *c, *d])) <= length,
        _ => true,
    }
}

const PNG_START: &[u8] = b"\x89PNG\r\n\x1a\n";

/// Reads a PNG's blocks through to its last, checking the sums of those the picture needs.
fn png_is_whole(mut file: BufReader<File>) -> std::io::Result<bool> {
    loop {
        let mut head = [0; 8];
        file.read_exact(&mut head)?;
        let [a, b, c, d, kind @ ..] = head;
        let mut left = u32::from_be_bytes([a, b, c, d]);
        // A small first letter marks a block the picture can be shown without.
        if kind[0].is_ascii_lowercase() {
            file.seek_relative(i64::from(left) + 4)?;
            continue;
        }
        let mut sum = crc32fast::Hasher::new();
        sum.update(&kind);
        while left > 0 {
            let bytes = file.fill_buf()?;
            let taken = bytes.len().min(left as usize);
            if taken == 0 {
                return Ok(false);
            }
            sum.update(&bytes[..taken]);
            file.consume(taken);
            left -= taken as u32;
        }
        let mut expected = [0; 4];
        file.read_exact(&mut expected)?;
        if sum.finalize() != u32::from_be_bytes(expected) {
            return Ok(false);
        }
        if &kind == b"IEND" {
            return Ok(true);
        }
    }
}

/// Steps through a GIF to the end of its first picture, which is all a still needs. Nothing is
/// decoded: a GIF is a run of blocks that each say how long they are.
fn gif_picture_is_whole(mut file: BufReader<File>) -> std::io::Result<bool> {
    // What a colour table takes, from the byte that says whether there is one and how big.
    let table = |packed: u8| if packed & 0x80 == 0 { 0 } else { 3 * (2_i64 << (packed & 7)) };
    let mut screen = [0; 13];
    file.read_exact(&mut screen)?;
    file.seek_relative(table(screen[10]))?;
    loop {
        let mut kind = [0; 1];
        file.read_exact(&mut kind)?;
        match kind[0] {
            // An extension: one byte saying which, then its data.
            0x21 => file.seek_relative(1)?,
            // A picture: where it goes, its own colours if it has them, and a byte for how it's packed.
            0x2C => {
                let mut place = [0; 9];
                file.read_exact(&mut place)?;
                file.seek_relative(table(place[8]) + 1)?;
            }
            // The end before any picture, or something that isn't a GIF block.
            _ => return Ok(false),
        }
        // Data comes in pieces of up to 255 bytes, each led by its length, ending with a zero.
        loop {
            let mut length = [0; 1];
            file.read_exact(&mut length)?;
            if length[0] == 0 {
                break;
            }
            // Read, not skipped, so that running off the end of the file is noticed.
            let mut piece = [0; 255];
            file.read_exact(&mut piece[..usize::from(length[0])])?;
        }
        if kind[0] == 0x2C {
            return Ok(true);
        }
    }
}

/// A picture's size in pixels, the right way up, from what the file says about itself.
pub fn real_size(path: &Path) -> Option<(u32, u32)> {
    if !fs::metadata(path).ok()?.is_file() {
        return None;
    }
    system::system_size(path).or_else(|| {
        let mut decoder = ImageReader::open(path).ok()?.with_guessed_format().ok()?.into_decoder().ok()?;
        let turned = decoder.orientation().ok()?.to_exif() >= 5;
        Some(upright(decoder.dimensions(), turned))
    })
}

/// The size of a picture once it's been turned on its side, if it has to be.
pub(crate) fn upright((width, height): (u32, u32), sideways: bool) -> (u32, u32) {
    if sideways { (height, width) } else { (width, height) }
}

/// Which way a picture still has to be turned on Windows, as EXIF numbers it, given what its file
/// says. For a HEIF (HEIC, and AVIF, which Windows reads the same way) that's ignored, because the
/// decoder applies it: the pixels and their size are upright already, though it's still reported.
#[cfg(any(windows, test))]
pub(crate) fn orientation_to_apply(container_is_heif: bool, exif: u16) -> u16 {
    if container_is_heif { 1 } else { exif }
}

/// The size that fits `longest` on the longer side in the same shape. Never larger than the
/// picture, and never without a pixel each way.
pub(crate) fn fit_within(real: (u32, u32), longest: u32) -> (u32, u32) {
    let longest_real = real.0.max(real.1).max(1);
    let longest = longest.clamp(1, longest_real);
    let scaled = |side: u32| ((f64::from(side) * f64::from(longest) / f64::from(longest_real)).round() as u32).clamp(1, longest);
    (scaled(real.0), scaled(real.1))
}

/// Whether files with this ending can only be read by the system's decoder, never by the `image`
/// crate as it's built here.
pub fn only_system_reads(lower_extension: &str) -> bool {
    matches!(
        lower_extension,
        "heic" | "heif" | "avif" | "tif" | "tiff" | "dng" | "cr2" | "cr3" | "nef" | "arw" | "raf" | "orf" | "rw2" | "pef" | "srw"
    )
}

/// Reads a picture with the `image` crate alone, with a limit on how much memory it may take.
fn crate_decode(path: &Path, longest_side: Option<u32>) -> Option<Picture> {
    let mut reader = ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(1024 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    let orientation = decoder.orientation().ok()?;
    let mut decoded = DynamicImage::from_decoder(decoder).ok()?;
    decoded.apply_orientation(orientation);
    let real = (decoded.width(), decoded.height());
    let (width, height) = fit_within(real, longest_side.unwrap_or(MAX_SIDE));
    if (width, height) != real {
        decoded = decoded.thumbnail_exact(width, height);
    }
    Some(Picture { image: decoded.into_rgba8(), real })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A folder of its own for a test, removed when the test is done with it.
    pub(crate) struct Sandbox(PathBuf);

    impl std::ops::Deref for Sandbox {
        type Target = Path;
        fn deref(&self) -> &Path {
            &self.0
        }
    }

    impl AsRef<Path> for Sandbox {
        fn as_ref(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Sandbox {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    pub(crate) fn sandbox(name: &str) -> Sandbox {
        let dir = std::env::temp_dir().join(format!("waypoint-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Sandbox(dir)
    }

    /// A JPEG that is red on its left half and blue on its right, with an EXIF block that holds
    /// nothing but which way up it goes.
    pub(crate) fn turned_jpeg(dir: &Path, width: u32, height: u32, orientation: u8) -> PathBuf {
        let picture = image::RgbImage::from_fn(width, height, |x, _| if x < width / 2 { image::Rgb([220, 20, 20]) } else { image::Rgb([20, 20, 220]) });
        let mut plain = std::io::Cursor::new(Vec::new());
        picture.write_to(&mut plain, image::ImageFormat::Jpeg).unwrap();
        let plain = plain.into_inner();
        let mut exif = b"Exif\0\0MM\0\x2a\0\0\0\x08\0\x01".to_vec();
        // Tag 0x0112, a 16-bit number, one of them, its value, and no further block.
        exif.extend_from_slice(&[0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, orientation, 0, 0, 0, 0, 0, 0]);
        let mut bytes = plain[..2].to_vec();
        bytes.extend_from_slice(&[0xFF, 0xE1]);
        bytes.extend_from_slice(&(exif.len() as u16 + 2).to_be_bytes());
        bytes.extend_from_slice(&exif);
        bytes.extend_from_slice(&plain[2..]);
        let path = dir.join(format!("turned-{orientation}.jpg"));
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn fitting_keeps_the_shape_and_never_enlarges() {
        assert_eq!(fit_within((6000, 4000), 192), (192, 128));
        assert_eq!(fit_within((4000, 6000), 192), (128, 192));
        assert_eq!(fit_within((100, 50), 192), (100, 50));
        assert_eq!(fit_within((30_000, 3), 192), (192, 1));
    }

    #[test]
    fn a_picture_is_read_small_and_knows_its_real_size() {
        let dir = sandbox("decode-small");
        let path = dir.join("wide.png");
        image::RgbaImage::from_pixel(800, 400, image::Rgba([10, 200, 30, 255])).save(&path).unwrap();
        let picture = decode(&path, Some(192)).unwrap();
        assert_eq!(picture.real, (800, 400));
        assert_eq!((picture.image.width(), picture.image.height()), (192, 96));
        let pixel = picture.image.get_pixel(96, 48);
        assert!(pixel[1] > 180 && pixel[0] < 40 && pixel[3] == 255);
        assert_eq!(real_size(&path), Some((800, 400)));
        assert_eq!(decode(&path, None).unwrap().image.width(), 800);
    }

    #[test]
    fn a_turned_photo_comes_back_upright() {
        // A 40×20 JPEG whose EXIF orientation is 6 (turn right to view).
        let dir = sandbox("decode-turned");
        let path = turned_jpeg(&dir, 40, 20, 6);
        let picture = decode(&path, None).unwrap();
        assert_eq!(picture.real, (20, 40));
        assert_eq!((picture.image.width(), picture.image.height()), (20, 40));
    }

    /// Every way up, read whole and small, by the system's decoder and by the fallback: the red
    /// half has to end up on the same side each time.
    #[test]
    fn every_way_up_is_put_right() {
        let dir = sandbox("decode-ways-up");
        // Where the middle of the red half is, as a share of the upright picture.
        let red = [(1, 0.25, 0.5), (2, 0.75, 0.5), (3, 0.75, 0.5), (4, 0.25, 0.5), (5, 0.5, 0.25), (6, 0.5, 0.25), (7, 0.5, 0.75), (8, 0.5, 0.75)];
        for (orientation, x, y) in red {
            let path = turned_jpeg(&dir, 400, 200, orientation);
            let real = if orientation >= 5 { (200, 400) } else { (400, 200) };
            assert_eq!(real_size(&path), Some(real), "{orientation}");
            for longest in [None, Some(100)] {
                for (by, picture) in [("decode", decode(&path, longest)), ("fallback", crate_decode(&path, longest))] {
                    let picture = picture.unwrap();
                    let (width, height) = picture.image.dimensions();
                    assert_eq!(picture.real, real, "{by} {orientation} {longest:?}");
                    assert_eq!((width, height), fit_within(real, longest.unwrap_or(400)), "{by} {orientation} {longest:?}");
                    let at = |x: f32, y: f32| *picture.image.get_pixel((x * width as f32) as u32, (y * height as f32) as u32);
                    let (red, blue) = (at(x, y), at(1.0 - x, 1.0 - y));
                    assert!(red[0] > 150 && red[2] < 90, "{by} {orientation} {longest:?}: {red:?}");
                    assert!(blue[2] > 150 && blue[0] < 90, "{by} {orientation} {longest:?}: {blue:?}");
                }
            }
        }
    }

    #[test]
    fn see_through_colours_are_kept() {
        let dir = sandbox("decode-alpha");
        let path = dir.join("glass.png");
        image::RgbaImage::from_fn(300, 300, |x, _| if x < 150 { image::Rgba([200, 100, 40, 128]) } else { image::Rgba([0, 0, 0, 0]) }).save(&path).unwrap();
        for longest in [None, Some(100)] {
            let picture = decode(&path, longest).unwrap().image;
            let glass = picture.get_pixel(picture.width() / 4, picture.height() / 2);
            for (got, wanted) in glass.0.iter().zip([200u8, 100, 40, 128]) {
                assert!(got.abs_diff(wanted) <= 3, "{longest:?}: {glass:?}");
            }
            assert_eq!(picture.get_pixel(picture.width() * 3 / 4, picture.height() / 2)[3], 0);
        }
    }

    /// Asked for whole, a picture still has no side over 8,192 pixels, whoever decodes it.
    #[test]
    fn a_whole_picture_has_a_largest_size() {
        let dir = sandbox("decode-long");
        let path = dir.join("long.png");
        image::RgbaImage::from_pixel(9000, 100, image::Rgba([10, 20, 200, 255])).save(&path).unwrap();
        for picture in [decode(&path, None), crate_decode(&path, None)] {
            let picture = picture.unwrap();
            assert_eq!(picture.real, (9000, 100));
            assert_eq!(picture.image.dimensions(), (8192, 91));
        }
    }

    #[test]
    fn what_cannot_be_read_gives_nothing() {
        let dir = sandbox("decode-bad");
        let path = dir.join("broken.jpg");
        std::fs::write(&path, b"not a picture").unwrap();
        assert!(decode(&path, Some(192)).is_none());
        assert!(decode(&dir.join("missing.png"), Some(192)).is_none());
        assert!(decode(&dir, Some(192)).is_none());
        assert_eq!(real_size(&path), None);
    }

    /// A picture with something different in every part of it, so it doesn't pack down to nothing.
    fn speckled(width: u32, height: u32) -> image::RgbImage {
        image::RgbImage::from_fn(width, height, |x, y| {
            let n = (x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(1_597_334_677)).wrapping_mul(3_266_489_917);
            image::Rgb([100 + (n >> 25) as u8, 100 + ((n >> 17) & 127) as u8, 100 + ((n >> 9) & 127) as u8])
        })
    }

    /// The ways a file ends up damaged: cut off, cut off but at its full length, as some copies
    /// leave it, and changed in the middle.
    fn damaged(whole: &[u8]) -> Vec<(&'static str, Vec<u8>)> {
        let half = whole.len() / 2;
        let mut emptied = whole.to_vec();
        emptied[half..].fill(0);
        let mut changed = whole.to_vec();
        changed[half..half + 20].iter_mut().for_each(|byte| *byte ^= 0x5A);
        vec![("start only", whole[..700].to_vec()), ("half", whole[..half].to_vec()), ("half empty", emptied), ("changed", changed)]
    }

    /// The Mac's decoder makes a black or see-through picture of a damaged PNG and says all is well.
    #[test]
    fn a_damaged_png_gives_nothing() {
        let dir = sandbox("decode-damaged-png");
        let path = dir.join("p.png");
        speckled(1200, 800).save(&path).unwrap();
        for longest in [Some(192), None] {
            assert!(decode(&path, longest).is_some(), "whole {longest:?}");
        }
        for (how, bytes) in damaged(&std::fs::read(&path).unwrap()) {
            std::fs::write(&path, bytes).unwrap();
            for longest in [Some(192), None] {
                assert!(decode(&path, longest).is_none(), "{how} {longest:?}");
            }
        }
    }

    /// A BMP has nothing in it to tell a changed middle by, but it does say how long it is.
    #[test]
    fn a_cut_off_picture_of_another_kind_gives_nothing() {
        let dir = sandbox("decode-cut");
        for ending in ["bmp", "gif", "webp"] {
            let path = dir.join(format!("p.{ending}"));
            speckled(300, 200).save(&path).unwrap();
            let whole = std::fs::read(&path).unwrap();
            for longest in [Some(192), None] {
                assert!(decode(&path, longest).is_some(), "whole {ending} {longest:?}");
            }
            for length in [700, whole.len() / 2, whole.len() * 9 / 10] {
                std::fs::write(&path, &whole[..length]).unwrap();
                for longest in [Some(192), None] {
                    assert!(decode(&path, longest).is_none(), "{ending} cut to {length} {longest:?}");
                }
            }
        }
    }

    /// Windows shows as much of a cut-off GIF as it got, as if it were fine, so those are told
    /// apart before it's asked.
    #[test]
    fn a_cut_off_gif_is_seen_not_to_be_whole() {
        let dir = sandbox("decode-gif-whole");
        let path = dir.join("p.gif");
        speckled(300, 200).save(&path).unwrap();
        let whole = std::fs::read(&path).unwrap();
        assert!(looks_whole(&path));
        for length in [5, 12, 700, whole.len() / 2, whole.len() * 9 / 10, whole.len() - 2] {
            std::fs::write(&path, &whole[..length]).unwrap();
            assert!(!looks_whole(&path), "cut to {length}");
        }
        // Without its last byte, which only marks the end, the picture is all there.
        std::fs::write(&path, &whole[..whole.len() - 1]).unwrap();
        assert!(looks_whole(&path));
    }

    /// Seeing nothing in a picture is taken as a failure only if the fallback can't read it either.
    #[test]
    fn a_picture_with_nothing_in_it_is_still_a_picture() {
        let dir = sandbox("decode-clear");
        let path = dir.join("clear.png");
        image::RgbaImage::new(300, 200).save(&path).unwrap();
        for longest in [Some(192), None] {
            assert_eq!(decode(&path, longest).unwrap().real, (300, 200));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_damaged_heic_gives_nothing() {
        let dir = sandbox("decode-damaged-heic");
        let (png, heic) = (dir.join("p.png"), dir.join("p.heic"));
        speckled(1200, 800).save(&png).unwrap();
        let made = std::process::Command::new("/usr/bin/sips").args(["-s", "format", "heic"]).arg(&png).arg("--out").arg(&heic).output().unwrap();
        assert!(made.status.success(), "sips could not make a HEIC");
        assert!(decode(&heic, Some(192)).is_some());
        for (how, bytes) in damaged(&std::fs::read(&heic).unwrap()) {
            std::fs::write(&heic, bytes).unwrap();
            for longest in [Some(192), None] {
                assert!(decode(&heic, longest).is_none(), "{how} {longest:?}");
            }
        }
    }

    #[test]
    fn a_file_over_the_limit_is_left_alone() {
        let dir = sandbox("decode-heavy");
        let path = dir.join("heavy.png");
        image::RgbaImage::from_pixel(8, 8, image::Rgba([1, 2, 3, 255])).save(&path).unwrap();
        assert!(decode(&path, Some(192)).is_some());
        std::fs::OpenOptions::new().write(true).open(&path).unwrap().set_len(MAX_IMAGE_FILE + 1).unwrap();
        assert!(decode(&path, Some(192)).is_none());
    }

    /// Windows has already turned a HEIC or AVIF by the time it hands over its pixels.
    #[test]
    fn a_heif_is_not_turned_a_second_time() {
        for exif in 0..=9 {
            assert_eq!(orientation_to_apply(true, exif), 1, "{exif}");
            assert_eq!(orientation_to_apply(false, exif), exif);
        }
    }

    #[test]
    fn the_formats_only_the_system_reads_are_listed() {
        for ext in ["heic", "heif", "avif", "tiff", "dng", "cr3", "nef", "arw"] {
            assert!(only_system_reads(ext), "{ext}");
        }
        assert!(!only_system_reads("jpg") && !only_system_reads("png"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_mac_reads_heic_and_a_huge_picture_small() {
        let dir = sandbox("decode-heic");
        let png = dir.join("p.png");
        image::RgbaImage::from_pixel(640, 480, image::Rgba([200, 30, 30, 255])).save(&png).unwrap();
        let heic = dir.join("p.heic");
        let made = std::process::Command::new("/usr/bin/sips").args(["-s", "format", "heic"]).arg(&png).arg("--out").arg(&heic).output().unwrap();
        assert!(made.status.success(), "sips could not make a HEIC");
        let picture = decode(&heic, Some(192)).unwrap();
        assert_eq!(picture.real, (640, 480));
        assert_eq!(picture.image.width(), 192);
        assert!(picture.image.get_pixel(96, 72)[0] > 150);
    }
}
