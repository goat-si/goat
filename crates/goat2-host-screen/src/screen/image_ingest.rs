//! Sizing and encoding a screenshot before it reaches the model.
//!
//! A capture arrives redacted at the size its backend took it. Here it is cut, made smaller and
//! encoded: the long edge is at most [DEFAULT_LONG_EDGE] pixels ([HIGH_DETAIL_LONG_EDGE] when the
//! caller asks for high detail), and a large opaque PNG becomes a JPEG. An image is never enlarged.
//! The caller keeps the returned sizes to turn a pixel of the delivered image back into a point.

use image::{
    DynamicImage, ExtendedColorType, ImageFormat, ImageReader, Limits, imageops::FilterType,
};
use sha2::{Digest, Sha256};
use std::io::Cursor;

/// Longest side of a delivered screenshot unless high detail is asked for.
pub const DEFAULT_LONG_EDGE: u32 = 1280;
/// Longest side with `detail: "high"`.
pub const HIGH_DETAIL_LONG_EDGE: u32 = 2048;
/// An opaque PNG larger than this is sent as a JPEG when that is smaller.
pub const JPEG_ABOVE_BYTES: usize = 100 * 1024;
/// JPEG quality when the request names none.
pub const DEFAULT_JPEG_QUALITY: u8 = 80;
/// Smallest and largest `scale` (delivered pixels per logical pixel) a request may name.
pub const SCALE_RANGE: std::ops::RangeInclusive<f64> = 0.1..=2.0;

const MAX_SIDE: u32 = 16_384;
const MAX_PIXELS: u64 = 64 * 1024 * 1024;
const MAX_ALLOC: u64 = MAX_PIXELS * 4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ImageDetail {
    #[default]
    Auto,
    High,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageCodec {
    Png,
    Jpeg,
}

/// A rectangle in the capture's own pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixelRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct IngestOptions {
    pub detail: ImageDetail,
    /// Delivered pixels per logical pixel.
    pub scale: Option<f64>,
    /// Capture pixels per logical pixel (2.0 on a 2x display). `scale` is relative to it.
    pub pixels_per_point: f64,
    pub crop: Option<PixelRect>,
    pub codec: Option<ImageCodec>,
    pub quality: Option<u8>,
    /// A lower limit on the long edge than `detail` gives.
    pub max_edge: Option<u32>,
    /// Encode the pixels again even when the bytes fit. For a picture from somebody else: whatever follows it in its file
    /// would come along, and a JPEG that breaks off is read as far as it goes.
    pub always_encode: bool,
}

impl Default for IngestOptions {
    fn default() -> Self {
        Self {
            detail: ImageDetail::Auto,
            scale: None,
            pixels_per_point: 1.0,
            crop: None,
            codec: None,
            quality: None,
            max_edge: None,
            always_encode: false,
        }
    }
}

impl IngestOptions {
    /// Whether the caller asked for a picture that needs the pixels read (a cut or a size).
    fn needs_pixels(&self) -> bool {
        self.crop.is_some() || self.scale.is_some()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ingested {
    pub bytes: Vec<u8>,
    pub mime_type: &'static str,
    /// Size of the delivered image.
    pub width: u32,
    pub height: u32,
    /// Size of the part of the capture it shows, before it was made smaller.
    pub source_width: u32,
    pub source_height: u32,
    /// Same delivered pixels, same hash.
    pub hash: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum IngestError {
    #[error("the image could not be read")]
    Unreadable,
    #[error("the crop lies outside the image")]
    CropOutside,
    #[error("the image could not be encoded")]
    Encode,
}

/// The delivered size of a `width` by `height` picture.
pub fn delivered_size(width: u32, height: u32, options: &IngestOptions) -> (u32, u32) {
    let limit = match options.detail {
        ImageDetail::Auto => DEFAULT_LONG_EDGE,
        ImageDetail::High => HIGH_DETAIL_LONG_EDGE,
    };
    let limit = f64::from(options.max_edge.unwrap_or(limit).min(limit).max(1));
    let per_point = if options.pixels_per_point.is_finite() && options.pixels_per_point > 0.0 {
        options.pixels_per_point
    } else {
        1.0
    };
    let wanted = options.scale.map_or(1.0, |scale| scale / per_point);
    let longest = f64::from(width.max(height).max(1));
    let factor = wanted.min(limit / longest).min(1.0);
    let side = |pixels: u32| ((f64::from(pixels) * factor).round() as u32).clamp(1, pixels.max(1));
    (side(width), side(height))
}

fn sniff(bytes: &[u8]) -> Option<(ImageFormat, &'static str)> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some((ImageFormat::Png, "image/png"))
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        Some((ImageFormat::Jpeg, "image/jpeg"))
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some((ImageFormat::WebP, "image/webp"))
    } else {
        None
    }
}

fn bounded_reader(bytes: &[u8], format: ImageFormat) -> ImageReader<Cursor<&[u8]>> {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_ALLOC);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits);
    reader
}

fn within_limits(width: u32, height: u32) -> bool {
    (1..=MAX_SIDE).contains(&width)
        && (1..=MAX_SIDE).contains(&height)
        && u64::from(width) * u64::from(height) <= MAX_PIXELS
}

fn vp8l_single_huffman_group(bitstream: &[u8]) -> Option<bool> {
    let mut bit_pos = 0usize;
    let read = |pos: &mut usize, n: usize| -> Option<u8> {
        let mut val = 0u8;
        for i in 0..n {
            let byte = *bitstream.get(*pos / 8)?;
            val |= ((byte >> (*pos % 8)) & 1) << i;
            *pos += 1;
        }
        Some(val)
    };
    let mut seen = [false; 4];
    while read(&mut bit_pos, 1)? == 1 {
        let kind = usize::from(read(&mut bit_pos, 2)?);
        if seen[kind] {
            return Some(false);
        }
        seen[kind] = true;
        match kind {
            2 => {}
            0 | 1 | 3 => {
                // Skip constant-symbol transform sub-images (zero pixel bits), including image-webp's default predictor.
                read(&mut bit_pos, if kind == 3 { 8 } else { 3 })?;
                if read(&mut bit_pos, 1)? == 1 {
                    read(&mut bit_pos, 4)?;
                }
                for _ in 0..5 {
                    if read(&mut bit_pos, 1)? != 1 || read(&mut bit_pos, 1)? != 0 {
                        return Some(false);
                    }
                    let wide = read(&mut bit_pos, 1)?;
                    read(&mut bit_pos, if wide == 1 { 8 } else { 1 })?;
                }
            }
            _ => return Some(false),
        }
    }
    if read(&mut bit_pos, 1)? == 1 {
        read(&mut bit_pos, 4)?;
    }
    Some(read(&mut bit_pos, 1)? == 0)
}

fn lossless_extra_alloc(w: u32, h: u32, bitstream: &[u8]) -> u64 {
    let sub_blocks = u64::from(w.div_ceil(4)) * u64::from(h.div_ceil(4));
    let transform_and_row = sub_blocks
        .saturating_mul(14)
        .saturating_add(u64::from(w).saturating_mul(8))
        .saturating_add(16_384);
    let huffman = if vp8l_single_huffman_group(bitstream) == Some(true) {
        32 * 1024
    } else {
        (bitstream.len() as u64)
            .saturating_mul(1024)
            .min(65_536 * 28 * 1024)
    };
    transform_and_row.saturating_add(huffman)
}

fn validate_webp(bytes: &[u8]) -> Option<usize> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return None;
    }
    let riff_size = usize::try_from(u32::from_le_bytes(bytes[4..8].try_into().ok()?)).ok()?;
    let riff_end = (riff_size >= 4).then(|| 8usize.checked_add(riff_size))??;
    if riff_end > bytes.len() {
        return None;
    }
    let container = &bytes[12..riff_end];
    let (mut offset, mut vp8x, mut alph, mut saw_image) = (0usize, None, None, false);
    while offset < container.len() {
        let header = container.get(offset..offset + 8)?;
        let fourcc = &header[0..4];
        let chunk_size = usize::try_from(u32::from_le_bytes(header[4..8].try_into().ok()?)).ok()?;
        let payload_start = offset + 8;
        let payload_end = payload_start.checked_add(chunk_size)?;
        let padded_end = payload_end.checked_add(chunk_size & 1)?;
        if padded_end > container.len() {
            return None;
        }
        let payload = &container[payload_start..payload_end];
        match fourcc {
            b"VP8X" => {
                if offset != 0 || payload.len() != 10 || payload[0] & 0x02 != 0 {
                    return None;
                }
                let w = 1 + u32::from_le_bytes([payload[4], payload[5], payload[6], 0]);
                let h = 1 + u32::from_le_bytes([payload[7], payload[8], payload[9], 0]);
                if !within_limits(w, h) {
                    return None;
                }
                vp8x = Some((w, h, payload[0] & 0x10 != 0));
            }
            b"ANIM" | b"ANMF" => return None,
            b"ALPH" => {
                if vp8x.is_none() || saw_image || alph.is_some() || payload.is_empty() {
                    return None;
                }
                let compression = payload[0] & 0x03;
                if compression > 1 {
                    return None;
                }
                alph = Some((compression, &payload[1..]));
            }
            b"VP8 " => {
                if saw_image
                    || payload.len() < 10
                    || payload[0] & 0x01 != 0
                    || payload[3..6] != [0x9D, 0x01, 0x2A]
                {
                    return None;
                }
                let w = u32::from(u16::from_le_bytes([payload[6], payload[7]]) & 0x3FFF);
                let h = u32::from(u16::from_le_bytes([payload[8], payload[9]]) & 0x3FFF);
                if !within_limits(w, h) || vp8x.is_some_and(|(cw, ch, _)| (cw, ch) != (w, h)) {
                    return None;
                }
                // Account for image-webp Y/U/V planes, row scratch, 2x partition copies, output, and ALPH buffers.
                let pixels = u64::from(w) * u64::from(h);
                let mb_pixels = u64::from(w.div_ceil(16) * 16) * u64::from(h.div_ceil(16) * 16);
                let yuv_and_row = (mb_pixels * 3 / 2)
                    .saturating_add(u64::from(w.div_ceil(16)) * 64)
                    .saturating_add(u64::from(w) * 4);
                let partitions = (payload.len() as u64).saturating_mul(2);
                let out_and_alph = match (vp8x.is_some_and(|(_, _, a)| a), alph) {
                    (true, Some((1, alph_stream))) => pixels
                        .saturating_mul(9)
                        .saturating_add(lossless_extra_alloc(w, h, alph_stream)),
                    (true, Some((0, _))) => pixels.saturating_mul(5),
                    (true, _) => return None,
                    (false, _) => pixels.saturating_mul(3),
                };
                let peak = yuv_and_row
                    .saturating_add(partitions)
                    .saturating_add(out_and_alph);
                if peak > MAX_ALLOC {
                    return None;
                }
                saw_image = true;
            }
            b"VP8L" => {
                if saw_image || payload.len() < 5 || payload[0] != 0x2F {
                    return None;
                }
                let bits = u32::from_le_bytes(payload[1..5].try_into().ok()?);
                if bits >> 29 != 0 {
                    return None;
                }
                let (w, h) = ((bits & 0x3FFF) + 1, ((bits >> 14) & 0x3FFF) + 1);
                if !within_limits(w, h) || vp8x.is_some_and(|(cw, ch, _)| (cw, ch) != (w, h)) {
                    return None;
                }
                // Extended VP8L uses VP8X's alpha flag; include transform/entropy and variable Huffman budgets.
                let has_alpha = vp8x.map_or((bits >> 28) & 1 != 0, |(_, _, alpha)| alpha);
                let out_bpp = if has_alpha { 4 } else { 7 };
                let peak = (u64::from(w) * u64::from(h))
                    .saturating_mul(out_bpp)
                    .saturating_add(lossless_extra_alloc(w, h, &payload[5..]));
                if peak > MAX_ALLOC {
                    return None;
                }
                saw_image = true;
            }
            _ => {
                vp8x?;
            }
        }
        offset = padded_end;
    }
    saw_image.then_some(riff_end)
}

fn decode(bytes: &[u8], format: ImageFormat) -> Option<(DynamicImage, bool)> {
    let (source, exact_container) = if format == ImageFormat::WebP {
        let riff_end = validate_webp(bytes)?;
        (&bytes[..riff_end], riff_end == bytes.len())
    } else {
        (bytes, true)
    };
    let (width, height) = bounded_reader(source, format).into_dimensions().ok()?;
    if !within_limits(width, height) {
        return None;
    }
    let decoded = bounded_reader(source, format).decode().ok()?;
    within_limits(decoded.width(), decoded.height()).then_some((decoded, exact_container))
}

fn short_hash(digest: Sha256) -> String {
    digest
        .finalize()
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn pixel_hash(image: &DynamicImage) -> String {
    let rgba = image.to_rgba8();
    let mut digest = Sha256::new();
    digest.update(rgba.width().to_be_bytes());
    digest.update(rgba.height().to_be_bytes());
    digest.update(rgba.as_raw());
    short_hash(digest)
}

/// Fingerprint of a picture's encoded bytes, for telling that a capture shows the same pixels as the
/// one before it. It reads eight bytes per step and mixes in the length. Equal bytes always give
/// equal fingerprints, and an encoder gives equal bytes for equal pixels, so a changed pixel is
/// never missed by reading the encoded picture instead of decoding it first.
///
/// Callers pass only pictures that were admitted and redacted. The value stays in memory: never
/// log it, store it or send it.
pub fn picture_fingerprint(bytes: &[u8]) -> u64 {
    const MIX: u64 = 0x517c_c1b7_2722_0a95;
    let step = |hash: u64, word: u64| (hash.rotate_left(5) ^ word).wrapping_mul(MIX);
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut words = bytes.chunks_exact(8);
    for word in &mut words {
        let mut le = [0u8; 8];
        le.copy_from_slice(word);
        hash = step(hash, u64::from_le_bytes(le));
    }
    let mut tail = [0u8; 8];
    tail[..words.remainder().len()].copy_from_slice(words.remainder());
    hash = step(hash, u64::from_le_bytes(tail));
    step(hash, bytes.len() as u64)
}

/// The image without its alpha channel when no pixel uses it, or None when one does.
fn opaque(image: &DynamicImage) -> Option<image::RgbImage> {
    if image.color().has_alpha() && image.to_rgba8().pixels().any(|pixel| pixel.0[3] != u8::MAX) {
        return None;
    }
    Some(image.to_rgb8())
}

#[cfg(test)]
thread_local! {
    static PNG_ENCODE_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn png(image: &DynamicImage) -> Result<Vec<u8>, IngestError> {
    #[cfg(test)]
    PNG_ENCODE_CALLS.with(|calls| calls.set(calls.get() + 1));
    let mut out = Vec::new();
    image
        .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
        .map_err(|_| IngestError::Encode)?;
    Ok(out)
}

/// A JPEG of the given quality (see [DEFAULT_JPEG_QUALITY]).
pub fn jpeg(image: &image::RgbImage, quality: u8) -> Result<Vec<u8>, IngestError> {
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality.clamp(1, 100))
        .encode(
            image.as_raw(),
            image.width(),
            image.height(),
            ExtendedColorType::Rgb8,
        )
        .map_err(|_| IngestError::Encode)?;
    Ok(out)
}

fn jpeg_dynamic(image: &DynamicImage, quality: u8) -> Result<Vec<u8>, IngestError> {
    match image {
        DynamicImage::ImageRgb8(rgb) => jpeg(rgb, quality),
        other => jpeg(&other.to_rgb8(), quality),
    }
}

/// Encodes finished pixels: PNG, or JPEG when asked for or when a large opaque PNG shrinks by it.
pub fn encode(
    image: &DynamicImage,
    codec: Option<ImageCodec>,
    quality: Option<u8>,
) -> Result<(Vec<u8>, &'static str), IngestError> {
    let quality = quality.unwrap_or(DEFAULT_JPEG_QUALITY);
    match codec {
        Some(ImageCodec::Jpeg) => Ok((jpeg_dynamic(image, quality)?, "image/jpeg")),
        Some(ImageCodec::Png) => Ok((png(image)?, "image/png")),
        None => {
            let Some(rgb) = opaque(image) else {
                return Ok((png(image)?, "image/png"));
            };
            let flat = DynamicImage::ImageRgb8(rgb);
            let as_png = png(&flat)?;
            if as_png.len() > JPEG_ABOVE_BYTES {
                let as_jpeg = jpeg_dynamic(&flat, quality)?;
                if as_jpeg.len() < as_png.len() {
                    return Ok((as_jpeg, "image/jpeg"));
                }
            }
            Ok((as_png, "image/png"))
        }
    }
}

/// Cuts, shrinks and encodes one capture. Bytes that already fit are returned unchanged, unless the options say otherwise.
pub fn ingest(bytes: &[u8], options: &IngestOptions) -> Result<Ingested, IngestError> {
    let (format, mime_type) = sniff(bytes).ok_or(IngestError::Unreadable)?;
    let Some((decoded, exact_container)) = decode(bytes, format) else {
        return Err(IngestError::Unreadable);
    };
    let cut = match options.crop {
        None => decoded,
        Some(rect) => {
            let inside = rect.width > 0
                && rect.height > 0
                && rect
                    .x
                    .checked_add(rect.width)
                    .is_some_and(|end| end <= decoded.width())
                && rect
                    .y
                    .checked_add(rect.height)
                    .is_some_and(|end| end <= decoded.height());
            if !inside {
                return Err(IngestError::CropOutside);
            }
            decoded.crop_imm(rect.x, rect.y, rect.width, rect.height)
        }
    };
    let (source_width, source_height) = (cut.width(), cut.height());
    let (width, height) = delivered_size(source_width, source_height, options);
    let resized = (width, height) != (source_width, source_height);
    let shown = if resized {
        cut.resize_exact(width, height, FilterType::Triangle)
    } else {
        cut
    };
    let hash = pixel_hash(&shown);
    let codec_kept = match options.codec {
        None => {
            matches!(format, ImageFormat::Jpeg | ImageFormat::WebP)
                || bytes.len() <= JPEG_ABOVE_BYTES
        }
        Some(ImageCodec::Png) => format == ImageFormat::Png,
        Some(ImageCodec::Jpeg) => format == ImageFormat::Jpeg,
    };
    let is_kept = !resized
        && options.crop.is_none()
        && codec_kept
        && exact_container
        && !options.always_encode;
    let (bytes, mime_type) = if is_kept {
        (bytes.to_vec(), mime_type)
    } else {
        let codec = match options.codec {
            Some(codec) => Some(codec),
            None if format == ImageFormat::Jpeg && !shown.color().has_alpha() => {
                Some(ImageCodec::Jpeg)
            }
            None => None,
        };
        encode(&shown, codec, options.quality)?
    };
    Ok(Ingested {
        bytes,
        mime_type,
        width,
        height,
        source_width,
        source_height,
        hash,
    })
}

/// [ingest], or the untouched capture when its pixels cannot be read and nothing was asked of them.
/// `size` is the size its backend reported. The mapping of such an image is one to one.
pub fn ingest_or_keep(
    bytes: Vec<u8>,
    mime_type: &'static str,
    size: (u32, u32),
    options: &IngestOptions,
) -> Result<Ingested, IngestError> {
    match ingest(&bytes, options) {
        Err(IngestError::Unreadable) if !options.needs_pixels() && size.0 > 0 && size.1 > 0 => {
            let mut digest = Sha256::new();
            digest.update(&bytes);
            Ok(Ingested {
                hash: short_hash(digest),
                bytes,
                mime_type,
                width: size.0,
                height: size.1,
                source_width: size.0,
                source_height: size.1,
            })
        }
        other => other,
    }
}

#[cfg(test)]
#[path = "image_ingest_tests.rs"]
mod tests;
