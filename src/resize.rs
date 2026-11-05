//! Making resized copies of pictures. The originals are never changed.

use std::fs;
use std::io::BufWriter;
use std::path::{Path, PathBuf};

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageFormat, ImageReader};

#[derive(Clone, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub struct ResizePreset {
    pub name: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum ResizeFit {
    /// Keeps the whole picture inside the size.
    Fit,
    /// Covers the size, cutting off what sticks out.
    Fill,
    /// Exactly the size, even if that changes the picture's shape.
    Stretch,
}

/// One round of resizing.
#[derive(Clone, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub struct ResizeSpec {
    pub preset: ResizePreset,
    pub fit: ResizeFit,
    pub shrink_only: bool,
    pub jpeg_quality: u8,
}

pub const LARGEST_SIDE: u32 = 20_000;

pub fn standard_presets() -> Vec<ResizePreset> {
    [("Small", 854, 480), ("Medium", 1366, 768), ("Large", 1920, 1080), ("Phone", 320, 568)]
        .into_iter()
        .map(|(name, width, height)| ResizePreset { name: name.to_owned(), width, height })
        .collect()
}

fn format_of(path: &Path) -> Option<ImageFormat> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    match extension.as_str() {
        "jpg" | "jpeg" => Some(ImageFormat::Jpeg),
        "png" => Some(ImageFormat::Png),
        "webp" => Some(ImageFormat::WebP),
        "bmp" => Some(ImageFormat::Bmp),
        // Left out on purpose: GIFs would lose their animation, and SVGs have no fixed size.
        _ => None,
    }
}

pub fn can_resize(path: &Path) -> bool {
    format_of(path).is_some()
}

fn resized(picture: &DynamicImage, spec: &ResizeSpec) -> Option<DynamicImage> {
    let (width, height) = (spec.preset.width.clamp(1, LARGEST_SIDE), spec.preset.height.clamp(1, LARGEST_SIDE));
    if spec.shrink_only && picture.width() <= width && picture.height() <= height {
        return None;
    }
    Some(match spec.fit {
        ResizeFit::Fit => picture.resize(width, height, FilterType::Lanczos3),
        ResizeFit::Fill => picture.resize_to_fill(width, height, FilterType::Lanczos3),
        ResizeFit::Stretch => picture.resize_exact(width, height, FilterType::Lanczos3),
    })
}

fn save(picture: &DynamicImage, target: &Path, format: ImageFormat, quality: u8) -> Result<(), String> {
    let file = fs::File::create(target).map_err(|error| crate::fsops::describe_error(&error))?;
    let mut writer = BufWriter::new(file);
    let saved = if format == ImageFormat::Jpeg {
        // JPEG has no see-through parts.
        JpegEncoder::new_with_quality(&mut writer, quality.clamp(1, 100)).encode_image(&picture.to_rgb8())
    } else if format == ImageFormat::WebP {
        picture.to_rgba8().write_to(&mut writer, format)
    } else {
        picture.write_to(&mut writer, format)
    };
    saved.map_err(|error| error.to_string())
}

/// Makes `Name (Small).jpg` next to the original. Returns nothing if the picture was already small
/// enough and only shrinking is allowed.
pub fn resize_one(path: &Path, spec: &ResizeSpec) -> Result<Option<PathBuf>, String> {
    let format = format_of(path).ok_or("That kind of picture can't be resized.")?;
    let reader = ImageReader::open(path).map_err(|error| crate::fsops::describe_error(&error))?.with_guessed_format().map_err(|error| error.to_string())?;
    let mut decoder = reader.into_decoder().map_err(|error| error.to_string())?;
    let orientation = image::ImageDecoder::orientation(&mut decoder).map_err(|error| error.to_string())?;
    let mut picture = DynamicImage::from_decoder(decoder).map_err(|error| error.to_string())?;
    picture.apply_orientation(orientation);
    let Some(result) = resized(&picture, spec) else { return Ok(None) };

    let folder = path.parent().ok_or("This can't be resized.")?;
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let extension = path.extension().unwrap_or_default().to_string_lossy();
    let label = spec.preset.name.replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], "-");
    let name = format!("{stem} ({label}).{extension}");
    let target = crate::fsops::unique_path(folder, std::ffi::OsStr::new(&name));
    if let Err(message) = save(&result, &target, format, spec.jpeg_quality) {
        let _ = fs::remove_file(&target);
        return Err(message);
    }
    Ok(Some(target))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sandbox(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("waypoint-resize-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn picture(dir: &Path, name: &str, width: u32, height: u32) -> PathBuf {
        let path = dir.join(name);
        DynamicImage::new_rgb8(width, height).save(&path).unwrap();
        path
    }

    fn spec(width: u32, height: u32, fit: ResizeFit) -> ResizeSpec {
        ResizeSpec { preset: ResizePreset { name: "Small".to_owned(), width, height }, fit, shrink_only: true, jpeg_quality: 85 }
    }

    fn size(path: &Path) -> (u32, u32) {
        image::image_dimensions(path).unwrap()
    }

    #[test]
    fn fitting_keeps_the_shape_and_the_original() {
        let dir = sandbox("fit");
        let original = picture(&dir, "a.png", 400, 200);
        let made = resize_one(&original, &spec(100, 100, ResizeFit::Fit)).unwrap().unwrap();
        assert_eq!(made.file_name().unwrap(), "a (Small).png");
        assert_eq!(size(&made), (100, 50));
        assert_eq!(size(&original), (400, 200));
    }

    #[test]
    fn filling_and_stretching_give_the_exact_size() {
        let dir = sandbox("fill");
        let original = picture(&dir, "a.jpg", 400, 200);
        let filled = resize_one(&original, &spec(100, 100, ResizeFit::Fill)).unwrap().unwrap();
        assert_eq!(size(&filled), (100, 100));
        let stretched = resize_one(&original, &spec(50, 100, ResizeFit::Stretch)).unwrap().unwrap();
        assert_eq!(size(&stretched), (50, 100));
    }

    #[test]
    fn small_pictures_are_left_alone_when_only_shrinking() {
        let dir = sandbox("small");
        let original = picture(&dir, "a.png", 50, 50);
        assert_eq!(resize_one(&original, &spec(100, 100, ResizeFit::Fit)).unwrap(), None);
        let grow = ResizeSpec { shrink_only: false, ..spec(100, 100, ResizeFit::Fit) };
        assert_eq!(size(&resize_one(&original, &grow).unwrap().unwrap()), (100, 100));
    }

    #[test]
    fn nothing_is_overwritten() {
        let dir = sandbox("again");
        let original = picture(&dir, "a.png", 400, 200);
        let first = resize_one(&original, &spec(100, 100, ResizeFit::Fit)).unwrap().unwrap();
        let second = resize_one(&original, &spec(100, 100, ResizeFit::Fit)).unwrap().unwrap();
        assert_ne!(first, second);
        assert!(first.exists() && second.exists());
    }

    #[test]
    fn every_listed_format_can_be_written() {
        let dir = sandbox("formats");
        for name in ["a.png", "a.jpg", "a.jpeg", "a.bmp", "a.webp"] {
            let original = picture(&dir, name, 40, 20);
            let made = resize_one(&original, &spec(20, 20, ResizeFit::Fit)).unwrap().unwrap();
            assert_eq!(size(&made), (20, 10), "{name}");
        }
        assert!(!can_resize(Path::new("a.gif")));
        assert!(!can_resize(Path::new("a.svg")));
    }

    #[test]
    fn a_damaged_picture_leaves_nothing_behind() {
        let dir = sandbox("broken");
        let path = dir.join("a.png");
        fs::write(&path, "not a picture").unwrap();
        assert!(resize_one(&path, &spec(10, 10, ResizeFit::Fit)).is_err());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    }
}
