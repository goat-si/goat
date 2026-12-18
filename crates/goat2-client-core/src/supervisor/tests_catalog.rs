//! Deterministic unit tests for HostCatalog, direct hints persistence, pull-drain queue, and backoff.

use crate::contracts::DEFAULT_DRAIN_BATCH_BYTES;

use super::{
    BackoffController, CatalogHostInput, ConnectionSupervisor, DIRECT_HINTS_SCHEMA_VERSION,
    DeterministicRng, DirectAddressHint, DrainState, EventDrainQueue, HostCatalog, HostRole,
    MachineConnectionKind, PEN_OVER_CAP_BACKOFF_MS, PeerReachability, RECONNECT_BASE_DELAY_MS,
    RECONNECT_HEALTHY_RESET_MS, RECONNECT_MAX_DELAY_MS, RouteKind, RoutePreference,
    SupervisorConfig, SupervisorError, SupervisorEvent,
};

fn host_input(id: &str, name: &str) -> CatalogHostInput {
    CatalogHostInput {
        environment_id: id.into(),
        display_name: name.into(),
        role: HostRole::Linked,
        connection_kind: MachineConnectionKind::Pen,
        is_hub: false,
        enabled: true,
        reachability: PeerReachability::Reachable,
        server_version: Some("0.2.0".into()),
        drain_state: DrainState::Active,
        route_preference: RoutePreference::Auto,
        direct_addresses: vec![],
        last_seen_ms: Some(1_000),
    }
}

#[test]
fn catalog_atomic_snapshot_diff_and_monotonic_revisions() {
    let mut catalog = HostCatalog::new();
    assert_eq!(catalog.revision(), 0);

    let mut a = host_input("env-a", "Studio");
    a.role = HostRole::Primary;
    a.is_hub = true;
    let b = host_input("env-b", "Laptop");

    let diff1 = catalog
        .apply_snapshot(vec![a.clone(), b.clone()])
        .expect("initial snapshot");
    assert_eq!(diff1.revision, 1);
    assert_eq!(diff1.added.len(), 2);
    assert!(diff1.updated.is_empty());
    assert!(diff1.removed.is_empty());

    // Identical snapshot produces an empty diff and does not bump revision.
    let diff_noop = catalog
        .apply_snapshot(vec![a.clone(), b])
        .expect("noop snapshot");
    assert!(diff_noop.is_empty());
    assert_eq!(diff_noop.revision, 1);
    assert_eq!(catalog.revision(), 1);

    // Update A, remove B, add C in one atomic reconciliation.
    let mut a_updated = a;
    a_updated.drain_state = DrainState::Draining;
    a_updated.server_version = Some("0.3.0".into());
    let c = host_input("env-c", "Linux Box");

    let diff2 = catalog
        .apply_snapshot(vec![a_updated, c])
        .expect("second snapshot");
    assert_eq!(diff2.revision, 2);
    assert_eq!(diff2.added.len(), 1);
    assert_eq!(diff2.added[0].environment_id, "env-c");
    assert_eq!(diff2.updated.len(), 1);
    assert_eq!(diff2.updated[0].drain_state, DrainState::Draining);
    assert_eq!(diff2.removed, vec!["env-b".to_owned()]);
    assert_eq!(catalog.summaries().len(), 2);
}

#[test]
fn catalog_direct_hints_persistence_round_trip_and_sanitization() {
    let mut catalog = HostCatalog::new();
    let mut a = host_input("env-a", "Studio");
    a.route_preference = RoutePreference::PreferDirect;
    a.direct_addresses = vec![
        DirectAddressHint {
            address: "100.64.0.12".into(),
            port: 8443,
            route_kind: RouteKind::Tailscale,
            observed_at_ms: 5_000,
        },
        DirectAddressHint {
            address: "192.168.1.40".into(),
            port: 8443,
            route_kind: RouteKind::DirectLan,
            observed_at_ms: 6_000,
        },
    ];
    catalog.upsert_host(a).expect("upsert host");

    // Hints are sorted by route rank (DirectLan before Tailscale).
    let saved = catalog.get("env-a").expect("present");
    assert_eq!(saved.direct_addresses[0].route_kind, RouteKind::DirectLan);
    assert_eq!(saved.direct_addresses[1].route_kind, RouteKind::Tailscale);

    let exported = catalog.export_direct_hints_json().expect("export JSON");
    assert!(exported.contains(&format!("\"schemaVersion\":{DIRECT_HINTS_SCHEMA_VERSION}")));

    // Restore into a fresh catalog that has the host registered without hints.
    let mut restored = HostCatalog::new();
    restored
        .upsert_host(host_input("env-a", "Studio"))
        .expect("seed host");
    let updated = restored
        .import_direct_hints_json(&exported)
        .expect("import hints");
    assert_eq!(updated.len(), 1);
    assert_eq!(updated[0].route_preference, RoutePreference::PreferDirect);
    assert_eq!(updated[0].direct_addresses.len(), 2);

    // Reject credential/userinfo or query strings in direct hints (non-secret boundary).
    for bad in [
        "user:pass@192.168.1.5",
        "192.168.1.5?token=secret",
        "192.168.1.5/path",
        "192.168.1.5#frag",
    ] {
        let res = catalog.update_direct_addresses(
            "env-a",
            vec![DirectAddressHint {
                address: bad.into(),
                port: 8443,
                route_kind: RouteKind::DirectLan,
                observed_at_ms: 7_000,
            }],
            None,
        );
        assert!(
            matches!(res, Err(SupervisorError::InvalidInput { .. })),
            "expected rejection for {bad}"
        );
    }

    // Reject non-direct route kinds in direct hints.
    let relay_hint_err = catalog.update_direct_addresses(
        "env-a",
        vec![DirectAddressHint {
            address: "relay.goat.si".into(),
            port: 443,
            route_kind: RouteKind::PenRelay,
            observed_at_ms: 7_000,
        }],
        None,
    );
    assert!(matches!(
        relay_hint_err,
        Err(SupervisorError::InvalidInput { .. })
    ));
}

#[test]
fn drain_queue_batches_by_byte_budget_and_collapses_overflow_into_full_resync() {
    let mut queue = EventDrainQueue::new(8);
    for idx in 0..5 {
        queue.push(SupervisorEvent::CatalogHostRemoved {
            environment_id: format!("env-{idx:02}"),
        });
    }
    assert_eq!(queue.revision(), 5);
    assert_eq!(queue.pending_count(), 5);

    // Small budget (210 bytes: 64 batch framing + 2 * ~70 bytes) fits 2 events, leaving has_more = true.
    let batch1 = queue.drain(210);
    assert_eq!(batch1.from_revision, 0);
    assert_eq!(batch1.events.len(), 2);
    assert!(batch1.has_more);
    assert!(!batch1.full_resync_required);

    // Default 64 KiB budget drains the remainder cleanly.
    let batch2 = queue.drain(DEFAULT_DRAIN_BATCH_BYTES);
    assert_eq!(batch2.from_revision, batch1.revision);
    assert_eq!(batch2.revision, 5);
    assert_eq!(batch2.events.len(), 3);
    assert!(!batch2.has_more);

    // Overflow a bounded ring of capacity 3 -> collapses into FullResyncRequired.
    let mut bounded = EventDrainQueue::new(3);
    for idx in 0..6 {
        bounded.push(SupervisorEvent::CatalogHostRemoved {
            environment_id: format!("drop-{idx}"),
        });
    }
    assert_eq!(bounded.overflow_resyncs(), 1);
    let resync = bounded.drain(0);
    assert!(resync.full_resync_required);
    assert!(!resync.has_more);
    assert_eq!(resync.revision, 6);
    assert_eq!(
        resync.events,
        vec![SupervisorEvent::FullResyncRequired {
            dropped_count: 6,
            latest_revision: 6,
        }]
    );
}

#[test]
fn backoff_controller_full_jitter_healthy_reset_and_over_cap_floor() {
    let mut rng_a = DeterministicRng::new(42);
    let mut rng_b = DeterministicRng::new(42);
    for _ in 0..10 {
        assert_eq!(rng_a.next_u64(), rng_b.next_u64());
    }

    let mut backoff = BackoffController::default();
    assert_eq!(backoff.ceiling_ms(0), RECONNECT_BASE_DELAY_MS);
    assert_eq!(backoff.ceiling_ms(1), RECONNECT_BASE_DELAY_MS * 2);
    assert_eq!(backoff.ceiling_ms(20), RECONNECT_MAX_DELAY_MS);

    // Sample 1.0 yields exact ceiling at each step.
    assert_eq!(backoff.next_delay_ms(1_000, 1.0), 300);
    assert_eq!(backoff.next_delay_ms(1_000, 0.5), 300); // floor(0.5 * 600)
    assert_eq!(backoff.attempt(), 2);

    // Short connection (< 30s) does NOT reset attempt counter.
    backoff.on_connected(2_000);
    backoff.on_disconnected(2_000 + RECONNECT_HEALTHY_RESET_MS - 1);
    assert_eq!(backoff.attempt(), 2);

    // Healthy connection (>= 30s) resets attempt counter to 0.
    backoff.on_connected(40_000);
    backoff.on_disconnected(40_000 + RECONNECT_HEALTHY_RESET_MS);
    assert_eq!(backoff.attempt(), 0);

    // Over-cap close code enforces 60s minimum floor.
    let until = backoff.record_over_cap(100_000, Some(10_000));
    assert_eq!(until, 100_000 + PEN_OVER_CAP_BACKOFF_MS);
    let delay = backoff.next_delay_ms(105_000, 0.5);
    assert_eq!(delay, 55_000);

    // Network path change resets attempt counter back to 0.
    backoff.reset_on_network_change();
    assert_eq!(backoff.attempt(), 0);
}

#[test]
fn supervisor_config_validation_rejects_zero_or_over_cap_limits() {
    let bad_cap = SupervisorConfig {
        max_active_sockets: 3,
        ..SupervisorConfig::default()
    };
    assert!(matches!(
        ConnectionSupervisor::new(bad_cap),
        Err(SupervisorError::InvalidInput { .. })
    ));

    let bad_queue = SupervisorConfig {
        max_queued_events: 0,
        ..SupervisorConfig::default()
    };
    assert!(matches!(
        ConnectionSupervisor::new(bad_queue),
        Err(SupervisorError::InvalidInput { .. })
    ));
}
