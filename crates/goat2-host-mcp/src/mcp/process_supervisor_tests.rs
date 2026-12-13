use super::*;
use std::path::Path;

#[test]
fn five_crashes_within_ten_minutes_quarantines_fail_closed_until_manual_restart() {
    let sup = McpProcessSupervisor::with_default_config();
    let t0 = Instant::now();

    // 4 crashes within 10 minutes -> Crashed + RestartAllowed with exponential backoff
    for i in 0..4 {
        let now = t0 + Duration::from_secs(i * 60);
        let permit = sup.admit_start_at("flaky-mcp", now).unwrap();
        assert!(sup.mark_initialized_at(
            "flaky-mcp",
            permit.generation,
            Some(1000 + i as u32),
            now
        ));
        match sup.record_crash_at(
            "flaky-mcp",
            Some(permit.generation),
            "exit status 1",
            now + Duration::from_secs(1),
        ) {
            CrashOutcome::RestartAllowed {
                crashes_in_window,
                remaining_restarts,
                backoff,
            } => {
                assert_eq!(crashes_in_window, (i as usize) + 1);
                assert_eq!(remaining_restarts, 5 - ((i as usize) + 1));
                assert_eq!(backoff, Duration::from_secs(1u64 << i));
            }
            other => panic!("expected RestartAllowed on crash {}, got {other:?}", i + 1),
        }
    }

    // During backoff after 4th crash (backoff = 8s), admit_start MUST refuse with BackoffActive
    let t_backoff = t0 + Duration::from_secs(3 * 60 + 2);
    assert!(matches!(
        sup.admit_start_at("flaky-mcp", t_backoff),
        Err(SupervisorAdmitError::BackoffActive { .. })
    ));

    // 5th crash at t0 + 240s -> Quarantined fail-closed!
    let t5 = t0 + Duration::from_secs(240);
    let permit = sup.admit_start_at("flaky-mcp", t5).unwrap();
    let quarantined = match sup.record_crash_at(
        "flaky-mcp",
        Some(permit.generation),
        "SIGSEGV",
        t5 + Duration::from_secs(1),
    ) {
        CrashOutcome::Quarantined(q) => q,
        other => panic!("expected Quarantined on 5th crash, got {other:?}"),
    };
    assert_eq!(quarantined.code, ERR_MCP_SERVER_QUARANTINED);
    assert_eq!(quarantined.crashes_in_window, 5);
    assert!(quarantined.diagnostic.contains("quarantined"));

    // Even 20 minutes later, Quarantined MUST stay fail-closed (no auto-respawn!)
    let err = sup
        .admit_start_at("flaky-mcp", t5 + Duration::from_secs(1200))
        .unwrap_err();
    assert!(matches!(err, SupervisorAdmitError::Quarantined(_)));
    match err.to_surface_result() {
        SurfaceResult::Error { error } => {
            assert_eq!(error.code, ErrorCode::Unavailable);
            assert_eq!(error.reason, ERR_MCP_SERVER_QUARANTINED);
            assert!(!error.retryable);
        }
        other => panic!("expected Unavailable SurfaceResult, got {other:?}"),
    }

    // Explicit manual restart clears quarantine and transitions to Starting -> Running
    let t_reset = t5 + Duration::from_secs(1201);
    let reset = sup.manual_restart_at("flaky-mcp", t_reset).unwrap();
    assert_eq!(reset.previous_state, SupervisorState::Quarantined);
    assert_eq!(reset.cleared_crashes, 5);
    assert!(sup.mark_initialized_at(
        "flaky-mcp",
        reset.generation,
        Some(2000),
        t_reset + Duration::from_secs(1)
    ));

    let snap = sup
        .status_at("flaky-mcp", t_reset + Duration::from_secs(2))
        .unwrap();
    assert_eq!(snap.state, SupervisorState::Running);
    assert_eq!(snap.crashes_in_window, 0);
    assert_eq!(snap.manual_restart_count, 1);
}

#[test]
fn crashes_outside_ten_minute_window_expire_cleanly_without_quarantine() {
    let sup = McpProcessSupervisor::with_default_config();
    let t0 = Instant::now();

    // 4 crashes at t0, t0+60s, t0+120s, t0+180s
    for i in 0..4 {
        let now = t0 + Duration::from_secs(i * 60);
        let permit = sup.admit_start_at("intermittent", now).unwrap();
        sup.record_crash_at(
            "intermittent",
            Some(permit.generation),
            "transient",
            now + Duration::from_secs(1),
        );
    }

    // 5th crash at t0 + 602s: the first crash at t0+1s is >= 600s old and expires!
    let t_later = t0 + Duration::from_secs(602);
    let permit = sup.admit_start_at("intermittent", t_later).unwrap();
    match sup.record_crash_at(
        "intermittent",
        Some(permit.generation),
        "transient",
        t_later + Duration::from_secs(1),
    ) {
        CrashOutcome::RestartAllowed {
            crashes_in_window,
            remaining_restarts,
            ..
        } => {
            assert_eq!(crashes_in_window, 4);
            assert_eq!(remaining_restarts, 1);
        }
        other => panic!("expired crash should not trip quarantine, got {other:?}"),
    }
}

#[test]
fn sandbox_failure_transitions_to_failed_closed_and_never_auto_recovers() {
    let sup = McpProcessSupervisor::with_default_config();
    let t0 = Instant::now();

    let permit = sup.admit_start_at("sandboxed-mcp", t0).unwrap();
    let failed = sup
        .record_sandbox_failure_at(
            "sandboxed-mcp",
            permit.generation,
            "seatbelt profile denied",
            t0 + Duration::from_secs(1),
        )
        .expect("must transition to FailedClosed");
    assert_eq!(failed.code, ERR_MCP_SERVER_FAILED_CLOSED);

    // Subsequent automatic start MUST fail closed
    let err = sup
        .admit_start_at("sandboxed-mcp", t0 + Duration::from_secs(900))
        .unwrap_err();
    assert!(matches!(err, SupervisorAdmitError::FailedClosed(_)));

    // Explicit manual restart recovers
    let reset = sup
        .manual_restart_at("sandboxed-mcp", t0 + Duration::from_secs(901))
        .unwrap();
    assert_eq!(reset.previous_state, SupervisorState::FailedClosed);
    assert!(sup.mark_initialized_at(
        "sandboxed-mcp",
        reset.generation,
        Some(42),
        t0 + Duration::from_secs(902)
    ));
}

#[test]
fn late_or_duplicate_crash_events_never_clear_failed_closed_or_quarantined() {
    let sup = McpProcessSupervisor::with_default_config();
    let t0 = Instant::now();

    // 1. Late same-generation crash after FailedClosed MUST keep FailedClosed
    let p1 = sup.admit_start_at("sbx-srv", t0).unwrap();
    assert!(
        sup.record_sandbox_failure_at("sbx-srv", p1.generation, "sandbox denied", t0)
            .is_some()
    );
    assert_eq!(
        sup.record_crash_at(
            "sbx-srv",
            Some(p1.generation),
            "late exit",
            t0 + Duration::from_secs(5)
        ),
        CrashOutcome::IgnoredStaleGeneration
    );
    assert!(matches!(
        sup.admit_start_at("sbx-srv", t0 + Duration::from_secs(10)),
        Err(SupervisorAdmitError::FailedClosed(_))
    ));

    // 2. Duplicate/late crash after Quarantined (even >10 min later) MUST stay Quarantined
    let mut last_gen = 0;
    for i in 0..5 {
        let now = t0 + Duration::from_secs(i * 30);
        let p = sup.admit_start_at("q-srv", now).unwrap();
        last_gen = p.generation;
        sup.record_crash_at(
            "q-srv",
            Some(p.generation),
            "boom",
            now + Duration::from_secs(1),
        );
    }
    assert!(matches!(
        sup.record_crash_at(
            "q-srv",
            Some(last_gen),
            "late duplicate",
            t0 + Duration::from_secs(3600),
        ),
        CrashOutcome::Quarantined(_)
    ));
    assert!(matches!(
        sup.admit_start_at("q-srv", t0 + Duration::from_secs(3601)),
        Err(SupervisorAdmitError::Quarantined(_))
    ));
}

#[test]
fn idle_stop_requires_ttl_and_zero_inflight_calls_and_subscriptions() {
    let sup = McpProcessSupervisor::with_default_config();
    let t0 = Instant::now();

    let permit = sup.admit_start_at("idle-mcp", t0).unwrap();
    assert!(sup.mark_initialized_at("idle-mcp", permit.generation, Some(99), t0));

    // Active call blocks idle stop even after TTL
    assert!(sup.begin_call_at("idle-mcp", t0));
    assert!(!sup.begin_idle_stop_at("idle-mcp", t0 + Duration::from_secs(300)));
    sup.end_call_at("idle-mcp", t0 + Duration::from_secs(301));

    // Active subscription blocks idle stop even after TTL
    sup.set_subscriptions_at("idle-mcp", 1, t0 + Duration::from_secs(301));
    assert!(!sup.begin_idle_stop_at("idle-mcp", t0 + Duration::from_secs(600)));
    sup.set_subscriptions_at("idle-mcp", 0, t0 + Duration::from_secs(601));

    // Before TTL elapses -> refused
    assert!(!sup.begin_idle_stop_at("idle-mcp", t0 + Duration::from_secs(700)));

    // After TTL elapses with 0 in-flight calls and 0 subscriptions -> IdleStopping -> Stopped
    assert!(sup.begin_idle_stop_at("idle-mcp", t0 + Duration::from_secs(721)));
    assert!(sup.complete_idle_stop_at(
        "idle-mcp",
        permit.generation,
        t0 + Duration::from_secs(722)
    ));
    let snap = sup
        .status_at("idle-mcp", t0 + Duration::from_secs(722))
        .unwrap();
    assert_eq!(snap.state, SupervisorState::Stopped);
    assert_eq!(snap.crashes_in_window, 0);
}

#[test]
fn capacity_guard_never_evicts_quarantined_servers() {
    let cfg = ProcessSupervisorConfig {
        max_restarts: 1,
        max_tracked_servers: 1,
        ..Default::default()
    };
    let sup = McpProcessSupervisor::new(cfg).unwrap();
    let t0 = Instant::now();

    let permit = sup.admit_start_at("bad-server", t0).unwrap();
    assert!(matches!(
        sup.record_crash_at("bad-server", Some(permit.generation), "boom", t0),
        CrashOutcome::Quarantined(_)
    ));

    // A second server MUST NOT evict the quarantined entry
    assert!(matches!(
        sup.admit_start_at("other-server", t0 + Duration::from_secs(1)),
        Err(SupervisorAdmitError::CapacityExceeded { .. })
    ));
}

#[test]
fn safe_python_probe_rejects_windows_store_stubs_and_unconfigured_macos_clt_shims() {
    assert_eq!(
        validate_python_executable(
            Path::new(r"C:\Users\dev\AppData\Local\Microsoft\WindowsApps\python3.exe"),
            false,
            true,
        ),
        Err(PythonProbeRejection::WindowsStoreAliasStub)
    );
    assert_eq!(
        validate_python_executable(Path::new("/usr/bin/python3"), true, false),
        Err(PythonProbeRejection::MacOsUnconfiguredCltShim)
    );
    assert_eq!(
        validate_python_executable(Path::new("/usr/bin/python3"), true, true),
        Ok(())
    );
    assert_eq!(
        validate_python_executable(Path::new("/opt/homebrew/bin/python3"), true, false),
        Ok(())
    );
}
