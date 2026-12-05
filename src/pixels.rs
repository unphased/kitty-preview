//! Bounded JPEG and PNG processing without terminal I/O.

use std::error::Error;
use std::io::{BufRead, Cursor, Seek};
use std::time::{Duration, Instant};

use fast_image_resize as fir;
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::metadata::Orientation;
use image::{
    DynamicImage, ExtendedColorType, ImageDecoder, ImageEncoder, ImageFormat, ImageReader, Limits,
    RgbImage, RgbaImage,
};

use super::{MAX_ENCODED_BYTES, MAX_PIXELS};

/// A supported encoded image format.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Format {
    /// JPEG image.
    Jpeg,
    /// PNG image.
    Png,
}

/// Identify JPEG or PNG by magic bytes, without validating the image.
pub fn sniff(bytes: &[u8]) -> Option<Format> {
    match image::guess_format(bytes).ok()? {
        ImageFormat::Jpeg => Some(Format::Jpeg),
        ImageFormat::Png => Some(Format::Png),
        _ => None,
    }
}

/// Decode and apply EXIF orientation, limited to 128 MiB encoded and 64 million pixels.
pub fn decode(bytes: &[u8]) -> Result<DynamicImage, Box<dyn Error>> {
    let (img, _, _) = decode_oriented(byte_decoder(bytes)?, None)?;
    Ok(img)
}

/// Read oriented dimensions without decoding pixels, with the same limits as [`decode`].
pub fn dimensions(bytes: &[u8]) -> Result<(u32, u32), Box<dyn Error>> {
    oriented_dimensions(byte_decoder(bytes)?, None)
}

/// Copy the rectangle intersected with the image bounds; return an error if empty.
pub fn crop(
    img: &DynamicImage,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
) -> Result<DynamicImage, Box<dyn Error>> {
    let w = w.min(img.width().saturating_sub(x));
    let h = h.min(img.height().saturating_sub(y));
    if w == 0 || h == 0 {
        return Err("crop rectangle is empty".into());
    }
    Ok(img.crop_imm(x, y, w, h))
}

/// Fit within `max_side` without upscaling, using Lanczos3 and 8-bit color when resampling.
pub fn resize_fit(img: DynamicImage, max_side: u32) -> Result<DynamicImage, Box<dyn Error>> {
    if max_side == 0 || img.width() == 0 || img.height() == 0 {
        return Err("image dimensions and max_side must be greater than zero".into());
    }
    let (width, height) = fit_dimensions(
        img.width(),
        img.height(),
        max_side as usize,
        max_side as usize,
    );
    if (width, height) == (img.width(), img.height()) {
        return Ok(img);
    }
    resize_to(img, width, height, fir::FilterType::Lanczos3)
}

/// Encode lossless PNG with Fast compression and Paeth prediction.
pub fn encode_png(img: &DynamicImage) -> Result<Vec<u8>, Box<dyn Error>> {
    let color = img.color();
    let (width, height) = (img.width(), img.height());
    // ImageBuffer may carry spare elements beyond the last pixel.
    let len = width as usize * height as usize * usize::from(color.bytes_per_pixel());
    Ok(encode_png_bytes(
        &img.as_bytes()[..len],
        width,
        height,
        color.into(),
    )?)
}

/// Encode JPEG at the given quality (1–100), discarding alpha.
pub fn encode_jpeg(img: &DynamicImage, quality: u8) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut payload = Vec::new();
    JpegEncoder::new_with_quality(&mut payload, quality).encode_image(img)?;
    Ok(payload)
}

fn byte_decoder(bytes: &[u8]) -> Result<impl ImageDecoder + '_, Box<dyn Error>> {
    if bytes.len() as u64 > MAX_ENCODED_BYTES {
        return Err("encoded image exceeds input size limit".into());
    }
    let format = match sniff(bytes) {
        Some(Format::Jpeg) => ImageFormat::Jpeg,
        Some(Format::Png) => ImageFormat::Png,
        None => return Err("input is not a supported JPEG or PNG image".into()),
    };
    Ok(limited_decoder(ImageReader::with_format(
        Cursor::new(bytes),
        format,
    ))?)
}

pub(super) fn limited_decoder<'a, R: BufRead + Seek + 'a>(
    mut reader: ImageReader<R>,
) -> image::ImageResult<impl ImageDecoder + 'a> {
    let mut limits = Limits::default();
    limits.max_image_width = Some(u16::MAX.into());
    limits.max_image_height = Some(u16::MAX.into());
    limits.max_alloc = Some(512 * 1024 * 1024);
    reader.limits(limits);
    reader.into_decoder()
}

fn checked_dimensions(decoder: &impl ImageDecoder) -> Result<(u32, u32), Box<dyn Error>> {
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(format!("image exceeds the {MAX_PIXELS}-pixel safety limit").into());
    }
    Ok((width, height))
}

fn orientation(
    decoder: &mut impl ImageDecoder,
    override_value: Option<Orientation>,
) -> image::ImageResult<Orientation> {
    match override_value {
        Some(value) => Ok(value),
        None => decoder.orientation(),
    }
}

pub(super) fn oriented_dimensions(
    mut decoder: impl ImageDecoder,
    orientation_override: Option<Orientation>,
) -> Result<(u32, u32), Box<dyn Error>> {
    let (width, height) = checked_dimensions(&decoder)?;
    Ok(
        if orientation(&mut decoder, orientation_override)?.to_exif() >= 5 {
            (height, width)
        } else {
            (width, height)
        },
    )
}

pub(super) fn decode_oriented(
    mut decoder: impl ImageDecoder,
    orientation_override: Option<Orientation>,
) -> Result<(DynamicImage, Duration, Duration), Box<dyn Error>> {
    checked_dimensions(&decoder)?;
    let started = Instant::now();
    let orientation = orientation(&mut decoder, orientation_override)?;
    let mut decoded = DynamicImage::from_decoder(decoder)?;
    let decode = started.elapsed();
    let started = Instant::now();
    decoded.apply_orientation(orientation);
    Ok((decoded, decode, started.elapsed()))
}

pub(super) fn fit_dimensions(
    source_width: u32,
    source_height: u32,
    max_width: usize,
    max_height: usize,
) -> (u32, u32) {
    let scale = (max_width as f64 / f64::from(source_width))
        .min(max_height as f64 / f64::from(source_height))
        .min(1.0);
    let width = (f64::from(source_width) * scale).round().max(1.0) as u32;
    let height = (f64::from(source_height) * scale).round().max(1.0) as u32;
    (width, height)
}

pub(super) fn resize_to(
    img: DynamicImage,
    width: u32,
    height: u32,
    filter: fir::FilterType,
) -> Result<DynamicImage, Box<dyn Error>> {
    let (src_width, src_height) = (img.width(), img.height());
    let has_alpha = img.color().has_alpha();
    let img = if has_alpha {
        DynamicImage::from(img.into_rgba8())
    } else {
        DynamicImage::from(img.into_rgb8())
    };
    if (src_width, src_height) == (width, height) {
        return Ok(img);
    }
    let pixel_type = if has_alpha {
        fir::PixelType::U8x4
    } else {
        fir::PixelType::U8x3
    };
    let src = fir::images::Image::from_vec_u8(src_width, src_height, img.into_bytes(), pixel_type)?;
    let mut dst = fir::images::Image::new(width, height, pixel_type);
    let options = fir::ResizeOptions::new().resize_alg(fir::ResizeAlg::Convolution(filter));
    fir::Resizer::new().resize(&src, &mut dst, Some(&options))?;
    let pixels = dst.into_vec();
    Ok(if has_alpha {
        RgbaImage::from_raw(width, height, pixels).unwrap().into()
    } else {
        RgbImage::from_raw(width, height, pixels).unwrap().into()
    })
}

pub(super) fn encode_png_bytes(
    pixels: &[u8],
    width: u32,
    height: u32,
    color_type: ExtendedColorType,
) -> image::ImageResult<Vec<u8>> {
    let mut payload = Vec::new();
    PngEncoder::new_with_quality(&mut payload, CompressionType::Fast, FilterType::Paeth)
        .write_image(pixels, width, height, color_type)?;
    Ok(payload)
}
