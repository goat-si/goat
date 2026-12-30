use super::*;

fn test_config() -> CircuitBreakerConfig {
    CircuitBreakerConfig {
        failure_threshold: 3,
        window: Duration::from_secs(60),
        cooldown: Duration::from_secs(30),
        half_open_max_probes: 1,
        half_open_success_threshold: 1,
        max_tracked_keys: 16,
    }
}

#[test]
fn config_validation_rejects_zero_values() {
    let base = CircuitBreakerConfig::default();
    assert!(base.validate().is_ok());

    let mut c = base;
    c.failure_threshold = 0;
    assert_eq!(
        McpCircuitBreaker::new(c).unwrap_err(),
        CircuitBreakerConfigError::ZeroFailureThreshold
    );

    let mut c = base;
    c.window = Duration::ZERO;
    assert_eq!(
        McpCircuitBreaker::new(c).unwrap_err(),
        CircuitBreakerConfigError::ZeroWindow
    );

    let mut c = base;
    c.cooldown = Duration::ZERO;
    assert_eq!(
        McpCircuitBreaker::new(c).unwrap_err(),
        CircuitBreakerConfigError::ZeroCooldown
    );

    let mut c = base;
    c.half_open_max_probes = 0;
    assert_eq!(
        McpCircuitBreaker::new(c).unwrap_err(),
        CircuitBreakerConfigError::ZeroHalfOpenMaxProbes
    );

    let mut c = base;
    c.half_open_success_threshold = 0;
    assert_eq!(
        McpCircuitBreaker::new(c).unwrap_err(),
        CircuitBreakerConfigError::ZeroHalfOpenSuccessThreshold
    );

    let mut c = base;
    c.max_tracked_keys = 0;
    assert_eq!(
        McpCircuitBreaker::new(c).unwrap_err(),
        CircuitBreakerConfigError::ZeroMaxTrackedKeys
    );
}

#[test]
fn closed_to_open_to_half_open_to_closed_lifecycle() {
    let breaker = McpCircuitBreaker::new(test_config()).unwrap();
    let key = CircuitKey::new("  docs-mcp ", " search_docs ");
    assert_eq!(key.provider, "docs-mcp");
    assert_eq!(key.tool, "search_docs");

    let t0 = Instant::now();

    // 2 failures keep circuit closed.
    for i in 0..2 {
        let permit = breaker
            .acquire_at(key.clone(), t0 + Duration::from_secs(i))
            .unwrap();
        assert!(!permit.is_half_open_probe());
        permit.record_failure_at(t0 + Duration::from_secs(i));
    }
    assert_eq!(
        breaker
            .snapshot_at(&key, t0 + Duration::from_secs(2))
            .unwrap()
            .state,
        CircuitState::Closed
    );

    // 3rd failure opens the circuit.
    let p3 = breaker
        .acquire_at(key.clone(), t0 + Duration::from_secs(2))
        .unwrap();
    p3.record_failure_at(t0 + Duration::from_secs(2));

    // During cooldown, calls are immediately rejected with structured circuit_open error.
    let err = breaker
        .acquire_at(key.clone(), t0 + Duration::from_secs(12))
        .unwrap_err();
    assert_eq!(err.code, CIRCUIT_OPEN_ERROR_CODE);
    assert_eq!(err.provider, "docs-mcp");
    assert_eq!(err.tool, "search_docs");
    assert_eq!(err.state, "open");
    assert_eq!(err.failure_count, 3);
    assert_eq!(err.retry_after_ms, 20_000);

    let json = err.to_json_value();
    assert_eq!(json["code"], "circuit_open");
    assert_eq!(json["provider"], "docs-mcp");
    assert_eq!(json["tool"], "search_docs");
    assert_eq!(json["state"], "open");
    assert_eq!(json["failure_count"], 3);
    assert_eq!(json["retry_after_ms"], 20_000);

    // After cooldown elapses (t0 + 2 + 30 = t0 + 32), half-open probe is admitted.
    let probe = breaker
        .acquire_at(key.clone(), t0 + Duration::from_secs(32))
        .unwrap();
    assert!(probe.is_half_open_probe());
    assert_eq!(
        breaker
            .snapshot_at(&key, t0 + Duration::from_secs(32))
            .unwrap()
            .state,
        CircuitState::HalfOpen
    );

    // Second concurrent caller during active probe receives half_open_saturated.
    let sat = breaker
        .acquire_at(key.clone(), t0 + Duration::from_secs(33))
        .unwrap_err();
    assert_eq!(sat.code, CIRCUIT_OPEN_ERROR_CODE);
    assert_eq!(sat.state, "half_open_saturated");
    assert!(sat.retry_after_ms > 0);

    // Probe succeeds -> transitions back to Closed and clears failure history.
    probe.record_success_at(t0 + Duration::from_secs(34));
    let snap = breaker
        .snapshot_at(&key, t0 + Duration::from_secs(34))
        .unwrap();
    assert_eq!(snap.state, CircuitState::Closed);
    assert_eq!(snap.failures_in_window, 0);
    assert_eq!(snap.in_flight_probes, 0);
}

#[test]
fn sliding_window_expires_old_failures() {
    let breaker = McpCircuitBreaker::new(test_config()).unwrap();
    let key = CircuitKey::new("git-mcp", "diff");
    let t0 = Instant::now();

    // Two failures at t=0 and t=10.
    breaker
        .acquire_at(key.clone(), t0)
        .unwrap()
        .record_failure_at(t0);
    breaker
        .acquire_at(key.clone(), t0 + Duration::from_secs(10))
        .unwrap()
        .record_failure_at(t0 + Duration::from_secs(10));

    // At t=61, failure at t=0 has aged out of the 60s window, so one more failure keeps it Closed.
    breaker
        .acquire_at(key.clone(), t0 + Duration::from_secs(61))
        .unwrap()
        .record_failure_at(t0 + Duration::from_secs(61));
    let snap = breaker
        .snapshot_at(&key, t0 + Duration::from_secs(61))
        .unwrap();
    assert_eq!(snap.state, CircuitState::Closed);
    assert_eq!(snap.failures_in_window, 2);

    // One more failure at t=62 reaches threshold 3 -> Open.
    breaker
        .acquire_at(key.clone(), t0 + Duration::from_secs(62))
        .unwrap()
        .record_failure_at(t0 + Duration::from_secs(62));
    assert_eq!(
        breaker
            .snapshot_at(&key, t0 + Duration::from_secs(62))
            .unwrap()
            .state,
        CircuitState::Open
    );
}

#[test]
fn half_open_failure_reopens_and_restarts_cooldown() {
    let breaker = McpCircuitBreaker::new(test_config()).unwrap();
    let key = CircuitKey::new("search", "query");
    let t0 = Instant::now();

    for _ in 0..3 {
        breaker
            .acquire_at(key.clone(), t0)
            .unwrap()
            .record_failure_at(t0);
    }

    // Cooldown expires at t0 + 30s.
    let probe = breaker
        .acquire_at(key.clone(), t0 + Duration::from_secs(30))
        .unwrap();
    assert!(probe.is_half_open_probe());

    // Probe fails at t0 + 35s -> restarts 30s cooldown until t0 + 65s.
    probe.record_failure_at(t0 + Duration::from_secs(35));
    let err = breaker
        .acquire_at(key.clone(), t0 + Duration::from_secs(50))
        .unwrap_err();
    assert_eq!(err.state, "open");
    assert_eq!(err.retry_after_ms, 15_000);
    assert_eq!(err.failure_count, 4);

    // At t0 + 65s, a fresh probe is admitted.
    let probe2 = breaker
        .acquire_at(key.clone(), t0 + Duration::from_secs(65))
        .unwrap();
    assert!(probe2.is_half_open_probe());
    probe2.record_success_at(t0 + Duration::from_secs(66));
    assert_eq!(
        breaker
            .snapshot_at(&key, t0 + Duration::from_secs(66))
            .unwrap()
            .state,
        CircuitState::Closed
    );
}

#[test]
fn half_open_multi_probe_success_threshold() {
    let mut cfg = test_config();
    cfg.half_open_max_probes = 2;
    cfg.half_open_success_threshold = 2;
    let breaker = McpCircuitBreaker::new(cfg).unwrap();
    let key = CircuitKey::new("db", "select");
    let t0 = Instant::now();

    for _ in 0..3 {
        breaker
            .acquire_at(key.clone(), t0)
            .unwrap()
            .record_failure_at(t0);
    }

    let t_probe = t0 + Duration::from_secs(30);
    let p1 = breaker.acquire_at(key.clone(), t_probe).unwrap();
    let p2 = breaker.acquire_at(key.clone(), t_probe).unwrap();
    assert!(p1.is_half_open_probe());
    assert!(p2.is_half_open_probe());

    // Third concurrent probe is rejected while 2 are in flight.
    let sat = breaker.acquire_at(key.clone(), t_probe).unwrap_err();
    assert_eq!(sat.state, "half_open_saturated");

    // First success keeps circuit HalfOpen until threshold (2) is reached.
    p1.record_success_at(t_probe + Duration::from_secs(1));
    assert_eq!(
        breaker
            .snapshot_at(&key, t_probe + Duration::from_secs(1))
            .unwrap()
            .state,
        CircuitState::HalfOpen
    );

    // Second success closes the circuit.
    p2.record_success_at(t_probe + Duration::from_secs(2));
    assert_eq!(
        breaker
            .snapshot_at(&key, t_probe + Duration::from_secs(2))
            .unwrap()
            .state,
        CircuitState::Closed
    );
}

#[test]
fn dropped_half_open_permit_recovers_without_deadlock() {
    let breaker = McpCircuitBreaker::new(test_config()).unwrap();
    let key = CircuitKey::new("flaky", "run");
    let t0 = Instant::now();

    for _ in 0..3 {
        breaker
            .acquire_at(key.clone(), t0)
            .unwrap()
            .record_failure_at(t0);
    }

    let t_probe = t0 + Duration::from_secs(30);
    let probe = breaker.acquire_at(key.clone(), t_probe).unwrap();
    assert!(probe.is_half_open_probe());
    // Drop without calling record_success or record_failure (e.g. panic or cancellation).
    drop(probe);

    // Circuit re-opened cleanly with 0 in-flight probes.
    let snap = breaker.snapshot_at(&key, t_probe).unwrap();
    assert_eq!(snap.state, CircuitState::Open);
    assert_eq!(snap.in_flight_probes, 0);

    // Immediately blocked during re-opened cooldown.
    let err = breaker
        .acquire_at(key.clone(), t_probe + Duration::from_secs(1))
        .unwrap_err();
    assert_eq!(err.state, "open");

    // After cooldown elapses again, a new probe is admitted (no deadlock).
    let probe2 = breaker
        .acquire_at(key.clone(), t_probe + Duration::from_secs(31))
        .unwrap();
    assert!(probe2.is_half_open_probe());
    probe2.record_success_at(t_probe + Duration::from_secs(32));
    assert_eq!(
        breaker
            .snapshot_at(&key, t_probe + Duration::from_secs(32))
            .unwrap()
            .state,
        CircuitState::Closed
    );
}

#[test]
fn per_tool_and_per_provider_isolation() {
    let breaker = McpCircuitBreaker::new(test_config()).unwrap();
    let k1 = CircuitKey::new("provider-a", "tool-1");
    let k2 = CircuitKey::new("provider-a", "tool-2");
    let k3 = CircuitKey::new("provider-b", "tool-1");
    let wide = CircuitKey::provider_wide("provider-a");
    assert_eq!(wide.tool, PROVIDER_WIDE_TOOL);

    let t0 = Instant::now();
    for _ in 0..3 {
        breaker
            .acquire_at(k1.clone(), t0)
            .unwrap()
            .record_failure_at(t0);
    }

    // k1 is Open, while k2, k3, and wide remain Closed and admit calls.
    assert!(breaker.acquire_at(k1.clone(), t0).is_err());
    breaker
        .acquire_at(k2.clone(), t0)
        .unwrap()
        .record_success_at(t0);
    breaker
        .acquire_at(k3.clone(), t0)
        .unwrap()
        .record_success_at(t0);
    breaker
        .acquire_at(wide.clone(), t0)
        .unwrap()
        .record_success_at(t0);
}

#[test]
fn bounded_key_eviction_and_fail_closed_when_all_open() {
    let mut cfg = test_config();
    cfg.failure_threshold = 1;
    cfg.max_tracked_keys = 2;
    let breaker = McpCircuitBreaker::new(cfg).unwrap();
    let t0 = Instant::now();

    let k1 = CircuitKey::new("p", "t1");
    let k2 = CircuitKey::new("p", "t2");
    let k3 = CircuitKey::new("p", "t3");

    // Fill table with two idle Closed keys.
    breaker
        .acquire_at(k1.clone(), t0)
        .unwrap()
        .record_success_at(t0);
    breaker
        .acquire_at(k2.clone(), t0 + Duration::from_secs(1))
        .unwrap()
        .record_success_at(t0 + Duration::from_secs(1));

    // Adding k3 evicts the oldest idle Closed entry (k1).
    breaker
        .acquire_at(k3.clone(), t0 + Duration::from_secs(2))
        .unwrap()
        .record_success_at(t0 + Duration::from_secs(2));
    assert!(
        breaker
            .snapshot_at(&k1, t0 + Duration::from_secs(2))
            .is_none()
    );
    assert!(
        breaker
            .snapshot_at(&k2, t0 + Duration::from_secs(2))
            .is_some()
    );
    assert!(
        breaker
            .snapshot_at(&k3, t0 + Duration::from_secs(2))
            .is_some()
    );
    assert_eq!(breaker.stats().evictions, 1);
    assert_eq!(breaker.stats().tracked_keys, 2);

    // Open both k2 and k3.
    breaker
        .acquire_at(k2.clone(), t0 + Duration::from_secs(3))
        .unwrap()
        .record_failure_at(t0 + Duration::from_secs(3));
    breaker
        .acquire_at(k3.clone(), t0 + Duration::from_secs(4))
        .unwrap()
        .record_failure_at(t0 + Duration::from_secs(4));

    // While both are actively Open, a new key fails closed without exceeding max_tracked_keys.
    let k4 = CircuitKey::new("p", "t4");
    let err = breaker
        .acquire_at(k4.clone(), t0 + Duration::from_secs(5))
        .unwrap_err();
    assert_eq!(err.code, CIRCUIT_OPEN_ERROR_CODE);
    assert_eq!(err.state, "open");
    assert!(err.retry_after_ms > 0);
    assert_eq!(breaker.stats().tracked_keys, 2);

    // Once k2's cooldown has expired, k4 evicts the expired Open entry (k2) and is admitted.
    breaker
        .acquire_at(k4.clone(), t0 + Duration::from_secs(34))
        .unwrap()
        .record_success_at(t0 + Duration::from_secs(34));
    assert!(
        breaker
            .snapshot_at(&k2, t0 + Duration::from_secs(34))
            .is_none()
    );
    assert!(
        breaker
            .snapshot_at(&k4, t0 + Duration::from_secs(34))
            .is_some()
    );
    assert_eq!(breaker.stats().tracked_keys, 2);
    assert_eq!(breaker.stats().evictions, 2);
}

#[test]
fn default_config_uses_ten_minute_window_and_open_cooldown() {
    assert_eq!(DEFAULT_FAILURE_WINDOW, Duration::from_secs(600));
    assert_eq!(DEFAULT_COOLDOWN, Duration::from_secs(600));

    let breaker = McpCircuitBreaker::with_default_config();
    assert_eq!(breaker.config().window, Duration::from_secs(600));
    assert_eq!(breaker.config().cooldown, Duration::from_secs(600));
    assert_eq!(
        breaker.config().failure_threshold,
        DEFAULT_FAILURE_THRESHOLD
    );

    let key = CircuitKey::new("external-mcp", "query");
    let t0 = Instant::now();
    for i in 0..DEFAULT_FAILURE_THRESHOLD {
        breaker
            .acquire_at(key.clone(), t0 + Duration::from_secs(i as u64))
            .unwrap()
            .record_failure_at(t0 + Duration::from_secs(i as u64));
    }

    let opened_at = t0 + Duration::from_secs((DEFAULT_FAILURE_THRESHOLD - 1) as u64);
    // Still open at 599s into the 10-minute (600s) cooldown.
    let err = breaker
        .acquire_at(key.clone(), opened_at + Duration::from_secs(599))
        .unwrap_err();
    assert_eq!(err.code, CIRCUIT_OPEN_ERROR_CODE);
    assert_eq!(err.state, "open");
    assert_eq!(err.retry_after_ms, 1_000);

    // At 600s, a half-open probe is admitted and recovery closes the circuit.
    let probe = breaker
        .acquire_at(key.clone(), opened_at + Duration::from_secs(600))
        .unwrap();
    assert!(probe.is_half_open_probe());
    probe.record_success_at(opened_at + Duration::from_secs(601));
    assert_eq!(
        breaker
            .snapshot_at(&key, opened_at + Duration::from_secs(601))
            .unwrap()
            .state,
        CircuitState::Closed
    );
}

#[test]
fn half_open_neutral_release_frees_probe_slot_without_reopening_circuit() {
    let breaker = McpCircuitBreaker::new(test_config()).unwrap();
    let key = CircuitKey::new("remote:peer-a", "thread.send");
    let t0 = Instant::now();

    // Neutral release in Closed state is a no-op and does not count as a failure.
    let closed_permit = breaker.acquire_at(key.clone(), t0).unwrap();
    assert!(!closed_permit.is_half_open_probe());
    closed_permit.release_neutral_at(t0);
    assert_eq!(breaker.snapshot_at(&key, t0).unwrap().failures_in_window, 0);

    // Open the circuit with 3 downstream failures.
    for _ in 0..3 {
        breaker
            .acquire_at(key.clone(), t0)
            .unwrap()
            .record_failure_at(t0);
    }
    assert_eq!(
        breaker.snapshot_at(&key, t0).unwrap().state,
        CircuitState::Open
    );

    // After cooldown elapses (t0 + 30s), a half-open probe is admitted.
    let t_probe = t0 + Duration::from_secs(30);
    let probe = breaker.acquire_at(key.clone(), t_probe).unwrap();
    assert!(probe.is_half_open_probe());

    // Caller error settles the probe neutrally: circuit remains HalfOpen with 0 in-flight
    // probes instead of re-opening for another full cooldown.
    probe.release_neutral_at(t_probe + Duration::from_secs(1));
    let snap = breaker
        .snapshot_at(&key, t_probe + Duration::from_secs(1))
        .unwrap();
    assert_eq!(snap.state, CircuitState::HalfOpen);
    assert_eq!(snap.in_flight_probes, 0);
    assert_eq!(snap.consecutive_half_open_successes, 0);

    // Next valid probe is admitted immediately without waiting another cooldown.
    let probe2 = breaker
        .acquire_at(key.clone(), t_probe + Duration::from_secs(2))
        .unwrap();
    assert!(probe2.is_half_open_probe());
    probe2.record_success_at(t_probe + Duration::from_secs(3));
    assert_eq!(
        breaker
            .snapshot_at(&key, t_probe + Duration::from_secs(3))
            .unwrap()
            .state,
        CircuitState::Closed
    );
}
