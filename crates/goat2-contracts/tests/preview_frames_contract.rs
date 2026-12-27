//! Contract round-trip and schema tests for live desktop computer-use preview frames.

use goat2_contracts::screen_relay::{ScreenRelayTabId, ScreenTabRef, ScreenTabRequest};
use goat2_contracts::{
    AgentCursorOwner, AgentCursorPhase, AgentCursorPoint, AgentCursorSnapshot, ClientFrame,
    HostFrame, LiveViewControlState, LiveViewController, LiveViewHistoryDirection,
    LiveViewInputEvent, LiveViewInputText, LiveViewKeyAction, LiveViewMouseAction,
    LiveViewMouseButton, PreviewFrameCap, PreviewFrameCursor, PreviewFrameCursorPhase,
    PreviewFrameDpr, PreviewFrameEvent, PreviewFrameMime, PreviewFrameNoPicture,
    PreviewFrameSurface, RunId, ThreadId, codegen, limits,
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
        frame_cap: None,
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
            frame_cap: None,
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
        frame_cap: None,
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
        "frameCap",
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
            viewport_width: None,
            viewport_height: None,
            mime: PreviewFrameMime::ImageJpeg,
            data: "/9j/4AAQ".into(),
            captured_at: Some(1_700_000_000_000),
            age_ms: Some(18),
            cursor: None,
            cursor_state: None,
            window_id: None,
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

    // Absent-only frame timing and paired cursor fields reject explicit null to match the generated schema.
    for key in ["capturedAt", "ageMs", "cursor", "cursorState", "windowId"] {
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

    // Additive paired cursor, cursorState, and windowId round-trip cleanly and validate against schema.
    let paired = HostFrame::PreviewFrame {
        sub_id: "pf-2".into(),
        thread_id: ThreadId::new("t-1"),
        event: PreviewFrameEvent::Frame {
            seq: 8,
            width: 480,
            height: 300,
            viewport_width: None,
            viewport_height: None,
            mime: PreviewFrameMime::ImageJpeg,
            data: "/9j/4AAQ".into(),
            captured_at: Some(1_700_000_000_500),
            age_ms: Some(12),
            cursor: Some(PreviewFrameCursor {
                window_id: 42,
                point: AgentCursorPoint { fx: 0.25, fy: 0.75 },
                phase: PreviewFrameCursorPhase::Acting,
            }),
            cursor_state: Some(AgentCursorSnapshot {
                identity: AgentCursorOwner {
                    environment_id: "local".into(),
                    run_id: RunId::new("run-1"),
                    turn_id: "turn-1".into(),
                    target_id: "window:42".into(),
                    generation: 2,
                    sequence: 5,
                },
                phase: AgentCursorPhase::Acting,
                point: Some(AgentCursorPoint { fx: 0.25, fy: 0.75 }),
                label: Some("Notes".into()),
                needs_you: Some(false),
                action: None,
                target_bounds: None,
                swipe_trail: None,
            }),
            window_id: Some(42),
        },
    };
    let paired_wire = serde_json::to_value(&paired).expect("serialize paired frame");
    assert_eq!(paired_wire["event"]["windowId"], 42);
    assert_eq!(paired_wire["event"]["cursor"]["windowId"], 42);
    assert_eq!(paired_wire["event"]["cursor"]["phase"], "acting");
    assert_eq!(
        paired_wire["event"]["cursorState"]["identity"]["targetId"],
        "window:42"
    );
    let host_validator =
        jsonschema::validator_for(&codegen::schema_value::<HostFrame>()).expect("host schema");
    assert!(
        host_validator.is_valid(&paired_wire),
        "schema rejected paired frame: {paired_wire}"
    );
    let paired_back: HostFrame =
        serde_json::from_value(paired_wire).expect("deserialize paired frame");
    assert_eq!(paired_back, paired);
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
        frame_cap: None,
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

#[test]
fn live_view_control_and_input_round_trip_redact_debug_and_validate_bounds() {
    let client_validator =
        jsonschema::validator_for(&codegen::schema_value::<ClientFrame>()).expect("client schema");
    let host_validator =
        jsonschema::validator_for(&codegen::schema_value::<HostFrame>()).expect("host schema");

    let take = ClientFrame::LiveViewTakeControl {
        req_id: "req-1".into(),
        client_request_id: "cr-1".into(),
        thread_id: ThreadId::new("t-1"),
        machine: None,
        surface: PreviewFrameSurface::Browser,
        tab_id: Some(ScreenRelayTabId::new("tab-7").expect("tab id")),
    };
    let take_wire = serde_json::to_value(&take).expect("serialize take");
    assert!(client_validator.is_valid(&take_wire));
    assert_eq!(
        serde_json::from_value::<ClientFrame>(take_wire).expect("round-trip take"),
        take
    );

    let release = ClientFrame::LiveViewReleaseControl {
        req_id: "req-2".into(),
        client_request_id: "cr-2".into(),
        thread_id: ThreadId::new("t-1"),
        machine: None,
        surface: PreviewFrameSurface::Browser,
        tab_id: Some(ScreenRelayTabId::new("tab-7").expect("tab id")),
    };
    let rel_wire = serde_json::to_value(&release).expect("serialize release");
    assert!(client_validator.is_valid(&rel_wire));
    assert_eq!(
        serde_json::from_value::<ClientFrame>(rel_wire).expect("round-trip release"),
        release
    );

    let navigate = ClientFrame::LiveViewNavigate {
        req_id: "req-nav-1".into(),
        client_request_id: "cr-nav-1".into(),
        thread_id: ThreadId::new("t-1"),
        machine: None,
        tab_id: Some(ScreenRelayTabId::new("tab-7").expect("tab id")),
        url: goat2_contracts::screen_relay::ScreenRelayUrl::new("https://example.com/login")
            .expect("valid url"),
        open_new_tab: Some(false),
    };
    assert_eq!(
        navigate.client_request_id(),
        None,
        "LiveViewNavigate is handled by WS live-view routing, not host.command_from_connection"
    );
    let nav_wire = serde_json::to_value(&navigate).expect("serialize navigate");
    assert!(client_validator.is_valid(&nav_wire));
    assert_eq!(
        serde_json::from_value::<ClientFrame>(nav_wire).expect("round-trip navigate"),
        navigate
    );
    let bad_nav = json!({"type":"live_view_navigate","reqId":"r","clientRequestId":"c","threadId":"t","url":"","openNewTab":null});
    assert!(
        serde_json::from_value::<ClientFrame>(bad_nav).is_err(),
        "empty url / null openNewTab must fail"
    );

    // live_view_close_tab: the person closed a host-served Browser tab; the tab id is required.
    let close = ClientFrame::LiveViewCloseTab {
        req_id: "req-close-1".into(),
        client_request_id: "cr-close-1".into(),
        thread_id: ThreadId::new("t-1"),
        machine: None,
        tab_id: ScreenRelayTabId::new("tab-7").expect("tab id"),
    };
    assert_eq!(
        close.client_request_id(),
        None,
        "LiveViewCloseTab is handled by WS live-view routing, not host.command_from_connection"
    );
    let close_wire = serde_json::to_value(&close).expect("serialize close");
    assert_eq!(close_wire["type"], "live_view_close_tab");
    assert!(client_validator.is_valid(&close_wire));
    assert_eq!(
        serde_json::from_value::<ClientFrame>(close_wire).expect("round-trip close"),
        close
    );
    for bad_close in [
        json!({"type":"live_view_close_tab","reqId":"r","clientRequestId":"c","threadId":"t"}),
        json!({"type":"live_view_close_tab","reqId":"r","clientRequestId":"c","threadId":"t","tabId":""}),
        json!({"type":"live_view_close_tab","reqId":"r","clientRequestId":"c","threadId":"t","tabId":"tab","machine":null}),
    ] {
        assert!(
            serde_json::from_value::<ClientFrame>(bad_close.clone()).is_err(),
            "{bad_close} must fail"
        );
        assert!(
            !client_validator.is_valid(&bad_close),
            "{bad_close} must fail the schema"
        );
    }

    let secret_text = LiveViewInputText::new("my-super-secret-passphrase").expect("valid text");
    let debug_out = format!("{secret_text:?}");
    assert!(
        !debug_out.contains("my-super-secret-passphrase"),
        "LiveViewInputText Debug must redact user keystrokes: {debug_out}"
    );

    let events = [
        LiveViewInputEvent::Mouse {
            action: LiveViewMouseAction::Down,
            x: 100,
            y: 220,
            button: LiveViewMouseButton::Left,
            buttons: 1,
            click_count: 1,
            modifiers: 0,
        },
        LiveViewInputEvent::Wheel {
            x: 100,
            y: 220,
            delta_x: 0,
            delta_y: 120,
            modifiers: 0,
        },
        LiveViewInputEvent::Key {
            action: LiveViewKeyAction::Down,
            key: "Enter".into(),
            code: "Enter".into(),
            key_code: Some(13),
            text: Some(LiveViewInputText::new("\r").expect("enter")),
            modifiers: 0,
        },
        LiveViewInputEvent::Text { text: secret_text },
        LiveViewInputEvent::Probe { x: 100, y: 220 },
        LiveViewInputEvent::History {
            direction: LiveViewHistoryDirection::Back,
        },
        LiveViewInputEvent::Reload {
            ignore_cache: Some(false),
        },
    ];
    for event in events {
        let frame = ClientFrame::LiveViewInput {
            req_id: "req-in".into(),
            thread_id: ThreadId::new("t-1"),
            machine: None,
            surface: PreviewFrameSurface::Browser,
            tab_id: Some(ScreenRelayTabId::new("tab-7").expect("tab id")),
            event: event.clone(),
        };
        let wire = serde_json::to_value(&frame).expect("serialize live_view_input");
        assert!(client_validator.is_valid(&wire), "schema rejected: {wire}");
        assert_eq!(
            serde_json::from_value::<ClientFrame>(wire).expect("round-trip live_view_input"),
            frame
        );
        let tab_req = ScreenTabRequest::HumanInput {
            tab_ref: ScreenTabRef {
                thread_id: ThreadId::new("env:t-1"),
                tab_id: ScreenRelayTabId::new("tab-7").expect("tab id"),
                generation: 1,
            },
            event,
        };
        let tab_wire = serde_json::to_value(&tab_req).expect("serialize human_input");
        assert_eq!(
            serde_json::from_value::<ScreenTabRequest>(tab_wire).expect("round-trip human_input"),
            tab_req
        );
    }

    // Key events must ALSO redact key/code/text in Debug output (Rule 1).
    let secret_key = LiveViewInputEvent::Key {
        action: LiveViewKeyAction::Down,
        key: "S".into(),
        code: "KeyS".into(),
        key_code: Some(83),
        text: Some(LiveViewInputText::new("S").expect("key text")),
        modifiers: 8,
    };
    let key_dbg = format!("{secret_key:?}");
    assert!(!key_dbg.contains("KeyS"));
    assert!(!key_dbg.contains("\"S\""));
    assert!(key_dbg.contains("<redacted>"));

    // Reject out-of-bounds coords, invalid modifiers/buttons/clickCount/keyCode/viewport, closed machine, and empty text.
    for bad in [
        json!({"type":"live_view_input","reqId":"r","threadId":"t","surface":"browser","event":{"type":"probe","x":-1,"y":10}}),
        json!({"type":"live_view_input","reqId":"r","threadId":"t","surface":"browser","event":{"type":"probe","x":20000,"y":10}}),
        json!({"type":"live_view_input","reqId":"r","threadId":"t","surface":"browser","event":{"type":"mouse","action":"down","x":10,"y":10,"button":"left","buttons":8,"clickCount":1,"modifiers":0}}),
        json!({"type":"live_view_input","reqId":"r","threadId":"t","surface":"browser","event":{"type":"mouse","action":"down","x":10,"y":10,"button":"left","buttons":1,"clickCount":11,"modifiers":0}}),
        json!({"type":"live_view_input","reqId":"r","threadId":"t","surface":"browser","event":{"type":"key","action":"down","key":"a","code":"KeyA","keyCode":65536,"modifiers":0}}),
        json!({"type":"live_view_input","reqId":"r","threadId":"t","surface":"browser","event":{"type":"key","action":"down","key":"a","code":"KeyA","modifiers":16}}),
        json!({"type":"live_view_input","reqId":"r","threadId":"t","surface":"browser","event":{"type":"text","text":""}}),
        json!({"type":"live_view_take_control","reqId":"r","clientRequestId":"c","threadId":"t","surface":"browser","machine":{"nodeId":"n1","extra":true}}),
    ] {
        assert!(
            serde_json::from_value::<ClientFrame>(bad.clone()).is_err(),
            "expected invalid live_view_input to fail: {bad}"
        );
    }
    for bad_host in [
        json!({"type":"live_view_control_changed","control":{"threadId":"t","surface":"browser","controller":"you","canOperate":true,"generation":1,"viewportWidth":0}}),
        json!({"type":"live_view_control_changed","control":{"threadId":"t","surface":"browser","controller":"you","canOperate":true,"generation":1,"viewportHeight":16385}}),
        json!({"type":"preview_frame","subId":"pf","threadId":"t","event":{"type":"frame","seq":1,"width":320,"height":200,"viewportWidth":0,"mime":"image/jpeg","data":"/9j/4AAQ"}}),
    ] {
        assert!(
            serde_json::from_value::<HostFrame>(bad_host.clone()).is_err(),
            "expected invalid host viewport bounds to fail: {bad_host}"
        );
    }

    let changed = HostFrame::LiveViewControlChanged {
        control: LiveViewControlState {
            thread_id: ThreadId::new("t-1"),
            surface: PreviewFrameSurface::Browser,
            tab_id: Some(ScreenRelayTabId::new("tab-7").expect("tab id")),
            controller: LiveViewController::You,
            can_operate: true,
            generation: 3,
            viewport_width: Some(1280),
            viewport_height: Some(800),
        },
        machine: None,
    };
    let changed_wire = serde_json::to_value(&changed).expect("serialize control changed");
    assert!(host_validator.is_valid(&changed_wire));
    assert!(changed_wire.get("machine").is_none());
    assert_eq!(
        serde_json::from_value::<HostFrame>(changed_wire).expect("round-trip control changed"),
        changed
    );

    let remote_changed = HostFrame::LiveViewControlChanged {
        control: LiveViewControlState {
            thread_id: ThreadId::new("t-1"),
            surface: PreviewFrameSurface::Desktop,
            tab_id: None,
            controller: LiveViewController::You,
            can_operate: true,
            generation: 4,
            viewport_width: Some(1440),
            viewport_height: Some(900),
        },
        machine: Some(goat2_contracts::MachineRef {
            node_id: "mac-studio".to_owned(),
            name: "Mac Studio".to_owned(),
        }),
    };
    let remote_wire =
        serde_json::to_value(&remote_changed).expect("serialize remote control changed");
    assert!(host_validator.is_valid(&remote_wire));
    assert_eq!(
        serde_json::from_value::<HostFrame>(remote_wire)
            .expect("round-trip remote control changed"),
        remote_changed
    );
}

#[test]
fn a_frame_cap_travels_on_subscriptions_and_live_frames_and_bounds_its_dpr() {
    let cap = PreviewFrameCap {
        max_width: Some(1920),
        dpr: PreviewFrameDpr::new(2.0),
        max_bytes: Some(262_144),
        ..PreviewFrameCap::default()
    };
    let wire_cap = json!({"maxWidth": 1920, "dpr": 2.0, "maxBytes": 262144});
    let subscribe = json!({
        "type": "subscribe_preview_frames", "subId": "pf", "threadId": "t-1", "surface": "browser",
        "maxWidth": 1920, "frameCap": wire_cap,
    });
    let frame: ClientFrame = serde_json::from_value(subscribe.clone()).expect("subscribe");
    assert!(
        matches!(&frame, ClientFrame::SubscribePreviewFrames { frame_cap: Some(sent), .. } if *sent == cap)
    );
    assert_eq!(serde_json::to_value(&frame).expect("serialize"), subscribe);
    let live = json!({
        "op": "live_frame",
        "tabRef": {"threadId": "goat2-local:t-1", "tabId": "tab-7", "generation": 1},
        "frameCap": wire_cap,
    });
    let request: ScreenTabRequest = serde_json::from_value(live.clone()).expect("live frame");
    assert!(
        matches!(&request, ScreenTabRequest::LiveFrame { frame_cap: Some(sent), max_width: None, .. } if *sent == cap)
    );
    assert_eq!(serde_json::to_value(&request).expect("serialize"), live);

    let client =
        jsonschema::validator_for(&codegen::schema_value::<ClientFrame>()).expect("client schema");
    assert!(client.is_valid(&subscribe));
    for dpr in [json!(0.5), json!(3.5), json!("2"), json!(null)] {
        let mut bad = subscribe.clone();
        bad["frameCap"]["dpr"] = dpr.clone();
        assert!(!client.is_valid(&bad), "{dpr}");
        assert!(serde_json::from_value::<ClientFrame>(bad).is_err(), "{dpr}");
    }
    // A field a newer viewer adds does not end the subscription.
    let mut newer = subscribe;
    newer["frameCap"]["codec"] = json!("av1");
    assert!(serde_json::from_value::<ClientFrame>(newer).is_ok());
}
