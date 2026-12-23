//! macOS only: reads pictures with ImageIO, the decoder Preview and Finder use.

use std::path::Path;

use image::metadata::Orientation;
use image::{DynamicImage, RgbaImage};
use objc2::rc::autoreleasepool;
use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGPoint, CGRect, CGSize, CFURL};
use objc2_core_graphics::{kCGColorSpaceSRGB, CGBitmapContextCreate, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo, CGImageByteOrderInfo, CGInterpolationQuality};
use objc2_image_io::{
    kCGImagePropertyOrientation, kCGImagePropertyPixelHeight, kCGImagePropertyPixelWidth, kCGImageSourceCreateThumbnailFromImageAlways,
    kCGImageSourceCreateThumbnailFromImageIfAbsent, kCGImageSourceCreateThumbnailWithTransform, kCGImageSourceShouldCache,
    kCGImageSourceThumbnailMaxPixelSize, CGImageSource,
};

use crate::decode::{fit_within, upright, Picture, MAX_SIDE};

type Options = CFDictionary<CFString, CFType>;

pub fn system_decode(path: &Path, longest_side: Option<u32>) -> Option<Picture> {
    // The loader's threads have no pool of their own, and ImageIO leaves objects for one.
    autoreleasepool(|_| {
        let opened = Opened::new(path)?;
        let real = opened.real();
        let image = match longest_side {
            Some(longest) => opened.small(longest)?,
            None if real.0.max(real.1) > MAX_SIDE => opened.small(MAX_SIDE)?,
            None => opened.whole()?,
        };
        Some(Picture { image, real })
    })
}

pub fn system_size(path: &Path) -> Option<(u32, u32)> {
    autoreleasepool(|_| Some(Opened::new(path)?.real()))
}

/// A picture file whose header has been read, but none of its pixels.
struct Opened {
    source: CFRetained<CGImageSource>,
    /// Which picture in the file: a HEIC can hold several, and says which is the main one.
    index: usize,
    /// As stored, before it's turned the right way up.
    stored: (u32, u32),
    orientation: Orientation,
}

impl Opened {
    fn new(path: &Path) -> Option<Self> {
        let url = CFURL::from_file_path(path)?;
        let options = options(&[]);
        // SAFETY: the options are keyed by ImageIO's own names, each with the type it asks for.
        let source = unsafe { CGImageSource::with_url(&url, Some(options.as_opaque())) }?;
        if unsafe { source.count() } == 0 {
            return None;
        }
        let index = unsafe { source.primary_image_index() };
        // SAFETY: as above.
        let properties = unsafe { source.properties_at_index(index, Some(options.as_opaque())) }?;
        // SAFETY: ImageIO's properties are always keyed by strings, and every value is a CF object.
        let properties = unsafe { properties.cast_unchecked::<CFString, CFType>() };
        let number = |key: &CFString| properties.get(key)?.downcast_ref::<CFNumber>()?.as_i64();
        // SAFETY: these are constants the framework sets before anything of ours runs.
        let (width, height, orientation) = unsafe { (kCGImagePropertyPixelWidth, kCGImagePropertyPixelHeight, kCGImagePropertyOrientation) };
        let side = |key| number(key).and_then(|side| u32::try_from(side).ok()).filter(|&side| side > 0);
        let orientation = number(orientation).and_then(|value| u8::try_from(value).ok()).and_then(Orientation::from_exif);
        Some(Self { stored: (side(width)?, side(height)?), source, index, orientation: orientation.unwrap_or(Orientation::NoTransforms) })
    }

    fn real(&self) -> (u32, u32) {
        upright(self.stored, self.orientation.to_exif() >= 5)
    }

    /// The picture shrunk to fit `longest`. The small copy cameras put in the file is used if it's
    /// large enough; otherwise it's made from the picture itself.
    fn small(&self, longest: u32) -> Option<RgbaImage> {
        let size = fit_within(self.real(), longest);
        // SAFETY: these are constants the framework sets before anything of ours runs.
        let (if_absent, always) = unsafe { (kCGImageSourceCreateThumbnailFromImageIfAbsent, kCGImageSourceCreateThumbnailFromImageAlways) };
        let image = self.thumbnail(size, if_absent).filter(|image| stands_for(image, size)).or_else(|| self.thumbnail(size, always))?;
        draw(&image, size)
    }

    /// ImageIO's small version of the picture, already the right way up.
    fn thumbnail(&self, size: (u32, u32), made: &CFString) -> Option<CFRetained<CGImage>> {
        let longest = CFNumber::new_i32(i32::try_from(size.0.max(size.1)).ok()?);
        let yes = CFBoolean::new(true);
        // SAFETY: these are constants the framework sets before anything of ours runs.
        let (transform, most) = unsafe { (kCGImageSourceCreateThumbnailWithTransform, kCGImageSourceThumbnailMaxPixelSize) };
        let options = options(&[(made, yes.as_ref()), (transform, yes.as_ref()), (most, longest.as_ref())]);
        // SAFETY: the options are keyed by ImageIO's own names, each with the type it asks for.
        unsafe { self.source.thumbnail_at_index(self.index, Some(options.as_opaque())) }
    }

    /// Every pixel, turned the right way up.
    fn whole(&self) -> Option<RgbaImage> {
        // SAFETY: the options are keyed by ImageIO's own names, each with the type it asks for.
        let image = unsafe { self.source.image_at_index(self.index, Some(options(&[]).as_opaque())) }?;
        let mut picture = DynamicImage::ImageRgba8(draw(&image, self.stored)?);
        picture.apply_orientation(self.orientation);
        Some(picture.into_rgba8())
    }
}

/// ImageIO's options, always with keeping decoded pixels turned off: Waypoint keeps its own.
fn options(more: &[(&CFString, &CFType)]) -> CFRetained<Options> {
    // SAFETY: this is a constant the framework sets before anything of ours runs.
    let mut keys = vec![unsafe { kCGImageSourceShouldCache }];
    let mut values: Vec<&CFType> = vec![CFBoolean::new(false).as_ref()];
    for (key, value) in more {
        keys.push(key);
        values.push(value);
    }
    Options::from_slices(&keys, &values)
}

/// Whether a small copy found in the file can be shown for the picture at `size`: at least as
/// large, and the same shape. Some cameras store one with black bars above and below.
fn stands_for(image: &CGImage, size: (u32, u32)) -> bool {
    let (width, height) = (CGImage::width(Some(image)) as f64, CGImage::height(Some(image)) as f64);
    let (wanted_width, wanted_height) = (f64::from(size.0), f64::from(size.1));
    if width.max(height) < wanted_width.max(wanted_height) {
        return false;
    }
    // Rounding to whole pixels can be a pixel out; a raw file's copy is often trimmed by a few more.
    let near = |got: f64, wanted: f64| (got - wanted).abs() <= (wanted * 0.02).max(1.0);
    near(width, wanted_width) && near(height, wanted_height)
}

/// Draws a picture at exactly `size` as sRGB, with colours no longer multiplied by their alpha.
fn draw(image: &CGImage, size: (u32, u32)) -> Option<RgbaImage> {
    let (width, height) = (size.0 as usize, size.1 as usize);
    let stride = width.checked_mul(4)?;
    let mut pixels = vec![0u8; stride.checked_mul(height)?];
    // SAFETY: this is a constant the framework sets before anything of ours runs.
    let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))?;
    let layout = CGImageAlphaInfo::PremultipliedLast.0 | CGImageByteOrderInfo::Order32Big.0;
    // SAFETY: `pixels` is `height` rows of `stride` bytes. It isn't touched or moved until the
    // context, the only thing that holds the pointer, has been let go below.
    let context = unsafe { CGBitmapContextCreate(pixels.as_mut_ptr().cast(), width, height, 8, stride, Some(&space), layout) }?;
    CGContext::set_interpolation_quality(Some(&context), CGInterpolationQuality::High);
    let whole = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(width as f64, height as f64));
    CGContext::draw_image(Some(&context), whole, Some(image));
    drop(context);
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let alpha = u32::from(pixel[3]);
        if alpha != 0 && alpha != 255 {
            for channel in &mut pixel[..3] {
                *channel = ((u32::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
    RgbaImage::from_raw(size.0, size.1, pixels)
}
