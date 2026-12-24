//! Windows only: reads pictures with the Windows Imaging Component, the decoder Explorer and Photos
//! use. HEIC, AVIF and raw files need Microsoft's extensions from the Store, which many PCs have.

use std::path::Path;

use image::metadata::Orientation;
use image::RgbaImage;
use windows::core::{w, Interface, Result, GUID, HSTRING};
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatHeif, GUID_WICPixelFormat24bppBGR, GUID_WICPixelFormat24bppRGB, GUID_WICPixelFormat32bppBGR,
    GUID_WICPixelFormat32bppBGRA, GUID_WICPixelFormat32bppCMYK, GUID_WICPixelFormat32bppPBGRA, GUID_WICPixelFormat32bppRGBA, GUID_WICPixelFormat8bppGray, IWICBitmapFrameDecode,
    IWICBitmapSource, IWICColorContext, IWICImagingFactory, WICBitmapCacheOnLoad, WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant,
    WICBitmapPaletteTypeCustom, WICBitmapTransformFlipHorizontal, WICBitmapTransformFlipVertical, WICBitmapTransformOptions,
    WICBitmapTransformRotate180, WICBitmapTransformRotate270, WICBitmapTransformRotate90, WICColorContextProfile, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToUInt16, PROPVARIANT};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};

use crate::decode::{fit_within, orientation_to_apply, upright, Picture, MAX_SIDE};

/// What the EXIF colour space tag calls sRGB and Adobe RGB.
const EXIF_SRGB: u32 = 1;
const EXIF_ADOBE_RGB: u32 = 2;

pub fn system_decode(path: &Path, longest_side: Option<u32>) -> Option<Picture> {
    let opened = Opened::new(path).ok()?;
    let real = opened.real();
    let image = opened.read(fit_within(real, longest_side.unwrap_or(MAX_SIDE))).ok()??;
    Some(Picture { image, real })
}

pub fn system_size(path: &Path) -> Option<(u32, u32)> {
    Some(Opened::new(path).ok()?.real())
}

/// A picture file whose header has been read, but none of its pixels.
struct Opened {
    factory: IWICImagingFactory,
    frame: IWICBitmapFrameDecode,
    /// As the decoder gives it, before it's turned the right way up.
    stored: (u32, u32),
    /// What's still to be done to it, which for a HEIF is nothing.
    orientation: Orientation,
}

impl Opened {
    fn new(path: &Path) -> Result<Self> {
        let full = std::path::absolute(path)?;
        // Fails harmlessly on a thread where it's already been started.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let factory: IWICImagingFactory = unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }?;
        let name = HSTRING::from(full.as_os_str());
        let decoder = unsafe { factory.CreateDecoderFromFilename(&name, None, GENERIC_READ, WICDecodeMetadataCacheOnDemand) }?;
        let frame = unsafe { decoder.GetFrame(0) }?;
        let (mut width, mut height) = (0, 0);
        unsafe { frame.GetSize(&mut width, &mut height) }?;
        // AVIF comes through the same container; Windows has no other name for it.
        let heif = unsafe { decoder.GetContainerFormat() }.is_ok_and(|container| container == GUID_ContainerFormatHeif);
        let orientation = orientation_of(&frame).and_then(|exif| Orientation::from_exif(u8::try_from(orientation_to_apply(heif, exif)).ok()?)).unwrap_or(Orientation::NoTransforms);
        // No picture has a side of nothing; one that says so is taken as one pixel and then fails.
        Ok(Self { factory, frame, stored: (width.max(1), height.max(1)), orientation })
    }

    fn sideways(&self) -> bool {
        self.orientation.to_exif() >= 5
    }

    fn real(&self) -> (u32, u32) {
        upright(self.stored, self.sideways())
    }

    /// The picture at `size`, the right way up, as sRGB.
    fn read(&self, size: (u32, u32)) -> Result<Option<RgbaImage>> {
        let mut source: IWICBitmapSource = self.frame.cast()?;
        // Shrinking comes first, so everything after it works on few pixels; a JPEG is even decoded
        // at a smaller size. It's turned upright last, so this is the size as stored.
        let stored = upright(size, self.sideways());
        if stored != self.stored {
            // Colours with alpha have to be multiplied by it to be averaged, and ones looked up in
            // a palette can't be averaged at all.
            if !can_be_averaged(&unsafe { source.GetPixelFormat() }?) {
                source = self.convert(&source, &GUID_WICPixelFormat32bppPBGRA)?;
            }
            let scaler = unsafe { self.factory.CreateBitmapScaler() }?;
            unsafe { scaler.Initialize(&source, stored.0, stored.1, WICBitmapInterpolationModeFant) }?;
            source = scaler.cast()?;
        }
        // A picture whose colours can't be put right is still worth showing.
        if let Ok(Some(managed)) = self.to_srgb(&source) {
            source = managed;
        }
        source = self.convert(&source, &GUID_WICPixelFormat32bppRGBA)?;
        source = self.turn(source)?;

        let (mut width, mut height) = (0, 0);
        unsafe { source.GetSize(&mut width, &mut height) }?;
        if (width, height) != size {
            return Ok(None);
        }
        // At most MAX_SIDE each way, so neither figure can be too large.
        let stride = width * 4;
        let mut pixels = vec![0u8; stride as usize * height as usize];
        // SAFETY: no rectangle means the whole picture, which is `height` rows of `stride` bytes.
        unsafe { source.CopyPixels(std::ptr::null(), stride, &mut pixels) }?;
        Ok(RgbaImage::from_raw(width, height, pixels))
    }

    fn convert(&self, source: &IWICBitmapSource, format: &GUID) -> Result<IWICBitmapSource> {
        let converter = unsafe { self.factory.CreateFormatConverter() }?;
        unsafe { converter.Initialize(source, format, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom) }?;
        converter.cast()
    }

    /// The same picture with its colours changed from the file's own colour space to sRGB, or
    /// `None` if the file doesn't name another.
    fn to_srgb(&self, source: &IWICBitmapSource) -> Result<Option<IWICBitmapSource>> {
        let Some(from) = self.color_space()? else { return Ok(None) };
        let to = unsafe { self.factory.CreateColorContext() }?;
        unsafe { to.InitializeFromExifColorSpace(EXIF_SRGB) }?;
        // The change is made on plain colours, not ones multiplied by their alpha.
        let format = unsafe { source.GetPixelFormat() }?;
        let plain = if format == GUID_WICPixelFormat32bppPBGRA { self.convert(source, &GUID_WICPixelFormat32bppBGRA)? } else { source.clone() };
        let transform = unsafe { self.factory.CreateColorTransformer() }?;
        unsafe { transform.Initialize(&plain, &from, &to, &GUID_WICPixelFormat32bppBGRA) }?;
        Ok(Some(transform.cast()?))
    }

    fn color_space(&self) -> Result<Option<IWICColorContext>> {
        let mut count = 0;
        unsafe { self.frame.GetColorContexts(&mut [], &mut count) }?;
        // The contexts have to exist before they're filled in. No file has more than a couple.
        let mut contexts = Vec::new();
        for _ in 0..count.min(8) {
            contexts.push(Some(unsafe { self.factory.CreateColorContext() }?));
        }
        if contexts.is_empty() {
            return Ok(None);
        }
        unsafe { self.frame.GetColorContexts(&mut contexts, &mut count) }?;
        let contexts: Vec<IWICColorContext> = contexts.into_iter().flatten().collect();
        // A full profile says more than the EXIF tag, which only knows two spaces.
        let profile = contexts.iter().find(|context| unsafe { context.GetType() }.is_ok_and(|kind| kind == WICColorContextProfile));
        let adobe = || contexts.iter().find(|context| unsafe { context.GetExifColorSpace() }.is_ok_and(|space| space == EXIF_ADOBE_RGB));
        Ok(profile.or_else(adobe).cloned())
    }

    /// Turns the picture the right way up.
    fn turn(&self, source: IWICBitmapSource) -> Result<IWICBitmapSource> {
        let steps: &[WICBitmapTransformOptions] = match self.orientation {
            Orientation::NoTransforms => return Ok(source),
            Orientation::Rotate90 => &[WICBitmapTransformRotate90],
            Orientation::Rotate180 => &[WICBitmapTransformRotate180],
            Orientation::Rotate270 => &[WICBitmapTransformRotate270],
            Orientation::FlipHorizontal => &[WICBitmapTransformFlipHorizontal],
            Orientation::FlipVertical => &[WICBitmapTransformFlipVertical],
            // One step each, so it doesn't matter which Windows would do first.
            Orientation::Rotate90FlipH => &[WICBitmapTransformRotate90, WICBitmapTransformFlipHorizontal],
            Orientation::Rotate270FlipH => &[WICBitmapTransformRotate270, WICBitmapTransformFlipHorizontal],
        };
        // Turning reads down the columns, which would decode the file again for every one of them.
        let mut turned: IWICBitmapSource = unsafe { self.factory.CreateBitmapFromSource(&source, WICBitmapCacheOnLoad) }?.cast()?;
        for step in steps {
            let rotator = unsafe { self.factory.CreateBitmapFlipRotator() }?;
            unsafe { rotator.Initialize(&turned, *step) }?;
            turned = rotator.cast()?;
        }
        Ok(turned)
    }
}

/// Whether neighbouring pixels of this format can be averaged as they are.
fn can_be_averaged(format: &GUID) -> bool {
    [GUID_WICPixelFormat24bppBGR, GUID_WICPixelFormat24bppRGB, GUID_WICPixelFormat32bppBGR, GUID_WICPixelFormat32bppCMYK, GUID_WICPixelFormat8bppGray, GUID_WICPixelFormat32bppPBGRA]
        .contains(format)
}

/// Which way up the file says it goes, as EXIF numbers it. This name for it works in every format
/// Windows knows.
fn orientation_of(frame: &IWICBitmapFrameDecode) -> Option<u16> {
    let reader = unsafe { frame.GetMetadataQueryReader() }.ok()?;
    let mut value = PROPVARIANT::default();
    unsafe { reader.GetMetadataByName(w!("System.Photo.Orientation"), &mut value) }.ok()?;
    let read = unsafe { PropVariantToUInt16(&value) }.ok();
    let _ = unsafe { PropVariantClear(&mut value) };
    read
}
