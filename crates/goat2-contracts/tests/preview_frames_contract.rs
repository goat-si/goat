//! Contract round-trip and schema tests for live desktop computer-use preview frames.

use goat2_contracts::{
    ClientFrame, HostFrame, PreviewFrameEvent, PreviewFrameMime, PreviewFrameNoPicture, ThreadId,
    limits,
};
use serde_json::json;

#[test]
fn subscribe_preview_frames_round_trips_and_rejects_null_optionals() {
    let frame = ClientFrame::SubscribePreviewFrames {
        sub_id: "pf-1".into(),
        thread_id: ThreadId::new("t-1"),
        machine: None,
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
            bundle_id: None,
            target: None,
            max_width: None,
            frame_interval_ms: None,
        }
    );

    // Absent-only optional fields reject explicit null.
    for key in [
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
