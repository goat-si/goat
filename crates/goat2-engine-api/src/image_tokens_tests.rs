use super::*;

fn png(width: u32, height: u32) -> Vec<u8> {
    let mut out = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR".to_vec();
    out.extend(width.to_be_bytes());
    out.extend(height.to_be_bytes());
    out.extend([8, 6, 0, 0, 0]);
    out
}

fn jpeg(width: u16, height: u16) -> Vec<u8> {
    // SOI, an APP0 segment, a Huffman table, a fill byte, then a progressive frame header.
    let mut out = vec![
        0xff, 0xd8, 0xff, 0xe0, 0, 4, 1, 2, 0xff, 0xc4, 0, 3, 9, 0xff,
    ];
    out.extend([0xff, 0xc2, 0, 17, 8]);
    out.extend(height.to_be_bytes());
    out.extend(width.to_be_bytes());
    out
}

fn webp(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = b"RIFF\0\0\0\0WEBP".to_vec();
    out.extend(kind);
    out.extend([0; 4]);
    out.extend(body);
    out
}

#[test]
fn reads_the_size_of_every_supported_format() {
    let want = Some((1280, 720));
    assert_eq!(image_dimensions(&png(1280, 720)), want);
    assert_eq!(image_dimensions(&jpeg(1280, 720)), want);
    let mut gif = b"GIF89a".to_vec();
    gif.extend(1280u16.to_le_bytes());
    gif.extend(720u16.to_le_bytes());
    assert_eq!(image_dimensions(&gif), want);
    // Extended: flags, then width - 1 and height - 1 in 24 bits.
    let extended = webp(b"VP8X", &[0, 0, 0, 0, 0xff, 0x04, 0, 0xcf, 0x02, 0]);
    assert_eq!(image_dimensions(&extended), want);
    let mut lossless = vec![0x2f];
    lossless.extend((1279u32 | (719 << 14)).to_le_bytes());
    assert_eq!(image_dimensions(&webp(b"VP8L", &lossless)), want);
    let mut lossy = vec![0, 0, 0, 0x9d, 0x01, 0x2a];
    lossy.extend(1280u16.to_le_bytes());
    lossy.extend(720u16.to_le_bytes());
    assert_eq!(image_dimensions(&webp(b"VP8 ", &lossy)), want);
}

#[test]
fn cut_or_unknown_headers_have_no_size_and_never_panic() {
    let whole = [
        png(9, 9),
        jpeg(9, 9),
        webp(b"VP8X", &[0; 10]),
        webp(b"VP8L", &[0x2f, 0, 0, 0, 0]),
        webp(b"VP8 ", &[0; 10]),
        b"GIF89a\x01\0\x01\0".to_vec(),
    ];
    for bytes in &whole {
        for end in 0..bytes.len() {
            let _ = image_dimensions(&bytes[..end]);
        }
    }
    for bytes in [&b""[..], b"plain text", b"\xff\xd8\xff\xe0\0\0", &png(0, 5)] {
        assert_eq!(image_dimensions(bytes), None);
        assert_eq!(image_tokens(bytes), MAX_IMAGE_TOKENS);
    }
}

#[test]
fn cost_follows_pixels_and_not_bytes() {
    assert_eq!(vision_tokens(1280, 720), 1_229);
    // The same picture with two megabytes of pixel data costs the same.
    let mut heavy = png(1280, 720);
    heavy.resize(2 * 1024 * 1024, 0xa5);
    assert_eq!(image_tokens(&heavy), 1_229);
    let from_base64_text = heavy.len().div_ceil(3) * 4 / 4;
    assert!(from_base64_text > 600_000);
}

#[test]
fn cost_is_bounded_for_any_size() {
    assert_eq!(vision_tokens(1, 1), 1);
    assert_eq!(vision_tokens(200, 200), 54);
    assert_eq!(vision_tokens(3840, 2160), MAX_IMAGE_TOKENS);
    assert_eq!(vision_tokens(720, 1280), vision_tokens(1280, 720));
    assert_eq!(vision_tokens(u32::MAX, u32::MAX), MAX_IMAGE_TOKENS);
    // A long thin image is scaled by its long edge.
    assert_eq!(vision_tokens(u32::MAX, 1), 3);
}
