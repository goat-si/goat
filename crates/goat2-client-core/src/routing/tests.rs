use super::*;

const HOST_UUID_HUB: &str = "550e8400-e29b-41d4-a716-446655440000";
const HOST_UUID_SECONDARY: &str = "6ba7b810-9dad-11d1-80b4-00c04fd430c8";
const HOST_UUID_PEER: &str = "7c9e6679-7425-40de-944b-e07fc1f90ae7";
const PEN_ID_HUB: &str = "gr2q7gf5lh6pzfdnurnkvputhm";
const PEN_ID_SECONDARY: &str = "234567234567234567234567ay";

fn sample_paired_hosts() -> Vec<PairedHostRecord> {
    vec![
        PairedHostRecord {
            environment_id: HOST_UUID_HUB.into(),
            pen_node_id: Some(PEN_ID_HUB.into()),
            display_name: Some("Mac Studio Hub".into()),
        },
        PairedHostRecord {
            environment_id: HOST_UUID_SECONDARY.into(),
            pen_node_id: Some(PEN_ID_SECONDARY.into()),
            display_name: Some("MacBook Secondary".into()),
        },
    ]
}

fn ready_hub_pool_owner() -> PoolOwnerView {
    PoolOwnerView {
        v: 1,
        cluster_id: "cluster-prod-1".into(),
        node_id: HOST_UUID_HUB.into(),
        generation: 3,
        roster_revision: 7,
        phase: "ready".into(),
        hub_managed: true,
        roster_bot_ids: vec!["goat".into(), "bot-research".into()],
    }
}

#[test]
fn id_space_strictly_separates_host_env_id_and_pen_node_id() {
    // Valid HostEnvironmentIds (UUID and hostname/label)
    assert!(HostEnvironmentId::parse(HOST_UUID_HUB).is_ok());
    assert!(HostEnvironmentId::parse("machine-a").is_ok());
    assert!(HostEnvironmentId::parse("mac-studio.local_1").is_ok());
    assert!(is_canonical_uuid(HOST_UUID_HUB));
    assert!(!is_canonical_uuid(PEN_ID_HUB));

    // Valid PenNodeIds
    assert!(PenNodeId::parse(PEN_ID_HUB).is_ok());
    assert!(PenNodeId::parse(PEN_ID_SECONDARY).is_ok());

    // Mutual exclusion: PenNodeId MUST be rejected as HostEnvironmentId (P0-01/P0-02/P0-04)
    assert_eq!(
        HostEnvironmentId::parse(PEN_ID_HUB),
        Err(RoutingError::ConflatedPenNodeId)
    );
    assert_eq!(
        HostEnvironmentId::parse(PEN_ID_SECONDARY),
        Err(RoutingError::ConflatedPenNodeId)
    );
    assert!(!is_valid_host_environment_id(PEN_ID_HUB));

    // Host UUID MUST be rejected as PenNodeId
    assert_eq!(
        PenNodeId::parse(HOST_UUID_HUB),
        Err(RoutingError::InvalidPenNodeId)
    );
    assert_eq!(
        PenNodeId::parse("GR2Q7GF5LH6PZFDNURNKVPUTHM"),
        Err(RoutingError::InvalidPenNodeId)
    );
    assert_eq!(
        HostEnvironmentId::parse("-bad-leading-hyphen"),
        Err(RoutingError::InvalidHostEnvironmentId)
    );
    assert_eq!(
        HostEnvironmentId::parse(""),
        Err(RoutingError::InvalidHostEnvironmentId)
    );
}

#[test]
fn p0_01_resolve_wire_machine_ref_always_uses_environment_id_never_pen_node_id() {
    let hosts = sample_paired_hosts();

    // Paired host: resolves to host UUID + display name, NEVER Pen base32 ID.
    let resolved = resolve_wire_machine_ref(HOST_UUID_HUB, &hosts).unwrap();
    assert_eq!(resolved.node_id, HOST_UUID_HUB);
    assert_ne!(resolved.node_id, PEN_ID_HUB);
    assert_eq!(resolved.name, "Mac Studio Hub");

    // Unpaired fleet peer UUID: resolves to itself.
    let peer = resolve_wire_machine_ref(HOST_UUID_PEER, &hosts).unwrap();
    assert_eq!(peer.node_id, HOST_UUID_PEER);
    assert_eq!(peer.name, HOST_UUID_PEER);

    // Passing a Pen QR transport node ID MUST fail closed.
    assert_eq!(
        resolve_wire_machine_ref(PEN_ID_HUB, &hosts),
        Err(RoutingError::ConflatedPenNodeId)
    );
}

#[test]
fn p0_19_parse_remote_thread_id_handles_percent_encoding_and_rejects_wrong_prefix() {
    let encoded = encode_remote_thread_id(HOST_UUID_HUB, "thr_abc:123").unwrap();
    assert_eq!(encoded, format!("goat2-remote:{HOST_UUID_HUB}:thr_abc:123"));

    let parsed = parse_remote_thread_id(&encoded).unwrap();
    assert_eq!(parsed.machine_node_id, HOST_UUID_HUB);
    assert_eq!(parsed.raw_thread_id, "thr_abc:123");

    // Percent-encoded host nodeId
    let pct = parse_remote_thread_id("goat2-remote:mac%2Dstudio.local_1:thr_99").unwrap();
    assert_eq!(pct.machine_node_id, "mac-studio.local_1");
    assert_eq!(pct.raw_thread_id, "thr_99");

    // Wrong Android prefix "remote:" (P1-16) and local thread IDs return None
    assert!(parse_remote_thread_id("remote:node-1:thr_1").is_none());
    assert!(parse_remote_thread_id("thr_local_1").is_none());
    assert!(parse_remote_thread_id("goat2-remote::thr_1").is_none());
    assert!(parse_remote_thread_id("goat2-remote:node-1:").is_none());
    assert!(parse_remote_thread_id("goat2-remote:%ZZ:thr_1").is_none());

    // Wire thread target resolution splits remote ID and drops machine if local to connected host
    let hosts = sample_paired_hosts();
    let remote_target = resolve_wire_thread_target(&encoded, HOST_UUID_SECONDARY, &hosts).unwrap();
    assert_eq!(remote_target.raw_thread_id, "thr_abc:123");
    assert_eq!(remote_target.target_env_id, HOST_UUID_HUB);
    assert_eq!(
        remote_target.machine.as_ref().map(|m| m.node_id.as_str()),
        Some(HOST_UUID_HUB)
    );

    let same_host_target = resolve_wire_thread_target(&encoded, HOST_UUID_HUB, &hosts).unwrap();
    assert_eq!(same_host_target.raw_thread_id, "thr_abc:123");
    assert!(same_host_target.machine.is_none());
}

#[test]
fn p0_02_and_p0_03_expected_pool_owner_attached_for_both_direct_and_relayed_hub_bot_threads() {
    let owner = ready_hub_pool_owner();

    // Direct Hub bot thread send (from Bot Chat OR normal Thread Detail): MUST attach expectedPoolOwner!
    let direct = resolve_expected_pool_owner(HOST_UUID_HUB, "bot", Some(&owner))
        .unwrap()
        .expect("direct hub bot thread MUST attach expectedPoolOwner");
    assert_eq!(direct.cluster_id, "cluster-prod-1");
    assert_eq!(direct.node_id, HOST_UUID_HUB);
    assert_eq!(direct.generation, 3);
    assert_eq!(direct.roster_revision, 7);

    // Wire JSON uses decimal strings for counters
    assert_eq!(
        direct.to_wire_json(),
        serde_json::json!({
            "clusterId": "cluster-prod-1",
            "nodeId": HOST_UUID_HUB,
            "generation": "3",
            "rosterRevision": "7",
        })
    );

    // Relayed Hub bot thread (connected via secondary, target is Hub): same result!
    let relayed =
        resolve_expected_pool_owner_for_bot(HOST_UUID_HUB, "bot", Some("goat"), Some(&owner))
            .unwrap()
            .expect("relayed hub bot thread MUST attach expectedPoolOwner");
    assert_eq!(relayed, direct);

    // Passing Pen QR node ID instead of host UUID (iOS P0-02 bug) MUST fail closed!
    assert_eq!(
        resolve_expected_pool_owner(PEN_ID_HUB, "bot", Some(&owner)),
        Err(RoutingError::ConflatedPenNodeId)
    );

    // Ordinary user / worker threads MUST NOT attach expectedPoolOwner
    assert_eq!(
        resolve_expected_pool_owner(HOST_UUID_HUB, "user", Some(&owner)).unwrap(),
        None
    );
    assert_eq!(
        resolve_expected_pool_owner(HOST_UUID_HUB, "worker", Some(&owner)).unwrap(),
        None
    );

    // Non-hub-managed host MUST NOT attach expectedPoolOwner
    let mut non_hub = owner.clone();
    non_hub.hub_managed = false;
    assert_eq!(
        resolve_expected_pool_owner(HOST_UUID_HUB, "bot", Some(&non_hub)).unwrap(),
        None
    );

    // Non-ready Pool Hub MUST error instead of silently stripping expectedPoolOwner
    let mut preparing = owner.clone();
    preparing.phase = "preparing".into();
    assert_eq!(
        resolve_expected_pool_owner(HOST_UUID_HUB, "bot", Some(&preparing)),
        Err(RoutingError::PoolOwnerNotReady {
            phase: "preparing".into()
        })
    );
}

#[test]
fn p1_01_resolve_pen_http_target_direct_vs_relayed_with_machine_query() {
    let hosts = sample_paired_hosts();

    // Directly paired host -> dial directly without ?machine=
    let direct = resolve_pen_http_target(
        HOST_UUID_HUB,
        "/api/bots/avatars/goat.png",
        &hosts,
        Some(HOST_UUID_SECONDARY),
    )
    .unwrap();
    assert_eq!(direct.transport_env_id, HOST_UUID_HUB);
    assert_eq!(direct.resolved_path, "/api/bots/avatars/goat.png");
    assert_eq!(direct.machine_query_node_id, None);
    assert!(!direct.is_relayed);

    // Unpaired fleet peer -> dial fleet_hub with ?machine=<peer_uuid>
    let relayed = resolve_pen_http_target(
        HOST_UUID_PEER,
        "/api/media-gen/file/abc123?thumb=1",
        &hosts,
        Some(HOST_UUID_HUB),
    )
    .unwrap();
    assert_eq!(relayed.transport_env_id, HOST_UUID_HUB);
    assert_eq!(
        relayed.resolved_path,
        format!("/api/media-gen/file/abc123?thumb=1&machine={HOST_UUID_PEER}")
    );
    assert_eq!(
        relayed.machine_query_node_id.as_deref(),
        Some(HOST_UUID_PEER)
    );
    assert!(relayed.is_relayed);

    // Replaces any stale machine= query param instead of duplicating
    let replaced = resolve_pen_http_target(
        HOST_UUID_PEER,
        "/api/bots/avatars/a.png?machine=old-id&v=2",
        &hosts,
        Some(HOST_UUID_HUB),
    )
    .unwrap();
    assert_eq!(
        replaced.resolved_path,
        format!("/api/bots/avatars/a.png?v=2&machine={HOST_UUID_PEER}")
    );

    // Non-proxyable routes for unpaired peer MUST fail closed (preventing silent Hub mutation!)
    for blocked_path in [
        "/api/account/status",
        "/api/connectors/snapshot",
        "/api/media-gen/providers/openai/key",
        "/api/media-gen/library/item-123",
        "/api/media-gen/library/item-123/delete",
        "/api/media-gen/edit-image",
        "/api/media-gen/generate-video",
        "/api/media-gen/save-output",
        "/api/media-gen/inputs",
    ] {
        assert_eq!(
            resolve_pen_http_target(HOST_UUID_PEER, blocked_path, &hosts, Some(HOST_UUID_HUB)),
            Err(RoutingError::RouteNotProxyable),
            "route {blocked_path} must NOT proxy via ?machine="
        );
    }

    // Exact proxyable routes succeed with ?machine=
    for allowed_path in [
        "/api/bots/avatars",
        "/api/bots/avatars/from-media",
        "/api/bots/avatars/goat.png",
        "/api/media-gen/capabilities",
        "/api/media-gen/generate-image",
        "/api/media-gen/library",
        "/api/media-gen/file/abc123",
    ] {
        assert!(
            resolve_pen_http_target(HOST_UUID_PEER, allowed_path, &hosts, Some(HOST_UUID_HUB))
                .is_ok(),
            "route {allowed_path} should proxy via ?machine="
        );
    }

    // Missing fleet hub for unpaired peer refuses cleanly
    assert_eq!(
        resolve_pen_http_target(HOST_UUID_PEER, "/api/bots/avatars/a.png", &hosts, None),
        Err(RoutingError::NoReachableTransport)
    );

    // Pen node ID refused on target and hub
    assert_eq!(
        resolve_pen_http_target(PEN_ID_HUB, "/api/bots/avatars/a.png", &hosts, None),
        Err(RoutingError::ConflatedPenNodeId)
    );
}

#[test]
fn p1_02_resolve_pen_relays_returns_empty_for_direct_only_lan_tailscale_pairings() {
    let defaults = vec![
        "https://relay1.goat.si".into(),
        "https://relay2.goat.si".into(),
    ];
    let direct = vec!["192.168.1.10:4433".into()];

    // Direct-only pairing (empty relays, non-empty direct) MUST return [] — NEVER leak default relays!
    assert_eq!(
        resolve_pen_relays(&[], &direct, &defaults),
        Vec::<String>::new()
    );
    assert_eq!(
        resolve_pen_relays(&["   ".into()], &direct, &defaults),
        Vec::<String>::new()
    );

    // Explicit relays are preserved (trimmed)
    let explicit = vec!["  https://custom.relay  ".into(), "".into()];
    assert_eq!(
        resolve_pen_relays(&explicit, &direct, &defaults),
        vec!["https://custom.relay".to_owned()]
    );

    // Only when BOTH relays and direct are empty do defaults apply
    assert_eq!(resolve_pen_relays(&[], &[], &defaults), defaults);
}
