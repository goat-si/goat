use super::super::test_support::fake_png as minimal_png;
use super::*;
use axum::extract::Query;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// #6553: every way expo-device-hub 0.19.1 drops its Android list makes GOAT list adb itself, so a running
/// emulator on the configured adb server shows booted under its serial.
#[test]
fn any_android_discovery_failure_of_the_hub_lists_adb_directly() {
    let entry = |message: &str| HubErrorEntry {
        message: message.to_owned(),
        error: Some("adb: failed to start daemon".to_owned()),
    };
    for message in [
        "[android-utils] Failed to run `avdmanager list avd`:",
        "[android-utils] Failed to run `adb devices -l`:",
        "[android-utils] Failed to read getprop for emulator-5690:",
        "[android-utils] Failed to read AVD name for emulator-5690:",
        "[android-utils] Failed to list devices:",
    ] {
        assert!(needs_own_adb_listing(&[entry(message)]), "{message}");
    }
    assert!(!needs_own_adb_listing(&[]));
    assert!(!needs_own_adb_listing(&[entry(
        "[apple-utils] Failed to run `xcrun simctl list devices`"
    )]));
}

/// #6582: when the hub fails `avdmanager list avd` and GOAT could not find `avdmanager`
/// anywhere, host status details name `avdmanager` and the places tried.
#[test]
fn hub_avdmanager_failure_reports_missing_avdmanager_places_tried() {
    let discovery = super::super::android_env::AndroidSdkDiscovery {
        sdk: Some(super::super::android_env::AndroidSdkInfo {
            root: PathBuf::from("/Users/studio/Library/Android/sdk"),
            adb: PathBuf::from("/Users/studio/Library/Android/sdk/platform-tools/adb"),
            emulator: Some(PathBuf::from(
                "/Users/studio/Library/Android/sdk/emulator/emulator",
            )),
            avdmanager: None,
            has_sdk_root: true,
        }),
        env_hints: vec![
            (
                "ANDROID_HOME",
                Some(PathBuf::from("/Users/studio/Library/Android/sdk")),
            ),
            ("ANDROID_SDK_ROOT", None),
        ],
        adb_tried: Vec::new(),
        emulator_tried: Vec::new(),
        avdmanager_tried: vec![
            PathBuf::from("/Users/studio/Library/Android/sdk/cmdline-tools/latest/bin/avdmanager"),
            PathBuf::from("/opt/homebrew/bin/avdmanager"),
        ],
        path_dir_count: 2,
        platform: "macos",
    };
    let hub_errors = vec![HubErrorEntry {
        message: "[android-utils] Failed to run `avdmanager list avd`:".to_owned(),
        error: Some("spawn avdmanager ENOENT".to_owned()),
    }];
    let mut details = Vec::new();
    append_missing_android_tool_details(&hub_errors, true, true, &discovery, &mut details);
    let joined = details.join("\n");
    assert!(joined.contains("avdmanager"), "{joined}");
    assert!(
        joined.contains("/opt/homebrew/bin/avdmanager"),
        "must include Homebrew path tried: {joined}"
    );
}

#[test]
fn validate_udid_enforces_strict_identifier_charset() {
    assert!(validate_udid("192.168.1.5:4321").is_ok());
    assert!(validate_udid("[::1]:5555").is_ok());
    for bad in ["[::1]:0", "[not-ipv6]:5555", "[::1]:5555;sh"] {
        assert!(validate_udid(bad).is_err());
    }
    for bad in [
        ".hidden",
        "_hidden",
        "a..b",
        "a::b",
        "a:",
        "",
        "-flag",
        "abc; rm -rf /",
        "../etc/passwd",
        "id with space",
    ] {
        assert!(validate_udid(bad).is_err(), "{bad}");
    }
    assert!(validate_udid("A1B2C3D4-E5F6-7890-ABCD-EF1234567890").is_ok());
    assert!(validate_udid("emulator-5554").is_ok());
}
#[test]
fn extract_png_and_dimensions_parse_valid_and_wrapped_payloads() {
    let png = minimal_png(390, 844);
    assert_eq!(extract_png(&png), Some(png.as_slice()));
    assert_eq!(png_dimensions(&png), Some((390, 844)));
    let wrapped = [
        b"WARNING: multiple displays\n".as_slice(),
        &png,
        b"trailing noise",
    ]
    .concat();
    let extracted = extract_png(&wrapped).expect("extract wrapped png");
    assert_eq!(extracted, png.as_slice());
    assert_eq!(png_dimensions(extracted), Some((390, 844)));
    assert_eq!(extract_png(&png[..png.len() - 2]), None);
    assert_eq!(png_dimensions(&png[..16]), None);
}
#[tokio::test]
async fn mock_hub_list_boot_attach_and_screenshot_fallback() {
    let attach_hits = Arc::new(AtomicUsize::new(0));
    let attach_hits_clone = attach_hits.clone();
    let shot_png = minimal_png(120, 240);
    let shot_png_clone = shot_png.clone();
    let app = Router::new()
        .route(
            "/api/devices",
            get(|| async {
                Json(json!({
                    "simulators": [{
                        "id": "SIM-1234",
                        "name": "iPhone 16 Pro",
                        "version": "iOS 26.0",
                        "platform": "ios",
                        "booted": false,
                        "physical": false
                    }],
                    "emulators": [],
                    "errors": []
                }))
            }),
        )
        .route(
            "/api/devices/boot",
            post(|| async { Json(json!({ "ok": true, "id": "SIM-1234" })) }),
        )
        .route(
            "/vendor/serve-sim/grid/api/start",
            post(move || {
                let hits = attach_hits_clone.clone();
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    Json(json!({ "ok": true }))
                }
            }),
        )
        .route(
            "/vendor/serve-sim/api/screenshot",
            post(move |Query(params): Query<HashMap<String, String>>| {
                let png = shot_png_clone.clone();
                async move {
                    if params.get("device").map(String::as_str) == Some("FALLBACK-SIM") {
                        (StatusCode::INTERNAL_SERVER_ERROR, Vec::<u8>::new())
                    } else {
                        (StatusCode::OK, png)
                    }
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let origin = format!("http://{addr}");
    let http = reqwest::Client::new();
    let listed = list_devices(&http, &origin, "local", true, false)
        .await
        .unwrap();
    assert_eq!(listed.devices.len(), 1);
    assert_eq!(listed.devices[0].id, "SIM-1234");
    let booted_id = boot_device(&http, &origin, "local", &listed.devices[0])
        .await
        .unwrap();
    assert_eq!(booted_id, "SIM-1234");
    assert_eq!(attach_hits.load(Ordering::SeqCst), 1);
    attach_device(&http, &origin, &listed.devices[0])
        .await
        .unwrap();
    assert_eq!(attach_hits.load(Ordering::SeqCst), 2);
    let shot = screenshot(&http, &origin, &listed.devices[0])
        .await
        .unwrap();
    assert_eq!(shot.mime_type, "image/png");
    assert_eq!((shot.width, shot.height), (Some(120), Some(240)));
    let mut fallback_dev = listed.devices[0].clone();
    fallback_dev.id = "FALLBACK-SIM".to_owned();
    let fallback_png = minimal_png(320, 640);
    let fallback_shot =
        screenshot_with_fallback(
            &http,
            &origin,
            &fallback_dev,
            || async move { Ok(fallback_png) },
        )
        .await
        .unwrap();
    assert_eq!(
        (fallback_shot.width, fallback_shot.height),
        (Some(320), Some(640))
    );
    server.abort();
}

#[tokio::test]
async fn android_hub_503_screenshot_falls_back_to_adb_and_preserves_hub_reason_on_failure() {
    let app = Router::new().route(
        "/vendor/serve-emu/api/screenshot",
        post(|| async {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({
                    "ok": false,
                    "error": "ffmpeg not found or unusable (tried \"ffmpeg\"): spawn ffmpeg ENOENT"
                })),
            )
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let origin = format!("http://{addr}");
    let http = reqwest::Client::new();
    let android_dev = DeviceSummary {
        host_id: "local".to_owned(),
        id: "emulator-5690".to_owned(),
        name: "goat-dev".to_owned(),
        version: "Android 15.0".to_owned(),
        platform: DevicePlatform::Android,
        booted: true,
        physical: false,
        transport: None,
        locked: None,
        allow_control: None,
        paused: None,
        wait_auth: None,
    };

    let fallback_png = minimal_png(1080, 2400);
    let shot =
        screenshot_with_fallback(
            &http,
            &origin,
            &android_dev,
            || async move { Ok(fallback_png) },
        )
        .await
        .expect("Android hub_rejected 503 should fall back to adb screencap");
    assert_eq!(shot.mime_type, "image/png");
    assert_eq!((shot.width, shot.height), (Some(1080), Some(2400)));

    let err = screenshot_with_fallback(&http, &origin, &android_dev, || async move {
        Err(DeviceError::operation_failed(
            "screenshot",
            "command_failed",
            "adb screencap failed: device offline",
            true,
        ))
    })
    .await
    .expect_err("double failure must report why hub rejected and what to do");
    assert!(
        err.message.contains("ffmpeg not found"),
        "missing hub error detail: {}",
        err.message
    );
    assert!(
        err.message.contains("adb screencap failed"),
        "missing fallback detail: {}",
        err.message
    );
    assert!(
        !err.message.contains(".."),
        "must not emit double periods: {}",
        err.message
    );
    assert!(
        err.message.contains("Verify the device is booted"),
        "missing actionable guidance: {}",
        err.message
    );

    let empty_err =
        screenshot_with_fallback(&http, &origin, &android_dev, || async move { Ok(vec![]) })
            .await
            .expect_err("empty fallback output must fail");
    assert!(
        empty_err.message.contains("ffmpeg not found"),
        "empty fallback dropped hub reason: {}",
        empty_err.message
    );
    assert!(
        empty_err
            .message
            .contains("adb screencap fallback returned 0 bytes"),
        "empty fallback misattributed cause: {}",
        empty_err.message
    );

    server.abort();
}

#[tokio::test]
async fn hub_error_detail_extraction_and_screencap_serial_validation_are_bounded_and_safe() {
    assert_eq!(extract_hub_error_detail(b""), None);
    assert_eq!(
        extract_hub_error_detail(br#"{"message":"stream unavailable."}"#).as_deref(),
        Some("stream unavailable")
    );
    assert_eq!(
        extract_hub_error_detail(b"plain text failure.").as_deref(),
        Some("plain text failure")
    );
    let oversized = vec![b'x'; MAX_HUB_ERROR_BODY_BYTES + 512];
    let bounded = extract_hub_error_detail(&oversized).expect("oversized text bounded");
    assert!(bounded.len() <= 2048);

    for bad in ["-flag", "../bad", "emulator 5690", ""] {
        let err = super::super::actions_android::screencap_png_result(bad)
            .await
            .expect_err("invalid serial must be rejected");
        assert_eq!(err.code, "invalid_input", "{bad}: {err:?}");
    }

    let app = Router::new().route(
        "/vendor/serve-emu/api/screenshot",
        post(|| async move {
            let mut body = b"{\"ok\":false,\"error\":\"".to_vec();
            body.extend(std::iter::repeat_n(b'z', MAX_HUB_ERROR_BODY_BYTES * 3));
            body.extend_from_slice(b"\"}");
            (StatusCode::SERVICE_UNAVAILABLE, body)
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind oversized 503 hub");
    let addr = listener.local_addr().expect("local addr");
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let http = reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("http client");
    let origin = format!("http://{addr}");
    let android_dev = DeviceSummary {
        host_id: "local".to_owned(),
        id: "emulator-5690".to_owned(),
        name: "goat-dev".to_owned(),
        version: "Android 15.0".to_owned(),
        platform: DevicePlatform::Android,
        booted: true,
        physical: false,
        transport: None,
        locked: None,
        allow_control: None,
        paused: None,
        wait_auth: None,
    };
    let err = screenshot_with_fallback(&http, &origin, &android_dev, || async move {
        Err(DeviceError::operation_failed(
            "screenshot",
            "command_failed",
            "adb failed",
            true,
        ))
    })
    .await
    .expect_err("double failure returns bounded error");
    assert!(
        err.message.len() < MAX_HUB_ERROR_BODY_BYTES,
        "oversized hub error body was not bounded: len={}",
        err.message.len()
    );
    server.abort();
}
