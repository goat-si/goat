//! Images on their way through the bridge: decoding, checks and limits.

use std::borrow::Borrow;
use std::fmt;

use base64::Engine as _;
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
        let bytes = if data.ends_with('=') {
            base64::engine::general_purpose::STANDARD.decode(data)
        } else {
            base64::engine::general_purpose::STANDARD_NO_PAD.decode(data)
        }
        .map_err(|_| ImageError::Data)?;
        Self::from_bytes(bytes)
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
    content.extend(tool_images(images));
    content
}

pub(crate) fn tool_images(images: &[impl Borrow<Image>]) -> impl Iterator<Item = Value> {
    (images.iter()).map(|image| json!({ "type": "content", "content": image.borrow().block() }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_of_every_length_is_read_with_optional_padding_and_damaged_text_is_not() {
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend(0u8..=255);
        for length in 8..=png.len() {
            let payload = &png[..length];
            let block = tool_media::image_block("image/png", payload);
            let text = block["data"].as_str().expect("data");
            assert_eq!(
                Image::from_base64(Some(text)).expect("padded").bytes,
                payload
            );
            let bare = text.trim_end_matches('=');
            assert_eq!(
                Image::from_base64(Some(bare)).expect("unpadded").bytes,
                payload
            );
            if text.ends_with("==") {
                let partial = format!("{bare}=");
                assert_eq!(
                    Image::from_base64(Some(&partial)),
                    Err(ImageError::Data),
                    "partial padding must be refused"
                );
            }
        }
        for damaged in [
            "A", "AAAAA", "AA=", "A===", "AA=A", "AA A", "AA-_", "é", "=", "==", "====",
        ] {
            assert_eq!(
                Image::from_base64(Some(damaged)),
                Err(ImageError::Data),
                "{damaged}"
            );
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
