//! What an image costs a model in tokens, from its size in pixels. A provider scales an image down and
//! counts patches of the result, so neither the file's bytes nor the length of its base64 text says
//! anything about the cost.

/// Providers scale an image so its long edge is at most this many pixels.
const MAX_LONG_EDGE: u64 = 1_568;
/// Pixels one token covers after scaling.
const PIXELS_PER_TOKEN: u64 = 750;
/// The most one scaled image costs, and the estimate for an image whose size cannot be read.
pub const MAX_IMAGE_TOKENS: u64 = 1_600;

/// The estimate for an image file or its bytes, read from the header alone.
pub fn image_tokens(bytes: &[u8]) -> u64 {
    image_dimensions(bytes).map_or(MAX_IMAGE_TOKENS, |(width, height)| {
        vision_tokens(width, height)
    })
}

/// The estimate for an image of `width` by `height` pixels.
pub fn vision_tokens(width: u32, height: u32) -> u64 {
    let (width, height) = (u64::from(width), u64::from(height));
    let long = width.max(height);
    let (width, height) = if long > MAX_LONG_EDGE {
        (
            (width * MAX_LONG_EDGE / long).max(1),
            (height * MAX_LONG_EDGE / long).max(1),
        )
    } else {
        (width, height)
    };
    (width * height)
        .div_ceil(PIXELS_PER_TOKEN)
        .clamp(1, MAX_IMAGE_TOKENS)
}

/// Width and height from a PNG, JPEG, GIF or WebP header; None for anything else or a cut header.
pub fn image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let size = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        png(bytes)
    } else if bytes.starts_with(b"\xff\xd8") {
        jpeg(bytes)
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some((le16(bytes, 6)?, le16(bytes, 8)?))
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12)? == b"WEBP" {
        webp(bytes)
    } else {
        None
    };
    size.filter(|(width, height)| *width > 0 && *height > 0)
}

fn array<const N: usize>(bytes: &[u8], at: usize) -> Option<[u8; N]> {
    bytes.get(at..at.checked_add(N)?)?.try_into().ok()
}

fn le16(bytes: &[u8], at: usize) -> Option<u32> {
    array(bytes, at).map(|b| u32::from(u16::from_le_bytes(b)))
}

fn be16(bytes: &[u8], at: usize) -> Option<u32> {
    array(bytes, at).map(|b| u32::from(u16::from_be_bytes(b)))
}

fn png(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.get(12..16)? != b"IHDR" {
        return None;
    }
    Some((
        u32::from_be_bytes(array(bytes, 16)?),
        u32::from_be_bytes(array(bytes, 20)?),
    ))
}

/// Walks the segments to the frame header (SOF0 to SOF15 without DHT, JPG and DAC).
fn jpeg(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut at = 2;
    loop {
        if *bytes.get(at)? != 0xff {
            return None;
        }
        let marker = *bytes.get(at + 1)?;
        match marker {
            // A fill byte before a marker.
            0xff => at += 1,
            0x01 | 0xd0..=0xd8 => at += 2,
            0xc0..=0xcf if !matches!(marker, 0xc4 | 0xc8 | 0xcc) => {
                return Some((be16(bytes, at + 7)?, be16(bytes, at + 5)?));
            }
            0xd9 | 0xda => return None,
            _ => {
                let length = be16(bytes, at + 2)?;
                if length < 2 {
                    return None;
                }
                at += 2 + length as usize;
            }
        }
    }
}

fn webp(bytes: &[u8]) -> Option<(u32, u32)> {
    match bytes.get(12..16)? {
        b"VP8X" => {
            let edge =
                |at| array::<3>(bytes, at).map(|b| u32::from_le_bytes([b[0], b[1], b[2], 0]) + 1);
            Some((edge(24)?, edge(27)?))
        }
        b"VP8L" => {
            if *bytes.get(20)? != 0x2f {
                return None;
            }
            let bits = u32::from_le_bytes(array(bytes, 21)?);
            Some(((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1))
        }
        b"VP8 " => {
            if bytes.get(23..26)? != b"\x9d\x01\x2a" {
                return None;
            }
            Some((le16(bytes, 26)? & 0x3fff, le16(bytes, 28)? & 0x3fff))
        }
        _ => None,
    }
}

#[cfg(test)]
#[path = "image_tokens_tests.rs"]
mod tests;
