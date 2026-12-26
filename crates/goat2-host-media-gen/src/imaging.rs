//! Pure-Rust image post-processing and pre-processing built on `image 0.25.10`.
//!
//! - `preserve_outside_mask`: deterministic pixel lock for soft-mask image edit backends.
//! - `verify_alpha`: inspects decoded RGBA pixels to verify real transparency (`alpha < 255`).
//! - `image_dimensions`: lightweight header-only `(width, height)` probe.
//! - `compress_reference_image`: Lanczos3 downscale + JPEG quality ladder for oversized refs.

use std::io::Cursor;
use std::sync::LazyLock;

use image::imageops::FilterType;
use image::{DynamicImage, ImageDecoder, ImageError, ImageFormat, ImageReader, Limits, RgbaImage};
use tokio::sync::Semaphore;

use crate::error::MediaGenError;

/// Maximum decoded pixels for mask compositing (4096 x 4096 = 16.7 MP) to cap peak RAM.
pub const MAX_COMPOSITE_PIXELS: u64 = 4096 * 4096;

/// Maximum width or height accepted when decoding any raster image in memory.
pub const MAX_DECODE_DIMENSION: u32 = 16_384;

/// Maximum total pixel count accepted when decoding any raster image (32 MiP, bounding RGBA8
/// expansion to <= 128 MiB even for 1-bpp grayscale/indexed inputs).
pub const MAX_DECODE_PIXELS: u64 = 32 * 1024 * 1024;

/// Maximum decoder buffer allocation allowed when decoding raster images (128 MiB).
pub const MAX_DECODE_ALLOC_BYTES: u64 = 128 * 1024 * 1024;

/// Serialize heavy pixel decoding/compositing so concurrent jobs cannot spike host RAM.
static COMPOSITE_SEMAPHORE: LazyLock<Semaphore> = LazyLock::new(|| Semaphore::new(1));

/// Inspect image `(width, height)` from headers without decoding full pixel buffers.
pub fn image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    reader.into_dimensions().ok()
}

/// Decode raster image bytes with strict width, height, pixel-count, and allocation limits so
/// crafted decompression or pixel bombs cannot exhaust host memory.
pub fn decode_image_bounded(bytes: &[u8]) -> Result<DynamicImage, ImageError> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DECODE_DIMENSION);
    limits.max_image_height = Some(MAX_DECODE_DIMENSION);
    limits.max_alloc = Some(MAX_DECODE_ALLOC_BYTES);
    reader.limits(limits);
    let decoder = reader.into_decoder()?;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > MAX_DECODE_PIXELS {
        return Err(ImageError::Limits(image::error::LimitError::from_kind(
            image::error::LimitErrorKind::DimensionError,
        )));
    }
    if decoder.total_bytes() > MAX_DECODE_ALLOC_BYTES {
        return Err(ImageError::Limits(image::error::LimitError::from_kind(
            image::error::LimitErrorKind::InsufficientMemory,
        )));
    }
    DynamicImage::from_decoder(decoder)
}

/// Verify that decoded image bytes actually contain at least one pixel with `alpha < 255`.
/// Immediately returns `Ok(false)` for JPEG payloads without decoding.
pub fn verify_alpha(bytes: &[u8]) -> Result<bool, MediaGenError> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Ok(false);
    }
    let img = decode_image_bounded(bytes).map_err(|e| {
        MediaGenError::Provider(format!("Failed to decode image for alpha check: {e}"))
    })?;
    let rgba = img.into_rgba8();
    Ok(rgba.pixels().any(|p| p[3] < 255))
}

/// Preserve pixels outside an edit mask (`mask alpha == 255` keeps source byte-for-byte;
/// `mask alpha == 0` takes edited pixel; intermediate alpha blends smoothly).
///
/// Runs under a 1-permit semaphore and enforces [MAX_COMPOSITE_PIXELS].
pub async fn preserve_outside_mask(
    source_bytes: Vec<u8>,
    edited_bytes: Vec<u8>,
    mask_bytes: Vec<u8>,
) -> Result<Vec<u8>, MediaGenError> {
    let _permit = COMPOSITE_SEMAPHORE
        .acquire()
        .await
        .map_err(|_| MediaGenError::Storage("Image composite queue closed.".into()))?;
    tokio::task::spawn_blocking(move || {
        preserve_outside_mask_sync(&source_bytes, &edited_bytes, &mask_bytes)
    })
    .await
    .map_err(|e| MediaGenError::Storage(format!("Image composite worker failed: {e}")))?
}

/// Synchronous mask compositor (tested directly in unit tests).
pub fn preserve_outside_mask_sync(
    source_bytes: &[u8],
    edited_bytes: &[u8],
    mask_bytes: &[u8],
) -> Result<Vec<u8>, MediaGenError> {
    let (sw, sh) = image_dimensions(source_bytes).ok_or_else(|| {
        MediaGenError::InvalidRequest("Could not read source image dimensions.".into())
    })?;
    if u64::from(sw) * u64::from(sh) > MAX_COMPOSITE_PIXELS {
        return Err(MediaGenError::InvalidRequest(
            "Source image exceeds maximum 16.7 MP limit for masked editing.".into(),
        ));
    }
    let source = decode_image_bounded(source_bytes)
        .map_err(|e| MediaGenError::InvalidRequest(format!("Invalid source image: {e}")))?
        .into_rgba8();
    let edited_dyn = decode_image_bounded(edited_bytes)
        .map_err(|e| MediaGenError::Provider(format!("Invalid edited image response: {e}")))?;
    let edited = if edited_dyn.width() == sw && edited_dyn.height() == sh {
        edited_dyn.into_rgba8()
    } else {
        edited_dyn
            .resize_exact(sw, sh, FilterType::Lanczos3)
            .into_rgba8()
    };
    let mask_dyn = decode_image_bounded(mask_bytes)
        .map_err(|e| MediaGenError::InvalidRequest(format!("Invalid mask image: {e}")))?;
    let mask = if mask_dyn.width() == sw && mask_dyn.height() == sh {
        mask_dyn.into_rgba8()
    } else {
        mask_dyn
            .resize_exact(sw, sh, FilterType::Lanczos3)
            .into_rgba8()
    };

    let mut out = RgbaImage::new(sw, sh);
    for (x, y, px) in out.enumerate_pixels_mut() {
        let s = source.get_pixel(x, y);
        let e = edited.get_pixel(x, y);
        let keep = mask.get_pixel(x, y)[3];
        if keep == 255 {
            *px = *s;
        } else if keep == 0 {
            *px = *e;
        } else {
            let k = f32::from(keep) / 255.0;
            let inv = 1.0 - k;
            *px = image::Rgba([
                (f32::from(s[0]) * k + f32::from(e[0]) * inv).round() as u8,
                (f32::from(s[1]) * k + f32::from(e[1]) * inv).round() as u8,
                (f32::from(s[2]) * k + f32::from(e[2]) * inv).round() as u8,
                (f32::from(s[3]) * k + f32::from(e[3]) * inv).round() as u8,
            ]);
        }
    }

    let mut png = Vec::new();
    DynamicImage::ImageRgba8(out)
        .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
        .map_err(|e| MediaGenError::Storage(format!("Failed to encode composited PNG: {e}")))?;
    Ok(png)
}

/// Downscale and re-encode an oversized reference image to fit within `max_bytes` and `max_edge`.
pub fn compress_reference_image(
    bytes: &[u8],
    mime_type: &'static str,
    max_bytes: usize,
    max_edge: u32,
) -> Result<(Vec<u8>, &'static str), MediaGenError> {
    if bytes.len() <= max_bytes
        && let Some((w, h)) = image_dimensions(bytes)
        && w <= max_edge
        && h <= max_edge
    {
        return Ok((bytes.to_vec(), mime_type));
    }
    let decoded = decode_image_bounded(bytes)
        .map_err(|e| MediaGenError::InvalidRequest(format!("Invalid reference image: {e}")))?;
    let mut edge = max_edge.min(decoded.width().max(decoded.height()));
    for attempt_edge in [edge, (edge * 3 / 4).max(512), 512] {
        edge = attempt_edge;
        let resized = if decoded.width() > edge || decoded.height() > edge {
            decoded.resize(edge, edge, FilterType::Lanczos3)
        } else {
            decoded.clone()
        };
        let rgb = resized.to_rgb8();
        for quality in [85u8, 75, 65, 55] {
            let mut out = Vec::new();
            let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality);
            enc.encode_image(&rgb).map_err(|e| {
                MediaGenError::Storage(format!("Failed to compress reference image: {e}"))
            })?;
            if out.len() <= max_bytes {
                return Ok((out, "image/jpeg"));
            }
        }
    }
    Err(MediaGenError::InvalidRequest(format!(
        "Reference image could not be compressed under {} KiB.",
        max_bytes / 1024
    )))
}
