//! Bounded header-only image dimension sniffing (PNG, GIF, WebP VP8/VP8L/VP8X, JPEG + EXIF
//! orientation) for `AssetUrl::image_dimensions`.
//!
//! Never re-opens paths, never follows symlinks, and never reads more than [MAX_HEADER_SNIFF_BYTES]
//! (256 KiB) from an already-opened file descriptor.

use std::io::{Read, Seek, SeekFrom};

use goat2_contracts::mcp_app::ImageDimensions;

/// Hard upper bound on bytes read from an image header while looking for dimensions.
pub const MAX_HEADER_SNIFF_BYTES: usize = 256 * 1024;
/// Initial fast-path read size (covers PNG, GIF, WebP, and typical JPEGs without extra I/O).
const INITIAL_SNIFF_BYTES: usize = 4 * 1024;
/// Reject bogus zero or absurd dimensions from corrupt headers.
const MAX_IMAGE_DIMENSION: u32 = 65_535;
const MAX_WEBP_CHUNKS: usize = 64;
const MAX_JPEG_SEGMENTS: usize = 256;
const MAX_EXIF_ENTRIES: usize = 256;

fn valid_dimensions(width: u32, height: u32) -> Option<ImageDimensions> {
    if width == 0 || height == 0 || width > MAX_IMAGE_DIMENSION || height > MAX_IMAGE_DIMENSION {
        return None;
    }
    Some(ImageDimensions { width, height })
}

fn read_exact_up_to(file: &mut std::fs::File, buf: &mut Vec<u8>, target_len: usize) -> bool {
    let mut chunk = [0u8; 4096];
    while buf.len() < target_len {
        let want = (target_len - buf.len()).min(chunk.len());
        match file.read(&mut chunk[..want]) {
            Ok(0) => return true,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return false,
        }
    }
    true
}

/// Sniffs natural pixel dimensions from an already-opened image file descriptor, reading at most
/// [MAX_HEADER_SNIFF_BYTES] from offset 0 and seeking back to 0 afterwards.
pub(crate) fn sniff_image_dimensions_from_file(
    file: &mut std::fs::File,
) -> Option<ImageDimensions> {
    if file.seek(SeekFrom::Start(0)).is_err() {
        return None;
    }
    let mut buf = Vec::with_capacity(INITIAL_SNIFF_BYTES);
    let read_ok = read_exact_up_to(file, &mut buf, INITIAL_SNIFF_BYTES);
    let mut dims = if read_ok {
        sniff_image_dimensions(&buf)
    } else {
        None
    };
    // JPEGs with large EXIF/ICC/XMP headers (or WebP with preceding metadata chunks) may place
    // SOF / VP8* past the first 4 KiB; extend up to the 256 KiB hard cap only for those headers.
    if dims.is_none()
        && read_ok
        && buf.len() == INITIAL_SNIFF_BYTES
        && (is_jpeg_header(&buf) || is_webp_header(&buf))
        && read_exact_up_to(file, &mut buf, MAX_HEADER_SNIFF_BYTES)
    {
        dims = sniff_image_dimensions(&buf);
    }
    let _ = file.seek(SeekFrom::Start(0));
    dims
}

fn is_jpeg_header(bytes: &[u8]) -> bool {
    bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xD8
}

fn is_webp_header(bytes: &[u8]) -> bool {
    bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP"
}

/// Pure header-only dimension sniffer over a bounded byte slice (PNG, GIF, WebP, JPEG + EXIF).
pub(crate) fn sniff_image_dimensions(bytes: &[u8]) -> Option<ImageDimensions> {
    if bytes.len() < 10 {
        return None;
    }
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return parse_png(bytes);
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return parse_gif(bytes);
    }
    if is_webp_header(bytes) {
        return parse_webp(bytes);
    }
    if is_jpeg_header(bytes) {
        return parse_jpeg(bytes);
    }
    None
}

fn parse_png(bytes: &[u8]) -> Option<ImageDimensions> {
    if bytes.len() < 24 {
        return None;
    }
    let ihdr_len = u32::from_be_bytes(bytes[8..12].try_into().ok()?);
    if ihdr_len != 13 || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    valid_dimensions(width, height)
}

fn parse_gif(bytes: &[u8]) -> Option<ImageDimensions> {
    if bytes.len() < 10 {
        return None;
    }
    let width = u32::from(u16::from_le_bytes([bytes[6], bytes[7]]));
    let height = u32::from(u16::from_le_bytes([bytes[8], bytes[9]]));
    valid_dimensions(width, height)
}

fn parse_webp(bytes: &[u8]) -> Option<ImageDimensions> {
    let mut offset: usize = 12;
    for _ in 0..MAX_WEBP_CHUNKS {
        let header_end = offset.checked_add(8)?;
        if header_end > bytes.len() {
            return None;
        }
        let tag = &bytes[offset..offset + 4];
        let chunk_size =
            u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().ok()?) as usize;
        let payload_start = header_end;
        let available = bytes.len().saturating_sub(payload_start);
        match tag {
            b"VP8X" => {
                if chunk_size >= 10 && available >= 10 {
                    let w_minus_1 = u32::from(bytes[payload_start + 4])
                        | (u32::from(bytes[payload_start + 5]) << 8)
                        | (u32::from(bytes[payload_start + 6]) << 16);
                    let h_minus_1 = u32::from(bytes[payload_start + 7])
                        | (u32::from(bytes[payload_start + 8]) << 8)
                        | (u32::from(bytes[payload_start + 9]) << 16);
                    return valid_dimensions(
                        w_minus_1.saturating_add(1),
                        h_minus_1.saturating_add(1),
                    );
                }
                return None;
            }
            b"VP8L" => {
                if chunk_size >= 5 && available >= 5 && bytes[payload_start] == 0x2F {
                    let bits = u32::from_le_bytes(
                        bytes[payload_start + 1..payload_start + 5]
                            .try_into()
                            .ok()?,
                    );
                    let width = (bits & 0x3FFF) + 1;
                    let height = ((bits >> 14) & 0x3FFF) + 1;
                    return valid_dimensions(width, height);
                }
                return None;
            }
            b"VP8 " => {
                if chunk_size >= 10
                    && available >= 10
                    && (bytes[payload_start] & 0x01) == 0
                    && bytes[payload_start + 3..payload_start + 6] == [0x9D, 0x01, 0x2A]
                {
                    let width = u32::from(
                        u16::from_le_bytes([bytes[payload_start + 6], bytes[payload_start + 7]])
                            & 0x3FFF,
                    );
                    let height = u32::from(
                        u16::from_le_bytes([bytes[payload_start + 8], bytes[payload_start + 9]])
                            & 0x3FFF,
                    );
                    return valid_dimensions(width, height);
                }
                return None;
            }
            _ => {}
        }
        let padded = chunk_size.checked_add(chunk_size & 1)?;
        offset = payload_start.checked_add(padded)?;
        if offset >= bytes.len() {
            return None;
        }
    }
    None
}

fn parse_jpeg(bytes: &[u8]) -> Option<ImageDimensions> {
    let mut i: usize = 2;
    let mut orientation: Option<u16> = None;
    let mut raw_dims: Option<(u32, u32)> = None;

    for _ in 0..MAX_JPEG_SEGMENTS {
        if i >= bytes.len() || bytes[i] != 0xFF {
            break;
        }
        while i < bytes.len() && bytes[i] == 0xFF {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let marker = bytes[i];
        i += 1;
        // Stop at byte-stuffing (0x00), End of Image (0xD9), or Start of Scan (0xDA).
        if matches!(marker, 0x00 | 0xD9 | 0xDA) {
            break;
        }
        // Standalone markers carry no length field.
        if marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            continue;
        }
        if i.checked_add(2)? > bytes.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([bytes[i], bytes[i + 1]]) as usize;
        if seg_len < 2 {
            break;
        }
        let payload_start = i + 2;
        let payload_len = seg_len - 2;
        let Some(seg_end) = i.checked_add(seg_len) else {
            break;
        };

        if marker == 0xE1 && orientation.is_none() && seg_end <= bytes.len() {
            orientation = parse_exif_orientation(&bytes[payload_start..seg_end]);
        } else if is_sof_marker(marker)
            && raw_dims.is_none()
            && payload_len >= 5
            && payload_start
                .checked_add(5)
                .is_some_and(|e| e <= bytes.len())
        {
            let height = u32::from(u16::from_be_bytes([
                bytes[payload_start + 1],
                bytes[payload_start + 2],
            ]));
            let width = u32::from(u16::from_be_bytes([
                bytes[payload_start + 3],
                bytes[payload_start + 4],
            ]));
            if width > 0 && height > 0 {
                raw_dims = Some((width, height));
            }
        }

        if seg_end > bytes.len() {
            break;
        }
        i = seg_end;
        if raw_dims.is_some() && orientation.is_some() {
            break;
        }
    }

    let (width, height) = raw_dims?;
    let (width, height) = match orientation {
        Some(5..=8) => (height, width),
        _ => (width, height),
    };
    valid_dimensions(width, height)
}

fn is_sof_marker(marker: u8) -> bool {
    matches!(
        marker,
        0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
    )
}

fn read_u16_endian(bytes: &[u8], offset: usize, little_endian: bool) -> Option<u16> {
    let end = offset.checked_add(2)?;
    let slice: [u8; 2] = bytes.get(offset..end)?.try_into().ok()?;
    Some(if little_endian {
        u16::from_le_bytes(slice)
    } else {
        u16::from_be_bytes(slice)
    })
}

fn read_u32_endian(bytes: &[u8], offset: usize, little_endian: bool) -> Option<u32> {
    let end = offset.checked_add(4)?;
    let slice: [u8; 4] = bytes.get(offset..end)?.try_into().ok()?;
    Some(if little_endian {
        u32::from_le_bytes(slice)
    } else {
        u32::from_be_bytes(slice)
    })
}

fn parse_exif_orientation(payload: &[u8]) -> Option<u16> {
    if payload.len() < 14 || &payload[0..6] != b"Exif\0\0" {
        return None;
    }
    let tiff = &payload[6..];
    let little_endian = match &tiff[0..2] {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    if read_u16_endian(tiff, 2, little_endian)? != 42 {
        return None;
    }
    let ifd0 = read_u32_endian(tiff, 4, little_endian)? as usize;
    let count = (read_u16_endian(tiff, ifd0, little_endian)? as usize).min(MAX_EXIF_ENTRIES);
    for idx in 0..count {
        let entry = ifd0.checked_add(2)?.checked_add(idx.checked_mul(12)?)?;
        if entry.checked_add(12)? > tiff.len() {
            break;
        }
        let tag = read_u16_endian(tiff, entry, little_endian)?;
        if tag == 0x0112 {
            let field_type = read_u16_endian(tiff, entry + 2, little_endian)?;
            let value_count = read_u32_endian(tiff, entry + 4, little_endian)?;
            if field_type == 3 && value_count == 1 {
                let value = read_u16_endian(tiff, entry + 8, little_endian)?;
                return (1..=8).contains(&value).then_some(value);
            }
            return None;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_png(width: u32, height: u32) -> Vec<u8> {
        let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        out.extend_from_slice(&13u32.to_be_bytes());
        out.extend_from_slice(b"IHDR");
        out.extend_from_slice(&width.to_be_bytes());
        out.extend_from_slice(&height.to_be_bytes());
        out.extend_from_slice(&[8, 6, 0, 0, 0]);
        out
    }

    fn make_gif(magic: &[u8; 6], width: u16, height: u16) -> Vec<u8> {
        let mut out = magic.to_vec();
        out.extend_from_slice(&width.to_le_bytes());
        out.extend_from_slice(&height.to_le_bytes());
        out
    }

    fn make_webp_vp8(width: u16, height: u16) -> Vec<u8> {
        let mut payload = vec![0x00, 0x00, 0x00, 0x9D, 0x01, 0x2A];
        payload.extend_from_slice(&width.to_le_bytes());
        payload.extend_from_slice(&height.to_le_bytes());
        let mut out = b"RIFF".to_vec();
        out.extend_from_slice(&((4 + 8 + payload.len()) as u32).to_le_bytes());
        out.extend_from_slice(b"WEBP");
        out.extend_from_slice(b"VP8 ");
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&payload);
        out
    }

    fn make_webp_vp8l(width: u32, height: u32) -> Vec<u8> {
        let bits = (width - 1) | ((height - 1) << 14);
        let mut payload = vec![0x2F];
        payload.extend_from_slice(&bits.to_le_bytes());
        let mut out = b"RIFF".to_vec();
        out.extend_from_slice(&((4 + 8 + payload.len()) as u32).to_le_bytes());
        out.extend_from_slice(b"WEBP");
        out.extend_from_slice(b"VP8L");
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&payload);
        out
    }

    fn make_webp_vp8x(width: u32, height: u32) -> Vec<u8> {
        let w = width - 1;
        let h = height - 1;
        let payload = vec![
            0x00,
            0x00,
            0x00,
            0x00,
            (w & 0xFF) as u8,
            ((w >> 8) & 0xFF) as u8,
            ((w >> 16) & 0xFF) as u8,
            (h & 0xFF) as u8,
            ((h >> 8) & 0xFF) as u8,
            ((h >> 16) & 0xFF) as u8,
        ];
        let mut out = b"RIFF".to_vec();
        out.extend_from_slice(&((4 + 8 + payload.len()) as u32).to_le_bytes());
        out.extend_from_slice(b"WEBP");
        out.extend_from_slice(b"VP8X");
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&payload);
        out
    }

    fn make_jpeg(
        width: u16,
        height: u16,
        exif_orientation: Option<(bool, u16)>,
        pad_before_sof: usize,
    ) -> Vec<u8> {
        let mut out = vec![0xFF, 0xD8];
        if let Some((little_endian, orient)) = exif_orientation {
            let mut tiff = Vec::new();
            if little_endian {
                tiff.extend_from_slice(b"II");
                tiff.extend_from_slice(&42u16.to_le_bytes());
                tiff.extend_from_slice(&8u32.to_le_bytes());
                tiff.extend_from_slice(&1u16.to_le_bytes());
                tiff.extend_from_slice(&0x0112u16.to_le_bytes());
                tiff.extend_from_slice(&3u16.to_le_bytes());
                tiff.extend_from_slice(&1u32.to_le_bytes());
                tiff.extend_from_slice(&orient.to_le_bytes());
                tiff.extend_from_slice(&0u16.to_le_bytes());
            } else {
                tiff.extend_from_slice(b"MM");
                tiff.extend_from_slice(&42u16.to_be_bytes());
                tiff.extend_from_slice(&8u32.to_be_bytes());
                tiff.extend_from_slice(&1u16.to_be_bytes());
                tiff.extend_from_slice(&0x0112u16.to_be_bytes());
                tiff.extend_from_slice(&3u16.to_be_bytes());
                tiff.extend_from_slice(&1u32.to_be_bytes());
                tiff.extend_from_slice(&orient.to_be_bytes());
                tiff.extend_from_slice(&0u16.to_be_bytes());
            }
            let mut app1 = b"Exif\0\0".to_vec();
            app1.extend_from_slice(&tiff);
            out.extend_from_slice(&[0xFF, 0xE1]);
            out.extend_from_slice(&((app1.len() + 2) as u16).to_be_bytes());
            out.extend_from_slice(&app1);
        }
        // Optional APP2 padding chunks (e.g. ICC profile) to test multi-KiB header extension.
        let mut remaining = pad_before_sof;
        while remaining > 0 {
            let chunk = remaining.min(32_000);
            out.extend_from_slice(&[0xFF, 0xE2]);
            out.extend_from_slice(&((chunk + 2) as u16).to_be_bytes());
            out.resize(out.len() + chunk, 0x55);
            remaining -= chunk;
        }
        // SOF0 marker.
        out.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x0B, 0x08]);
        out.extend_from_slice(&height.to_be_bytes());
        out.extend_from_slice(&width.to_be_bytes());
        out.extend_from_slice(&[0x01, 0x01, 0x11, 0x00]);
        out.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x02, 0xFF, 0xD9]);
        out
    }

    #[test]
    fn sniffs_png_gif_webp_variants_and_jpeg_with_exif_orientation() {
        assert_eq!(
            sniff_image_dimensions(&make_png(1920, 1080)),
            Some(ImageDimensions {
                width: 1920,
                height: 1080
            })
        );
        assert_eq!(
            sniff_image_dimensions(&make_gif(b"GIF87a", 320, 240)),
            Some(ImageDimensions {
                width: 320,
                height: 240
            })
        );
        assert_eq!(
            sniff_image_dimensions(&make_gif(b"GIF89a", 640, 480)),
            Some(ImageDimensions {
                width: 640,
                height: 480
            })
        );
        assert_eq!(
            sniff_image_dimensions(&make_webp_vp8(800, 600)),
            Some(ImageDimensions {
                width: 800,
                height: 600
            })
        );
        assert_eq!(
            sniff_image_dimensions(&make_webp_vp8l(1024, 768)),
            Some(ImageDimensions {
                width: 1024,
                height: 768
            })
        );
        assert_eq!(
            sniff_image_dimensions(&make_webp_vp8x(2560, 1440)),
            Some(ImageDimensions {
                width: 2560,
                height: 1440
            })
        );
        // JPEG without EXIF keeps raw width/height.
        assert_eq!(
            sniff_image_dimensions(&make_jpeg(4032, 3024, None, 0)),
            Some(ImageDimensions {
                width: 4032,
                height: 3024
            })
        );
        // JPEG with EXIF orientation 1 (normal) keeps raw width/height.
        assert_eq!(
            sniff_image_dimensions(&make_jpeg(4032, 3024, Some((true, 1)), 0)),
            Some(ImageDimensions {
                width: 4032,
                height: 3024
            })
        );
        // JPEG with EXIF orientation 6 (little-endian) and 8 (big-endian) swaps width/height.
        assert_eq!(
            sniff_image_dimensions(&make_jpeg(4032, 3024, Some((true, 6)), 0)),
            Some(ImageDimensions {
                width: 3024,
                height: 4032
            })
        );
        assert_eq!(
            sniff_image_dimensions(&make_jpeg(4032, 3024, Some((false, 8)), 0)),
            Some(ImageDimensions {
                width: 3024,
                height: 4032
            })
        );
    }

    #[test]
    fn rejects_corrupt_truncated_zero_and_oversized_headers_and_respects_256kib_cap() {
        assert_eq!(sniff_image_dimensions(b""), None);
        assert_eq!(sniff_image_dimensions(b"\x89PNG\r\n\x1a\n"), None);
        assert_eq!(sniff_image_dimensions(&make_png(0, 100)), None);
        assert_eq!(sniff_image_dimensions(&make_png(100, 0)), None);
        assert_eq!(sniff_image_dimensions(&make_png(70_000, 100)), None);
        assert_eq!(sniff_image_dimensions(&make_gif(b"GIF89a", 0, 10)), None);
        assert_eq!(
            sniff_image_dimensions(b"RIFF\x00\x00\x00\x00WEBPVP8 "),
            None
        );
        assert_eq!(
            sniff_image_dimensions(&[0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x01]),
            None
        );
        assert_eq!(
            sniff_image_dimensions(b"<svg width=\"100\" height=\"100\"/>"),
            None
        );

        // File helper reads past 4 KiB up to 256 KiB for JPEGs with large ICC profiles,
        // and stops cleanly at the 256 KiB cap.
        let dir = tempfile::tempdir().unwrap();
        let within_cap = dir.path().join("icc.jpg");
        std::fs::write(&within_cap, make_jpeg(1600, 900, Some((true, 6)), 16_000)).unwrap();
        let mut f = std::fs::File::open(&within_cap).unwrap();
        assert_eq!(
            sniff_image_dimensions_from_file(&mut f),
            Some(ImageDimensions {
                width: 900,
                height: 1600
            })
        );

        let beyond_cap = dir.path().join("huge-header.jpg");
        std::fs::write(
            &beyond_cap,
            make_jpeg(1600, 900, None, MAX_HEADER_SNIFF_BYTES + 4096),
        )
        .unwrap();
        let mut f2 = std::fs::File::open(&beyond_cap).unwrap();
        assert_eq!(sniff_image_dimensions_from_file(&mut f2), None);
    }
}
