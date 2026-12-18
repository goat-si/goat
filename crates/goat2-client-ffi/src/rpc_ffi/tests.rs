//! Unit tests for the synchronous UniFFI `HostRpcClientHandle` facade (`M1-B`).

use crate::rpc_ffi::{
    FfiRpcError, FfiRpcInboundEvent, FfiRpcRequestSpec, FfiRpcSessionConfig, FfiStreamTopic,
    HostRpcClientHandle, WS_CLOSE_REVOKED, default_rpc_session_config,
};

#[test]
fn host_rpc_handle_fences_sockets_expires_deadlines_and_cleans_scopes() {
    let handle = HostRpcClientHandle::new();
    assert_eq!(default_rpc_session_config().default_timeout_ms, 30_000);

    assert!(
        handle
            .attach_socket("env-1".into(), "sock-1".into())
            .unwrap()
            .is_none()
    );

    let out = handle
        .begin_request(
            FfiRpcRequestSpec {
                environment_id: "env-1".into(),
                method: "threads.list".into(),
                params_json: "{}".into(),
                timeout_ms: Some(1_000),
            },
            "sock-1".into(),
            5_000,
        )
        .unwrap();
    let req_id = out.request_id.clone().unwrap();
    assert_eq!(req_id, "rpc-1");

    // Stale socket frame is ignored without disturbing pending state.
    let ignored = handle
        .handle_ingress_frame(
            "env-1".into(),
            "sock-stale".into(),
            format!(r#"{{"jsonrpc":"2.0","id":"{req_id}","result":{{}}}}"#),
        )
        .unwrap();
    assert!(matches!(
        ignored,
        FfiRpcInboundEvent::IgnoredStaleSocket { .. }
    ));

    // Valid response settles the request.
    let ok = handle
        .handle_ingress_frame(
            "env-1".into(),
            "sock-1".into(),
            format!(r#"{{"jsonrpc":"2.0","id":"{req_id}","result":{{"ok":true}}}}"#),
        )
        .unwrap();
    assert!(matches!(ok, FfiRpcInboundEvent::Response { .. }));

    // Timeout sweep works with deterministic clock.
    let out2 = handle
        .begin_request(
            FfiRpcRequestSpec {
                environment_id: "env-1".into(),
                method: "slow.op".into(),
                params_json: "{}".into(),
                timeout_ms: Some(250),
            },
            "sock-1".into(),
            6_000,
        )
        .unwrap();
    let expired = handle.expire_deadlines(6_250).unwrap();
    assert_eq!(expired.len(), 1);
    assert!(expired[0].is_timeout);
    assert_eq!(expired[0].request_id, out2.request_id.unwrap());

    // Subscription + remove_scope emits unsubscribe frame.
    let sub = handle
        .subscribe(
            "scope-a".into(),
            "sock-1".into(),
            FfiStreamTopic {
                environment_id: "env-1".into(),
                topic: "thread:1".into(),
                cursor: None,
            },
        )
        .unwrap();
    let unsubs = handle.remove_scope("scope-a".into()).unwrap();
    assert_eq!(unsubs.len(), 1);
    assert_eq!(unsubs[0].subscription_id, sub.subscription_id);

    // Revocation close latches environment.
    let close = handle
        .on_socket_closed("env-1".into(), "sock-1".into(), Some(WS_CLOSE_REVOKED))
        .unwrap();
    assert!(close.revoked);
    assert!(matches!(
        handle.attach_socket("env-1".into(), "sock-2".into()),
        Err(FfiRpcError::Revoked { .. })
    ));
}

#[test]
fn host_rpc_handle_rejects_bad_config_and_redacts_malformed_json() {
    let mut cfg = default_rpc_session_config();
    cfg.max_frame_bytes = 0;
    assert!(matches!(
        HostRpcClientHandle::with_config(cfg),
        Err(FfiRpcError::InvalidRequest { .. })
    ));

    let small = FfiRpcSessionConfig {
        max_frame_bytes: 128,
        max_pending_requests: 4,
        max_active_subscriptions: 4,
        default_timeout_ms: 1_000,
        max_timeout_ms: 5_000,
    };
    let handle = HostRpcClientHandle::with_config(small).unwrap();
    handle
        .attach_socket("env-1".into(), "sock-1".into())
        .unwrap();

    let sentinel = "SECRET_FRAME_PAYLOAD_7741";
    let err = handle
        .handle_ingress_frame(
            "env-1".into(),
            "sock-1".into(),
            format!("not-json-{sentinel}"),
        )
        .unwrap_err();
    assert!(matches!(err, FfiRpcError::MalformedFrame { .. }));
    assert!(!err.to_string().contains(sentinel));
}
