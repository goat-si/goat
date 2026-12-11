use super::*;

#[test]
fn flags_and_titles() {
    for s in [
        None,
        Some(""),
        Some("1"),
        Some("TRUE"),
        Some(" on "),
        Some("yes"),
        Some("other"),
    ] {
        assert!(parse_private_mode_flag(s), "expected true for {s:?}");
    }
    for s in ["0", " FALSE ", "off", "No", "  no  "] {
        assert!(
            !parse_private_mode_flag(Some(s)),
            "expected false for {s:?}"
        );
    }
    for t in [
        "Site — Private Browsing",
        "site (Incognito)",
        "Site - InPrivate",
        "[Private Browsing]",
    ] {
        assert!(is_private_browsing_title(t, None));
    }
    for t in ["Private Notes.txt", "Incognito Design Doc"] {
        assert!(!is_private_browsing_title(t, None));
    }
}
#[test]
fn rectangles_and_policy() {
    let r = RedactRect {
        x: -2.0,
        y: 1.0,
        width: 5.0,
        height: 4.0,
    };
    assert_eq!(
        r.clamp_to(10.0, 3.0),
        Some(RedactRect {
            x: 0.0,
            y: 1.0,
            width: 3.0,
            height: 2.0
        })
    );
    let p = DisplayMaskPolicy::default_security(true)
        .with_allowed_pids([4, 2, 4, 0])
        .with_excluded_bundles([" X.Vault ".into(), "bad,entry".into()]);
    assert!(p.should_mask_window(4, Some("COM.APPLE.PASSWORDS")));
    assert!(p.should_mask_window(3, None));
    assert!(!p.should_mask_window(4, None));
    assert_eq!(p.to_driver_env()[0].1, "2,4");
    assert!(!p.to_driver_env()[1].1.contains("bad,entry"));
    assert!(matches!(
        evaluate_capture_privacy(&p, 4, None, Some("X - Incognito"), false),
        CapturePrivacyVerdict::Refused { .. }
    ));
    let disabled = DisplayMaskPolicy::default_security(false).with_allowed_pids([4]);
    assert!(matches!(
        evaluate_capture_privacy(&disabled, 4, None, Some("Normal"), true),
        CapturePrivacyVerdict::Refused {
            code: "privateMode",
            ..
        }
    ));
    assert_eq!(
        evaluate_capture_privacy(&disabled, 4, None, Some("X - Incognito"), false),
        CapturePrivacyVerdict::Allowed
    );
    assert_eq!(p.to_watch_params("w")["watchId"], "w");
}
#[test]
fn secure_tree() {
    let mut state = json!({"elements":[{"role":"AXSecureTextField","value":"secret","value_state":"secret","frame":{"x":2,"y":3,"w":10,"h":4}}, {"role":"AXTextField","value":"visible"}]}).as_object().unwrap().clone();
    assert_eq!(extract_secure_redact_rects(&state).len(), 1);
    assert_eq!(scrub_secure_elements_in_tree(&mut state), 1);
    assert_eq!(state["elements"][0]["value"], "[redacted]");
    assert_eq!(state["elements"][1]["value"], "visible");
}

#[test]
fn excluded_bundles_synced_with_manifest_and_cross_platform_sensitive_apps() {
    assert_eq!(
        DEFAULT_EXCLUDED_MASK_BUNDLES,
        super::super::manifest::excluded_bundle_ids()
    );
    let policy = DisplayMaskPolicy::default_security(false).with_allowed_pids([42]);
    for vault in [
        "com.keepersecurity.passwordmanager",
        "in.sinew.Enpass-Desktop",
        "com.yubico.authenticator",
        "com.yubico.yubioath",
        "com.1password.1password8",
        "com.bitwarden.desktop.helper",
        "org.keepassxc.keepassxc.proxy",
    ] {
        assert!(
            policy.should_mask_window(42, Some(vault)),
            "DisplayMaskPolicy must mask vault app {vault}"
        );
    }
    for id in super::super::manifest::excluded_bundle_ids() {
        assert!(
            policy.should_mask_window(42, Some(id)),
            "DisplayMaskPolicy must mask manifest excluded bundle {id}"
        );
    }
    for sensitive in [
        "com.apple.tccd",
        "com.apple.coreauthd",
        "com.apple.systempreferences",
        "com.lastpass.lastpass",
        "si.goat.desktop.computer-use",
        r"C:\Windows\regedit.exe",
        r"C:\Windows\SystemApps\SecHealthUI.exe",
        "Windows Security",
        "/usr/libexec/gcr-prompter",
        "/usr/bin/gnome-keyring-daemon",
        "polkit",
    ] {
        assert!(
            policy.should_mask_window(42, Some(sensitive)),
            "DisplayMaskPolicy must mask sensitive app {sensitive}"
        );
    }
    assert!(!policy.should_mask_window(42, Some("com.apple.Notes")));
}

#[test]
fn redact_png_blacks_out_exact_retina_2x_region_and_preserves_surroundings() {
    // 100x80 logical window at screen origin (50, 30), captured at 2x Retina (200x160 px).
    let (w, h) = (200u32, 160u32);
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for px in rgba.chunks_exact_mut(4) {
        px.copy_from_slice(&[240, 200, 160, 255]);
    }
    let raw_png = encode_png_rgba(w, h, &rgba).expect("encode test png");
    let rect = RedactRect {
        x: 70.0,
        y: 50.0,
        width: 20.0,
        height: 10.0,
    };
    let redacted = redact_image_bytes(
        &raw_png,
        "image/png",
        &[rect],
        RedactCoordSpace::ScreenPoints {
            window_x: 50.0,
            window_y: 30.0,
            window_width: 100.0,
            window_height: 80.0,
        },
        Some((w, h)),
        4,
    )
    .expect("redaction must succeed");
    assert_eq!(super::super::driver::image_size(&redacted), Some((w, h)));
    let (dw, dh, decoded) = decode_png_rgba(&redacted).expect("decode redacted png");
    assert_eq!((dw, dh), (w, h));
    // Window-local (20,20,20,10) * 2x = [40..80) x [40..60), with 4px margin = [36..84) x [36..64).
    for y in 0..h {
        for x in 0..w {
            let idx = ((y * w + x) * 4) as usize;
            let px = &decoded[idx..idx + 4];
            if (36..84).contains(&x) && (36..64).contains(&y) {
                assert_eq!(
                    px,
                    &[0, 0, 0, 255],
                    "pixel ({x},{y}) inside redacted Retina 2x box must be opaque black"
                );
            } else {
                assert_eq!(
                    px,
                    &[240, 200, 160, 255],
                    "pixel ({x},{y}) outside redacted box must be preserved"
                );
            }
        }
    }
}

#[test]
fn redact_jpeg_blacks_out_exact_downscaled_region_and_preserves_surroundings() {
    // 100x80 logical window captured downscaled to 1.5x (150x120 px).
    let (w, h) = (150u32, 120u32);
    let mut rgb = vec![0u8; (w * h * 3) as usize];
    for px in rgb.chunks_exact_mut(3) {
        px.copy_from_slice(&[220, 40, 40]);
    }
    let raw_jpeg = encode_jpeg_rgb(w, h, &rgb).expect("encode test jpeg");
    assert_eq!(super::super::driver::image_size(&raw_jpeg), Some((w, h)));
    let rect = RedactRect {
        x: 20.0,
        y: 20.0,
        width: 30.0,
        height: 20.0,
    };
    let redacted = redact_image_bytes(
        &raw_jpeg,
        "image/jpeg",
        &[rect],
        RedactCoordSpace::WindowPoints {
            window_width: 100.0,
            window_height: 80.0,
        },
        Some((w, h)),
        4,
    )
    .expect("jpeg redaction must succeed");
    assert_eq!(super::super::driver::image_size(&redacted), Some((w, h)));
    let (dw, dh, decoded) = decode_jpeg_rgb(&redacted).expect("decode redacted jpeg");
    assert_eq!((dw, dh), (w, h));
    // Window-local (20,20,30,20) * 1.5x = [30..75) x [30..60).
    // Because JPEG blackout snaps outward to 8x8 DCT blocks, every pixel in the secret box
    // round-trips as literal (0,0,0) with zero ringing leakage.
    for y in 30..60 {
        for x in 30..75 {
            let idx = ((y * w + x) * 3) as usize;
            let (r, g, b) = (decoded[idx], decoded[idx + 1], decoded[idx + 2]);
            assert_eq!(
                (r, g, b),
                (0, 0, 0),
                "JPEG pixel ({x},{y}) inside secret box must be pure black"
            );
        }
    }
    // Surrounding bright red pixels far from the redacted box remain bright red.
    for (x, y) in [(8u32, 8u32), (135, 105), (8, 105), (135, 8)] {
        let idx = ((y * w + x) * 3) as usize;
        let (r, g, b) = (decoded[idx], decoded[idx + 1], decoded[idx + 2]);
        assert!(
            r >= 180 && g <= 80 && b <= 80,
            "JPEG surrounding pixel ({x},{y}) was corrupted ({r},{g},{b})"
        );
    }
}

#[test]
fn redact_fails_closed_on_corrupt_bytes_invalid_dims_or_bad_rects() {
    let valid_rect = RedactRect {
        x: 10.0,
        y: 10.0,
        width: 20.0,
        height: 10.0,
    };
    let valid_png = encode_png_rgba(40, 40, &vec![255u8; 40 * 40 * 4]).expect("png");
    assert!(matches!(
        redact_image_bytes(
            b"not a png",
            "image/png",
            &[valid_rect],
            RedactCoordSpace::ImagePixels,
            None,
            4,
        ),
        Err(ImageRedactionError::DecodeFailed(_))
    ));
    assert!(matches!(
        redact_image_bytes(
            b"\xff\xd8\xff\xe0corrupt",
            "image/jpeg",
            &[valid_rect],
            RedactCoordSpace::ImagePixels,
            None,
            4,
        ),
        Err(ImageRedactionError::DecodeFailed(_))
    ));
    assert_eq!(
        redact_image_bytes(
            &valid_png,
            "image/webp",
            &[valid_rect],
            RedactCoordSpace::ImagePixels,
            None,
            4,
        ),
        Err(ImageRedactionError::UnsupportedMimeType)
    );
    assert_eq!(
        redact_image_bytes(
            &valid_png,
            "image/png",
            &[valid_rect],
            RedactCoordSpace::WindowPoints {
                window_width: 0.0,
                window_height: 40.0,
            },
            None,
            4,
        ),
        Err(ImageRedactionError::InvalidCoordinateSpace)
    );
    assert_eq!(
        redact_image_bytes(
            &valid_png,
            "image/png",
            &[valid_rect],
            RedactCoordSpace::ImagePixels,
            Some((80, 80)),
            4,
        ),
        Err(ImageRedactionError::DimensionMismatch {
            expected: (80, 80),
            actual: (40, 40),
        })
    );
    assert_eq!(
        redact_image_bytes(
            &valid_png,
            "image/png",
            &[RedactRect {
                x: f64::NAN,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            }],
            RedactCoordSpace::ImagePixels,
            None,
            4,
        ),
        Err(ImageRedactionError::InvalidRect)
    );
}

#[test]
fn secure_elements_cover_cross_platform_password_fields_and_focus() {
    let mut state = json!({
            "elements": [
                {"role": "AXTextField", "subrole": "AXSecureTextField", "value": "p1", "frame": {"x": 1, "y": 2, "w": 10, "h": 5}},
                {"role": "Edit", "is_password": true, "focused": true, "value": "p2", "frame": {"x": 3, "y": 4, "w": 12, "h": 6}},
                {"role": "ROLE_PASSWORD_TEXT", "value": "p3", "frame": {"x": 5, "y": 6, "w": 14, "h": 7}},
                {"role": "AXTextField", "focused": true, "value": "public", "frame": {"x": 7, "y": 8, "w": 16, "h": 8}}
            ]
        })
        .as_object()
        .unwrap()
        .clone();
    assert_eq!(extract_secure_redact_rects(&state).len(), 3);
    assert!(has_focused_secure_element(&state));
    assert_eq!(scrub_secure_elements_in_tree(&mut state), 3);
    assert_eq!(state["elements"][0]["value"], "[redacted]");
    assert_eq!(state["elements"][1]["value"], "[redacted]");
    assert_eq!(state["elements"][2]["value"], "[redacted]");
    assert_eq!(state["elements"][3]["value"], "public");
}

#[test]
fn map_redact_rects_clamps_edges_and_normalizes_negative_dimensions() {
    let mapped = map_redact_rects_to_pixels(
        &[
            RedactRect {
                x: -5.0,
                y: -3.0,
                width: 15.0,
                height: 10.0,
            },
            RedactRect {
                x: 95.0,
                y: 75.0,
                width: -15.0,
                height: -10.0,
            },
        ],
        RedactCoordSpace::WindowPoints {
            window_width: 100.0,
            window_height: 80.0,
        },
        200,
        160,
        4,
    )
    .expect("clamped rects");
    assert_eq!(
        mapped,
        vec![
            PixelRect {
                x0: 0,
                y0: 0,
                x1: 24,
                y1: 18,
            },
            PixelRect {
                x0: 156,
                y0: 126,
                x1: 194,
                y1: 154,
            },
        ]
    );
}

#[test]
fn decode_jpeg_fails_closed_on_16bit_dqt_dc_overflow_without_panicking() {
    // Craft a valid-header Baseline grayscale JPEG (160x8 = 20 MCUs) with 16-bit DQT
    // (pq=1, q[0]=65535) and repeated DC diff = +2047 per MCU so `dc_pred * q[0]` exceeds
    // `i32::MAX` by MCU #17. Must fail closed with DecodeFailed("jpeg_dc_overflow"), never panic.
    let mut jpeg = Vec::new();
    // SOI
    jpeg.extend_from_slice(&[0xFF, 0xD8]);
    // DQT: Pq=1 (16-bit), Tq=0, 64 x 0xFFFF (length = 2 + 1 + 128 = 131 = 0x0083)
    jpeg.extend_from_slice(&[0xFF, 0xDB, 0x00, 0x83, 0x10]);
    for _ in 0..64 {
        jpeg.extend_from_slice(&[0xFF, 0xFF]);
    }
    // SOF0: 8-bit, height=8, width=160 (20 MCUs), 1 component (id=1, 1x1, tq=0)
    jpeg.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x0B, 8, 0, 8, 0, 160, 1, 1, 0x11, 0]);
    // DHT DC0: 1 symbol of length 1 => bit '0' decodes to category 11
    jpeg.extend_from_slice(&[
        0xFF, 0xC4, 0x00, 0x14, 0x00, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 11,
    ]);
    // DHT AC0: 1 symbol of length 1 => bit '0' decodes to EOB (0x00)
    jpeg.extend_from_slice(&[
        0xFF, 0xC4, 0x00, 0x14, 0x10, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x00,
    ]);
    // SOS: 1 component (id=1, td=0, ta=0), Ss=0, Se=63, Ah/Al=0
    jpeg.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x08, 1, 1, 0x00, 0, 63, 0]);
    // Entropy stream: 20 MCUs, each = DC sym 11 (bit 0) + 11 ones (diff=+2047) + AC EOB (bit 0)
    let mut bw = JpegBitWriter::new(jpeg);
    for _ in 0..20 {
        bw.write_bits(0, 1);
        bw.write_bits(0x7FF, 11);
        bw.write_bits(0, 1);
    }
    let mut bytes = bw.finish();
    bytes.extend_from_slice(&[0xFF, 0xD9]);

    let rect = RedactRect {
        x: 0.0,
        y: 0.0,
        width: 16.0,
        height: 8.0,
    };
    assert_eq!(
        redact_image_bytes(
            &bytes,
            "image/jpeg",
            &[rect],
            RedactCoordSpace::ImagePixels,
            Some((160, 8)),
            0,
        ),
        Err(ImageRedactionError::DecodeFailed("jpeg_dc_overflow"))
    );
}
