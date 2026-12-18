//! Unit tests for Host WS JSON-RPC codec, socket fencing, deadlines, and subscriptions (`M1-B`).

use crate::contracts::{CoreContractError, RpcRequestSpec};
use crate::rpc::{
    DEFAULT_RPC_TIMEOUT_MS, RpcError, RpcInboundEvent, RpcMultiplexer, RpcSessionConfig,
    StreamTopic, WS_CLOSE_REVOKED,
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
fn monotonic_correlation_ids_and_response_matching() {
    let mut mux = RpcMultiplexer::with_defaults();
    assert!(mux.attach_socket("env-1", "sock-1").unwrap().is_none());

    let f1 = mux
        .begin_request(&req("env-1", "threads.list", "{}", None), "sock-1", 1_000)
        .unwrap();
    let f2 = mux
        .begin_request(
            &req(
                "env-1",
                "threads.read",
                r#"{"threadId":"t-1"}"#,
                Some(5_000),
            ),
            "sock-1",
            1_010,
        )
        .unwrap();

    assert_eq!(f1.request_id.as_deref(), Some("rpc-1"));
    assert_eq!(f2.request_id.as_deref(), Some("rpc-2"));

    let parsed: Value = serde_json::from_str(&f1.payload_json).unwrap();
    assert_eq!(parsed["jsonrpc"], "2.0");
    assert_eq!(parsed["id"], "rpc-1");
    assert_eq!(parsed["method"], "threads.list");

    let ev = mux
        .handle_ingress_frame(
            "env-1",
            "sock-1",
            r#"{"jsonrpc":"2.0","id":"rpc-1","result":{"threads":[]}}"#,
        )
        .unwrap();
    match ev {
        RpcInboundEvent::Response {
            method, envelope, ..
        } => {
            assert_eq!(method, "threads.list");
            assert_eq!(envelope.request_id, "rpc-1");
            assert_eq!(envelope.result_json.as_deref(), Some(r#"{"threads":[]}"#));
            assert!(envelope.error.is_none());
        }
        other => panic!("expected response, got {other:?}"),
    }

    // Duplicate response for already-settled ID is ignored without error.
    let dup = mux
        .handle_ingress_frame(
            "env-1",
            "sock-1",
            r#"{"jsonrpc":"2.0","id":"rpc-1","result":{"threads":[]}}"#,
        )
        .unwrap();
    assert!(matches!(
        dup,
        RpcInboundEvent::IgnoredUnknownId { ref id, .. } if id == "rpc-1"
    ));

    // Host JSON-RPC error response maps cleanly into RpcErrorPayload.
    let err_ev = mux
        .handle_ingress_frame(
            "env-1",
            "sock-1",
            r#"{"jsonrpc":"2.0","id":"rpc-2","error":{"code":-32001,"message":"denied","data":{"scope":"read"}}}"#,
        )
        .unwrap();
    match err_ev {
        RpcInboundEvent::Response { envelope, .. } => {
            let payload = envelope.error.expect("error payload");
            assert_eq!(payload.code, -32001);
            assert_eq!(payload.message, "denied");
            assert_eq!(payload.data_json.as_deref(), Some(r#"{"scope":"read"}"#));
        }
        other => panic!("expected error response, got {other:?}"),
    }
}

#[test]
fn socket_id_fencing_drops_stale_responses_and_cross_env_spoofing() {
    let mut mux = RpcMultiplexer::with_defaults();
    mux.attach_socket("env-1", "sock-1").unwrap();
    mux.attach_socket("env-2", "sock-2").unwrap();

    let f1 = mux
        .begin_request(&req("env-1", "server.probe", "{}", None), "sock-1", 100)
        .unwrap();
    let req_id = f1.request_id.unwrap();

    // Cross-environment spoofing must NOT settle env-1's request.
    let spoof = mux
        .handle_ingress_frame(
            "env-2",
            "sock-2",
            &format!(r#"{{"jsonrpc":"2.0","id":"{req_id}","result":{{}}}}"#),
        )
        .unwrap();
    assert!(matches!(
        spoof,
        RpcInboundEvent::IgnoredStaleSocket { ref environment_id, .. } if environment_id == "env-2"
    ));
    assert_eq!(mux.snapshot().pending_request_count, 1);

    // Reconnecting env-1 with sock-3 fences & cancels sock-1's pending request.
    let report = mux
        .attach_socket("env-1", "sock-3")
        .unwrap()
        .expect("previous socket torn down");
    assert_eq!(report.socket_id, "sock-1");
    assert_eq!(report.failed_requests.len(), 1);
    assert!(matches!(
        report.failed_requests[0].error,
        RpcError::Cancelled { .. }
    ));

    // Stale frame arriving on sock-1 is dropped.
    let stale = mux
        .handle_ingress_frame(
            "env-1",
            "sock-1",
            &format!(r#"{{"jsonrpc":"2.0","id":"{req_id}","result":{{}}}}"#),
        )
        .unwrap();
    assert!(matches!(
        stale,
        RpcInboundEvent::IgnoredStaleSocket { ref socket_id, .. } if socket_id == "sock-1"
    ));

    // Stale close for sock-1 does not detach sock-3.
    let stale_close = mux.on_socket_closed("env-1", "sock-1", Some(1006)).unwrap();
    assert!(!stale_close.was_active);
    assert_eq!(mux.snapshot().attached_sockets.len(), 2);
}

#[test]
fn injectable_clock_deadlines_and_cancellation() {
    let mut mux = RpcMultiplexer::with_defaults();
    mux.attach_socket("env-1", "sock-1").unwrap();

    let fast = mux
        .begin_request(&req("env-1", "fast.op", "{}", Some(500)), "sock-1", 1_000)
        .unwrap();
    let slow = mux
        .begin_request(&req("env-1", "slow.op", "{}", None), "sock-1", 1_000)
        .unwrap();

    assert!(mux.expire_deadlines(1_499).is_empty());
    let expired = mux.expire_deadlines(1_500);
    assert_eq!(expired.len(), 1);
    assert_eq!(expired[0].request_id, fast.request_id.clone().unwrap());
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
            request_id: slow_id.clone(),
        }
    );
    assert!(
        mux.expire_deadlines(1_000 + DEFAULT_RPC_TIMEOUT_MS)
            .is_empty()
    );
}

#[test]
fn subscription_lifecycle_scope_cleanup_and_teardown() {
    let mut mux = RpcMultiplexer::with_defaults();
    mux.attach_socket("env-1", "sock-1").unwrap();

    let sub_a = mux
        .subscribe(
            "scope-thread-1",
            "sock-1",
            StreamTopic {
                environment_id: "env-1".into(),
                topic: "thread:t-1".into(),
                cursor: Some("cur-0".into()),
            },
        )
        .unwrap();
    let sub_b = mux
        .subscribe(
            "scope-thread-1",
            "sock-1",
            StreamTopic {
                environment_id: "env-1".into(),
                topic: "board:b-1".into(),
                cursor: None,
            },
        )
        .unwrap();
    let sub_c = mux
        .subscribe(
            "scope-other",
            "sock-1",
            StreamTopic {
                environment_id: "env-1".into(),
                topic: "fleet".into(),
                cursor: None,
            },
        )
        .unwrap();

    let sub_a_id = sub_a.subscription_id.unwrap();
    let sub_b_id = sub_b.subscription_id.unwrap();
    let sub_c_id = sub_c.subscription_id.unwrap();

    let stream_ev = mux
        .handle_ingress_frame(
            "env-1",
            "sock-1",
            &format!(
                r#"{{"jsonrpc":"2.0","method":"stream.event","params":{{"subId":"{sub_a_id}","cursor":"cur-1","payload":{{"delta":"hi"}}}}}}"#
            ),
        )
        .unwrap();
    match stream_ev {
        RpcInboundEvent::SubscriptionEvent {
            subscription_id,
            scope_id,
            topic,
            payload_json,
            ..
        } => {
            assert_eq!(subscription_id, sub_a_id);
            assert_eq!(scope_id, "scope-thread-1");
            assert_eq!(topic.cursor.as_deref(), Some("cur-1"));
            assert_eq!(payload_json, r#"{"delta":"hi"}"#);
        }
        other => panic!("expected subscription event, got {other:?}"),
    }

    // remove_scope cleans up both subscriptions in scope-thread-1 and emits unsubscribe frames.
    let unsub_frames = mux.remove_scope("scope-thread-1").unwrap();
    assert_eq!(unsub_frames.len(), 2);
    assert_eq!(
        unsub_frames
            .iter()
            .filter_map(|f| f.subscription_id.as_deref())
            .collect::<Vec<_>>(),
        vec![sub_a_id.as_str(), sub_b_id.as_str()]
    );

    // Late event on removed subscription is ignored cleanly.
    let late = mux
        .handle_ingress_frame(
            "env-1",
            "sock-1",
            &format!(r#"{{"subId":"{sub_a_id}","payload":{{"delta":"late"}}}}"#),
        )
        .unwrap();
    assert!(matches!(
        late,
        RpcInboundEvent::IgnoredUnknownId { ref id, .. } if id == &sub_a_id
    ));

    // Socket close cleans up remaining subscriptions on sock-1.
    let close = mux
        .on_socket_closed("env-1", "sock-1", Some(WS_CLOSE_REVOKED))
        .unwrap();
    assert!(close.was_active);
    assert!(close.revoked);
    assert_eq!(close.removed_subscription_ids, vec![sub_c_id]);
    assert!(mux.is_revoked("env-1"));

    // Re-attaching while revoked is blocked until revocation is explicitly cleared.
    assert!(matches!(
        mux.attach_socket("env-1", "sock-2"),
        Err(RpcError::Revoked { .. })
    ));
    assert!(mux.clear_revocation("env-1").unwrap());
    assert!(mux.attach_socket("env-1", "sock-2").unwrap().is_none());
}

#[test]
fn ingress_validation_bounds_malformed_frames_and_capacity() {
    let config = RpcSessionConfig {
        max_frame_bytes: 256,
        max_pending_requests: 1,
        max_active_subscriptions: 1,
        default_timeout_ms: 5_000,
        max_timeout_ms: 10_000,
    };
    let mut mux = RpcMultiplexer::new(config).unwrap();
    mux.attach_socket("env-1", "sock-1").unwrap();

    // Oversized frame rejected before JSON parse.
    let giant = "x".repeat(300);
    assert!(matches!(
        mux.handle_ingress_frame("env-1", "sock-1", &giant),
        Err(RpcError::PayloadTooLarge {
            bytes: 300,
            limit: 256
        })
    ));

    // Malformed / ambiguous frames rejected without panic.
    for bad in [
        "",
        "{not json",
        "[]",
        r#"{"jsonrpc":"1.0","id":"rpc-1","result":{}}"#,
        r#"{"jsonrpc":"2.0","id":"rpc-1"}"#,
        r#"{"jsonrpc":"2.0","id":"rpc-1","result":{},"error":{"code":-1,"message":"x"}}"#,
        r#"{"jsonrpc":"2.0","id":123,"result":{}}"#,
        r#"{"jsonrpc":"2.0","id":"rpc-1","error":{"code":"bad","message":"x"}}"#,
        r#"{"jsonrpc":"2.0","method":"notify","params":42}"#,
    ] {
        assert!(
            matches!(
                mux.handle_ingress_frame("env-1", "sock-1", bad),
                Err(RpcError::MalformedFrame { .. })
            ),
            "expected malformed frame error for {bad:?}"
        );
    }

    // Pending capacity cap enforced.
    mux.begin_request(&req("env-1", "a", "{}", None), "sock-1", 10)
        .unwrap();
    assert!(matches!(
        mux.begin_request(&req("env-1", "b", "{}", None), "sock-1", 10),
        Err(RpcError::Contract(
            CoreContractError::CapacityExceeded { .. }
        ))
    ));

    // Subscription capacity cap enforced.
    mux.subscribe(
        "s1",
        "sock-1",
        StreamTopic {
            environment_id: "env-1".into(),
            topic: "t1".into(),
            cursor: None,
        },
    )
    .unwrap();
    assert!(matches!(
        mux.subscribe(
            "s1",
            "sock-1",
            StreamTopic {
                environment_id: "env-1".into(),
                topic: "t2".into(),
                cursor: None,
            },
        ),
        Err(RpcError::Contract(
            CoreContractError::CapacityExceeded { .. }
        ))
    ));
}
