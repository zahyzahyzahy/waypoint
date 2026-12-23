//! The one way pictures are read: the system's own decoder first, which is quicker, reads what
//! phones and cameras make and puts colours right, and the `image` crate wherever that can't.

use std::fs;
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
pub(crate) const MAX_SIDE: u32 = 8192;

pub struct Picture {
    /// The right way up.
    pub image: RgbaImage,
    /// The file's own size in pixels, the right way up, however small `image` was asked to be.
    #[allow(dead_code)] // Used once zooming in asks for the whole picture.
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
    system::system_decode(path, longest_side).or_else(|| crate_decode(path, longest_side))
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
#[allow(dead_code)] // Used once resizing takes these formats too.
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
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn sandbox(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("waypoint-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A JPEG that is red on its left half and blue on its right, with an EXIF block that holds
    /// nothing but which way up it goes.
    fn turned_jpeg(dir: &Path, width: u32, height: u32, orientation: u8) -> PathBuf {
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
        let path = turned_jpeg(&sandbox("decode-turned"), 40, 20, 6);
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
        let path = sandbox("decode-long").join("long.png");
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

    #[test]
    fn a_file_over_the_limit_is_left_alone() {
        let path = sandbox("decode-heavy").join("heavy.png");
        image::RgbaImage::from_pixel(8, 8, image::Rgba([1, 2, 3, 255])).save(&path).unwrap();
        assert!(decode(&path, Some(192)).is_some());
        std::fs::OpenOptions::new().write(true).open(&path).unwrap().set_len(MAX_IMAGE_FILE + 1).unwrap();
        assert!(decode(&path, Some(192)).is_none());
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
