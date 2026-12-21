use super::*;

fn make_red_png_base64(width: u32, height: u32) -> String {
    let mut img = image::RgbaImage::new(width, height);
    for pixel in img.pixels_mut() {
        *pixel = image::Rgba([255, 0, 0, 255]);
    }
    let mut out = Vec::new();
    PngEncoder::new(&mut out)
        .write_image(img.as_raw(), width, height, image::ExtendedColorType::Rgba8)
        .unwrap();
    base64::engine::general_purpose::STANDARD.encode(out)
}

fn base_reply(b64: &str) -> PhoneReply {
    PhoneReply {
        value: json!({
            "locked": false,
            "secureScreenDetected": false,
            "privacyCurtainActive": false,
            "hasPasswordField": true,
            "viewportWidth": 100.0,
            "viewportHeight": 200.0,
            "maskedRegions": [{ "x": 10.0, "y": 50.0, "width": 80.0, "height": 20.0 }],
            "elements": [
                {
                    "elementRef": { "snapshotId": "snap_1", "refId": "@e1" },
                    "role": "static_text",
                    "label": "Sign in",
                    "value": "Sign in",
                    "bounds": { "x": 10.0, "y": 10.0, "width": 80.0, "height": 20.0 },
                    "enabled": true,
                    "isSecure": false
                },
                {
                    "elementRef": { "snapshotId": "snap_1", "refId": "@e2" },
                    "role": "secure_text_field",
                    "label": "Password",
                    "value": null,
                    "bounds": { "x": 10.0, "y": 50.0, "width": 80.0, "height": 20.0 },
                    "enabled": true,
                    "isSecure": true
                }
            ],
            "screenshotBase64": b64,
        }),
        effect: Effect::NotSent,
        image: None,
    }
}

#[test]
fn phone_observe_image_allows_tier_b_redacted_png_and_blocks_tier_a_curtain() {
    let b64 = make_red_png_base64(200, 400);
    let clear = CurtainSnapshot {
        active: false,
        epoch: 7,
    };

    let mut ok_reply = base_reply(&b64);
    attach_observe_image(&mut ok_reply, true, clear, clear, 512 * 1024).unwrap();
    assert_eq!(ok_reply.value["imageIncluded"], json!(true));
    assert_eq!(ok_reply.value["tierBRedacted"], json!(true));
    let image = ok_reply.image.expect("Tier-B redacted PNG attached");
    assert_eq!(image.mime_type, "image/png");
    let decoded = image::load_from_memory(&image.bytes).unwrap().into_rgba8();
    assert_eq!(*decoded.get_pixel(100, 120), image::Rgba([0, 0, 0, 255]));
    assert_eq!(*decoded.get_pixel(100, 40), image::Rgba([255, 0, 0, 255]));

    for (field, val) in [
        ("locked", json!(true)),
        ("secureScreenDetected", json!(true)),
        ("privacyCurtainActive", json!(true)),
    ] {
        let mut blocked = base_reply(&b64);
        blocked.value[field] = val;
        attach_observe_image(&mut blocked, true, clear, clear, 512 * 1024).unwrap();
        assert_eq!(
            blocked.value["imageIncluded"],
            json!(false),
            "Tier-A {field}=true must withhold pixels"
        );
        assert!(blocked.image.is_none());
    }
    let mut curtain_active = base_reply(&b64);
    attach_observe_image(
        &mut curtain_active,
        true,
        clear,
        CurtainSnapshot {
            active: true,
            epoch: 8,
        },
        512 * 1024,
    )
    .unwrap();
    assert_eq!(curtain_active.value["imageIncluded"], json!(false));
    assert!(curtain_active.image.is_none());

    let mut uncovered = base_reply(&b64);
    uncovered.value["maskedRegions"] =
        json!([{ "x": 10.0, "y": 50.0, "width": 20.0, "height": 20.0 }]);
    attach_observe_image(&mut uncovered, true, clear, clear, 512 * 1024).unwrap();
    assert_eq!(uncovered.value["imageIncluded"], json!(false));
    assert!(uncovered.image.is_none());

    let mut no_flag = base_reply(&b64);
    no_flag.value["hasPasswordField"] = json!(false);
    attach_observe_image(&mut no_flag, true, clear, clear, 512 * 1024).unwrap();
    assert_eq!(no_flag.value["imageIncluded"], json!(false));
    assert!(no_flag.image.is_none());

    let mut no_viewport = base_reply(&b64);
    no_viewport
        .value
        .as_object_mut()
        .unwrap()
        .remove("viewportWidth");
    no_viewport
        .value
        .as_object_mut()
        .unwrap()
        .remove("viewportHeight");
    attach_observe_image(&mut no_viewport, true, clear, clear, 512 * 1024).unwrap();
    assert_eq!(no_viewport.value["imageIncluded"], json!(false));
    assert!(no_viewport.image.is_none());

    let mut empty_els_with_regions = base_reply(&b64);
    empty_els_with_regions.value["elements"] = json!([]);
    attach_observe_image(&mut empty_els_with_regions, true, clear, clear, 512 * 1024).unwrap();
    assert_eq!(empty_els_with_regions.value["imageIncluded"], json!(true));
    assert_eq!(empty_els_with_regions.value["tierBRedacted"], json!(true));
    let empty_img = empty_els_with_regions.image.expect("host-redacted png");
    let empty_dec = image::load_from_memory(&empty_img.bytes)
        .unwrap()
        .into_rgba8();
    assert_eq!(*empty_dec.get_pixel(100, 120), image::Rgba([0, 0, 0, 255]));

    let mut pw_true_no_regions = base_reply(&b64);
    pw_true_no_regions.value["elements"] = json!([]);
    pw_true_no_regions.value["maskedRegions"] = json!([]);
    attach_observe_image(&mut pw_true_no_regions, true, clear, clear, 512 * 1024).unwrap();
    assert_eq!(pw_true_no_regions.value["imageIncluded"], json!(false));
    assert!(pw_true_no_regions.image.is_none());

    let mut pw_false_with_regions = base_reply(&b64);
    pw_false_with_regions.value["elements"] = json!([]);
    pw_false_with_regions.value["hasPasswordField"] = json!(false);
    attach_observe_image(&mut pw_false_with_regions, true, clear, clear, 512 * 1024).unwrap();
    assert_eq!(pw_false_with_regions.value["imageIncluded"], json!(false));
    assert!(pw_false_with_regions.image.is_none());

    let mut malformed_els = base_reply(&b64);
    malformed_els.value["elements"] = json!([]);
    malformed_els.value["hasPasswordField"] = json!(false);
    malformed_els.value["maskedRegions"] = json!([]);
    malformed_els.value["elementsMalformed"] = json!(true);
    attach_observe_image(&mut malformed_els, true, clear, clear, 512 * 1024).unwrap();
    assert_eq!(malformed_els.value["imageIncluded"], json!(false));
    assert!(malformed_els.image.is_none());
}

fn make_android_premasked_png_base64(
    width: u32,
    height: u32,
    gray_rect: (u32, u32, u32, u32),
) -> String {
    let mut img = image::RgbaImage::new(width, height);
    for (x, y, pixel) in img.enumerate_pixels_mut() {
        if x >= gray_rect.0 && x < gray_rect.2 && y >= gray_rect.1 && y < gray_rect.3 {
            *pixel = image::Rgba([0x80, 0x80, 0x80, 255]);
        } else {
            *pixel = image::Rgba([255, 0, 0, 255]);
        }
    }
    let mut out = Vec::new();
    PngEncoder::new(&mut out)
        .write_image(img.as_raw(), width, height, image::ExtendedColorType::Rgba8)
        .unwrap();
    base64::engine::general_purpose::STANDARD.encode(out)
}

#[test]
fn tier_b_android_premasked_gray_png_requires_trusted_viewport_contract_and_preserves_valid_masks()
{
    let clear = CurtainSnapshot {
        active: false,
        epoch: 3,
    };
    let b64_premasked = make_android_premasked_png_base64(200, 400, (10, 50, 90, 70));

    for extra in [
        json!({ "viewport_width": 200.0, "viewport_height": 400.0 }),
        json!({ "geometry": { "pointWidth": 200.0, "pointHeight": 400.0 } }),
        json!({ "coordinateSpace": "pixels" }),
        json!({ "boundsInPixels": true }),
    ] {
        let mut android_ok = base_reply(&b64_premasked);
        let obj = android_ok.value.as_object_mut().unwrap();
        obj.remove("viewportWidth");
        obj.remove("viewportHeight");
        obj.insert("platform".into(), json!("physical_android"));
        for (k, v) in extra.as_object().unwrap() {
            obj.insert(k.clone(), v.clone());
        }
        attach_observe_image(&mut android_ok, true, clear, clear, 512 * 1024).unwrap();
        assert_eq!(android_ok.value["imageIncluded"], json!(true), "{extra}");
        assert_eq!(android_ok.value["tierBRedacted"], json!(true), "{extra}");
        let img = android_ok
            .image
            .expect("Android pre-masked Tier-B PNG kept");
        let dec = image::load_from_memory(&img.bytes).unwrap().into_rgba8();
        assert_eq!(*dec.get_pixel(50, 60), image::Rgba([0, 0, 0, 255]));
        assert_eq!(*dec.get_pixel(50, 20), image::Rgba([255, 0, 0, 255]));
    }

    for plat in [
        Some("physical_android"),
        Some("android_emulator"),
        Some("physical_ios"),
        Some("ios_simulator"),
        None,
    ] {
        let mut no_vp = base_reply(&b64_premasked);
        let obj = no_vp.value.as_object_mut().unwrap();
        obj.remove("viewportWidth");
        obj.remove("viewportHeight");
        if let Some(p) = plat {
            obj.insert("platform".into(), json!(p));
        }
        obj["elements"].as_array_mut().unwrap().push(json!({
            "elementRef": { "snapshotId": "snap_1", "refId": "@e3" },
            "role": "button",
            "label": "Submit",
            "value": null,
            "bounds": { "x": 0.0, "y": 350.0, "width": 200.0, "height": 50.0 },
            "enabled": true,
            "isSecure": false
        }));
        attach_observe_image(&mut no_vp, true, clear, clear, 512 * 1024).unwrap();
        assert_eq!(
            no_vp.value["imageIncluded"],
            json!(false),
            "platform {plat:?} without explicit viewport/scale contract must fail closed"
        );
        assert!(no_vp.image.is_none());
    }

    let b64_unmasked = make_red_png_base64(200, 400);
    let mut android_contradictory = base_reply(&b64_premasked);
    let obj = android_contradictory.value.as_object_mut().unwrap();
    obj.insert("platform".into(), json!("physical_android"));
    obj.insert("scaleFactor".into(), json!(3.0));
    attach_observe_image(&mut android_contradictory, true, clear, clear, 512 * 1024).unwrap();
    assert_eq!(android_contradictory.value["imageIncluded"], json!(false));
    assert!(android_contradictory.image.is_none());

    let mut bad_coord_space = base_reply(&b64_premasked);
    let obj = bad_coord_space.value.as_object_mut().unwrap();
    obj.remove("viewportWidth");
    obj.remove("viewportHeight");
    obj.insert("coordinateSpace".into(), json!("unknown"));
    attach_observe_image(&mut bad_coord_space, true, clear, clear, 512 * 1024).unwrap();
    assert_eq!(bad_coord_space.value["imageIncluded"], json!(false));
    assert!(bad_coord_space.image.is_none());

    let b64_hiscale = make_red_png_base64(600, 1200);
    let mut hiscale = base_reply(&b64_hiscale);
    hiscale.value["maskedRegions"] =
        json!([{ "x": 10.9, "y": 50.9, "width": 78.2, "height": 18.2 }]);
    attach_observe_image(&mut hiscale, true, clear, clear, 512 * 1024).unwrap();
    assert_eq!(hiscale.value["imageIncluded"], json!(true));
    let hi_img = hiscale.image.expect("high-scale redacted PNG");
    let hi_dec = image::load_from_memory(&hi_img.bytes).unwrap().into_rgba8();
    assert_eq!(*hi_dec.get_pixel(60, 300), image::Rgba([0, 0, 0, 255]));
    assert_eq!(*hi_dec.get_pixel(539, 419), image::Rgba([0, 0, 0, 255]));

    let mut oob = base_reply(&b64_unmasked);
    oob.value["maskedRegions"] = json!([
        { "x": 10.0, "y": 50.0, "width": 80.0, "height": 20.0 },
        { "x": 500.0, "y": 50.0, "width": 20.0, "height": 20.0 }
    ]);
    attach_observe_image(&mut oob, true, clear, clear, 512 * 1024).unwrap();
    assert_eq!(oob.value["imageIncluded"], json!(false));
    assert!(oob.image.is_none());

    let mut mismatch = base_reply(&b64_unmasked);
    mismatch.value["scaleFactor"] = json!(3.0);
    attach_observe_image(&mut mismatch, true, clear, clear, 512 * 1024).unwrap();
    assert_eq!(mismatch.value["imageIncluded"], json!(false));
    assert!(mismatch.image.is_none());

    let b64_1000 = make_red_png_base64(1000, 1000);
    let mut subtle_drift = base_reply(&b64_1000);
    subtle_drift.value["viewportWidth"] = json!(1000.0);
    subtle_drift.value["viewportHeight"] = json!(1000.0);
    subtle_drift.value["scaleFactor"] = json!(0.96);
    subtle_drift.value["maskedRegions"] =
        json!([{ "x": 800.0, "y": 50.0, "width": 100.0, "height": 20.0 }]);
    subtle_drift.value["elements"][1]["bounds"] =
        json!({ "x": 800.0, "y": 50.0, "width": 100.0, "height": 20.0 });
    attach_observe_image(&mut subtle_drift, true, clear, clear, 512 * 1024).unwrap();
    assert_eq!(subtle_drift.value["imageIncluded"], json!(false));
    assert!(subtle_drift.image.is_none());

    for bad_meta in [
        json!({ "coordinateSpace": "points", "boundsInPixels": true }),
        json!({ "coordinateSpace": "pixels", "coordinate_space": "points" }),
        json!({ "boundsInPixels": true, "bounds_in_pixels": false }),
        json!({ "geometry": { "pointWidth": 100.0, "pointHeight": 200.0, "width": 200.0, "height": 400.0 } }),
    ] {
        let mut conflict = base_reply(&b64_premasked);
        let obj = conflict.value.as_object_mut().unwrap();
        obj.remove("viewportWidth");
        obj.remove("viewportHeight");
        for (k, v) in bad_meta.as_object().unwrap() {
            obj.insert(k.clone(), v.clone());
        }
        attach_observe_image(&mut conflict, true, clear, clear, 512 * 1024).unwrap();
        assert_eq!(
            conflict.value["imageIncluded"],
            json!(false),
            "contradictory metadata must fail closed: {bad_meta}"
        );
        assert!(conflict.image.is_none());
    }
}

#[test]
fn attach_observe_coordinate_metadata_surfaces_logical_viewport_and_resized_image_dims() {
    let clear = CurtainSnapshot {
        active: false,
        epoch: 1,
    };

    // 1. Explicit logical viewport (393x852) + full-res 3x screenshot (1179x2556).
    let full_b64 = make_red_png_base64(393, 852);
    let mut reply = PhoneReply {
        value: json!({
            "locked": false,
            "secureScreenDetected": false,
            "privacyCurtainActive": false,
            "viewportWidth": 393.0,
            "viewportHeight": 852.0,
            "elements": [],
            "screenshotBase64": full_b64,
        }),
        effect: Effect::NotSent,
        image: None,
    };
    attach_observe_image(&mut reply, true, clear, clear, 512 * 1024).unwrap();
    attach_observe_coordinate_metadata(&mut reply.value, reply.image.as_ref());
    assert_eq!(
        reply.value["viewport"],
        json!({ "width": 393.0, "height": 852.0 })
    );
    assert_eq!(reply.value["coordinateSpace"], json!("logical"));
    assert_eq!(reply.value["imageWidth"], json!(393));
    assert_eq!(reply.value["imageHeight"], json!(852));

    // 2. Resized/reencoded screenshot: imageWidth/imageHeight reflect the actual downscaled JPEG
    // dimensions while viewport stays in logical device points (393x852).
    let mut noisy = image::RgbaImage::new(393, 852);
    for (x, y, px) in noisy.enumerate_pixels_mut() {
        let v = ((x.wrapping_mul(31) ^ y.wrapping_mul(17)) & 0xFF) as u8;
        *px = image::Rgba([v, v.wrapping_add(73), v.wrapping_add(149), 255]);
    }
    let mut noisy_png = Vec::new();
    PngEncoder::new(&mut noisy_png)
        .write_image(noisy.as_raw(), 393, 852, image::ExtendedColorType::Rgba8)
        .unwrap();
    let noisy_b64 = base64::engine::general_purpose::STANDARD.encode(&noisy_png);
    let mut resized_reply = PhoneReply {
        value: json!({
            "locked": false,
            "secureScreenDetected": false,
            "privacyCurtainActive": false,
            "viewportWidth": 393.0,
            "viewportHeight": 852.0,
            "elements": [],
            "screenshotBase64": noisy_b64,
        }),
        effect: Effect::NotSent,
        image: None,
    };
    // Tight budget forces JPEG downscale (< 393x852).
    attach_observe_image(&mut resized_reply, true, clear, clear, 18 * 1024).unwrap();
    attach_observe_coordinate_metadata(&mut resized_reply.value, resized_reply.image.as_ref());
    assert_eq!(resized_reply.value["imageReencoded"], json!(true));
    assert_eq!(
        resized_reply.value["viewport"],
        json!({ "width": 393.0, "height": 852.0 })
    );
    assert_eq!(resized_reply.value["coordinateSpace"], json!("logical"));
    let iw = resized_reply.value["imageWidth"].as_u64().unwrap();
    let ih = resized_reply.value["imageHeight"].as_u64().unwrap();
    assert!(
        iw > 0 && iw < 393,
        "expected downscaled imageWidth, got {iw}"
    );
    assert!(
        ih > 0 && ih < 852,
        "expected downscaled imageHeight, got {ih}"
    );

    // 3. Fallback from pixel dims + scaleFactor when explicit viewportWidth/Height are absent.
    let mut scaled_val = json!({
        "screenWidthPx": 1170,
        "screenHeightPx": 2532,
        "scaleFactor": 3.0,
        "elements": []
    });
    attach_observe_coordinate_metadata(&mut scaled_val, None);
    assert_eq!(
        scaled_val["viewport"],
        json!({ "width": 390.0, "height": 844.0 })
    );
    assert_eq!(scaled_val["coordinateSpace"], json!("logical"));

    // 4. Fallback from root-origin element bounds when viewport/scale fields are absent.
    let mut root_el_val = json!({
        "elements": [
            {
                "role": "window",
                "bounds": { "x": 0.0, "y": 0.0, "width": 390.0, "height": 844.0 }
            }
        ]
    });
    attach_observe_coordinate_metadata(&mut root_el_val, None);
    assert_eq!(
        root_el_val["viewport"],
        json!({ "width": 390.0, "height": 844.0 })
    );
    assert_eq!(root_el_val["coordinateSpace"], json!("logical"));
}
