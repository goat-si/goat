use super::*;
use std::io::Cursor;

fn held(name: &str, size: (u32, u32), color: [u8; 3]) -> AppImage {
    let mut bytes = Vec::new();
    RgbImage::from_pixel(size.0, size.1, Rgb(color))
        .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
        .expect("png");
    AppImage {
        image_ref: name.into(),
        mime_type: "image/png",
        bytes,
    }
}

const MB: usize = 2 * 1024 * 1024;

#[test]
fn tiles_keep_their_colors_labels_and_order() {
    let mut images = vec![
        held("a", (390, 844), [200, 0, 0]),
        held("b", (768, 1024), [0, 200, 0]),
        held("c", (1280, 720), [0, 0, 200]),
    ];
    let args = json!({"captures": [
        {"imageRef": "a", "label": "mobile"}, {"imageRef": "b", "label": "tablet"},
        {"imageRef": "c", "label": "desktop"}
    ]});
    let out = call(Some(&args), &mut images, MB);
    let v = &out["result"]["v"];
    assert_eq!(images.len(), 4);
    let sheet = images.last().expect("sheet");
    assert_eq!(v["imageRef"], sheet.image_ref.as_str());
    assert_eq!(v["clickable"], false);
    let pixels = image::load_from_memory(&sheet.bytes)
        .expect("reads")
        .to_rgb8();
    assert_eq!(
        (json!(pixels.width()), json!(pixels.height())),
        (v["width"].clone(), v["height"].clone())
    );
    assert!(pixels.width() <= DEFAULT_LONG_EDGE && pixels.height() <= HIGH_DETAIL_LONG_EDGE);
    let cells = v["cells"].as_array().expect("cells");
    for (cell, (label, channel)) in cells
        .iter()
        .zip([("mobile", 0), ("tablet", 1), ("desktop", 2)])
    {
        assert_eq!(cell["label"], label);
        let at = |key: &str| cell[key].as_u64().expect("number") as u32;
        let middle = pixels.get_pixel(at("x") + at("width") / 2, at("y") + at("height") / 2);
        assert!(middle.0[channel] > 150, "{label}: {middle:?}");
        // The label above the tile has ink.
        let band = (at("y") - LABEL_BAND..at("y"))
            .flat_map(|y| (at("x")..at("x") + 40).map(move |x| (x, y)))
            .filter(|(x, y)| pixels.get_pixel(*x, *y).0.iter().all(|c| *c > 200))
            .count();
        assert!(band > 20, "{label}: {band}");
    }
    let text = v.to_string();
    assert!(!text.contains("\"a\"") && !text.contains("\"b\""), "{text}");
}

#[test]
fn many_tall_pictures_stay_inside_the_limits() {
    let names: Vec<String> = (0..16).map(|n| format!("p{n}")).collect();
    let mut images: Vec<AppImage> = names
        .iter()
        .map(|n| held(n, (300, 1200), [90, 90, 90]))
        .collect();
    let captures: Vec<Value> = names.iter().map(|n| json!({"imageRef": n})).collect();
    let out = call(
        Some(&json!({"captures": captures, "columns": 2})),
        &mut images,
        MB,
    );
    let v = &out["result"]["v"];
    assert!(v["height"].as_u64().is_some_and(|h| h <= 2048), "{v}");
    assert!(v["width"].as_u64().is_some_and(|w| w <= 1280), "{v}");
}

#[test]
fn bad_requests_are_refused_and_hold_nothing() {
    let mut images = vec![held("a", (40, 40), [1, 2, 3])];
    for (args, code) in [
        (json!({}), "invalid_argument"),
        (json!({"captures": []}), "invalid_argument"),
        (
            json!({"captures": [{"imageRef": "gone"}]}),
            "stale_reference",
        ),
        (
            json!({"captures": [{"imageRef": "a"}], "columns": 0}),
            "invalid_argument",
        ),
        (
            json!({"captures": [{"imageRef": "a"}], "maxWidth": 9000}),
            "invalid_argument",
        ),
    ] {
        assert_eq!(
            call(Some(&args), &mut images, MB)["error"]["code"],
            code,
            "{args}"
        );
    }
    let small = call(
        Some(&json!({"captures": [{"imageRef": "a"}]})),
        &mut images,
        100,
    );
    assert_eq!(small["error"]["code"], "image_too_large");
    assert_eq!(images.len(), 1);
}

#[test]
fn a_tile_over_the_decode_limit_is_refused() {
    let mut images = vec![held("wide", (16_385, 1), [0, 0, 200])];
    let args = json!({"captures": [{"imageRef": "wide"}]});
    let out = call(Some(&args), &mut images, MB);
    assert_eq!(out["error"]["code"], "invalid_image", "{out}");
    assert_eq!(images.len(), 1);
}

#[test]
fn tiles_share_one_pixel_allowance() {
    // Sixteen full tablet screenshots fit. The third picture at the decode limit does not.
    let sheet =
        |tiles: u64, pixels: u64| (0..tiles).try_fold(0, |total, _| add_pixels(total, pixels));
    assert!(sheet(16, 2_064 * 2_752).is_some());
    assert!(sheet(2, 64_000_000).is_some());
    assert!(sheet(3, 64_000_000).is_none());
}
