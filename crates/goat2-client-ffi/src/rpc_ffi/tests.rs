//! Unit tests for `HostRpcClientHandle`, `goat2-contracts` ClientFrame/HostFrame wire round-trips,
//! epoch fencing, Kotlin exception collision guards, and error redaction (`M1-B`).

use crate::rpc_ffi::{
    FfiRpcError, FfiRpcInboundEvent, FfiRpcRequestSpec, FfiRpcSessionConfig, FfiRpcWireProtocol,
    FfiStreamTopic, HostRpcClientHandle, WS_CLOSE_REVOKED, default_rpc_session_config,
};
use goat2_contracts::{AgentSurfaceErrorCode, ClientFrame, CommandError, CommandValue, HostFrame};

#[test]
fn host_rpc_handle_round_trips_real_goat2_contracts_client_and_host_frames() {
    let handle = HostRpcClientHandle::new();
    let cfg = default_rpc_session_config();
    assert_eq!(cfg.default_timeout_ms, 30_000);
    assert_eq!(cfg.wire_protocol, FfiRpcWireProtocol::HostWs);

    let att = handle
        .attach_socket("env-1".into(), "sock-1".into())
        .unwrap();
    assert_eq!(att.attachment_epoch, 1);

    // 1. Outbound command deserializes cleanly as real `goat2_contracts::ClientFrame::LocateThread`.
    let out = handle
        .begin_request(
            FfiRpcRequestSpec {
                environment_id: "env-1".into(),
                method: "locate_thread".into(),
                params_json: r#"{"threadId":"thr-123"}"#.into(),
                timeout_ms: Some(1_000),
            },
            "sock-1".into(),
            att.attachment_epoch,
            Some("idem-locate-1".into()),
            5_000,
        )
        .unwrap();
    let req_id = out.request_id.clone().unwrap();
    assert!(!format!("{out:?}").contains("thr-123"));

    let decoded_cmd: ClientFrame =
        serde_json::from_str(&out.payload_json).expect("outbound command is valid ClientFrame");
    assert!(matches!(
        decoded_cmd,
        ClientFrame::LocateThread {
            req_id: ref r,
            client_request_id: ref c,
            ..
        } if r == &req_id && c == "idem-locate-1"
    ));

    // 2. Real serialized `HostFrame::command_ok` settles the pending request cleanly.
    let host_ok = serde_json::to_string(&HostFrame::command_ok(
        req_id.clone(),
        CommandValue::default(),
    ))
    .unwrap();
    let ok_ev = handle
        .handle_ingress_frame(
            "env-1".into(),
            "sock-1".into(),
            att.attachment_epoch,
            host_ok,
        )
        .unwrap();
    assert!(matches!(
        ok_ev,
        FfiRpcInboundEvent::Response { ref envelope, .. }
            if envelope.request_id == req_id && envelope.error.is_none()
    ));

    // 3. Real serialized `HostFrame::command_err` settles with structured error payload.
    let out2 = handle
        .begin_request(
            FfiRpcRequestSpec {
                environment_id: "env-1".into(),
                method: "locate_thread".into(),
                params_json: r#"{"threadId":"thr-456"}"#.into(),
                timeout_ms: Some(1_000),
            },
            "sock-1".into(),
            att.attachment_epoch,
            Some("idem-locate-2".into()),
            5_010,
        )
        .unwrap();
    let req_id2 = out2.request_id.clone().unwrap();
    let host_err = serde_json::to_string(&HostFrame::command_err(
        req_id2.clone(),
        CommandError {
            code: AgentSurfaceErrorCode::PermissionDenied,
            reason: "scope_missing".into(),
            message: "SECRET_HOST_DENIAL".into(),
            retryable: false,
            details: None,
        },
    ))
    .unwrap();
    let err_ev = handle
        .handle_ingress_frame(
            "env-1".into(),
            "sock-1".into(),
            att.attachment_epoch,
            host_err,
        )
        .unwrap();
    assert!(!format!("{err_ev:?}").contains("SECRET_HOST_DENIAL"));
    assert!(matches!(
        err_ev,
        FfiRpcInboundEvent::Response { ref envelope, .. }
            if envelope.request_id == req_id2
                && envelope.error.as_ref().is_some_and(|e| e.code == -32001)
    ));

    // 4. Outbound subscribe & unsubscribe deserialize cleanly as real `ClientFrame`s, and real
    //    `HostFrame::FleetSummary` preserves all sibling fields on ingress.
    let sub = handle
        .subscribe(
            "scope-a".into(),
            "sock-1".into(),
            att.attachment_epoch,
            FfiStreamTopic {
                environment_id: "env-1".into(),
                topic: "subscribe_fleet_summary".into(),
                cursor: None,
            },
            None,
        )
        .unwrap();
    let sub_id = sub.subscription_id.clone().unwrap();
    let decoded_sub: ClientFrame =
        serde_json::from_str(&sub.payload_json).expect("outbound subscribe is valid ClientFrame");
    assert!(matches!(
        decoded_sub,
        ClientFrame::SubscribeFleetSummary { sub_id: ref s } if s == &sub_id
    ));

    let fleet_frame = serde_json::to_string(&HostFrame::FleetSummary {
        sub_id: sub_id.clone(),
        seq: 9,
        machines: Vec::new(),
        alert_count: 3,
        home_node_id: Some("hub-1".into()),
    })
    .unwrap();
    let sub_ev = handle
        .handle_ingress_frame(
            "env-1".into(),
            "sock-1".into(),
            att.attachment_epoch,
            fleet_frame,
        )
        .unwrap();
    match sub_ev {
        FfiRpcInboundEvent::SubscriptionEvent {
            frame_type,
            payload_json,
            ..
        } => {
            assert_eq!(frame_type, "fleet_summary");
            let round_tripped: HostFrame = serde_json::from_str(&payload_json).unwrap();
            assert!(matches!(
                round_tripped,
                HostFrame::FleetSummary {
                    seq: 9,
                    alert_count: 3,
                    ..
                }
            ));
        }
        other => panic!("expected SubscriptionEvent, got {other:?}"),
    }

    let unsubs = handle.remove_scope("scope-a".into()).unwrap();
    assert_eq!(unsubs.len(), 1);
    let decoded_unsub: ClientFrame = serde_json::from_str(&unsubs[0].payload_json)
        .expect("outbound unsubscribe is valid ClientFrame");
    assert!(matches!(
        decoded_unsub,
        ClientFrame::Unsubscribe { sub_id: ref s } if s == &sub_id
    ));

    // 5. Revocation close latches environment.
    let close = handle
        .on_socket_closed(
            "env-1".into(),
            "sock-1".into(),
            att.attachment_epoch,
            Some(WS_CLOSE_REVOKED),
        )
        .unwrap();
    assert!(close.revoked);
    assert!(matches!(
        handle.attach_socket("env-1".into(), "sock-2".into()),
        Err(FfiRpcError::Revoked { .. })
    ));
}

#[test]
fn host_rpc_handle_rejects_bad_config_redacts_malformed_json_and_fences_a_b_a() {
    let mut cfg = default_rpc_session_config();
    cfg.max_frame_bytes = 0;
    assert!(matches!(
        HostRpcClientHandle::with_config(cfg),
        Err(FfiRpcError::InvalidRequest { .. })
    ));

    let small = FfiRpcSessionConfig {
        wire_protocol: FfiRpcWireProtocol::HostWs,
        max_frame_bytes: 128,
        max_pending_requests: 4,
        max_active_subscriptions: 4,
        default_timeout_ms: 1_000,
        max_timeout_ms: 5_000,
    };
    let handle = HostRpcClientHandle::with_config(small).unwrap();
    let a1 = handle
        .attach_socket("env-1".into(), "sock-a".into())
        .unwrap();
    let _b = handle
        .attach_socket("env-1".into(), "sock-b".into())
        .unwrap();
    let a2 = handle
        .attach_socket("env-1".into(), "sock-a".into())
        .unwrap();

    // Late 4401 from original sock-a (a1.attachment_epoch) must not revoke a2.
    let stale_close = handle
        .on_socket_closed(
            "env-1".into(),
            "sock-a".into(),
            a1.attachment_epoch,
            Some(WS_CLOSE_REVOKED),
        )
        .unwrap();
    assert!(!stale_close.was_active);
    assert!(!stale_close.revoked);

    let sentinel = "SECRET_FRAME_PAYLOAD_7741";
    let err = handle
        .handle_ingress_frame(
            "env-1".into(),
            "sock-a".into(),
            a2.attachment_epoch,
            format!("not-json-{sentinel}"),
        )
        .unwrap_err();
    assert!(matches!(err, FfiRpcError::MalformedFrame { .. }));
    assert!(!err.to_string().contains(sentinel));
}
