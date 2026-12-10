use super::*;
use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
use std::io::Cursor;

fn sample(format: ImageFormat) -> Vec<u8> {
    let image = DynamicImage::ImageRgba8(RgbaImage::from_pixel(20, 20, Rgba([255, 255, 255, 255])));
    let mut bytes = Cursor::new(Vec::new());
    if format == ImageFormat::Jpeg {
        DynamicImage::ImageRgb8(image.to_rgb8())
            .write_to(&mut bytes, format)
            .unwrap();
    } else {
        image.write_to(&mut bytes, format).unwrap();
    }
    bytes.into_inner()
}

#[test]
fn outward_scaled_mask_and_invalid_inputs() {
    let png = sample(ImageFormat::Png);
    let rect = MaskRect {
        x: 1.1,
        y: 2.1,
        width: 2.1,
        height: 2.1,
    };
    let result = mask_png(&png, &[rect], 2.0).unwrap();
    let image = image::load_from_memory(&result).unwrap().to_rgba8();
    for y in 4..9 {
        for x in 2..7 {
            assert_eq!(image.get_pixel(x, y).0, [128, 128, 128, 255]);
        }
    }
    assert_eq!(image.get_pixel(0, 0).0, [255, 255, 255, 255]);
    assert!(
        mask_png(
            &png,
            &[MaskRect {
                x: f64::NAN,
                ..rect
            }],
            1.0
        )
        .is_err()
    );
    assert!(mask_png(b"garbage", &[], 1.0).is_err());
}

#[test]
fn jpeg_round_trip_masks() {
    let jpeg = sample(ImageFormat::Jpeg);
    let rect = MaskRect {
        x: 2.0,
        y: 2.0,
        width: 14.0,
        height: 14.0,
    };
    let result = mask_jpeg(&jpeg, &[rect], 1.0, 95).unwrap();
    let image = image::load_from_memory(&result).unwrap().to_rgb8();
    assert!(
        image
            .get_pixel(8, 8)
            .0
            .iter()
            .all(|v| (i16::from(*v) - 128).abs() <= 5)
    );
}

#[test]
fn whole_frame_and_invalid_geometry() {
    let png = sample(ImageFormat::Png);
    let result = mask_all(&png).unwrap();
    assert!(
        image::load_from_memory(&result)
            .unwrap()
            .to_rgba8()
            .pixels()
            .all(|p| p.0 == [128, 128, 128, 255])
    );
    assert!(mask_png(&png, &[], 0.0).is_err());
    assert!(
        mask_png(
            &png,
            &[MaskRect {
                x: -1.0,
                y: 0.0,
                width: 1.0,
                height: 1.0
            }],
            1.0
        )
        .is_err()
    );
    assert!(mask_jpeg(b"invalid", &[], 1.0, 90).is_err());
}
