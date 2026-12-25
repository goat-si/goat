use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use super::*;

#[tokio::test]
async fn live_dispatch_trips_circuit_on_repeated_downstream_failures_and_fails_fast() {
    let cfg = circuit_breaker::CircuitBreakerConfig {
        failure_threshold: 3,
        window: Duration::from_secs(600),
        cooldown: Duration::from_secs(600),
        half_open_max_probes: 1,
        half_open_success_threshold: 1,
        max_tracked_keys: 64,
    };
    let breaker = circuit_breaker::McpCircuitBreaker::new(cfg).unwrap();
    let invocations = Arc::new(AtomicUsize::new(0));
    let args = json!({"instanceId": "external-mcp-a"});

    // First 3 downstream Unavailable failures hit the handler and open the circuit.
    for _ in 0..3 {
        let count = invocations.clone();
        let res = run_guarded_call(&breaker, "provider.check", &args, || async move {
            count.fetch_add(1, Ordering::SeqCst);
            SurfaceResult::err(
                ErrorCode::Unavailable,
                "provider_unavailable",
                "simulated downstream outage",
                true,
            )
        })
        .await;
        match res {
            SurfaceResult::Error { error } => assert_eq!(error.reason, "provider_unavailable"),
            other => panic!("expected provider_unavailable, got {other:?}"),
        }
    }
    assert_eq!(invocations.load(Ordering::SeqCst), 3);

    // 4th call fails fast with `circuit_open` without invoking the downstream handler again.
    let count = invocations.clone();
    let fast_fail = run_guarded_call(&breaker, "provider.check", &args, || async move {
        count.fetch_add(1, Ordering::SeqCst);
        SurfaceResult::ok(json!({}))
    })
    .await;
    assert_eq!(settlement(&fast_fail), Settle::Release);
    match fast_fail {
        SurfaceResult::Error { error } => {
            assert_eq!(error.code, ErrorCode::Unavailable);
            assert_eq!(error.reason, circuit_breaker::CIRCUIT_OPEN_ERROR_CODE);
            assert!(error.retryable);
            let details = error.details.expect("structured circuit_open details");
            assert_eq!(details["code"], "circuit_open");
            assert_eq!(details["provider"], "external-mcp-a");
            assert_eq!(details["tool"], "provider.check");
            assert_eq!(details["state"], "open");
            assert_eq!(details["failure_count"], 3);
            assert!(details["retry_after_ms"].as_u64().unwrap() > 0);
        }
        other => panic!("expected circuit_open error, got {other:?}"),
    }
    assert_eq!(invocations.load(Ordering::SeqCst), 3);

    // A distinct provider target remains isolated and succeeds cleanly.
    let other_args = json!({"instanceId": "external-mcp-b"});
    let other_res = run_guarded_call(&breaker, "provider.check", &other_args, || async move {
        SurfaceResult::ok(json!({"healthy": true}))
    })
    .await;
    assert!(matches!(other_res, SurfaceResult::Ok { .. }));
}

#[tokio::test]
async fn live_dispatch_does_not_trip_circuit_on_caller_errors() {
    let cfg = circuit_breaker::CircuitBreakerConfig {
        failure_threshold: 2,
        window: Duration::from_secs(600),
        cooldown: Duration::from_secs(600),
        half_open_max_probes: 1,
        half_open_success_threshold: 1,
        max_tracked_keys: 64,
    };
    let breaker = circuit_breaker::McpCircuitBreaker::new(cfg).unwrap();
    let invocations = Arc::new(AtomicUsize::new(0));
    let args = json!({"instanceId": "external-mcp-caller-err"});

    for _ in 0..4 {
        let count = invocations.clone();
        let res = run_guarded_call(&breaker, "provider.check", &args, || async move {
            count.fetch_add(1, Ordering::SeqCst);
            SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "permission_denied",
                "caller lacks grant",
                false,
            )
        })
        .await;
        match res {
            SurfaceResult::Error { error } => assert_eq!(error.reason, "permission_denied"),
            other => panic!("expected permission_denied, got {other:?}"),
        }
    }
    assert_eq!(invocations.load(Ordering::SeqCst), 4);
    assert_eq!(breaker.stats().open_count, 0);
}

#[tokio::test]
async fn local_core_tools_and_non_outage_reasons_never_trip_circuit() {
    let cfg = circuit_breaker::CircuitBreakerConfig {
        failure_threshold: 2,
        window: Duration::from_secs(600),
        cooldown: Duration::from_secs(600),
        half_open_max_probes: 1,
        half_open_success_threshold: 1,
        max_tracked_keys: 64,
    };
    let breaker = circuit_breaker::McpCircuitBreaker::new(cfg).unwrap();

    // Core local tools return None from circuit_key_for_call even on repeated errors.
    assert!(circuit_key_for_call("screen.run", &json!({"code": "1+1"})).is_none());
    assert!(circuit_key_for_call("thread.wait", &json!({"threadId": "t1"})).is_none());
    assert!(
        circuit_key_for_call("thread.send", &json!({"threadId": "t1", "text": "hi"})).is_none()
    );
    assert!(circuit_key_for_call("thread.read", &json!({"threadId": "t1"})).is_none());
    assert!(circuit_key_for_call("thread.launch", &json!({"title": "local"})).is_none());
    assert!(circuit_key_for_call("task.create", &json!({"task": "local"})).is_none());
    assert!(circuit_key_for_call("memory.search", &json!({"query": "x"})).is_none());
    assert!(circuit_key_for_call("provider.list", &json!({})).is_none());
    // Local host aliases and malformed caller-supplied targets are ignored.
    assert!(circuit_key_for_call("thread.send", &json!({"host": "localhost"})).is_none());
    assert!(circuit_key_for_call("thread.send", &json!({"host": "bad host\nname"})).is_none());

    for (path, reason, code) in [
        ("screen.run", "timeout", ErrorCode::Timeout),
        (
            "screen.run",
            "PreviewAutomationExecutionError",
            ErrorCode::Internal,
        ),
        ("thread.wait", "wait_timeout", ErrorCode::Timeout),
        ("thread.send", "orchestration_error", ErrorCode::Internal),
        ("thread.send", "storage_failed", ErrorCode::Internal),
    ] {
        for _ in 0..4 {
            let res = run_guarded_call(&breaker, path, &json!({}), || async move {
                SurfaceResult::err(code, reason, "local non-outage failure", true)
            })
            .await;
            match res {
                SurfaceResult::Error { error } => assert_eq!(error.reason, reason),
                other => panic!("expected {reason}, got {other:?}"),
            }
        }
    }
    assert_eq!(breaker.stats().tracked_keys, 0);
    assert_eq!(breaker.stats().open_count, 0);

    // Even on a remote-routed call, non-outage reasons must never trip the breaker.
    let remote_args = json!({"host": "peer-a", "threadId": "t1", "text": "hi"});
    for (reason, code) in [
        ("timeout", ErrorCode::Timeout),
        ("wait_timeout", ErrorCode::Timeout),
        ("PreviewAutomationExecutionError", ErrorCode::Internal),
        ("orchestration_error", ErrorCode::Internal),
        ("storage_failed", ErrorCode::Internal),
    ] {
        for _ in 0..3 {
            let res = run_guarded_call(&breaker, "thread.send", &remote_args, || async move {
                SurfaceResult::err(code, reason, "non-outage error", true)
            })
            .await;
            match res {
                SurfaceResult::Error { error } => assert_eq!(error.reason, reason),
                other => panic!("expected {reason}, got {other:?}"),
            }
        }
    }
    assert_eq!(breaker.stats().open_count, 0);
}

#[tokio::test]
async fn remote_transport_outages_trip_breaker_and_half_open_caller_error_releases_neutrally() {
    let cfg = circuit_breaker::CircuitBreakerConfig {
        failure_threshold: 2,
        window: Duration::from_secs(600),
        cooldown: Duration::from_millis(20),
        half_open_max_probes: 1,
        half_open_success_threshold: 1,
        max_tracked_keys: 64,
    };
    let breaker = circuit_breaker::McpCircuitBreaker::new(cfg).unwrap();
    let args = json!({"host": "peer-east", "threadId": "t1", "text": "ping"});
    let key = circuit_key_for_call("thread.send", &args).expect("remote call has circuit key");
    assert_eq!(key.provider, "remote:peer-east");
    assert_eq!(key.tool, "thread.send");

    // 2 genuine downstream transport failures trip the circuit.
    for reason in ["peer_unreachable", "host_unavailable"] {
        let res = run_guarded_call(&breaker, "thread.send", &args, || async move {
            SurfaceResult::err(ErrorCode::Unavailable, reason, "remote peer down", true)
        })
        .await;
        match res {
            SurfaceResult::Error { error } => assert_eq!(error.reason, reason),
            other => panic!("expected {reason}, got {other:?}"),
        }
    }

    // Open circuit fails fast immediately.
    let fast_fail = run_guarded_call(&breaker, "thread.send", &args, || async move {
        panic!("handler must not run while circuit is open")
    })
    .await;
    match fast_fail {
        SurfaceResult::Error { error } => {
            assert_eq!(error.reason, circuit_breaker::CIRCUIT_OPEN_ERROR_CODE);
        }
        other => panic!("expected circuit_open, got {other:?}"),
    }

    // Wait past short test cooldown (20 ms) so circuit admits a half-open probe.
    // discipline-allow: test-fixed-sleep moved unchanged from mcp/mod.rs
    tokio::time::sleep(Duration::from_millis(30)).await;

    // First half-open probe hits a caller error (`permission_denied`): settles neutrally
    // without re-opening the circuit!
    let caller_err = run_guarded_call(&breaker, "thread.send", &args, || async move {
        SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "permission_denied",
            "bad scope",
            false,
        )
    })
    .await;
    match caller_err {
        SurfaceResult::Error { error } => assert_eq!(error.reason, "permission_denied"),
        other => panic!("expected permission_denied, got {other:?}"),
    }
    let snap = breaker.snapshot(&key).unwrap();
    assert_eq!(snap.state, circuit_breaker::CircuitState::HalfOpen);
    assert_eq!(snap.in_flight_probes, 0);

    // Next valid probe runs immediately (NOT blocked by cooldown!) and closes the circuit.
    let recovered = run_guarded_call(&breaker, "thread.send", &args, || async move {
        SurfaceResult::ok(json!({"delivered": true}))
    })
    .await;
    assert!(matches!(recovered, SurfaceResult::Ok { .. }));
    assert_eq!(
        breaker.snapshot(&key).unwrap().state,
        circuit_breaker::CircuitState::Closed
    );
}

/// Review round 1 P1: a reply-mode wait that runs its whole (default or maximum) time must
/// end in the host's `still_running` answer, so the edge guard outlasts the host's 60 s bound
/// plus the resume; a remote one outlasts GOAT 1's 60 s answer margin too.
#[test]
fn reply_waits_outlast_the_host_bound_at_the_edge() {
    let wait = |extra: serde_json::Value| {
        let mut args = json!({"threadId": "t", "returnReply": true});
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        thread_wait_guard(&serde_json::from_value::<api::ThreadWaitArgs>(args).unwrap())
    };
    let host_max = Duration::from_secs(60);
    for local in [wait(json!({})), wait(json!({"timeoutMs": 60000}))] {
        assert!(local >= host_max + Duration::from_secs(10), "{local:?}");
    }
    assert!(wait(json!({"timeoutMs": 1000})) >= Duration::from_secs(11));
    assert!(wait(json!({"host": "peer-b"})) >= host_max + Duration::from_secs(90));
    let plain: api::ThreadWaitArgs = serde_json::from_value(json!({"threadId": "t"})).unwrap();
    assert_eq!(thread_wait_guard(&plain), host_max);
}

#[test]
fn circuit_key_for_call_covers_environment_usage() {
    // `environment.usage`: remote host is guarded; local, omitted, and fleet rollup are not.
    let usage_remote = circuit_key_for_call("environment.usage", &json!({ "host": "Peer-East" }))
        .expect("remote environment.usage must produce a circuit key");
    assert_eq!(usage_remote.provider, "remote:peer-east");
    assert_eq!(usage_remote.tool, "environment.usage");

    assert!(circuit_key_for_call("environment.usage", &json!({})).is_none());
    assert!(circuit_key_for_call("environment.usage", &json!({ "host": "local" })).is_none());
    assert!(circuit_key_for_call("environment.usage", &json!({ "fleet": true })).is_none());
}

#[test]
fn should_trip_circuit_recognizes_provider_fleet_and_transport_outages() {
    for reason in [
        "provider_unavailable",
        "providers_unavailable",
        "fleet_unavailable",
        "remote_host_unreachable",
        "remote_hosts_unavailable",
        "transfer_failed",
        "coordinator_closed",
    ] {
        let res = SurfaceResult::err(ErrorCode::Unavailable, reason, "simulated outage", true);
        assert!(
            should_trip_circuit(&res),
            "expected should_trip_circuit to return true for '{reason}'"
        );
    }

    for reason in [
        "permission_denied",
        "not_supported",
        "timeout",
        "storage_failed",
        "invalid_params",
    ] {
        let res = SurfaceResult::err(ErrorCode::Unavailable, reason, "non-outage", false);
        assert!(
            !should_trip_circuit(&res),
            "expected should_trip_circuit to return false for '{reason}'"
        );
    }
}

#[test]
fn remote_run_wait_guard_covers_handshake_and_answer_margin() {
    for extra in [
        json!({}),
        json!({"runId":"r"}),
        json!({"untilDelegatedWorkSettled":true}),
    ] {
        let mut args = json!({"threadId":"t","host":"peer-b","timeoutMs":60000});
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let wait = serde_json::from_value::<api::ThreadWaitArgs>(args).unwrap();
        assert!(!wait.reply_mode());
        assert!(thread_wait_guard(&wait) > Duration::from_secs(30 + 60 + 60));
    }
}

#[test]
fn the_third_identical_invalid_input_is_blocked_until_the_input_is_accepted() {
    let breaker = circuit_breaker::McpCircuitBreaker::with_default_config();
    let thread = goat2_contracts::ThreadId::from("t");
    let args = json!({"threadId": 7});
    let refused = || {
        SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "threadId must be a string",
            true,
        )
    };
    let call = |refused| match check_input_loop(&breaker, &thread, "thread.read", &args, refused) {
        Some(SurfaceResult::Error { error }) => Some(error),
        None => None,
        other => panic!("{other:?}"),
    };
    for _ in 0..2 {
        let error = call(Some(refused())).unwrap();
        assert_eq!(error.message, "threadId must be a string");
    }
    let blocked = call(Some(refused())).unwrap();
    assert!(blocked.message.starts_with("Blocked: thread.read"));
    assert!(blocked.message.contains("threadId must be a string"));
    assert!(!blocked.retryable);
    // The same input has become valid: it goes through at once and the streak is over.
    assert!(call(None).is_none());
    assert_eq!(
        call(Some(refused())).unwrap().message,
        "threadId must be a string"
    );
}
