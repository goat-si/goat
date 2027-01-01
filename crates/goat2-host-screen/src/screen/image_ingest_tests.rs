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
