//! imageMetadata of a screen_run result: what each attached picture is, read from the bytes that are delivered.

use serde_json::{Value, json};

use crate::screen::app_port::AppImage;

/// One entry per attached picture, in the order of the result's image blocks. A tab screenshot the cell returned
/// (`shown`) also gives the part of the page it covers in CSS pixels, and the delivered pixels per CSS pixel.
pub(super) fn image_metadata(images: &[AppImage], shown: Option<&Value>) -> Vec<Value> {
    images
        .iter()
        .map(|image| {
            let mut entry = json!({
                "imageRef": image.image_ref,
                "mimeType": image.mime_type,
                "byteLen": image.bytes.len(),
            });
            if let Some((width, height)) =
                super::screen_run::image_size(image.mime_type, &image.bytes)
            {
                entry["width"] = json!(width.get());
                entry["height"] = json!(height.get());
                let shot = shown.and_then(|value| tab_shot(value, &image.image_ref));
                if let Some((x, y)) = shot.and_then(css_per_pixel) {
                    let covers =
                        |pixels: u32, css: f64| (f64::from(pixels) * css).round().max(1.0) as u64;
                    entry["cssWidth"] = json!(covers(width.get(), x));
                    entry["cssHeight"] = json!(covers(height.get(), y));
                    entry["dpr"] = json!((1000.0 / x).round() / 1000.0);
                }
            }
            entry
        })
        .collect()
}

/// The screenshot object of a browser tab that names the picture, anywhere in the value the cell returned.
fn tab_shot<'a>(value: &'a Value, image_ref: &str) -> Option<&'a Value> {
    match value {
        Value::Array(items) => items.iter().find_map(|item| tab_shot(item, image_ref)),
        Value::Object(map) if map.get("imageRef").and_then(Value::as_str) == Some(image_ref) => {
            map.contains_key("cssWidth").then_some(value)
        }
        Value::Object(map) => map.values().find_map(|item| tab_shot(item, image_ref)),
        _ => None,
    }
}

/// CSS pixels per delivered pixel. It is measured on the delivered picture, unlike the screenshot's own dpr.
fn css_per_pixel(shot: &Value) -> Option<(f64, f64)> {
    let axis = |key: &str| {
        shot["pointsPerPixel"][key]
            .as_f64()
            .filter(|n| n.is_finite() && *n > 0.0)
    };
    Some((axis("x")?, axis("y")?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(image_ref: &str, width: u32, height: u32) -> AppImage {
        let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        bytes.extend_from_slice(&13u32.to_be_bytes());
        bytes.extend_from_slice(b"IHDR");
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        AppImage {
            image_ref: image_ref.into(),
            mime_type: "image/png",
            bytes,
        }
    }

    #[test]
    fn sizes_are_those_of_the_delivered_picture() {
        // A 1280x800 page delivered at 1024x640, whose own dpr was read before the picture was made smaller.
        let shot = json!({
            "imageRef": "a", "width": 1280, "height": 800, "cssWidth": 1280, "cssHeight": 800, "dpr": 1,
            "pointsPerPixel": {"x": 1.25, "y": 1.25},
        });
        let shown = json!({"steps": [{"shot": shot}], "window": {
            "imageRef": "b", "pointsPerPixel": {"x": 1.0, "y": 1.0},
        }});
        let images = [png("a", 1024, 640), png("b", 300, 200), png("c", 10, 20)];
        let entries = image_metadata(&images, Some(&shown));
        assert_eq!(
            entries,
            [
                json!({
                    "imageRef": "a", "mimeType": "image/png", "byteLen": 24, "width": 1024, "height": 640,
                    "cssWidth": 1280, "cssHeight": 800, "dpr": 0.8,
                }),
                // An app window has no CSS pixels, and nothing is known of a picture that was not returned.
                json!({"imageRef": "b", "mimeType": "image/png", "byteLen": 24, "width": 300, "height": 200}),
                json!({"imageRef": "c", "mimeType": "image/png", "byteLen": 24, "width": 10, "height": 20}),
            ]
        );
    }

    #[test]
    fn a_cut_covers_its_own_part_of_the_page() {
        let shown = json!({
            "imageRef": "a", "cssWidth": 1440, "cssHeight": 900, "pointsPerPixel": {"x": 0.5, "y": 0.5},
        });
        let entries = image_metadata(&[png("a", 400, 200)], Some(&shown));
        assert_eq!(
            [
                &entries[0]["cssWidth"],
                &entries[0]["cssHeight"],
                &entries[0]["dpr"]
            ],
            [&json!(200), &json!(100), &json!(2.0)]
        );
    }
}
