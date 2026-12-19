//! Unit tests for Host WS wire adapter, socket/epoch fencing, deadlines, subscriptions, and redaction (`M1-B`).

use crate::contracts::{CoreContractError, RpcErrorPayload, RpcRequestSpec};
use crate::rpc::{
    DEFAULT_RPC_TIMEOUT_MS, RpcError, RpcInboundEvent, RpcMultiplexer, RpcSessionConfig,
    RpcWireProtocol, StreamTopic, WS_CLOSE_REVOKED,
};
use serde_json::Value;

fn req(env: &str, method: &str, params_json: &str, timeout_ms: Option<u64>) -> RpcRequestSpec {
    RpcRequestSpec {
        environment_id: env.into(),
        method: method.into(),
        params_json: params_json.into(),
        timeout_ms,
    }
}

#[test]
fn host_ws_commands_preserve_idempotency_and_match_command_result() {
    let mut mux = RpcMultiplexer::with_defaults();
    let att = mux.attach_socket("env-1", "sock-1").unwrap();
    assert_eq!(att.attachment_epoch, 1);

    let f1 = mux
        .begin_request(
            &req("env-1", "locate_thread", r#"{"threadId":"t-1"}"#, None),
            "sock-1",
            att.attachment_epoch,
            Some("idem-key-1"),
            1_000,
        )
        .unwrap();
    assert_eq!(f1.request_id.as_deref(), Some("rpc-1"));
    assert_eq!(f1.client_request_id.as_deref(), Some("idem-key-1"));

    // Wire shape matches type-tagged ClientFrame (reqId + clientRequestId + fields).
    let parsed: Value = serde_json::from_str(&f1.payload_json).unwrap();
    assert_eq!(parsed["type"], "locate_thread");
    assert_eq!(parsed["reqId"], "rpc-1");
    assert_eq!(parsed["clientRequestId"], "idem-key-1");
    assert_eq!(parsed["threadId"], "t-1");

    // Debug output redacts payload_json.
    assert!(!format!("{f1:?}").contains("t-1"));

    let ok_ev = mux
        .handle_ingress_frame(
            "env-1",
            "sock-1",
            att.attachment_epoch,
            r#"{"type":"command_result","reqId":"rpc-1","ok":true,"value":{"threadId":"t-1"}}"#,
        )
        .unwrap();
    match &ok_ev {
        RpcInboundEvent::Response {
            method, envelope, ..
        } => {
            assert_eq!(method, "locate_thread");
            assert_eq!(envelope.request_id, "rpc-1");
            assert_eq!(
                envelope.result_json.as_deref(),
                Some(r#"{"threadId":"t-1"}"#)
            );
            assert!(envelope.error.is_none());
        }
        other => panic!("expected response, got {other:?}"),
    }
    assert!(!format!("{ok_ev:?}").contains("t-1"));

    // Retry reuses clientRequestId with a fresh monotonic reqId.
    let f2 = mux
        .begin_request(
            &req(
                "env-1",
                "locate_thread",
                r#"{"threadId":"t-1"}"#,
                Some(5_000),
            ),
            "sock-1",
            att.attachment_epoch,
            Some("idem-key-1"),
            1_010,
        )
        .unwrap();
    assert_eq!(f2.request_id.as_deref(), Some("rpc-2"));

    // Host command_result error maps cleanly without leaking message into HostError Display.
    let err_ev = mux
        .handle_ingress_frame(
            "env-1",
            "sock-1",
            att.attachment_epoch,
            r#"{"type":"command_result","reqId":"rpc-2","ok":false,"error":{"code":"permission_denied","reason":"scope","message":"SENSITIVE_HOST_MSG","retryable":false}}"#,
        )
        .unwrap();
    match err_ev {
        RpcInboundEvent::Response { envelope, .. } => {
            let payload = envelope.error.expect("error payload");
            assert_eq!(payload.code, -32001);
            assert_eq!(payload.message, "SENSITIVE_HOST_MSG");
            let host_err = RpcError::HostError {
                method: "locate_thread".into(),
                payload: RpcErrorPayload {
                    code: payload.code,
                    message: payload.message,
                    data_json: payload.data_json,
                },
            };
            assert!(!host_err.to_string().contains("SENSITIVE_HOST_MSG"));
            assert!(!format!("{host_err:?}").contains("SENSITIVE_HOST_MSG"));
            let decoded = crate::rpc::decode_ingress_frame(
                RpcWireProtocol::HostWs,
                r#"{"type":"command_result","reqId":"rpc-2","ok":false,"error":{"code":"permission_denied","reason":"scope","message":"SENSITIVE_HOST_MSG","retryable":false}}"#,
                4096,
            )
            .unwrap();
            assert!(!format!("{decoded:?}").contains("SENSITIVE_HOST_MSG"));
        }
        other => panic!("expected error response, got {other:?}"),
    }
}

#[test]
fn socket_uniqueness_and_a_b_a_epoch_fencing_prevent_stale_revocation() {
    let mut mux = RpcMultiplexer::with_defaults();
    let env1_a1 = mux.attach_socket("env-1", "sock-a").unwrap();

    // Duplicate socket_id across environments is rejected with Conflict.
    assert!(matches!(
        mux.attach_socket("env-2", "sock-a"),
        Err(RpcError::Contract(CoreContractError::Conflict { .. }))
    ));

    let env2 = mux.attach_socket("env-2", "sock-2").unwrap();
    let f1 = mux
        .begin_request(
            &req("env-1", "locate_thread", r#"{"threadId":"t-1"}"#, None),
            "sock-a",
            env1_a1.attachment_epoch,
            Some("cid-1"),
            100,
        )
        .unwrap();
    let req_id = f1.request_id.unwrap();

    // Cross-environment spoof does not settle env-1's request.
    let spoof = mux
        .handle_ingress_frame(
            "env-2",
            "sock-2",
            env2.attachment_epoch,
            &format!(r#"{{"type":"command_result","reqId":"{req_id}","ok":true,"value":{{}}}}"#),
        )
        .unwrap();
    assert!(matches!(
        spoof,
        RpcInboundEvent::IgnoredStaleSocket { ref environment_id, .. } if environment_id == "env-2"
    ));

    // A -> B -> A socket_id reuse issues a fresh attachment_epoch (3 > 1).
    let env1_b = mux.attach_socket("env-1", "sock-b").unwrap();
    assert!(env1_b.previous_socket.is_some());
    let env1_a2 = mux.attach_socket("env-1", "sock-a").unwrap();
    assert!(env1_a2.attachment_epoch > env1_a1.attachment_epoch);

    // Late 4401 close from the ORIGINAL sock-a (epoch 1) MUST NOT revoke its replacement (epoch 3)!
    let late_close = mux
        .on_socket_closed(
            "env-1",
            "sock-a",
            env1_a1.attachment_epoch,
            Some(WS_CLOSE_REVOKED),
        )
        .unwrap();
    assert!(!late_close.was_active);
    assert!(!late_close.revoked);
    assert!(!mux.is_revoked("env-1"));

    // Late frame from epoch 1 is also ignored as stale.
    let stale_frame = mux
        .handle_ingress_frame(
            "env-1",
            "sock-a",
            env1_a1.attachment_epoch,
            r#"{"type":"ping","at":"2026-12-18T00:00:00Z"}"#,
        )
        .unwrap();
    assert!(matches!(
        stale_frame,
        RpcInboundEvent::IgnoredStaleSocket { attachment_epoch, .. } if attachment_epoch == env1_a1.attachment_epoch
    ));
}

#[test]
fn injectable_clock_deadlines_and_cancellation() {
    let mut mux = RpcMultiplexer::with_defaults();
    let att = mux.attach_socket("env-1", "sock-1").unwrap();

    let fast = mux
        .begin_request(
            &req("env-1", "locate_thread", r#"{"threadId":"t-1"}"#, Some(500)),
            "sock-1",
            att.attachment_epoch,
            Some("c1"),
            1_000,
        )
        .unwrap();
    let slow = mux
        .begin_request(
            &req("env-1", "locate_thread", r#"{"threadId":"t-2"}"#, None),
            "sock-1",
            att.attachment_epoch,
            Some("c2"),
            1_000,
        )
        .unwrap();

    assert!(mux.expire_deadlines(1_499).is_empty());
    let expired = mux.expire_deadlines(1_500);
    assert_eq!(expired.len(), 1);
    assert_eq!(
        expired[0].error,
        RpcError::Timeout {
            request_id: fast.request_id.unwrap(),
            timeout_ms: 500,
        }
    );

    let slow_id = slow.request_id.unwrap();
    let cancelled = mux.cancel_request(&slow_id).expect("cancelled");
    assert_eq!(
        cancelled.error,
        RpcError::Cancelled {
            request_id: slow_id,
        }
    );
    assert!(
        mux.expire_deadlines(1_000 + DEFAULT_RPC_TIMEOUT_MS)
            .is_empty()
    );
}

#[test]
fn host_ws_subscriptions_preserve_full_typed_events_and_clean_up_scopes() {
    let mut mux = RpcMultiplexer::with_defaults();
    let att = mux.attach_socket("env-1", "sock-1").unwrap();

    let sub_a = mux
        .subscribe(
            "scope-fleet",
            "sock-1",
            att.attachment_epoch,
            StreamTopic {
                environment_id: "env-1".into(),
                topic: "subscribe_fleet_summary".into(),
                cursor: None,
            },
            None,
        )
        .unwrap();
    let sub_a_id = sub_a.subscription_id.clone().unwrap();
    let wire_sub: Value = serde_json::from_str(&sub_a.payload_json).unwrap();
    assert_eq!(wire_sub["type"], "subscribe_fleet_summary");
    assert_eq!(wire_sub["subId"], sub_a_id);

    // Full typed event with sibling fields is preserved verbatim (never discarding siblings).
    let raw_event = format!(
        r#"{{"type":"fleet_summary","subId":"{sub_a_id}","seq":7,"alertCount":2,"data":{{"extra":1}},"machines":[]}}"#
    );
    let ev = mux
        .handle_ingress_frame("env-1", "sock-1", att.attachment_epoch, &raw_event)
        .unwrap();
    match ev {
        RpcInboundEvent::SubscriptionEvent {
            frame_type,
            payload_json,
            ..
        } => {
            assert_eq!(frame_type, "fleet_summary");
            let parsed: Value = serde_json::from_str(&payload_json).unwrap();
            assert_eq!(parsed["seq"], 7);
            assert_eq!(parsed["alertCount"], 2);
            assert_eq!(parsed["data"]["extra"], 1);
            assert!(parsed["machines"].is_array());
        }
        other => panic!("expected SubscriptionEvent, got {other:?}"),
    }

    // remove_scope emits HostWs `{ "type": "unsubscribe", "subId": ... }`.
    let unsubs = mux.remove_scope("scope-fleet").unwrap();
    assert_eq!(unsubs.len(), 1);
    let wire_unsub: Value = serde_json::from_str(&unsubs[0].payload_json).unwrap();
    assert_eq!(wire_unsub["type"], "unsubscribe");
    assert_eq!(wire_unsub["subId"], sub_a_id);
}

#[test]
fn explicit_jsonrpc2_mode_and_ingress_bounds_validation() {
    let config = RpcSessionConfig {
        wire_protocol: RpcWireProtocol::JsonRpc2,
        max_frame_bytes: 256,
        max_pending_requests: 1,
        max_active_subscriptions: 1,
        default_timeout_ms: 5_000,
        max_timeout_ms: 10_000,
    };
    let mut mux = RpcMultiplexer::new(config).unwrap();
    let att = mux.attach_socket("env-1", "sock-1").unwrap();

    let f = mux
        .begin_request(
            &req("env-1", "ext.ping", "{}", None),
            "sock-1",
            att.attachment_epoch,
            None,
            10,
        )
        .unwrap();
    let parsed: Value = serde_json::from_str(&f.payload_json).unwrap();
    assert_eq!(parsed["jsonrpc"], "2.0");
    assert_eq!(parsed["id"], "rpc-1");

    // Capacity exceeded enforced.
    assert!(matches!(
        mux.begin_request(
            &req("env-1", "ext.b", "{}", None),
            "sock-1",
            att.attachment_epoch,
            None,
            10,
        ),
        Err(RpcError::Contract(
            CoreContractError::CapacityExceeded { .. }
        ))
    ));

    // Oversized frame rejected before JSON parse.
    assert!(matches!(
        mux.handle_ingress_frame("env-1", "sock-1", att.attachment_epoch, &"x".repeat(300)),
        Err(RpcError::PayloadTooLarge {
            bytes: 300,
            limit: 256
        })
    ));

    // Malformed / ambiguous JSON-RPC 2.0 frames rejected without panic.
    for bad in [
        "",
        "{bad",
        "[]",
        r#"{"jsonrpc":"1.0","id":"rpc-1","result":{}}"#,
        r#"{"jsonrpc":"2.0","id":"rpc-1"}"#,
        r#"{"jsonrpc":"2.0","id":"rpc-1","result":{},"error":{"code":-1,"message":"x"}}"#,
    ] {
        assert!(
            matches!(
                mux.handle_ingress_frame("env-1", "sock-1", att.attachment_epoch, bad),
                Err(RpcError::MalformedFrame { .. })
            ),
            "expected malformed frame error for {bad:?}"
        );
    }
}
