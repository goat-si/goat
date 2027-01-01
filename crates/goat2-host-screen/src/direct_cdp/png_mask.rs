//! Bounded, fail-closed screenshot pixel masking.
use image::{DynamicImage, ImageFormat, ImageReader, Rgba};
use std::io::Cursor;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct MaskRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl MaskRect {
    /// The box with `by` more on every side, cut at the top and left edge of the page.
    pub(crate) fn grown(self, by: f64) -> Self {
        let (x, y) = ((self.x - by).max(0.0), (self.y - by).max(0.0));
        Self {
            x,
            y,
            width: self.x + self.width + by - x,
            height: self.y + self.height + by - y,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum MaskError {
    #[error("invalid image or unsupported dimensions")]
    InvalidImage,
    #[error("invalid mask geometry")]
    InvalidGeometry,
    #[error("image encoding failed")]
    Encode,
}

fn decode(bytes: &[u8], format: ImageFormat) -> Result<image::RgbaImage, MaskError> {
    let reader = ImageReader::with_format(Cursor::new(bytes), format);
    let (width, height) = reader
        .into_dimensions()
        .map_err(|_| MaskError::InvalidImage)?;
    if width == 0
        || height == 0
        || width > 16_384
        || height > 16_384
        || u64::from(width) * u64::from(height) > 64 * 1024 * 1024
    {
        return Err(MaskError::InvalidImage);
    }
    image::load_from_memory_with_format(bytes, format)
        .map(|img| img.to_rgba8())
        .map_err(|_| MaskError::InvalidImage)
}

fn apply(img: &mut image::RgbaImage, rects: &[MaskRect], scale: f64) -> Result<(), MaskError> {
    if !scale.is_finite() || scale <= 0.0 {
        return Err(MaskError::InvalidGeometry);
    }
    for rect in rects {
        if [rect.x, rect.y, rect.width, rect.height]
            .iter()
            .any(|v| !v.is_finite() || *v < 0.0)
        {
            return Err(MaskError::InvalidGeometry);
        }
        let coords = [
            rect.x * scale,
            rect.y * scale,
            (rect.x + rect.width) * scale,
            (rect.y + rect.height) * scale,
        ];
        if coords.iter().any(|v| !v.is_finite()) {
            return Err(MaskError::InvalidGeometry);
        }
        let x0 = coords[0].floor().min(f64::from(img.width())) as u32;
        let y0 = coords[1].floor().min(f64::from(img.height())) as u32;
        let x1 = coords[2].ceil().min(f64::from(img.width())) as u32;
        let y1 = coords[3].ceil().min(f64::from(img.height())) as u32;
        for y in y0..y1 {
            for x in x0..x1 {
                img.put_pixel(x, y, Rgba([128, 128, 128, 255]));
            }
        }
    }
    Ok(())
}

pub(crate) fn mask_png(
    png: &[u8],
    rects: &[MaskRect],
    device_scale: f64,
) -> Result<Vec<u8>, MaskError> {
    let mut img = decode(png, ImageFormat::Png)?;
    apply(&mut img, rects, device_scale)?;
    let mut output = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(img)
        .write_to(&mut output, ImageFormat::Png)
        .map_err(|_| MaskError::Encode)?;
    Ok(output.into_inner())
}

/// Covers `rects` in a picture that is already decoded.
pub(crate) fn mask_picture(
    picture: DynamicImage,
    rects: &[MaskRect],
    device_scale: f64,
) -> Result<DynamicImage, MaskError> {
    let mut img = picture.into_rgba8();
    apply(&mut img, rects, device_scale)?;
    Ok(DynamicImage::ImageRgba8(img))
}

pub(crate) fn mask_all(png: &[u8]) -> Result<Vec<u8>, MaskError> {
    let mut img = decode(png, ImageFormat::Png)?;
    for pixel in img.pixels_mut() {
        *pixel = Rgba([128, 128, 128, 255]);
    }
    let mut output = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(img)
        .write_to(&mut output, ImageFormat::Png)
        .map_err(|_| MaskError::Encode)?;
    Ok(output.into_inner())
}

/// A pixel box inside an image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PixelBox {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// Cuts an already masked PNG to `region` and encodes it: as a JPEG of the given quality, else as a
/// PNG. It takes masked bytes only, so no hidden pixel can bleed into a cut or a compressed block.
pub(crate) fn encode_masked(
    masked_png: &[u8],
    region: Option<PixelBox>,
    jpeg_quality: Option<u8>,
) -> Result<Vec<u8>, MaskError> {
    let img = decode(masked_png, ImageFormat::Png)?;
    let img = match region {
        None => img,
        Some(r) => {
            let inside = r.width > 0
                && r.height > 0
                && r.x.checked_add(r.width).is_some_and(|x| x <= img.width())
                && r.y.checked_add(r.height).is_some_and(|y| y <= img.height());
            if !inside {
                return Err(MaskError::InvalidGeometry);
            }
            image::imageops::crop_imm(&img, r.x, r.y, r.width, r.height).to_image()
        }
    };
    let img = DynamicImage::ImageRgba8(img);
    let mut output = Cursor::new(Vec::new());
    match jpeg_quality {
        None => img.write_to(&mut output, ImageFormat::Png),
        Some(quality) => {
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut output, quality.clamp(1, 100))
                .encode_image(&img.to_rgb8())
        }
    }
    .map_err(|_| MaskError::Encode)?;
    Ok(output.into_inner())
}

#[cfg(test)]
#[path = "png_mask_tests.rs"]
mod tests;
