use super::*;

/// What a browser answers for a picture of width x height with this many pixels per CSS pixel.
fn capture(width: u32, height: u32, dpr: f64) -> Value {
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_fn(width, height, |x, y| image::Rgb([x as u8, y as u8, 90]))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    json!({
        "base64": base64::engine::general_purpose::STANDARD.encode(png.into_inner()),
        "pixelWidth": width, "pixelHeight": height,
        "cssWidth": f64::from(width) / dpr, "cssHeight": f64::from(height) / dpr, "dpr": dpr,
    })
}

fn stored(value: &Value, args: Value) -> Value {
    let options = parse_shot(&args).unwrap();
    store_screenshot_image(
        value,
        &Mutex::new(Vec::new()),
        8 * 1024 * 1024,
        "obs".into(),
        1,
        &options,
    )
    .unwrap()
    .meta
}

#[test]
fn dpr_is_that_of_the_picture_the_cell_gets() {
    for (capture, args) in [
        (capture(2880, 1800, 2.0), json!({})),
        (capture(2880, 1800, 2.0), json!({"scale": 0.5})),
        (capture(800, 600, 1.0), json!({"scale": 0.25})),
        (capture(800, 600, 1.0), json!({})),
    ] {
        let meta = stored(&capture, args.clone());
        let number = |key: &str| meta[key].as_f64().unwrap();
        let delivered = number("width") / number("cssWidth");
        assert!((number("dpr") - delivered).abs() < 0.002, "{args}: {meta}");
        assert_eq!(meta["dpr"], meta["scale"], "{args}: {meta}");
    }
    // The browser window went to a screen with another ratio between two captures: nothing is remembered.
    for dpr in [2.0, 1.0, 1.5] {
        assert_eq!(stored(&capture(600, 300, dpr), json!({}))["dpr"], dpr);
    }
}

#[test]
fn dpr_follows_a_smaller_picture_of_a_crop_and_of_a_pinch_zoomed_page() {
    // 400 x 300 CSS pixels of a 1440 x 900 page at two pixels each, delivered at half size.
    let mut crop = capture(800, 600, 2.0);
    for (key, number) in [
        ("sourceWidth", 2880),
        ("sourceHeight", 1800),
        ("sourceCssWidth", 1440),
        ("sourceCssHeight", 900),
        ("cropX", 200),
        ("cropY", 100),
    ] {
        crop[key] = json!(number);
    }
    let region = json!({"crop": {"x": 100, "y": 50, "width": 400, "height": 300}, "scale": 0.5});
    let meta = stored(&crop, region);
    assert_eq!(meta["width"], 200, "{meta}");
    assert_eq!(meta["dpr"], 0.5, "{meta}");
    // Pinch zoomed twofold: four capture pixels per CSS pixel, while the ratio of the page stays two.
    let mut pinched = capture(2880, 1800, 2.0);
    pinched["cssWidth"] = json!(720);
    pinched["cssHeight"] = json!(450);
    pinched["pageScaleFactor"] = json!(2);
    pinched["visualViewport"] =
        json!({"offsetX": 0, "offsetY": 0, "scale": 2, "width": 720, "height": 450});
    let meta = stored(&pinched, json!({"scale": 0.5}));
    let shrunk = meta["width"].as_f64().unwrap() / 2880.0;
    assert!(
        (meta["dpr"].as_f64().unwrap() - 2.0 * shrunk).abs() < 0.001,
        "{meta}"
    );
}
