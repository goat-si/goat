//! Decoding a picture whose size nobody has checked yet.
//!
//! A few hundred kilobytes of PNG can name a picture of several gigabytes. The header is read first,
//! and a picture over the limits is refused before any pixel buffer exists.

use image::{DynamicImage, ImageError, ImageFormat, ImageReader, Limits};
use std::io::Cursor;

/// Longest side that is decoded.
pub const MAX_SIDE: u32 = 16_384;
/// Most pixels that are decoded.
pub const MAX_PIXELS: u64 = 64_000_000;
/// Largest buffer a decode may ask for: [MAX_PIXELS] of 8-bit RGBA are 256,000,000 bytes. The JPEG
/// decoder's own working memory is not counted here; only the pixel limits bound it.
const MAX_ALLOC: u64 = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum BoundedImageError {
    #[error("the picture could not be read")]
    Unreadable,
    #[error("the picture is larger than the decode limit")]
    TooLarge,
}

/// Decodes a PNG or JPEG, told apart by its first bytes.
pub fn decode(bytes: &[u8]) -> Result<DynamicImage, BoundedImageError> {
    let format = image::guess_format(bytes).map_err(refusal)?;
    decode_as(bytes, format)
}

/// Decodes a picture of a known format.
pub fn decode_as(bytes: &[u8], format: ImageFormat) -> Result<DynamicImage, BoundedImageError> {
    let (width, height) = reader(bytes, format).into_dimensions().map_err(refusal)?;
    if width == 0 || height == 0 {
        return Err(BoundedImageError::Unreadable);
    }
    if width > MAX_SIDE || height > MAX_SIDE || u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(BoundedImageError::TooLarge);
    }
    reader(bytes, format).decode().map_err(refusal)
}

fn reader(bytes: &[u8], format: ImageFormat) -> ImageReader<Cursor<&[u8]>> {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_ALLOC);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits);
    reader
}

fn refusal(error: ImageError) -> BoundedImageError {
    match error {
        ImageError::Limits(_) => BoundedImageError::TooLarge,
        _ => BoundedImageError::Unreadable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encoded(picture: DynamicImage, format: ImageFormat) -> Vec<u8> {
        let mut out = Vec::new();
        picture
            .write_to(&mut Cursor::new(&mut out), format)
            .unwrap();
        out
    }

    /// A one-pixel PNG whose header (with a valid checksum) names another size and bit depth.
    fn claiming(width: u32, height: u32, depth: u8) -> Vec<u8> {
        let mut png = encoded(DynamicImage::new_rgba8(1, 1), ImageFormat::Png);
        png[16..20].copy_from_slice(&width.to_be_bytes());
        png[20..24].copy_from_slice(&height.to_be_bytes());
        png[24] = depth;
        let mut crc = flate2::Crc::new();
        crc.update(&png[12..29]);
        png[29..33].copy_from_slice(&crc.sum().to_be_bytes());
        png
    }

    #[test]
    fn a_header_over_the_limits_is_refused_without_its_pixels() {
        for (width, height) in [
            (16_385, 1),
            (1, 16_385),
            (8_001, 8_000),
            (16_384, 16_384),
            (u32::MAX >> 1, u32::MAX >> 1),
        ] {
            assert_eq!(
                decode(&claiming(width, height, 8)).unwrap_err(),
                BoundedImageError::TooLarge,
                "{width}x{height}"
            );
        }
        // Inside the limits the same file is only missing its pixels.
        for (width, height) in [(8_000, 8_000), (16_384, 3_906)] {
            assert_eq!(
                decode(&claiming(width, height, 8)).unwrap_err(),
                BoundedImageError::Unreadable,
                "{width}x{height}"
            );
        }
    }

    #[test]
    fn deep_pixels_count_against_memory() {
        // 64 million pixels of 16-bit RGBA need twice the allowance.
        assert_eq!(
            decode(&claiming(8_000, 8_000, 16)).unwrap_err(),
            BoundedImageError::TooLarge
        );
    }

    #[test]
    fn ordinary_pictures_and_the_longest_side_decode() {
        for format in [ImageFormat::Png, ImageFormat::Jpeg] {
            let bytes = encoded(DynamicImage::new_rgb8(16_384, 1), format);
            for picture in [decode(&bytes), decode_as(&bytes, format)] {
                let picture = picture.unwrap();
                assert_eq!((picture.width(), picture.height()), (16_384, 1));
            }
        }
    }

    #[test]
    fn broken_bytes_are_unreadable() {
        let png = encoded(DynamicImage::new_rgba8(64, 64), ImageFormat::Png);
        for bytes in [
            &b""[..],
            b"not a picture",
            &png[..20],
            &png[..png.len() / 2],
        ] {
            assert_eq!(decode(bytes).unwrap_err(), BoundedImageError::Unreadable);
        }
        assert_eq!(
            decode_as(&png, ImageFormat::Jpeg).unwrap_err(),
            BoundedImageError::Unreadable
        );
    }
}
