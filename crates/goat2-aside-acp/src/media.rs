//! Images on their way through the bridge: decoding, checks and limits.

use std::borrow::Borrow;
use std::fmt;

use goat2_engine_api::tool_media;
use serde_json::{Value, json};

pub(crate) use goat2_engine_api::tool_media::MAX_IMAGES;

pub(crate) const MAX_IMAGE_BYTES: usize = tool_media::MAX_IMAGE_BYTES as usize;
/// Most image bytes of one message, one tool call, or one turn's fetched references.
pub(crate) const MAX_TOTAL_BYTES: usize = 20 * 1024 * 1024;

/// A PNG, JPEG, GIF or WebP image, its type taken from its first bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Image {
    pub(crate) mime: &'static str,
    pub(crate) bytes: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ImageError {
    Type,
    Data,
    TooLarge,
    TooMany,
}

impl fmt::Display for ImageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Type => "it is not a PNG, JPEG, GIF or WebP image",
            Self::Data => "its data is empty or damaged",
            Self::TooLarge => "it is larger than 10 MiB",
            Self::TooMany => "a message takes at most 8 images of 20 MiB together",
        })
    }
}

impl Image {
    pub(crate) fn from_bytes(bytes: Vec<u8>) -> Result<Self, ImageError> {
        if bytes.len() > MAX_IMAGE_BYTES {
            return Err(ImageError::TooLarge);
        }
        let mime = tool_media::sniff_image(&bytes).ok_or(ImageError::Type)?;
        Ok(Self { mime, bytes })
    }

    /// An image block with its data inline.
    pub(crate) fn from_block(block: &Value) -> Result<Self, ImageError> {
        let mime = block.get("mimeType").and_then(Value::as_str);
        mime.and_then(tool_media::raster_mime)
            .ok_or(ImageError::Type)?;
        Self::from_base64(block.get("data").and_then(Value::as_str))
    }

    pub(crate) fn from_base64(data: Option<&str>) -> Result<Self, ImageError> {
        let data = data.map(str::trim).filter(|data| !data.is_empty());
        let data = data.ok_or(ImageError::Data)?;
        if data.len() > tool_media::MAX_BASE64_CHARS {
            return Err(ImageError::TooLarge);
        }
        Self::from_bytes(decode_base64(data).ok_or(ImageError::Data)?)
    }

    /// The block both ACP and Aside use.
    pub(crate) fn block(&self) -> Value {
        tool_media::image_block(self.mime, &self.bytes)
    }

    pub(crate) fn extension(&self) -> &'static str {
        match self.mime {
            "image/jpeg" => "jpg",
            "image/gif" => "gif",
            "image/webp" => "webp",
            _ => "png",
        }
    }
}

/// What is left of [MAX_IMAGES] and [MAX_TOTAL_BYTES].
#[derive(Debug, Default)]
pub(crate) struct ImageBudget {
    images: usize,
    bytes: usize,
}

impl ImageBudget {
    /// The image of an inline block. Once full, no further one is decoded.
    pub(crate) fn take(&mut self, block: &Value) -> Result<Image, ImageError> {
        if self.images >= MAX_IMAGES {
            return Err(ImageError::TooMany);
        }
        let image = Image::from_block(block)?;
        self.admit(image.bytes.len())?;
        Ok(image)
    }

    pub(crate) fn admit(&mut self, bytes: usize) -> Result<(), ImageError> {
        if self.images >= MAX_IMAGES || self.bytes.saturating_add(bytes) > MAX_TOTAL_BYTES {
            return Err(ImageError::TooMany);
        }
        self.images += 1;
        self.bytes += bytes;
        Ok(())
    }
}

/// The content of an ACP tool call: its text, then its images.
pub(crate) fn tool_content(text: &str, images: &[impl Borrow<Image>]) -> Vec<Value> {
    let mut content = Vec::new();
    if !text.is_empty() || images.is_empty() {
        content.push(json!({ "type": "content", "content": { "type": "text", "text": text } }));
    }
    content.extend(
        images
            .iter()
            .map(|image| json!({ "type": "content", "content": image.borrow().block() })),
    );
    content
}

/// Standard base64, its padding optional.
fn decode_base64(text: &str) -> Option<Vec<u8>> {
    let digits = text.trim_end_matches('=');
    let padding = text.len() - digits.len();
    if padding > 2 || (padding > 0 && !text.len().is_multiple_of(4)) || digits.len() % 4 == 1 {
        return None;
    }
    let mut bytes = Vec::with_capacity(digits.len() / 4 * 3 + 2);
    for group in digits.as_bytes().chunks(4) {
        let mut bits = 0u32;
        for digit in group {
            let value = match digit {
                b'A'..=b'Z' => digit - b'A',
                b'a'..=b'z' => digit - b'a' + 26,
                b'0'..=b'9' => digit - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                _ => return None,
            };
            bits = bits << 6 | u32::from(value);
        }
        bits <<= 6 * (4 - group.len());
        bytes.extend_from_slice(&bits.to_be_bytes()[1..group.len()]);
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_of_every_length_is_read_and_damaged_text_is_not() {
        let bytes: Vec<u8> = (0..=255).collect();
        for length in 1..bytes.len() {
            let block = tool_media::image_block("image/png", &bytes[..length]);
            let text = block["data"].as_str().expect("data");
            assert_eq!(decode_base64(text).as_deref(), Some(&bytes[..length]));
            let bare = text.trim_end_matches('=');
            assert_eq!(decode_base64(bare).as_deref(), Some(&bytes[..length]));
        }
        for damaged in ["A", "AAAAA", "AA=", "A===", "AA=A", "AA A", "AA-_", "é"] {
            assert_eq!(decode_base64(damaged), None, "{damaged}");
        }
    }

    #[test]
    fn a_budget_ends_at_eight_images_or_twenty_mebibytes() {
        let mut budget = ImageBudget::default();
        assert!((0..MAX_IMAGES).all(|_| budget.admit(1).is_ok()));
        assert_eq!(budget.admit(1), Err(ImageError::TooMany));
        let mut budget = ImageBudget::default();
        assert_eq!(budget.admit(MAX_TOTAL_BYTES), Ok(()));
        assert_eq!(budget.admit(1), Err(ImageError::TooMany));
    }
}
