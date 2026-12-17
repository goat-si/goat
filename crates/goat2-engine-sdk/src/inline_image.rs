//! Recovery is local to a rejected wire request. Never reread attachments or change history.
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{DynamicImage, ImageDecoder, ImageReader, Limits, codecs::jpeg::JpegEncoder};
use serde_json::Value;
use std::{cmp::Reverse, io::Cursor};

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum SizeError {
    #[error("payload_too_large: The request is too large. Send less content.")]
    Payload,
    #[error("compression_exhausted: The request is still too large. Send fewer or smaller images.")]
    Exhausted,
    #[error("Image processing failed. Try sending smaller images.")]
    Processing,
}

pub(crate) fn too_large(message: &str) -> bool {
    let text = message
        .chars()
        .take(512)
        .collect::<String>()
        .to_ascii_lowercase();
    let normalized = text.replace(['-', '_'], " ");
    let words = normalized.trim();
    words == "413"
        || words.starts_with("413 ")
        || words.starts_with("413:")
        || [
            "http 413",
            "http/1.1 413",
            "http/2 413",
            "status 413",
            "status: 413",
            "payload too large",
            "request too large",
            "request entity too large",
            "request body too large",
            "content too large",
        ]
        .iter()
        .any(|pattern| {
            words.match_indices(pattern).any(|(i, matched)| {
                !words[..i].ends_with(char::is_alphanumeric)
                    && !words[i + matched.len()..].starts_with(char::is_alphanumeric)
            })
        })
}

#[derive(Default)]
pub(crate) struct Recovery {
    pass: usize,
}

impl Recovery {
    /// Each pass can produce at most one resend, even if the provider keeps rejecting it.
    pub(crate) async fn shrink(&mut self, mut request: Value) -> Result<Value, SizeError> {
        const PASSES: [(u32, u8); 2] = [(1600, 78), (960, 58)];
        let start = self.pass;
        if start >= PASSES.len() {
            return Err(SizeError::Exhausted);
        }
        let (key, data, mime) = if request.get("images").is_some() {
            ("images", "data", "mimeType")
        } else {
            ("input", "base64Data", "mediaType")
        };
        if !request[key]
            .as_array()
            .is_some_and(|parts| parts.iter().any(|part| part["type"] == "image"))
        {
            return Err(SizeError::Payload);
        }
        let (next, request) = tokio::task::spawn_blocking(move || {
            let parts = request
                .get_mut(key)
                .and_then(Value::as_array_mut)
                .ok_or(SizeError::Payload)?;
            let mut candidates: Vec<_> = parts
                .iter_mut()
                .filter(|part| {
                    part["type"] == "image" && part[data].as_str().is_some_and(|s| !s.is_empty())
                })
                .collect();
            if candidates.is_empty() {
                return Err(SizeError::Payload);
            }
            candidates.sort_by_key(|part| Reverse(part[data].as_str().map_or(0, str::len)));
            for (index, &(edge, quality)) in PASSES.iter().enumerate().skip(start) {
                let mut changed = false;
                for part in candidates.iter_mut().take(4) {
                    if let Some(encoded) = part[data]
                        .as_str()
                        .and_then(|s| smaller_jpeg(s, edge, quality))
                    {
                        part[data] = Value::String(encoded);
                        part[mime] = Value::String("image/jpeg".into());
                        changed = true;
                    }
                }
                if changed {
                    return Ok((index + 1, request));
                }
            }
            Err(SizeError::Exhausted)
        })
        .await
        .map_err(|_| SizeError::Processing)??;
        self.pass = next;
        Ok(request)
    }
}

fn smaller_jpeg(encoded: &str, edge: u32, quality: u8) -> Option<String> {
    if encoded.len() > 32 * 1024 * 1024 {
        return None;
    }
    let bytes = STANDARD.decode(encoded).ok()?;
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    let (width, height) = decoder.dimensions();
    if width.saturating_mul(height) > 24_000_000 || decoder.total_bytes() > 96 * 1024 * 1024 {
        return None;
    }
    let orientation = decoder.orientation().ok()?;
    let mut image = DynamicImage::from_decoder(decoder).ok()?;
    image.apply_orientation(orientation);
    let side = edge.min(width.max(height) * 3 / 4).max(1);
    let mut rgb = image.into_rgba8();
    // JPEG has no alpha. Composite on white instead of exposing hidden RGB values.
    for pixel in rgb.pixels_mut() {
        let a = u16::from(pixel[3]);
        for channel in &mut pixel.0[..3] {
            *channel = (255 - (255 - u16::from(*channel)) * a / 255) as u8;
        }
    }
    let resized = DynamicImage::ImageRgba8(rgb)
        .thumbnail(side, side)
        .into_rgb8();
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, quality)
        .encode_image(&resized)
        .ok()?;
    let result = STANDARD.encode(jpeg);
    (result.len() * 100 <= encoded.len() * 95).then_some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_recognizes_size_errors() {
        for message in [
            "413",
            "HTTP 413",
            "Request Entity Too Large",
            "payload_too_large",
            "request-too-large",
        ] {
            assert!(too_large(message));
        }
        for message in [
            "HTTP 4130",
            "model-413",
            "input has 413 tokens",
            "HTTP 429",
            "context length exceeded",
        ] {
            assert!(!too_large(message));
        }
    }

    #[tokio::test]
    async fn largest_four_are_resized_without_reordering_parts() {
        let mut images = Vec::new();
        for edge in [64, 128, 160, 192, 224] {
            let image = image::RgbImage::from_fn(edge, edge, |x, y| {
                image::Rgb([(x * y) as u8, (x ^ y) as u8, (x + 7 * y) as u8])
            });
            let mut png = Cursor::new(Vec::new());
            image.write_to(&mut png, image::ImageFormat::Png).unwrap();
            images.push(json!({"type":"image","mimeType":"image/png","data":STANDARD.encode(png.into_inner()),"edge":edge}));
        }
        let mut recovery = Recovery::default();
        let resized = recovery.shrink(json!({"images":images})).await.unwrap();
        assert_eq!(resized["images"][0], images[0]);
        for (index, original) in images.iter().enumerate().skip(1) {
            assert_eq!(resized["images"][index]["edge"], original["edge"]);
            assert_eq!(resized["images"][index]["mimeType"], "image/jpeg");
        }
    }

    #[tokio::test]
    async fn unusable_images_never_retry_or_disappear() {
        let mut recovery = Recovery::default();
        assert_eq!(
            recovery.shrink(json!({"images":[]})).await,
            Err(SizeError::Payload)
        );
        assert_eq!(
            recovery
                .shrink(json!({"images":[{"type":"image","data":"invalid"}]}))
                .await,
            Err(SizeError::Exhausted)
        );
    }
}
