//! Unit tests for `InternalPenSocketBridge` and managed socket lifecycle/passthrough parity.

use std::sync::Mutex;

use super::*;
use crate::native_client_ffi::types::{
    FfiManagedPassthroughFrame, FfiManagedPassthroughMode, FfiManagedSocketCloseEvent,
    FfiManagedSocketOpenEvent, FfiManagedSocketOptions, FfiNativeListenerError,
    ManagedSocketListener, default_managed_socket_options, default_native_client_config,
};

#[derive(Default)]
struct RecordingManagedListener {
    opens: Mutex<Vec<FfiManagedSocketOpenEvent>>,
    closes: Mutex<Vec<FfiManagedSocketCloseEvent>>,
    frames: Mutex<Vec<FfiManagedPassthroughFrame>>,
}

impl ManagedSocketListener for RecordingManagedListener {
    fn on_open(&self, event: FfiManagedSocketOpenEvent) -> Result<(), FfiNativeListenerError> {
        self.opens.lock().expect("opens").push(event);
        Ok(())
    }

    fn on_close(&self, event: FfiManagedSocketCloseEvent) -> Result<(), FfiNativeListenerError> {
        self.closes.lock().expect("closes").push(event);
        Ok(())
    }

    fn on_passthrough_frame(
        &self,
        frame: FfiManagedPassthroughFrame,
    ) -> Result<(), FfiNativeListenerError> {
        self.frames.lock().expect("frames").push(frame);
        Ok(())
    }
}

#[test]
fn pen_bridge_routes_open_text_close_with_zero_ffi_calls() {
    let dir = tempfile::tempdir().expect("tempdir");
    let conv_path = dir.path().join("conversations.sqlite");
    let inner = MegazordInner::new(default_native_client_config(
        conv_path.to_string_lossy().into_owned(),
    ))
    .expect("inner");
    let bridge = InternalPenSocketBridge::new(Arc::downgrade(&inner), "env-pen".into(), 10_000);

    bridge
        .on_open("sock-pen-1".into(), 1, PenPathKind::Direct)
        .expect("on_open");
    let epoch = bridge.attachment_epoch.load(Ordering::SeqCst);
    assert!(epoch >= 1);

    let frame = serde_json::json!({
        "type": "text_append",
        "threadId": "thr-pen",
        "itemId": "item-pen",
        "offset": 0,
        "text": "zero ping pong",
        "isFinal": true
    })
    .to_string();
    bridge
        .on_text_frame("sock-pen-1".into(), 1, frame)
        .expect("on_text_frame");

    let metrics = inner.metrics.snapshot();
    assert_eq!(metrics.rust_internal_events_total, 1);
    assert_eq!(
        metrics.ffi_calls_total, 0,
        "Pen-internal ingress must incur ZERO FFI boundary calls"
    );

    bridge
        .on_close(PenCloseEvent {
            socket_id: "sock-pen-1".into(),
            generation: 1,
            code: 1000,
            reason: "done".into(),
            clean: true,
            refusal_reason: None,
            error: None,
        })
        .expect("on_close");

    // Second duplicate close on the same epoch is idempotent and does not emit duplicate event.
    bridge
        .on_close(PenCloseEvent {
            socket_id: "sock-pen-1".into(),
            generation: 1,
            code: 1000,
            reason: "duplicate".into(),
            clean: true,
            refusal_reason: None,
            error: None,
        })
        .expect("duplicate on_close");

    let batch = inner.drain_changes_internal(0).expect("drain");
    let close_events = batch
        .changes
        .iter()
        .filter(|c| {
            matches!(
                c,
                super::super::types::FfiNativeClientChange::SocketStateChanged {
                    connected: false,
                    ..
                }
            )
        })
        .count();
    assert_eq!(close_events, 1, "duplicate close must be deduplicated");
}

#[test]
fn r_p1_10_pump_quiesce_discards_stale_background_close_and_freeze_when_epoch_changes() {
    use crate::supervisor_ffi::{
        FfiSupervisorConnectionKind, FfiSupervisorDrainState, FfiSupervisorEvictionReason,
        FfiSupervisorHostInput, FfiSupervisorHostRole, FfiSupervisorLifecyclePhase,
        FfiSupervisorPeerReachability, FfiSupervisorRoutePreference,
    };

    struct BumpEpochOnWake {
        inner: Weak<MegazordInner>,
    }
    impl super::super::types::NativeClientWakeListener for BumpEpochOnWake {
        fn on_native_changes_available(
            &self,
            _signal: super::super::types::FfiNativeWakeSignal,
        ) -> Result<(), super::super::types::FfiNativeListenerError> {
            if let Some(inner) = self.inner.upgrade() {
                inner.lifecycle_epoch.fetch_add(1, Ordering::SeqCst);
            }
            Ok(())
        }
    }

    let dir = tempfile::tempdir().expect("tempdir");
    let conv_path = dir.path().join("quiesce_race.sqlite");
    let inner = MegazordInner::new(default_native_client_config(
        conv_path.to_string_lossy().into_owned(),
    ))
    .expect("inner");

    let make_host = |id: &str| FfiSupervisorHostInput {
        environment_id: id.into(),
        display_name: format!("Host {id}"),
        role: FfiSupervisorHostRole::Linked,
        connection_kind: FfiSupervisorConnectionKind::Pen,
        is_hub: id == "env-trigger",
        enabled: true,
        reachability: FfiSupervisorPeerReachability::Reachable,
        server_version: Some("0.2.0".into()),
        drain_state: FfiSupervisorDrainState::Active,
        route_preference: FfiSupervisorRoutePreference::Auto,
        direct_addresses: vec![],
        last_seen_ms: Some(1_000),
    };
    let _ = inner
        .supervisor
        .upsert_host(make_host("env-trigger"))
        .expect("upsert trigger");
    let _ = inner
        .supervisor
        .upsert_host(make_host("env-qrace"))
        .expect("upsert qrace");
    inner
        .supervisor
        .set_home_host(Some("env-trigger".into()))
        .expect("home");

    let trig_ids = inner
        .supervisor
        .request_connect("env-trigger".into(), vec![], 1_000)
        .expect("dial trigger");
    let _ = inner
        .supervisor
        .on_socket_connected("env-trigger".into(), trig_ids[0].clone(), Some(10), 1_050)
        .expect("conn trigger");
    let _ = inner
        .supervisor
        .request_connect("env-qrace".into(), vec![], 1_100)
        .expect("dial qrace");
    let _ = inner.supervisor.take_commands().expect("clear setup dials");

    let _sub = inner
        .subscribe_wake_internal(Arc::new(BumpEpochOnWake {
            inner: Arc::downgrade(&inner),
        }))
        .expect("subscribe wake");

    inner
        .supervisor
        .request_disconnect("env-trigger".into())
        .expect("disc trigger");
    inner
        .supervisor
        .set_lifecycle_phase(FfiSupervisorLifecyclePhase::Background, 2_000)
        .expect("bg");

    let epoch = inner.lifecycle_epoch.load(Ordering::SeqCst);
    pump_quiesce_close_commands_internal(&inner, epoch, 2_000).expect("pump quiesce");
    assert_ne!(
        inner.lifecycle_epoch.load(Ordering::SeqCst),
        epoch,
        "wake callback must have bumped lifecycle_epoch mid-loop"
    );

    let deferred = {
        let guard = inner.lock_runtime().expect("runtime");
        guard
            .deferred_supervisor_commands
            .iter()
            .cloned()
            .collect::<Vec<_>>()
    };
    assert!(
        !deferred.iter().any(|c| matches!(
            c,
            FfiSupervisorCommand::CloseSocket {
                reason: FfiSupervisorEvictionReason::Background,
                ..
            }
        )),
        "stale Background CloseSocket must be discarded when !epoch_current, not deferred: {deferred:?}"
    );
    assert!(
        !deferred
            .iter()
            .any(|c| matches!(c, FfiSupervisorCommand::FreezeSubscriptions { .. })),
        "stale FreezeSubscriptions must be discarded when !epoch_current, not deferred: {deferred:?}"
    );

    let _ = inner.drain_changes_internal(0).expect("rearm wake");
    inner
        .supervisor
        .set_lifecycle_phase(FfiSupervisorLifecyclePhase::Active, 3_000)
        .expect("active");
    let _ = inner.supervisor.take_commands().expect("clear active");
    let t2 = inner
        .supervisor
        .request_connect("env-trigger".into(), vec![], 3_100)
        .expect("dial trigger 2");
    let _ = inner
        .supervisor
        .on_socket_connected("env-trigger".into(), t2[0].clone(), Some(10), 3_150)
        .expect("conn trigger 2");
    inner.supervisor.set_tab_visible(false).expect("hide tab");
    let _ = inner.supervisor.take_commands().expect("clear hide");

    inner
        .supervisor
        .request_disconnect("env-trigger".into())
        .expect("disc trigger 2");
    inner.supervisor.set_tab_visible(true).expect("show tab");

    let epoch2 = inner.lifecycle_epoch.load(Ordering::SeqCst);
    pump_quiesce_close_commands_internal(&inner, epoch2, 3_200).expect("pump quiesce 2");
    assert_ne!(inner.lifecycle_epoch.load(Ordering::SeqCst), epoch2);

    let deferred2 = {
        let guard = inner.lock_runtime().expect("runtime");
        guard
            .deferred_supervisor_commands
            .iter()
            .cloned()
            .collect::<Vec<_>>()
    };
    assert!(
        deferred2
            .iter()
            .any(|c| matches!(c, FfiSupervisorCommand::UnfreezeSubscriptions)),
        "non-stale UnfreezeSubscriptions must still be deferred when !epoch_current: {deferred2:?}"
    );

    let _ = inner.drain_changes_internal(0).expect("rearm wake 2");
    {
        let mut guard = inner.lock_runtime().expect("runtime");
        guard.deferred_supervisor_commands.clear();
    }
    let t3 = inner
        .supervisor
        .request_connect("env-trigger".into(), vec![], 4_000)
        .expect("dial trigger 3");
    let _ = inner
        .supervisor
        .on_socket_connected("env-trigger".into(), t3[0].clone(), Some(10), 4_050)
        .expect("conn trigger 3");
    let _ = inner.supervisor.take_commands().expect("clear dial 3");
    inner
        .supervisor
        .request_disconnect("env-trigger".into())
        .expect("disc trigger 3");
    inner.supervisor.set_tab_visible(false).expect("hide tab 2");

    let epoch3 = inner.lifecycle_epoch.load(Ordering::SeqCst);
    pump_quiesce_close_commands_internal(&inner, epoch3, 4_100).expect("pump quiesce 3");
    assert_ne!(inner.lifecycle_epoch.load(Ordering::SeqCst), epoch3);

    let deferred3 = {
        let guard = inner.lock_runtime().expect("runtime");
        guard
            .deferred_supervisor_commands
            .iter()
            .cloned()
            .collect::<Vec<_>>()
    };
    assert!(
        deferred3.iter().any(|c| matches!(
            c,
            FfiSupervisorCommand::FreezeSubscriptions {
                reason: FfiSupervisorFreezeReason::HiddenTab
            }
        )),
        "HiddenTab FreezeSubscriptions must be preserved when !epoch_current: {deferred3:?}"
    );
}

#[test]
fn r_p1_11_bridge_wall_clock_advances_across_sleep_and_clamps_ntp_backward_jumps() {
    let dir = tempfile::tempdir().expect("tempdir");
    let conv_path = dir.path().join("clock_drift.sqlite");
    let inner = MegazordInner::new(default_native_client_config(
        conv_path.to_string_lossy().into_owned(),
    ))
    .expect("inner");

    let start_wall = 1_797_770_000_000u64;
    let bridge = InternalPenSocketBridge::with_wall_clock(
        Arc::downgrade(&inner),
        "env-clock".into(),
        (start_wall, start_wall),
        0,
        false,
        default_managed_socket_options(),
        None,
    );

    assert_eq!(bridge.current_ts_ms_at(start_wall), start_wall);
    let after_sleep = start_wall + 600_000;
    assert_eq!(bridge.current_ts_ms_at(after_sleep), after_sleep);
    assert_eq!(bridge.current_ts_ms_at(after_sleep - 300_000), after_sleep);
    assert_eq!(bridge.current_ts_ms_at(start_wall - 10_000), after_sleep);
    assert_eq!(
        bridge.current_ts_ms_at(after_sleep + 5_000),
        after_sleep + 5_000
    );
}

#[test]
fn internal_pen_bridge_on_open_auto_negotiates_zstd_on_non_speech_and_skips_speech() {
    let dir = tempfile::tempdir().expect("tempdir");
    let conv_path = dir.path().join("zstd_on_open.sqlite");
    let inner = MegazordInner::new(default_native_client_config(
        conv_path.to_string_lossy().into_owned(),
    ))
    .expect("inner");

    struct SendSubOnWake {
        inner: Weak<MegazordInner>,
    }
    impl super::super::types::NativeClientWakeListener for SendSubOnWake {
        fn on_native_changes_available(
            &self,
            _signal: super::super::types::FfiNativeWakeSignal,
        ) -> Result<(), super::super::types::FfiNativeListenerError> {
            if let Some(inner) = self.inner.upgrade() {
                let batch = inner.drain_changes_internal(0).expect("drain");
                for change in batch.changes {
                    if let super::super::types::FfiNativeClientChange::SocketStateChanged {
                        socket_id,
                        connected: true,
                        ..
                    } = change
                    {
                        let _ = inner.pen.send_text(
                            socket_id,
                            r#"{"type":"subscribe_cards","subId":"sub-1"}"#.into(),
                        );
                    }
                }
            }
            Ok(())
        }
    }
    let _sub = inner
        .subscribe_wake_internal(Arc::new(SendSubOnWake {
            inner: Arc::downgrade(&inner),
        }))
        .expect("subscribe wake");

    // 1. Default (`include_schema_binary = false`) offers `client_ws.zstd/1` + dict ONLY.
    inner.pen.insert_test_active_slot("sock-machine", false);
    let bridge = InternalPenSocketBridge::new(Arc::downgrade(&inner), "env-machine".into(), 10_000);
    bridge
        .on_open("sock-machine".into(), 7, PenPathKind::Direct)
        .expect("on_open machine");

    let frames = inner.pen.drain_test_outbound_text("sock-machine");
    assert!(
        frames.len() >= 2,
        "expected transport_negotiate followed by subscribe_cards, got {frames:?}"
    );
    let first: serde_json::Value =
        serde_json::from_str(&frames[0]).expect("parse first outbound frame");
    assert_eq!(first["type"], "transport_negotiate");
    let offer: Vec<String> = serde_json::from_value(first["offer"].clone()).expect("offer array");
    assert!(
        offer
            .iter()
            .any(|t| t == goat2_contracts::CLIENT_WS_ZSTD_CAP),
        "offer must include client_ws.zstd/1: {offer:?}"
    );
    assert!(
        offer
            .iter()
            .any(|t| t == goat2_contracts::CLIENT_WS_ZSTD_DICT_CAP),
        "offer must include pinned zstd dict token: {offer:?}"
    );
    assert!(
        offer.iter().any(|t| t == goat2_contracts::CLIENT_PING_CAP),
        "a host takes one offer only, so it must include client-ping/1: {offer:?}"
    );
    assert!(
        !offer.iter().any(|t| t.contains("schema-binary")),
        "default include_schema_binary=false must NOT offer schema-binary: {offer:?}"
    );
    assert!(frames[1].contains("subscribe_cards"));

    // 2. Opt-in `include_schema_binary = true` adds SchemaBinary (`GSB1`) capabilities!
    inner.pen.insert_test_active_slot("sock-gsb1", false);
    let gsb1_bridge = InternalPenSocketBridge::new_with_options(
        Arc::downgrade(&inner),
        "env-gsb1".into(),
        10_050,
        false,
        FfiManagedSocketOptions {
            include_schema_binary: true,
            passthrough_mode: FfiManagedPassthroughMode::None,
            auto_reply_ping: true,
        },
        None,
    );
    gsb1_bridge
        .on_open("sock-gsb1".into(), 11, PenPathKind::Relay)
        .expect("on_open gsb1");
    let gsb1_frames = inner.pen.drain_test_outbound_text("sock-gsb1");
    let gsb1_first: serde_json::Value =
        serde_json::from_str(gsb1_frames.first().expect("gsb1 negotiate")).expect("parse gsb1");
    let gsb1_offer: Vec<String> =
        serde_json::from_value(gsb1_first["offer"].clone()).expect("gsb1 offer");
    assert!(
        gsb1_offer
            .iter()
            .any(|t| t == goat2_contracts::CLIENT_WS_ZSTD_CAP),
        "gsb1 offer must keep client_ws.zstd/1: {gsb1_offer:?}"
    );
    assert!(
        gsb1_offer
            .iter()
            .any(|t| t == goat2_contracts::CLIENT_PING_CAP),
        "gsb1 offer must include client-ping/1: {gsb1_offer:?}"
    );
    assert!(
        gsb1_offer.iter().any(|t| t.contains("schema-binary")),
        "include_schema_binary=true must offer schema-binary (GSB1): {gsb1_offer:?}"
    );

    // 3. Speech socket MUST NOT offer `client_ws.zstd/1`.
    inner.pen.insert_test_active_slot("sock-speech", true);
    let speech_bridge = InternalPenSocketBridge::new_with_speech(
        Arc::downgrade(&inner),
        "env-speech".into(),
        10_100,
        true,
    );
    speech_bridge
        .on_open("sock-speech".into(), 8, PenPathKind::Direct)
        .expect("on_open speech");
    let speech_frames = inner.pen.drain_test_outbound_text("sock-speech");
    assert!(
        !speech_frames
            .iter()
            .any(|f| f.contains("transport_negotiate")),
        "speech socket must NEVER offer client_ws.zstd/1: {speech_frames:?}"
    );

    // 4. Max-length 128-byte `socket_id` still negotiates cleanly.
    let max_len_socket_id = "s".repeat(128);
    inner.pen.insert_test_active_slot(&max_len_socket_id, false);
    let long_bridge =
        InternalPenSocketBridge::new(Arc::downgrade(&inner), "env-long".into(), 10_200);
    long_bridge
        .on_open(max_len_socket_id.clone(), 9, PenPathKind::Relay)
        .expect("on_open 128-byte socket_id");
    let long_frames = inner.pen.drain_test_outbound_text(&max_len_socket_id);
    let long_first: serde_json::Value =
        serde_json::from_str(long_frames.first().expect("zstd offer queued"))
            .expect("parse long offer");
    assert_eq!(long_first["type"], "transport_negotiate");
    let req_id_str = long_first["reqId"].as_str().expect("reqId string");
    assert!(!req_id_str.is_empty() && req_id_str.len() <= 128);
}

#[test]
fn r17b_managed_bridge_exposes_path_refusal_inline_ping_and_passthrough_modes() {
    let dir = tempfile::tempdir().expect("tempdir");
    let conv_path = dir.path().join("managed_complete.sqlite");
    let inner = MegazordInner::new(default_native_client_config(
        conv_path.to_string_lossy().into_owned(),
    ))
    .expect("inner");

    inner.pen.insert_test_active_slot("sock-m1", false);
    let listener = Arc::new(RecordingManagedListener::default());
    let bridge = InternalPenSocketBridge::new_with_options(
        Arc::downgrade(&inner),
        "env-m1".into(),
        1_797_770_000_000,
        false,
        FfiManagedSocketOptions {
            include_schema_binary: false,
            passthrough_mode: FfiManagedPassthroughMode::UnhandledOnly,
            auto_reply_ping: true,
        },
        Some(Arc::clone(&listener) as Arc<dyn ManagedSocketListener>),
    );

    // 1. `on_open` delivers winning `path` to listener AND stores it in `managed_socket_info`.
    bridge
        .on_open("sock-m1".into(), 42, PenPathKind::Relay)
        .expect("on_open");
    let _ = inner.pen.drain_test_outbound_text("sock-m1"); // clear zstd offer

    let opens = listener.opens.lock().expect("opens");
    assert_eq!(opens.len(), 1);
    assert_eq!(opens[0].path, PenPathKind::Relay);
    assert_eq!(opens[0].generation, 42);
    assert!(opens[0].attachment_epoch >= 1);
    drop(opens);

    let info_open = inner
        .managed_socket_info_internal("sock-m1")
        .expect("info")
        .expect("present");
    assert!(info_open.connected);
    assert_eq!(info_open.path, PenPathKind::Relay);
    assert_eq!(info_open.refusal_reason, None);

    // 2. Host `ping` replies inline with `{"type":"pong","at":"..."}` and NEVER hits passthrough!
    bridge
        .on_text_frame(
            "sock-m1".into(),
            42,
            r#"{"type":"ping","at":"2026-12-21T12:00:00Z"}"#.into(),
        )
        .expect("ping");
    let pong_frames = inner.pen.drain_test_outbound_text("sock-m1");
    assert_eq!(pong_frames.len(), 1, "ping must trigger inline pong reply");
    let pong: serde_json::Value = serde_json::from_str(&pong_frames[0]).expect("parse pong");
    assert_eq!(pong["type"], "pong");
    assert_eq!(pong["at"], "2026-12-21T12:00:00Z");

    // 3. Rust-consumed frame (`card_changed`) stays zero-bounce in `UnhandledOnly` mode,
    //    while `phone_hello` (unhandled host control frame) forwards to `on_passthrough_frame`!
    bridge
        .on_text_frame(
            "sock-m1".into(),
            42,
            serde_json::json!({
                "type": "card_changed",
                "subId": "s1",
                "card": {"id": "thr-1", "title": "Consumed", "status": "idle", "updatedAtMs": 100}
            })
            .to_string(),
        )
        .expect("card_changed");
    bridge
        .on_text_frame(
            "sock-m1".into(),
            42,
            r#"{"type":"phone_hello","capabilities":["push/1"],"phoneId":"ph-1"}"#.into(),
        )
        .expect("phone_hello");

    let forwarded = listener.frames.lock().expect("frames");
    assert_eq!(
        forwarded.len(),
        1,
        "only unhandled phone_hello should forward in UnhandledOnly mode: {forwarded:?}"
    );
    assert_eq!(forwarded[0].frame_type, "phone_hello");
    assert!(forwarded[0].raw_json.contains("\"push/1\""));
    drop(forwarded);

    // 4. `on_close` preserves Noise `refusal_reason`, `clean`, and `error` in both listener & info.
    bridge
        .on_close(PenCloseEvent {
            socket_id: "sock-m1".into(),
            generation: 42,
            code: 4403,
            reason: "not admitted".into(),
            clean: false,
            refusal_reason: Some("unlisted".into()),
            error: Some("noise refusal".into()),
        })
        .expect("on_close");

    let closes = listener.closes.lock().expect("closes");
    assert_eq!(closes.len(), 1);
    assert_eq!(closes[0].code, 4403);
    assert!(!closes[0].clean);
    assert_eq!(closes[0].refusal_reason.as_deref(), Some("unlisted"));
    assert_eq!(closes[0].error.as_deref(), Some("noise refusal"));
    drop(closes);

    let info_closed = inner
        .managed_socket_info_internal("sock-m1")
        .expect("info closed")
        .expect("present");
    assert!(!info_closed.connected);
    assert_eq!(info_closed.path, PenPathKind::Relay);
    assert_eq!(info_closed.close_code, Some(4403));
    assert_eq!(info_closed.refusal_reason.as_deref(), Some("unlisted"));
    assert_eq!(info_closed.error.as_deref(), Some("noise refusal"));
}

#[test]
fn r17b_r1_on_open_records_managed_info_before_wake_and_fences_stale_ping() {
    use std::sync::atomic::AtomicBool;

    let dir = tempfile::tempdir().expect("tempdir");
    let conv_path = dir.path().join("wake_order.sqlite");
    let inner = MegazordInner::new(default_native_client_config(
        conv_path.to_string_lossy().into_owned(),
    ))
    .expect("inner");

    // P1-4: Verify a synchronous wake listener reacting to `SocketStateChanged { connected: true }`
    // ALREADY observes `managed_socket_info("sock-w1")` with `connected=true`, `path=Direct`, and
    // `attachment_epoch >= 1`.
    let saw_info_in_wake = Arc::new(AtomicBool::new(false));
    struct CheckInfoOnWake {
        inner: Weak<MegazordInner>,
        saw: Arc<AtomicBool>,
    }
    impl super::super::types::NativeClientWakeListener for CheckInfoOnWake {
        fn on_native_changes_available(
            &self,
            _signal: super::super::types::FfiNativeWakeSignal,
        ) -> Result<(), super::super::types::FfiNativeListenerError> {
            if let Some(inner) = self.inner.upgrade()
                && let Ok(Some(info)) = inner.managed_socket_info_internal("sock-w1")
                && info.connected
                && info.path == PenPathKind::Direct
                && info.attachment_epoch >= 1
            {
                self.saw.store(true, Ordering::SeqCst);
            }
            Ok(())
        }
    }
    let _sub = inner
        .subscribe_wake_internal(Arc::new(CheckInfoOnWake {
            inner: Arc::downgrade(&inner),
            saw: Arc::clone(&saw_info_in_wake),
        }))
        .expect("subscribe wake");

    inner.pen.insert_test_active_slot("sock-w1", false);
    let bridge = InternalPenSocketBridge::new(Arc::downgrade(&inner), "env-w1".into(), 10_000);
    bridge
        .on_open("sock-w1".into(), 5, PenPathKind::Direct)
        .expect("on_open");
    let _ = inner.pen.drain_test_outbound_text("sock-w1");
    assert!(
        saw_info_in_wake.load(Ordering::SeqCst),
        "managed_socket_info must be recorded BEFORE SocketStateChanged wake fires (P1-4)"
    );

    // P2-1a: A frame whose text contains `"ping"` must still ingest normally (single peek, never swallowed).
    bridge
        .on_text_frame(
            "sock-w1".into(),
            5,
            r#"{"type":"text_append","threadId":"t-ping","itemId":"i1","offset":0,"text":"echo \"ping\" world","isFinal":true}"#.into(),
        )
        .expect("text mentioning ping");
    assert!(
        inner.pen.drain_test_outbound_text("sock-w1").is_empty(),
        "text_append mentioning ping must never trigger pong"
    );

    // P2-1b: After a newer socket supersedes sock-w1, a late `ping` on sock-w1 MUST NOT send `pong`.
    let _ = inner
        .attach_socket_internal("env-w1", "sock-w2", 10_500)
        .expect("supersede socket");
    let suppressed_before = inner.metrics.snapshot().offscreen_suppressed_events_total;
    bridge
        .on_text_frame(
            "sock-w1".into(),
            5,
            r#"{"type":"ping","at":"2026-12-21T12:30:00Z"}"#.into(),
        )
        .expect("stale ping");
    assert!(
        inner.pen.drain_test_outbound_text("sock-w1").is_empty(),
        "stale superseded socket must NEVER reply pong to ping (P2-1)"
    );
    assert!(
        inner.metrics.snapshot().offscreen_suppressed_events_total > suppressed_before,
        "stale ping must increment offscreen_suppressed"
    );
}
