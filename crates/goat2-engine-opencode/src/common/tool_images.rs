//! Tool images from apps/engine-helper/src/toolImages.ts.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
/// apps/engine-helper/src/toolImages.ts:6: max images per tool row.
pub(crate) const MAX_TOOL_IMAGES: usize = 8;
const MAX_IMAGE_BASE64: usize = (10 * 1024 * 1024usize).div_ceil(3) * 4;
const MAX_ROW_BASE64: usize = (32 * 1024 * 1024usize).div_ceil(3) * 4;
/// apps/engine-helper/src/toolImages.ts:13: image bytes and sniffed raster type.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ToolImageBlock {
    pub mime_type: &'static str,
    pub data: String,
}
/// apps/engine-helper/src/toolImages.ts:32: validate base64 and determine type by magic bytes.
pub(crate) fn image_block_from_base64(value: &str) -> Option<ToolImageBlock> {
    let data = if value
        .get(..5)
        .is_some_and(|head| head.eq_ignore_ascii_case("data:"))
    {
        let (header, data) = value.split_once(',')?;
        let lower = header.to_ascii_lowercase();
        let mime = lower.strip_prefix("data:image/")?.strip_suffix(";base64")?;
        if mime.is_empty()
            || !mime
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b".+-".contains(&c))
        {
            return None;
        }
        data
    } else {
        value
    };
    let bare = data.trim_end_matches('=');
    if data.is_empty()
        || data.len() > MAX_IMAGE_BASE64
        || data.len() - bare.len() > 2
        || !bare
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'+' || c == b'/')
    {
        return None;
    }
    let prefix = &bare[..bare.len().min(24)];
    let usable = if prefix.len() % 4 == 1 {
        prefix.len() - 1
    } else {
        prefix.len()
    };
    let mut encoded = prefix[..usable].to_owned();
    while encoded.len() % 4 != 0 {
        encoded.push('=');
    }
    let decoded = STANDARD.decode(encoded).ok()?;
    let mime_type = if decoded.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if decoded.starts_with(b"\xff\xd8\xff") {
        "image/jpeg"
    } else if decoded.starts_with(b"GIF87a") || decoded.starts_with(b"GIF89a") {
        "image/gif"
    } else if decoded.starts_with(b"RIFF") && decoded.get(8..12) == Some(b"WEBP") {
        "image/webp"
    } else {
        return None;
    };
    Some(ToolImageBlock {
        mime_type,
        data: data.to_owned(),
    })
}
/// apps/engine-helper/src/toolImages.ts:46: cap count and combined encoded size.
pub(crate) fn bounded_image_blocks<'a>(
    values: impl IntoIterator<Item = &'a str>,
    max_chars: usize,
) -> Vec<ToolImageBlock> {
    let room = max_chars.min(MAX_ROW_BASE64);
    let mut images = Vec::new();
    let mut chars = 0;
    for value in values {
        if images.len() >= MAX_TOOL_IMAGES {
            break;
        }
        if let Some(image) = image_block_from_base64(value) {
            if chars + image.data.len() <= room {
                chars += image.data.len();
                images.push(image);
            }
        }
    }
    images
}
/// apps/engine-helper/src/toolImages.ts:63: append image blocks after text.
pub(crate) fn with_tool_images(text: Option<&str>, images: &[ToolImageBlock]) -> Option<Value> {
    if images.is_empty() {
        return text.map(|s| json!(s));
    }
    let mut blocks = Vec::new();
    if let Some(text) = text.filter(|s| !s.is_empty()) {
        blocks.push(json!({"type":"text","text":text}));
    }
    blocks.extend(
        images
            .iter()
            .take(MAX_TOOL_IMAGES)
            .map(|i| json!({"type":"image","mimeType":i.mime_type,"data":i.data})),
    );
    Some(Value::Array(blocks))
}
