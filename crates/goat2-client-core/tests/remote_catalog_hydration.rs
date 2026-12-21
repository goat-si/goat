//! Integration and real-contract tests for Wave 19-R / R-19B:
//! 1. Canonical `(node_id, raw_thread_id)` direct & Hub-relayed card metadata lookup
//! 2. `read_page` log-line metadata hydration & `CardIndexes` synchronization
//! 3. Remote fleet peer subscription planner (`subscribe_providers`, `subscribe_settings`,
//!    `subscribe_artifacts`, `subscribe_memory`, `subscribe_projects` with `{ machine }`)

use std::collections::BTreeMap;

use goat2_client_core::contract_verify::validate_phone_client_frame;
use goat2_client_core::indexes::{CardIndexes, ShellCardRecord, encode_remote_machine_thread_id};
use goat2_client_core::ingest::{
    CardModelOption, MAX_READ_PAGE_JSON_BYTES, ReadPageHydrationError,
    hydrate_read_page_into_index, hydrate_thread_metadata_from_read_page,
    merge_hydrated_thread_metadata, normalize_thread_lookup_key,
};
use goat2_client_core::supervisor::catalog::{
    ActiveRemoteSubscription, CatalogHostInput, HostCatalog, RemoteFleetPeerInput,
    RemoteSubscriptionCapabilities, RemoteSubscriptionSkipReason, RemoteSubscriptionTopic,
    canonical_remote_sub_id, plan_remote_peer_subscriptions,
};
use goat2_client_core::supervisor::{
    DrainState, HostRole, MachineConnectionKind, PeerReachability, RoutePreference, SupervisorError,
};
use goat2_contracts::subscribe::ClientFrame;
use serde_json::json;

fn make_shell_card(
    machine_id: &str,
    thread_id: &str,
    title: &str,
    card_seq: u64,
    updated_at_ms: i64,
    payload: serde_json::Value,
) -> ShellCardRecord {
    ShellCardRecord {
        machine_id: machine_id.to_owned(),
        thread_id: thread_id.to_owned(),
        project_id: "proj-1".to_owned(),
        parent_thread_id: None,
        title: title.to_owned(),
        status: "idle".to_owned(),
        running: false,
        needs_you: false,
        archived: false,
        updated_at_ms,
        card_seq,
        payload: serde_json::to_vec(&payload).expect("serialize payload"),
        launcher_key: None,
        is_root: true,
        priority_flags: 0,
    }
}

#[test]
fn lookup_resolves_direct_and_hub_relayed_cards_without_hub_drift() {
    let mut indexes = CardIndexes::new(Some("hub-studio"));
    let machine_names = BTreeMap::from([
        ("hub-studio".to_owned(), "Mac Studio (Hub)".to_owned()),
        ("lidge".to_owned(), "Lidge Linux".to_owned()),
    ]);

    let relayed_tid = encode_remote_machine_thread_id("lidge", "thr_sub_42");
    let relayed_card = make_shell_card(
        "hub-studio",
        &relayed_tid,
        "Fix remote hydration",
        12,
        2_000,
        json!({
            "id": "thr_sub_42",
            "title": "Fix remote hydration",
            "projectId": "proj-lidge",
            "machine": { "nodeId": "lidge", "name": "Lidge Box" },
            "effectiveCwd": "/srv/goat/worktrees/r19b",
            "workspace": {
                "mode": "worktree",
                "root": "/srv/goat",
                "worktreePath": "/srv/goat/worktrees/r19b",
                "branch": "pr/r19b",
            },
            "interactionMode": "plan",
            "engine": {
                "providerInstanceId": "codex-lidge",
                "cwd": "/srv/goat",
                "runtimeMode": "full-access",
                "interactionMode": "default",
                "modelSelection": {
                    "instanceId": "codex-lidge",
                    "model": "gpt-6.1-terra",
                    "options": [
                        { "id": "reasoningEffort", "value": "xhigh" },
                        { "id": "persistenceMode", "value": true }
                    ]
                }
            }
        }),
    );
    indexes.upsert_shell_cards(vec![relayed_card]);

    // Caller passes Hub env_id alongside a remote-encoded thread ID (JUN Addendum P0 Link 1).
    let via_encoded = indexes
        .resolve_card_metadata(
            Some("hub-studio"),
            &relayed_tid,
            Some("hub-studio"),
            &machine_names,
        )
        .expect("must resolve relayed card even when caller passed hub env_id");
    assert_eq!(via_encoded.node_id, "lidge");
    assert_eq!(via_encoded.raw_thread_id, "thr_sub_42");
    assert_eq!(via_encoded.title.as_deref(), Some("Fix remote hydration"));
    assert_eq!(
        via_encoded.machine_display_name.as_deref(),
        Some("Lidge Box")
    );
    assert_eq!(
        via_encoded.workspace_cwd.as_deref(),
        Some("/srv/goat/worktrees/r19b")
    );
    assert_eq!(via_encoded.workspace_root.as_deref(), Some("/srv/goat"));
    assert_eq!(
        via_encoded.worktree_path.as_deref(),
        Some("/srv/goat/worktrees/r19b")
    );
    assert_eq!(via_encoded.branch.as_deref(), Some("pr/r19b"));
    assert_eq!(
        via_encoded.provider_instance_id.as_deref(),
        Some("codex-lidge")
    );
    assert_eq!(via_encoded.model_id.as_deref(), Some("gpt-6.1-terra"));
    assert_eq!(via_encoded.interaction_mode.as_deref(), Some("plan"));
    assert_eq!(via_encoded.runtime_mode.as_deref(), Some("full-access"));
    assert_eq!(
        via_encoded.model_options,
        vec![
            CardModelOption {
                id: "reasoningEffort".into(),
                value: "xhigh".into(),
                is_bool: false,
            },
            CardModelOption {
                id: "persistenceMode".into(),
                value: "true".into(),
                is_bool: true,
            },
        ]
    );
    assert!(via_encoded.is_relayed);
    assert_eq!(via_encoded.transport_environment_id, "hub-studio");

    // Caller passes canonical (Some("lidge"), "thr_sub_42") -> resolves the exact same card.
    let via_canonical = indexes
        .resolve_card_metadata(
            Some("lidge"),
            "thr_sub_42",
            Some("hub-studio"),
            &machine_names,
        )
        .expect("must resolve canonical (node_id, raw_thread_id)");
    assert_eq!(via_canonical, via_encoded);

    // Caller passes host-scoped hub::goat2-remote:lidge:thr_sub_42 -> resolves identically.
    let via_scoped = indexes
        .resolve_card_metadata(
            None,
            &format!("hub-studio::{relayed_tid}"),
            Some("hub-studio"),
            &machine_names,
        )
        .expect("must resolve host-scoped remote thread ID");
    assert_eq!(via_scoped, via_encoded);

    // Direct card from `lidge` arrives with LOWER seq -> direct STILL beats relayed!
    let direct_card = make_shell_card(
        "lidge",
        "thr_sub_42",
        "Direct authoritative title",
        5,
        1_000,
        json!({
            "id": "thr_sub_42",
            "title": "Direct authoritative title",
            "engine": {
                "providerInstanceId": "claude-lidge",
                "cwd": "/srv/goat/direct",
                "modelSelection": {
                    "instanceId": "claude-lidge",
                    "model": "claude-sonnet-4-6"
                }
            }
        }),
    );
    indexes.upsert_shell_cards(vec![direct_card]);

    let winner = indexes
        .resolve_card_metadata(
            Some("lidge"),
            "thr_sub_42",
            Some("hub-studio"),
            &machine_names,
        )
        .expect("direct card wins");
    assert!(!winner.is_relayed);
    assert_eq!(winner.node_id, "lidge");
    assert_eq!(winner.title.as_deref(), Some("Direct authoritative title"));
    // Display name resolves from machine_names catalog for `lidge`, never Hub!
    assert_eq!(winner.machine_display_name.as_deref(), Some("Lidge Linux"));
    assert_eq!(winner.provider_instance_id.as_deref(), Some("claude-lidge"));
    assert_eq!(winner.model_id.as_deref(), Some("claude-sonnet-4-6"));

    // Cross-machine isolation: asking for another machine never leaks lidge's card.
    assert!(
        indexes
            .resolve_card_metadata(
                Some("macmini-ts"),
                "thr_sub_42",
                Some("hub-studio"),
                &machine_names,
            )
            .is_none()
    );
}

#[test]
fn lookup_relayed_tie_break_prefers_higher_seq_then_newer_ts_then_smallest_hub() {
    let mut indexes = CardIndexes::new(Some("hub-a"));
    let encoded = encode_remote_machine_thread_id("lidge", "thr_tie");

    let hub_b_older = make_shell_card(
        "hub-b",
        &encoded,
        "From Hub B seq 10",
        10,
        5_000,
        json!({ "id": "thr_tie", "machine": { "nodeId": "lidge", "name": "Lidge" } }),
    );
    let hub_a_same = make_shell_card(
        "hub-a",
        &encoded,
        "From Hub A seq 10",
        10,
        5_000,
        json!({ "id": "thr_tie", "machine": { "nodeId": "lidge", "name": "Lidge" } }),
    );
    indexes.upsert_shell_cards(vec![hub_b_older, hub_a_same]);

    let tie = indexes
        .resolve_card_metadata(Some("lidge"), "thr_tie", None, &BTreeMap::new())
        .expect("tie broken deterministically");
    assert_eq!(tie.transport_environment_id, "hub-a");

    // Higher card_seq on hub-b wins over hub-a.
    let hub_b_newer_seq = make_shell_card(
        "hub-b",
        &encoded,
        "From Hub B seq 11",
        11,
        4_000,
        json!({ "id": "thr_tie", "machine": { "nodeId": "lidge", "name": "Lidge" } }),
    );
    indexes.upsert_shell_cards(vec![hub_b_newer_seq]);

    let winner = indexes
        .resolve_card_metadata(Some("lidge"), "thr_tie", None, &BTreeMap::new())
        .expect("higher seq wins");
    assert_eq!(winner.transport_environment_id, "hub-b");
    assert_eq!(winner.title.as_deref(), Some("From Hub B seq 11"));
}

#[test]
fn read_page_hydrates_missing_remote_subthread_and_syncs_index() {
    let mut indexes = CardIndexes::new(Some("hub-studio"));
    let machine_names = BTreeMap::from([
        ("hub-studio".to_owned(), "Mac Studio".to_owned()),
        ("macbookpro2".to_owned(), "MacBook Pro 2".to_owned()),
    ]);

    // Lines intentionally delivered out-of-order to verify seq sorting.
    let read_page_json = json!({
        "type": "page",
        "machine": { "nodeId": "macbookpro2", "name": "MacBook Pro 2" },
        "reqId": "req-1",
        "threadId": "thr_remote_child_9",
        "hasMore": false,
        "lines": [
            {
                "v": 1,
                "seq": 9,
                "at": "2026-12-22T01:05:00Z",
                "type": "provider.switched",
                "providerInstanceId": "antigravity-mbp2",
                "modelSelection": {
                    "instanceId": "antigravity-mbp2",
                    "model": "gemini-4-neon",
                    "options": [
                        { "id": "thought_level", "value": "high" }
                    ]
                }
            },
            {
                "v": 1,
                "seq": 1,
                "at": "2026-12-22T01:00:00Z",
                "type": "thread.created",
                "kind": "worker",
                "title": "Initial worker title",
                "projectId": "proj-mbp2",
                "parent": { "threadId": "thr_parent_1" },
                "workspace": {
                    "mode": "worktree",
                    "root": "/Users/jun/goat",
                    "worktreePath": "/Users/jun/goat/.wt/child9",
                    "branch": "feat/child9"
                },
                "engine": {
                    "providerInstanceId": "codex-mbp2",
                    "cwd": "/Users/jun/goat/.wt/child9",
                    "runtimeMode": "full-access",
                    "interactionMode": "default",
                    "modelSelection": {
                        "instanceId": "codex-mbp2",
                        "model": "gpt-6.1-terra",
                        "options": [{ "id": "reasoningEffort", "value": "medium" }]
                    }
                }
            },
            {
                "v": 1,
                "seq": 4,
                "at": "2026-12-22T01:02:00Z",
                "type": "thread.changed",
                "title": "Audit Build 19 Remote Routing",
                "interactionMode": "plan"
            }
        ]
    })
    .to_string();

    // Even when caller mistakenly passes Hub's env_id, page.machine.nodeId wins!
    let hydrated = hydrate_read_page_into_index(
        &mut indexes,
        &read_page_json,
        Some("hub-studio"),
        "thr_remote_child_9",
        Some("hub-studio"),
        &machine_names,
        1_766_365_500_000,
    )
    .expect("hydrate read_page into index");

    assert!(hydrated.hydrated_from_read_page);
    assert!(!hydrated.has_authoritative_card);
    assert_eq!(hydrated.machine_node_id.as_deref(), Some("macbookpro2"));
    assert_eq!(
        hydrated.machine_display_name.as_deref(),
        Some("MacBook Pro 2")
    );
    assert_eq!(
        hydrated.title.as_deref(),
        Some("Audit Build 19 Remote Routing")
    );
    assert_eq!(
        hydrated.provider_instance_id.as_deref(),
        Some("antigravity-mbp2")
    );
    assert_eq!(hydrated.model_id.as_deref(), Some("gemini-4-neon"));
    assert_eq!(
        hydrated.model_options,
        vec![CardModelOption {
            id: "thought_level".into(),
            value: "high".into(),
            is_bool: false,
        }]
    );
    assert_eq!(hydrated.interaction_mode.as_deref(), Some("plan"));
    assert_eq!(
        hydrated.workspace_cwd.as_deref(),
        Some("/Users/jun/goat/.wt/child9")
    );
    assert_eq!(hydrated.highest_line_seq, Some(9));

    // Subsequent canonical lookup hits the synthesized indexed card in O(log N)!
    let looked_up = indexes
        .resolve_card_metadata(
            Some("macbookpro2"),
            "thr_remote_child_9",
            Some("hub-studio"),
            &machine_names,
        )
        .expect("synthesized card must be indexed");
    assert_eq!(
        looked_up.title.as_deref(),
        Some("Audit Build 19 Remote Routing")
    );
    assert_eq!(
        looked_up.provider_instance_id.as_deref(),
        Some("antigravity-mbp2")
    );
    assert_eq!(looked_up.model_id.as_deref(), Some("gemini-4-neon"));
    assert_eq!(
        looked_up.machine_display_name.as_deref(),
        Some("MacBook Pro 2")
    );
    assert!(looked_up.is_relayed);
}

#[test]
fn read_page_scrollback_backfills_missing_title_without_clobbering_newer_model() {
    let machine_names = BTreeMap::from([("lidge".to_owned(), "Lidge".to_owned())]);

    // Latest page (seq 40..50): no thread.created, has run.accepted.actualExecution + provider.switched.
    let latest_page = json!({
        "result": {
            "threadId": "thr_long",
            "lines": [
                {
                    "seq": 42,
                    "type": "run.accepted",
                    "runId": "run_42",
                    "actualExecution": {
                        "machine": "lidge",
                        "provider": "claude-lidge",
                        "model": "claude-opus-4-6",
                        "requested": {
                            "instanceId": "claude-lidge",
                            "model": "claude-opus-4-6",
                            "options": [{ "id": "reasoningEffort", "value": "high" }]
                        }
                    }
                },
                {
                    "seq": 48,
                    "type": "provider.switched",
                    "providerInstanceId": "codex-lidge",
                    "modelSelection": {
                        "instanceId": "codex-lidge",
                        "model": "gpt-6.1-terra",
                        "options": [{ "id": "reasoningEffort", "value": "xhigh" }]
                    }
                }
            ]
        }
    })
    .to_string();

    let h_latest = hydrate_thread_metadata_from_read_page(
        &latest_page,
        None,
        "thr_long",
        None,
        &machine_names,
    )
    .expect("hydrate latest page");
    assert_eq!(h_latest.machine_node_id.as_deref(), Some("lidge"));
    assert_eq!(h_latest.machine_display_name.as_deref(), Some("Lidge"));
    assert_eq!(h_latest.title, None);
    assert_eq!(h_latest.model_id.as_deref(), Some("gpt-6.1-terra"));
    assert_eq!(h_latest.engine_seq, Some(48));

    // Earlier scroll-back page (seq 1..10) carries thread.created with initial title & old model.
    let older_page = json!({
        "page": {
            "threadId": "thr_long",
            "lines": [
                {
                    "seq": 1,
                    "type": "thread.created",
                    "title": "Real Original Title",
                    "workspace": {
                        "root": "/srv/repo",
                        "worktreePath": "/srv/repo/.wt/a",
                        "branch": "main"
                    },
                    "engine": {
                        "providerInstanceId": "old-provider",
                        "cwd": "/srv/repo/.wt/a",
                        "modelSelection": {
                            "instanceId": "old-provider",
                            "model": "old-model"
                        }
                    }
                }
            ]
        }
    })
    .to_string();

    let h_older = hydrate_thread_metadata_from_read_page(
        &older_page,
        Some("lidge"),
        "thr_long",
        None,
        &machine_names,
    )
    .expect("hydrate older page");

    let merged = merge_hydrated_thread_metadata(&h_latest, &h_older);
    // Title & workspace are backfilled from seq 1!
    assert_eq!(merged.title.as_deref(), Some("Real Original Title"));
    assert_eq!(merged.workspace_cwd.as_deref(), Some("/srv/repo/.wt/a"));
    // Newer seq 48 engine selection is NOT clobbered by seq 1!
    assert_eq!(merged.provider_instance_id.as_deref(), Some("codex-lidge"));
    assert_eq!(merged.model_id.as_deref(), Some("gpt-6.1-terra"));
    assert_eq!(merged.engine_seq, Some(48));
}

#[test]
fn read_page_hydration_rejects_oversized_malformed_and_missing_id() {
    let names = BTreeMap::new();
    let too_big = " ".repeat(MAX_READ_PAGE_JSON_BYTES + 1);
    assert_eq!(
        hydrate_thread_metadata_from_read_page(&too_big, None, "thr_1", None, &names),
        Err(ReadPageHydrationError::PayloadTooLarge)
    );
    assert!(matches!(
        hydrate_thread_metadata_from_read_page("{not json", None, "thr_1", None, &names),
        Err(ReadPageHydrationError::InvalidJson { .. })
    ));
    assert_eq!(
        hydrate_thread_metadata_from_read_page("{}", None, "   ", None, &names),
        Err(ReadPageHydrationError::MissingThreadId)
    );
    assert!(normalize_thread_lookup_key(None, "   ").is_none());
}

#[test]
fn peer_subscription_planner_emits_contract_valid_frames_and_reconciles_unsubscribes() {
    let mut catalog = HostCatalog::new();
    let hub_input = CatalogHostInput {
        environment_id: "hub-studio".into(),
        display_name: "Mac Studio".into(),
        role: HostRole::Primary,
        connection_kind: MachineConnectionKind::Pen,
        is_hub: true,
        enabled: true,
        reachability: PeerReachability::Reachable,
        server_version: Some("0.2.0".into()),
        drain_state: DrainState::Active,
        route_preference: RoutePreference::Auto,
        direct_addresses: vec![],
        last_seen_ms: Some(1_000),
    };
    let peer_lidge = CatalogHostInput {
        environment_id: "lidge".into(),
        display_name: "Lidge Linux".into(),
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
    };
    let peer_offline = CatalogHostInput {
        environment_id: "macmini-ts".into(),
        display_name: "Mac Mini".into(),
        role: HostRole::Linked,
        connection_kind: MachineConnectionKind::Pen,
        is_hub: false,
        enabled: true,
        reachability: PeerReachability::Offline,
        server_version: None,
        drain_state: DrainState::Active,
        route_preference: RoutePreference::Auto,
        direct_addresses: vec![],
        last_seen_ms: None,
    };
    catalog
        .apply_snapshot(vec![hub_input, peer_lidge, peer_offline])
        .expect("seed catalog");

    let caps = RemoteSubscriptionCapabilities::from_host_status_json(
        r#"{"type":"host_status","remoteSettings":true,"remoteArtifacts":true,"remoteMemory":true,"remoteProjects":true}"#,
    )
    .expect("parse host_status caps");
    assert_eq!(caps, RemoteSubscriptionCapabilities::all_enabled());

    let plan = catalog
        .plan_remote_peer_subscriptions("hub-studio", caps, &[], &[])
        .expect("plan all 5 topics");

    // Only `lidge` gets the 5 remote subscriptions; `hub-studio` is SelfMachine, `macmini-ts` is NotReachable.
    assert_eq!(plan.subscribe.len(), 5);
    assert!(plan.unsubscribe.is_empty());
    let frame_types: Vec<&str> = plan
        .subscribe
        .iter()
        .map(|f| f.frame_type.as_str())
        .collect();
    assert_eq!(
        frame_types,
        vec![
            "subscribe_providers",
            "subscribe_settings",
            "subscribe_artifacts",
            "subscribe_memory",
            "subscribe_projects",
        ]
    );

    // REAL CONTRACT PROOF: every generated wire frame deserializes into the exact
    // `goat2_contracts::subscribe::ClientFrame` variant with `machine: Some(MachineRef)`.
    for frame in &plan.subscribe {
        let decoded: ClientFrame = serde_json::from_str(&frame.wire_json)
            .unwrap_or_else(|e| panic!("invalid ClientFrame {}: {e}", frame.wire_json));
        let (sub_id, machine) = match decoded {
            ClientFrame::SubscribeProviders { sub_id, machine } => (sub_id, machine),
            ClientFrame::SubscribeSettings { sub_id, machine } => (sub_id, machine),
            ClientFrame::SubscribeArtifacts { sub_id, machine } => (sub_id, machine),
            ClientFrame::SubscribeMemory { sub_id, machine } => (sub_id, machine),
            ClientFrame::SubscribeProjects { sub_id, machine } => (sub_id, machine),
            other => panic!("unexpected ClientFrame variant: {other:?}"),
        };
        assert_eq!(sub_id, frame.sub_id);
        let m = machine.expect("remote subscription must carry machine");
        assert_eq!(m.node_id, "lidge");
        assert_eq!(m.name, "Lidge Linux");
    }

    // Re-running with all 5 active is a strict no-op.
    let active: Vec<ActiveRemoteSubscription> = plan
        .subscribe
        .iter()
        .map(|f| ActiveRemoteSubscription {
            node_id: f.node_id.clone(),
            topic: f.topic,
            sub_id: f.sub_id.clone(),
        })
        .collect();
    let noop = catalog
        .plan_remote_peer_subscriptions("hub-studio", caps, &[], &active)
        .expect("idempotent re-plan");
    assert!(noop.subscribe.is_empty());
    assert!(noop.unsubscribe.is_empty());

    // When remote_artifacts/remote_memory/remote_projects drop off, stale subs get canonical unsubscribe frames.
    let settings_only = RemoteSubscriptionCapabilities {
        remote_settings: true,
        remote_artifacts: false,
        remote_memory: false,
        remote_projects: false,
    };
    let reduced = catalog
        .plan_remote_peer_subscriptions("hub-studio", settings_only, &[], &active)
        .expect("plan with narrower capabilities");
    assert!(reduced.subscribe.is_empty());
    assert_eq!(reduced.unsubscribe.len(), 3);
    for unsub in &reduced.unsubscribe {
        let decoded: ClientFrame = serde_json::from_str(&unsub.wire_json)
            .unwrap_or_else(|e| panic!("invalid Unsubscribe frame {}: {e}", unsub.wire_json));
        assert!(matches!(decoded, ClientFrame::Unsubscribe { sub_id } if sub_id == unsub.sub_id));
        let check = validate_phone_client_frame("unsubscribe", "{}");
        assert!(check.valid, "unsubscribe rejected: {:?}", check.reason);
    }
    assert!(reduced.skipped.iter().any(|s| {
        s.node_id == "lidge"
            && s.topic == Some(RemoteSubscriptionTopic::Artifacts)
            && s.reason == RemoteSubscriptionSkipReason::CapabilityUnsupported
    }));
}

#[test]
fn peer_subscription_planner_blocks_conflated_pen_node_ids_and_caps_sub_id_length() {
    let pen_id = "abcdefghijklmnopqrstuvwxyz"; // 26 lowercase base32 -> PenNodeId!
    let long_node_id = "n".repeat(256);

    // Conflated PenNodeId as transport_environment_id is refused.
    assert!(matches!(
        plan_remote_peer_subscriptions(
            pen_id,
            &[],
            RemoteSubscriptionCapabilities::all_enabled(),
            &[],
            &[],
        ),
        Err(SupervisorError::InvalidInput { field, .. }) if field == "transport_environment_id"
    ));

    let peers = vec![
        RemoteFleetPeerInput {
            node_id: pen_id.into(),
            display_name: "Conflated".into(),
            enabled: true,
            reachability: PeerReachability::Reachable,
            is_hub: false,
        },
        RemoteFleetPeerInput {
            node_id: long_node_id.clone(),
            display_name: "Long Peer".into(),
            enabled: true,
            reachability: PeerReachability::Reachable,
            is_hub: false,
        },
        RemoteFleetPeerInput {
            node_id: "disabled-peer".into(),
            display_name: "Disabled".into(),
            enabled: false,
            reachability: PeerReachability::Reachable,
            is_hub: false,
        },
    ];
    let plan = plan_remote_peer_subscriptions(
        "hub-studio",
        &peers,
        RemoteSubscriptionCapabilities::all_enabled(),
        &[RemoteSubscriptionTopic::Providers],
        &[],
    )
    .expect("plan handles mixed peers");

    assert_eq!(plan.subscribe.len(), 1);
    let sub = &plan.subscribe[0];
    assert_eq!(sub.node_id, long_node_id);
    assert!(sub.sub_id.len() <= 256);
    assert_eq!(
        sub.sub_id,
        canonical_remote_sub_id(RemoteSubscriptionTopic::Providers, &long_node_id)
    );
    let _: ClientFrame = serde_json::from_str(&sub.wire_json).expect("valid ClientFrame");

    assert!(plan.skipped.iter().any(|s| {
        s.node_id == pen_id && s.reason == RemoteSubscriptionSkipReason::ConflatedPenNodeId
    }));
    assert!(plan.skipped.iter().any(|s| {
        s.node_id == "disabled-peer" && s.reason == RemoteSubscriptionSkipReason::Disabled
    }));
}
