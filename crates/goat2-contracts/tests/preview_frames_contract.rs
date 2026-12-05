//! Contract round-trip and schema tests for live desktop computer-use preview frames.

use goat2_contracts::screen_relay::{ScreenRelayTabId, ScreenTabRef, ScreenTabRequest};
use goat2_contracts::{
    ClientFrame, HostFrame, PreviewFrameEvent, PreviewFrameMime, PreviewFrameNoPicture,
    PreviewFrameSurface, ThreadId, codegen, limits,
};
use serde_json::json;

#[test]
fn subscribe_preview_frames_round_trips_and_rejects_null_optionals() {
    let frame = ClientFrame::SubscribePreviewFrames {
        sub_id: "pf-1".into(),
        thread_id: ThreadId::new("t-1"),
        machine: None,
        surface: None,
        tab_id: None,
        bundle_id: Some("com.apple.Notes".into()),
        target: Some("Notes".into()),
        max_width: Some(limits::PREVIEW_FRAME_MAX_WIDTH),
        frame_interval_ms: Some(limits::PREVIEW_FRAME_MIN_INTERVAL_MS),
    };
    let wire = serde_json::to_value(&frame).expect("serialize");
    assert_eq!(
        wire,
        json!({
            "type": "subscribe_preview_frames",
            "subId": "pf-1",
            "threadId": "t-1",
            "bundleId": "com.apple.Notes",
            "target": "Notes",
            "maxWidth": 480,
            "frameIntervalMs": 500
        })
    );
    let back: ClientFrame = serde_json::from_value(wire).expect("deserialize");
    assert_eq!(back, frame);

    let minimal: ClientFrame = serde_json::from_value(json!({
        "type": "subscribe_preview_frames",
        "subId": "pf-min",
        "threadId": "t-1"
    }))
    .expect("minimal subscribe_preview_frames");
    assert_eq!(
        minimal,
        ClientFrame::SubscribePreviewFrames {
            sub_id: "pf-min".into(),
            thread_id: ThreadId::new("t-1"),
            machine: None,
            surface: None,
            tab_id: None,
            bundle_id: None,
            target: None,
            max_width: None,
            frame_interval_ms: None,
        }
    );

    // Browser live-view subscription with surface, tabId, interactive maxWidth <= 960, and
    // browser frameIntervalMs down to PREVIEW_FRAME_BROWSER_MIN_INTERVAL_MS (100 ms).
    let browser_sub = ClientFrame::SubscribePreviewFrames {
        sub_id: "pf-browser".into(),
        thread_id: ThreadId::new("t-1"),
        machine: None,
        surface: Some(PreviewFrameSurface::Browser),
        tab_id: Some(ScreenRelayTabId::new("tab-7").expect("tab id")),
        bundle_id: None,
        target: None,
        max_width: Some(limits::PREVIEW_FRAME_BROWSER_MAX_WIDTH),
        frame_interval_ms: Some(limits::PREVIEW_FRAME_BROWSER_MIN_INTERVAL_MS),
    };
    let browser_wire = serde_json::to_value(&browser_sub).expect("serialize browser sub");
    assert_eq!(
        browser_wire,
        json!({
            "type": "subscribe_preview_frames",
            "subId": "pf-browser",
            "threadId": "t-1",
            "surface": "browser",
            "tabId": "tab-7",
            "maxWidth": 960,
            "frameIntervalMs": 100
        })
    );
    let client_validator =
        jsonschema::validator_for(&codegen::schema_value::<ClientFrame>()).expect("client schema");
    assert!(client_validator.is_valid(&browser_wire));
    assert!(client_validator.is_valid(&json!({
        "type": "subscribe_preview_frames",
        "subId": "pf-browser-default",
        "threadId": "t-1",
        "surface": "browser",
        "tabId": "tab-7",
        "maxWidth": 720,
        "frameIntervalMs": 250
    })));
    assert!(!client_validator.is_valid(&json!({
        "type": "subscribe_preview_frames",
        "subId": "pf-browser-too-fast",
        "threadId": "t-1",
        "surface": "browser",
        "frameIntervalMs": 99
    })));
    assert!(!client_validator.is_valid(&json!({
        "type": "subscribe_preview_frames",
        "subId": "pf-browser-too-slow",
        "threadId": "t-1",
        "surface": "browser",
        "frameIntervalMs": 60001
    })));
    assert_eq!(
        serde_json::from_value::<ClientFrame>(browser_wire).expect("deserialize browser sub"),
        browser_sub
    );

    // Absent-only optional fields reject explicit null.
    for key in [
        "surface",
        "tabId",
        "bundleId",
        "target",
        "maxWidth",
        "frameIntervalMs",
        "machine",
    ] {
        let mut bad = json!({
            "type": "subscribe_preview_frames",
            "subId": "pf-bad",
            "threadId": "t-1"
        });
        bad[key] = serde_json::Value::Null;
        assert!(
            serde_json::from_value::<ClientFrame>(bad).is_err(),
            "{key}: null must be rejected"
        );
    }

    // Empty and overlength (>256) selector strings are rejected to match the schema bounds.
    let overlong = "a".repeat(257);
    for key in ["bundleId", "target"] {
        for bad_val in ["", overlong.as_str()] {
            let mut bad = json!({
                "type": "subscribe_preview_frames",
                "subId": "pf-bad-bounds",
                "threadId": "t-1"
            });
            bad[key] = json!(bad_val);
            assert!(
                serde_json::from_value::<ClientFrame>(bad).is_err(),
                "{key}={bad_val:?} must be rejected"
            );
        }
    }
}

#[test]
fn preview_frame_host_events_match_v1_wire_shapes() {
    let frame = HostFrame::PreviewFrame {
        sub_id: "pf-1".into(),
        thread_id: ThreadId::new("t-1"),
        event: PreviewFrameEvent::Frame {
            seq: 7,
            width: 480,
            height: 300,
            mime: PreviewFrameMime::ImageJpeg,
            data: "/9j/4AAQ".into(),
            captured_at: Some(1_700_000_000_000),
            age_ms: Some(18),
        },
    };
    let wire = serde_json::to_value(&frame).expect("serialize");
    assert_eq!(
        wire,
        json!({
            "type": "preview_frame",
            "subId": "pf-1",
            "threadId": "t-1",
            "event": {
                "type": "frame",
                "seq": 7,
                "width": 480,
                "height": 300,
                "mime": "image/jpeg",
                "data": "/9j/4AAQ",
                "capturedAt": 1_700_000_000_000u64,
                "ageMs": 18
            }
        })
    );
    let back: HostFrame = serde_json::from_value(wire).expect("deserialize");
    assert_eq!(back, frame);

    let reasons = [
        (
            PreviewFrameNoPicture::ScreenRecordingNotGranted,
            "screenRecordingNotGranted",
        ),
        (PreviewFrameNoPicture::WindowUnknown, "windowUnknown"),
        (PreviewFrameNoPicture::WindowGone, "windowGone"),
        (PreviewFrameNoPicture::AppNotApproved, "appNotApproved"),
        (PreviewFrameNoPicture::Private, "private"),
        (PreviewFrameNoPicture::Paused, "paused"),
        (PreviewFrameNoPicture::Stopped, "stopped"),
        (PreviewFrameNoPicture::Unsupported, "unsupported"),
        (PreviewFrameNoPicture::CaptureFailed, "captureFailed"),
    ];
    for (variant, expected) in reasons {
        let unavailable = HostFrame::PreviewFrame {
            sub_id: "pf-1".into(),
            thread_id: ThreadId::new("t-1"),
            event: PreviewFrameEvent::Unavailable { reason: variant },
        };
        let v = serde_json::to_value(&unavailable).expect("serialize unavailable");
        assert_eq!(v["event"]["type"], "unavailable");
        assert_eq!(v["event"]["reason"], expected);
        let decoded: HostFrame = serde_json::from_value(v).expect("deserialize unavailable");
        assert_eq!(decoded, unavailable);
    }

    // Absent-only frame timing fields reject explicit null to match the generated schema.
    for key in ["capturedAt", "ageMs"] {
        let mut bad = json!({
            "type": "preview_frame",
            "subId": "pf-1",
            "threadId": "t-1",
            "event": {
                "type": "frame",
                "seq": 1,
                "width": 320,
                "height": 200,
                "mime": "image/jpeg",
                "data": "/9j/4AAQ"
            }
        });
        bad["event"][key] = serde_json::Value::Null;
        assert!(
            serde_json::from_value::<HostFrame>(bad).is_err(),
            "event.{key}: null must be rejected"
        );
    }
}

#[test]
fn screen_tab_live_frame_round_trips_and_matches_schema() {
    let req = ScreenTabRequest::LiveFrame {
        tab_ref: ScreenTabRef {
            thread_id: ThreadId::new("env:t-1"),
            tab_id: ScreenRelayTabId::new("tab-1").expect("tab id"),
            generation: 2,
        },
        max_width: Some(limits::PREVIEW_FRAME_BROWSER_MAX_WIDTH),
        quality: Some(72),
        allow_human_owner: Some(false),
    };
    let wire = serde_json::to_value(&req).expect("serialize live_frame");
    assert_eq!(
        wire,
        json!({
            "op": "live_frame",
            "tabRef": { "threadId": "env:t-1", "tabId": "tab-1", "generation": 2 },
            "maxWidth": 960,
            "quality": 72,
            "allowHumanOwner": false
        })
    );
    let back: ScreenTabRequest = serde_json::from_value(wire).expect("deserialize live_frame");
    assert_eq!(back, req);

    // Explicit null on optional live_frame fields must be rejected.
    for key in ["maxWidth", "quality", "allowHumanOwner"] {
        let mut bad = json!({
            "op": "live_frame",
            "tabRef": { "threadId": "env:t-1", "tabId": "tab-1", "generation": 2 }
        });
        bad[key] = serde_json::Value::Null;
        assert!(
            serde_json::from_value::<ScreenTabRequest>(bad).is_err(),
            "{key}: null must be rejected"
        );
    }
}
