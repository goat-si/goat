use super::*;
use image::{Rgb, RgbImage, Rgba, RgbaImage};

fn png_of(image: DynamicImage) -> Vec<u8> {
    png(&image).unwrap()
}

/// A picture no encoder can shrink much, like a photo.
fn noisy(width: u32, height: u32) -> DynamicImage {
    let mut seed = 0x2545_F491_u32;
    DynamicImage::ImageRgb8(RgbImage::from_fn(width, height, |x, y| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        let base = ((x + y) / 8 % 200) as u8;
        Rgb([
            base.wrapping_add((seed & 31) as u8),
            base,
            (seed >> 8 & 63) as u8,
        ])
    }))
}

fn flat(width: u32, height: u32) -> DynamicImage {
    DynamicImage::ImageRgb8(RgbImage::from_pixel(width, height, Rgb([240, 240, 240])))
}

#[test]
fn sizes_follow_the_long_edge_the_detail_and_the_logical_scale() {
    let auto = IngestOptions::default();
    let high = IngestOptions {
        detail: ImageDetail::High,
        ..auto
    };
    let scaled = |scale, pixels_per_point| IngestOptions {
        scale: Some(scale),
        pixels_per_point,
        ..auto
    };
    for (size, options, wanted) in [
        ((2880, 1800), auto, (1280, 800)),
        ((1800, 2880), auto, (800, 1280)),
        ((2880, 1800), high, (2048, 1280)),
        ((1000, 700), auto, (1000, 700)),
        // The same page at 1x and at 2x gives the same picture.
        ((1440, 900), scaled(0.5, 1.0), (720, 450)),
        ((2880, 1800), scaled(0.5, 2.0), (720, 450)),
        // Never enlarged, and still inside the limit.
        ((400, 300), scaled(2.0, 1.0), (400, 300)),
        ((2880, 1800), scaled(1.0, 2.0), (1280, 800)),
        ((3000, 1), auto, (1280, 1)),
        (
            (2880, 1800),
            IngestOptions {
                max_edge: Some(1568),
                ..high
            },
            (1568, 980),
        ),
    ] {
        assert_eq!(delivered_size(size.0, size.1, &options), wanted, "{size:?}");
    }
}

#[test]
fn a_large_opaque_capture_becomes_a_small_jpeg() {
    let capture = png_of(noisy(2880, 1800));
    let out = ingest(&capture, &IngestOptions::default()).unwrap();
    assert_eq!((out.width, out.height), (1280, 800));
    assert_eq!((out.source_width, out.source_height), (2880, 1800));
    assert_eq!(out.mime_type, "image/jpeg");
    assert!(out.bytes.len() * 4 < capture.len());
    let shown = image::load_from_memory(&out.bytes).unwrap();
    assert_eq!((shown.width(), shown.height()), (1280, 800));
}

#[test]
fn small_transparent_and_explicit_png_images_stay_png() {
    let small = png_of(flat(300, 200));
    let kept = ingest(&small, &IngestOptions::default()).unwrap();
    assert_eq!(kept.bytes, small, "bytes that fit are not touched");
    let again = IngestOptions {
        always_encode: true,
        ..IngestOptions::default()
    };
    let longer = [&small[..], b"and more"].concat();
    assert_eq!(ingest(&longer, &again).unwrap().bytes, small);

    let mut seen_through = noisy(900, 700).to_rgba8();
    seen_through.put_pixel(5, 5, Rgba([0, 0, 0, 10]));
    let transparent = png_of(DynamicImage::ImageRgba8(seen_through));
    assert!(transparent.len() > JPEG_ABOVE_BYTES);
    let out = ingest(&transparent, &IngestOptions::default()).unwrap();
    assert_eq!(out.mime_type, "image/png");

    let explicit = IngestOptions {
        codec: Some(ImageCodec::Png),
        ..IngestOptions::default()
    };
    let out = ingest(&png_of(noisy(1600, 900)), &explicit).unwrap();
    assert_eq!((out.mime_type, out.width), ("image/png", 1280));
}

#[test]
fn a_crop_is_cut_from_the_capture_before_it_is_made_smaller() {
    let mut page = RgbaImage::from_pixel(2000, 1000, Rgba([255, 255, 255, 255]));
    for y in 400..440 {
        for x in 1200..1240 {
            page.put_pixel(x, y, Rgba([200, 0, 0, 255]));
        }
    }
    let capture = png_of(DynamicImage::ImageRgba8(page));
    let options = IngestOptions {
        crop: Some(PixelRect {
            x: 1200,
            y: 400,
            width: 100,
            height: 50,
        }),
        ..IngestOptions::default()
    };
    let out = ingest(&capture, &options).unwrap();
    assert_eq!((out.width, out.height), (100, 50));
    let shown = image::load_from_memory(&out.bytes).unwrap().to_rgb8();
    assert_eq!(shown.get_pixel(39, 39), &Rgb([200, 0, 0]));
    assert_eq!(shown.get_pixel(41, 39), &Rgb([255, 255, 255]));

    let outside = IngestOptions {
        crop: Some(PixelRect {
            x: 1950,
            y: 0,
            width: 100,
            height: 50,
        }),
        ..IngestOptions::default()
    };
    assert_eq!(ingest(&capture, &outside), Err(IngestError::CropOutside));
}

#[test]
fn equal_pixels_share_a_hash_and_one_changed_pixel_does_not() {
    let hash = |image: &DynamicImage| {
        ingest(&png_of(image.clone()), &IngestOptions::default())
            .unwrap()
            .hash
    };
    let first = flat(200, 100);
    let mut second = first.to_rgb8();
    assert_eq!(hash(&first), hash(&flat(200, 100)));
    second.put_pixel(150, 50, Rgb([0, 0, 0]));
    assert_ne!(hash(&first), hash(&DynamicImage::ImageRgb8(second)));
    assert_ne!(hash(&first), hash(&flat(100, 200)));
}

#[test]
fn an_unreadable_capture_is_kept_one_to_one_but_never_cut_or_scaled() {
    let broken = b"\x89PNG\r\n\x1a\nnot an image".to_vec();
    let kept = ingest_or_keep(
        broken.clone(),
        "image/png",
        (640, 480),
        &IngestOptions::default(),
    )
    .unwrap();
    assert_eq!(
        (
            kept.width,
            kept.height,
            kept.source_width,
            kept.source_height
        ),
        (640, 480, 640, 480)
    );
    let scaled = IngestOptions {
        scale: Some(0.5),
        ..IngestOptions::default()
    };
    assert_eq!(
        ingest_or_keep(broken, "image/png", (640, 480), &scaled),
        Err(IngestError::Unreadable)
    );
}

#[test]
fn picture_fingerprint_is_stable_and_sees_every_bit_and_the_length() {
    let shot: Vec<u8> = (0..77u8).map(|b| b.wrapping_mul(31)).collect();
    let base = picture_fingerprint(&shot);
    assert_eq!(base, picture_fingerprint(&shot.clone()));
    for at in 0..shot.len() {
        for bit in 0..8 {
            let mut changed = shot.clone();
            changed[at] ^= 1 << bit;
            assert_ne!(picture_fingerprint(&changed), base, "byte {at} bit {bit}");
        }
    }
    // Zero padding of the last word does not hide a length change.
    assert_ne!(
        picture_fingerprint(&[1, 2, 3]),
        picture_fingerprint(&[1, 2, 3, 0])
    );
    assert_ne!(picture_fingerprint(&[]), picture_fingerprint(&[0]));
}

#[test]
fn jpeg_direct_reencode_and_webp_ingest() {
    let auto = IngestOptions::default();
    let (mut always, mut as_png) = (auto, auto);
    always.always_encode = true;
    (as_png.always_encode, as_png.codec) = (true, Some(ImageCodec::Png));
    let jpg = |img: DynamicImage| jpeg(&img.to_rgb8(), DEFAULT_JPEG_QUALITY).unwrap();
    let webp = |img: DynamicImage| {
        let mut out = Vec::new();
        img.write_to(&mut Cursor::new(&mut out), ImageFormat::WebP)
            .unwrap();
        out
    };
    let check = |raw: &[u8], opts, dims: (u32, u32), mime, pngs| {
        PNG_ENCODE_CALLS.with(|c| c.set(0));
        let o = ingest(raw, &opts).unwrap();
        assert_eq!((o.mime_type, o.width, o.height), (mime, dims.0, dims.1));
        assert!(!o.bytes.ends_with(b"<script>"));
        assert_eq!(o.bytes.starts_with(&[0xFF, 0xD8]), mime == "image/jpeg");
        assert_eq!(PNG_ENCODE_CALLS.with(std::cell::Cell::get), pngs);
    };
    let small_jpg = jpg(flat(300, 200));
    let tail = [&small_jpg[..], b"<script>"].concat();
    check(&tail, always, (300, 200), "image/jpeg", 0);
    check(&jpg(noisy(1280, 800)), always, (1280, 800), "image/jpeg", 0);
    check(&jpg(noisy(2880, 1800)), auto, (1280, 800), "image/jpeg", 0);
    check(&small_jpg, as_png, (300, 200), "image/png", 1);
    let small = webp(flat(300, 200));
    let k = ingest(&small, &auto).unwrap();
    assert!(k.mime_type == "image/webp" && (k.width, k.height) == (300, 200) && k.bytes == small);
    let small_tail = [&small[..], b"<script>"].concat();
    for opts in [always, auto] {
        let cl = ingest(&small_tail, &opts).unwrap();
        assert!(cl.mime_type == "image/png" && !cl.bytes.ends_with(b"<script>"));
    }
    let mut alpha = RgbaImage::from_pixel(120, 80, Rgba([20, 40, 60, 255]));
    alpha.put_pixel(3, 4, Rgba([10, 20, 30, 12]));
    let re = ingest(&webp(DynamicImage::ImageRgba8(alpha)), &always).unwrap();
    let px = image::load_from_memory(&re.bytes).unwrap().to_rgba8();
    assert!(re.mime_type == "image/png" && px.get_pixel(3, 4).0[3] == 12);
    let wide_webp = webp(noisy(2880, 1800));
    assert!(wide_webp.len() > 256 * 1024 && wide_webp.len() < 10 * 1024 * 1024);
    let b = ingest(&wide_webp, &auto).unwrap();
    assert_eq!((b.mime_type, b.width, b.height), ("image/jpeg", 1280, 800));
    assert_eq!((b.source_width, b.source_height), (2880, 1800));
    let mut inflated_riff = small.clone();
    inflated_riff[4..8].copy_from_slice(&(small.len() as u32 + 16).to_le_bytes());
    let mut huff_bomb = Vec::with_capacity(270_025);
    huff_bomb.extend_from_slice(b"RIFF");
    huff_bomb.extend_from_slice(&(270_018u32).to_le_bytes());
    huff_bomb.extend_from_slice(b"WEBPVP8L");
    huff_bomb.extend_from_slice(&(270_005u32).to_le_bytes());
    huff_bomb.extend_from_slice(&[0x2F, 0x0F, 0xC0, 0x03, 0x00, 0x04]);
    huff_bomb.resize(270_026, 0);
    for bad in [
        &b"RIFF\x04\0\0\0WEB"[..],
        b"RIFF\x04\0\0\0WAVE1234",
        b"RIFF\x04\0\0\0WEBP",
        &small[..small.len() / 2],
        &inflated_riff,
        b"RIFF\x10\0\0\0WEBPVP8L\x04\0\0\0\x2f\xff\xff\xff",
        b"RIFF\x16\0\0\0WEBPVP8X\x0a\0\0\0\0\0\0\0\x00\x40\x00\x00\x00\x00",
        b"RIFF\x16\0\0\0WEBPVP8X\x0a\0\0\0\0\0\0\0\x00\x00\x00\x00\x40\x00",
        b"RIFF\x16\0\0\0WEBPVP8X\x0a\0\0\0\0\0\0\0\xff\x3f\x00\xff\x3f\x00",
        b"RIFF\x14\0\0\0WEBPVP8L\x08\0\0\0\x2f\x3f\xdf\xd5\x16\0\0\0",
        b"RIFF\x16\0\0\0WEBPVP8 \x0a\0\0\0\0\0\0\x9d\x01\x2a\x00\x20\x70\x1c",
        b"RIFF\x28\0\0\0WEBPVP8X\x0a\0\0\0\0\0\0\0\0\0\0\0\0\0VP8 \x0a\0\0\0\0\0\0\x9d\x01\x2a\xff\x3f\xff\x3f",
        b"RIFF\x24\0\0\0WEBPVP8X\x0a\0\0\0\x02\0\0\0\0\0\0\0\0\0ANIM\x06\0\0\0\0\0\0\0\0\0",
        b"RIFF\x32\0\0\0WEBPVP8X\x0a\0\0\0\x10\0\0\0\xdf\x15\x00\xdf\x15\x00ALPH\x01\0\0\0\x01\0VP8 \x0a\0\0\0\0\0\0\x9d\x01\x2a\xe0\x15\xe0\x15",
        b"RIFF\x26\0\0\0WEBPVP8X\x0a\0\0\0\0\0\0\0\x6f\x17\x00\x6f\x17\x00VP8L\x08\0\0\0\x2f\x6f\xd7\xdb\x15\0\0\0",
        &huff_bomb,
    ] {
        assert_eq!(validate_webp(bad), None);
        assert_eq!(ingest(bad, &auto), Err(IngestError::Unreadable));
    }
    huff_bomb[25] = 0x00;
    assert_eq!(validate_webp(&huff_bomb), Some(270_026));
    assert_eq!(
        validate_webp(b"RIFF\x32\0\0\0WEBPVP8X\x0a\0\0\0\x10\0\0\0\xdf\x15\x00\xdf\x15\x00ALPH\x01\0\0\0\x00\0VP8 \x0a\0\0\0\0\0\0\x9d\x01\x2a\xe0\x15\xe0\x15"),
        Some(58)
    );
    assert_eq!(
        validate_webp(b"RIFF\x26\0\0\0WEBPVP8X\x0a\0\0\0\x10\0\0\0\x6f\x17\x00\x6f\x17\x00VP8L\x08\0\0\0\x2f\x6f\xd7\xdb\x15\0\0\0"),
        Some(46)
    );
    assert_eq!(
        validate_webp(b"RIFF\x14\0\0\0WEBPVP8L\x08\0\0\0\x2f\x9f\xcf\xe7\x13\0\0\0"),
        Some(28)
    );
}
