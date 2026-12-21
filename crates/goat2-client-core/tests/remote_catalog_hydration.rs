//! Integration and real-contract tests for Wave 19-R / R-19B:
//! 1. Canonical `(node_id, raw_thread_id)` direct & Hub-relayed card metadata lookup
//! 2. `read_page` log-line metadata hydration (`thread.created`, `thread.changed`,
//!    `provider.switched`, `checkpoint`, real `ActualExecution`), seq-monotonic scroll-back merge,
//!    and atomic `CardIndexes` reconciliation
//! 3. Remote fleet peer subscription planner (`subscribe_providers`, `subscribe_settings`,
//!    `subscribe_artifacts`, `subscribe_memory`, `subscribe_projects`, `HubRelayed` vs
//!    `PairedPhoneOneHop`, direct 1-hop frames, duplicate unsubscribe reconciliation)

use std::collections::BTreeMap;

use goat2_client_core::contract_verify::validate_phone_client_frame;
use goat2_client_core::indexes::{CardIndexes, ShellCardRecord, encode_remote_machine_thread_id};
use goat2_client_core::ingest::{
    CardModelOption, MAX_READ_PAGE_JSON_BYTES, ReadPageHydrationError,
    hydrate_read_page_into_index, hydrate_thread_metadata_from_read_page,
    merge_hydrated_thread_metadata, normalize_thread_lookup_key, parse_card_metadata_json,
};
use goat2_client_core::supervisor::catalog::{
    ActiveRemoteSubscription, CatalogHostInput, HostCatalog, MAX_ACTIVE_REMOTE_SUBSCRIPTIONS,
    RemoteFleetPeerInput, RemoteSubscriptionCapabilities, RemoteSubscriptionSkipReason,
    RemoteSubscriptionTopic, RemoteSubscriptionTransportMode, canonical_remote_sub_id,
    plan_direct_peer_subscriptions, plan_remote_peer_subscriptions,
    plan_remote_peer_subscriptions_for_transport,
};
use goat2_client_core::supervisor::{
    DrainState, HostRole, MachineConnectionKind, PeerReachability, RoutePreference, SupervisorError,
};
use goat2_contracts::ids::ProviderInstanceId;
use goat2_contracts::model::{
    ModelSelection, ProviderOptionSelection, ProviderOptionSelectionValue,
};
use goat2_contracts::model_policy::{
    ActualExecution, ExecutionOptions, ExecutionText, FallbackKind, FallbackReason,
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
fn lookup_resolves_direct_and_hub_relayed_cards_and_enforces_strict_isolation() {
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
            "appliedSeq": 18,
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
    assert_eq!(via_encoded.applied_seq, Some(18));
    assert!(!via_encoded.is_synthetic);
    assert_eq!(via_encoded.title.as_deref(), Some("Fix remote hydration"));
    assert_eq!(
        via_encoded.machine_display_name.as_deref(),
        Some("Lidge Box")
    );
    assert_eq!(
        via_encoded.workspace_cwd.as_deref(),
        Some("/srv/goat/worktrees/r19b")
    );
    assert_eq!(
        via_encoded.provider_instance_id.as_deref(),
        Some("codex-lidge")
    );
    assert_eq!(via_encoded.model_id.as_deref(), Some("gpt-6.1-terra"));
    assert_eq!(via_encoded.interaction_mode.as_deref(), Some("plan"));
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

    // Canonical (lidge, thr_sub_42) and host-scoped hub::goat2-remote:lidge:thr_sub_42 match.
    assert_eq!(
        indexes.resolve_card_metadata(
            Some("lidge"),
            "thr_sub_42",
            Some("hub-studio"),
            &machine_names
        ),
        Some(via_encoded.clone())
    );
    assert_eq!(
        indexes.resolve_card_metadata(
            None,
            &format!("hub-studio::{relayed_tid}"),
            Some("hub-studio"),
            &machine_names,
        ),
        Some(via_encoded.clone())
    );

    // P1 #3 regression: Hub-relayed card stored under (hub-studio, thr_raw_only) with
    // payload.machine.nodeId = "lidge" MUST NOT be returned for a query scoped to "hub-studio",
    // MUST be returned for a query scoped to "lidge"!
    let relayed_raw_key = make_shell_card(
        "hub-studio",
        "thr_raw_only",
        "Lidge Raw Key Card",
        20,
        3_000,
        json!({
            "id": "thr_raw_only",
            "title": "Lidge Raw Key Card",
            "machine": { "nodeId": "lidge", "name": "Lidge" }
        }),
    );
    indexes.upsert_shell_cards(vec![relayed_raw_key]);
    assert!(
        indexes
            .resolve_card_metadata(
                Some("hub-studio"),
                "thr_raw_only",
                Some("hub-studio"),
                &machine_names,
            )
            .is_none(),
        "must not leak lidge card into hub-studio-scoped lookup"
    );
    let lidge_raw = indexes
        .resolve_card_metadata(
            Some("lidge"),
            "thr_raw_only",
            Some("hub-studio"),
            &machine_names,
        )
        .expect("must resolve under lidge");
    assert_eq!(lidge_raw.node_id, "lidge");
    assert!(lidge_raw.is_relayed);

    // Direct card from `lidge` arrives with LOWER card_seq -> direct STILL beats relayed!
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
    assert_eq!(winner.title.as_deref(), Some("Direct authoritative title"));
    assert_eq!(winner.machine_display_name.as_deref(), Some("Lidge Linux"));
}

#[test]
fn resolved_cwd_matches_goat2_contracts_thread_card_precedence() {
    // Worktree mode + ready -> worktreePath beats engine.cwd.
    let wt_ready = parse_card_metadata_json(
        &json!({
            "id": "t1",
            "workspace": {
                "mode": "worktree",
                "root": "/repo",
                "worktreePath": "/repo/.wt/a",
                "preparation": "ready"
            },
            "engine": { "cwd": "/repo" }
        })
        .to_string(),
    )
    .expect("parse");
    assert_eq!(wt_ready.workspace_cwd.as_deref(), Some("/repo/.wt/a"));

    // Worktree mode + preparing -> None (never falls back to root or engine.cwd).
    let wt_prep = parse_card_metadata_json(
        &json!({
            "id": "t2",
            "workspace": {
                "mode": "worktree",
                "root": "/repo",
                "worktreePath": "/repo/.wt/b",
                "preparation": "preparing"
            },
            "engine": { "cwd": "/repo" }
        })
        .to_string(),
    )
    .expect("parse");
    assert_eq!(wt_prep.workspace_cwd, None);

    // Local mode -> worktreePath > workspace.root > engine.cwd.
    let local_root = parse_card_metadata_json(
        &json!({
            "id": "t3",
            "workspace": { "mode": "local", "root": "/repo/main", "worktreePath": null },
            "engine": { "cwd": "/repo/stale-engine-cwd" }
        })
        .to_string(),
    )
    .expect("parse");
    assert_eq!(local_root.workspace_cwd.as_deref(), Some("/repo/main"));

    // normalize_thread_lookup_key edge cases (P3).
    assert!(normalize_thread_lookup_key(Some("hub"), "env::").is_none());
    let scoped = normalize_thread_lookup_key(Some("hub"), "lidge::thr_7").expect("scoped");
    assert_eq!(scoped.node_id.as_deref(), Some("lidge"));
    assert_eq!(scoped.raw_thread_id, "thr_7");
}

#[test]
fn real_actual_execution_and_fallback_default_selection_and_checkpoint_hydration() {
    let machine_names = BTreeMap::from([("lidge".to_owned(), "Lidge Linux".to_owned())]);

    // P0 #1 + P2 #9: Real serialized `goat2_contracts::ActualExecution` with `ExecutionText::Confirmed`,
    // `ExecutionOptions::Confirmed`, and `FallbackReason { default_selection }`, while caller passed
    // Hub's `requested_node_id = Some("hub-studio")` and page has no top-level `machine`.
    let exec_override = ActualExecution {
        requested: ModelSelection {
            instance_id: ProviderInstanceId::from("fast-override-provider"),
            model: "fast-sibling".into(),
            options: Some(vec![ProviderOptionSelection {
                id: "reasoningEffort".into(),
                value: ProviderOptionSelectionValue::Text("low".into()),
            }]),
        },
        provider: ExecutionText::Confirmed {
            value: "fast-override-provider".into(),
        },
        model: ExecutionText::Confirmed {
            value: "fast-sibling".into(),
        },
        options: ExecutionOptions::Confirmed {
            value: vec![ProviderOptionSelection {
                id: "reasoningEffort".into(),
                value: ProviderOptionSelectionValue::Text("low".into()),
            }],
        },
        machine: ExecutionText::Confirmed {
            value: "lidge".into(),
        },
        fallback_reason: Some(FallbackReason {
            kind: FallbackKind::ReplyOverride,
            default_selection: ModelSelection {
                instance_id: ProviderInstanceId::from("claude-lidge"),
                model: "claude-opus-4-6".into(),
                options: Some(vec![ProviderOptionSelection {
                    id: "reasoningEffort".into(),
                    value: ProviderOptionSelectionValue::Text("xhigh".into()),
                }]),
            },
            unavailable: None,
        }),
    };

    // Include a mode-only `thread.changed` at seq 4 (P2 #8: must NOT suppress actualExecution fallback).
    let page_json = json!({
        "threadId": "thr_exec_1",
        "lines": [
            {
                "seq": 4,
                "type": "thread.changed",
                "interactionMode": "plan"
            },
            {
                "seq": 5,
                "type": "run.accepted",
                "runId": "run_5",
                "actualExecution": serde_json::to_value(&exec_override).expect("serialize ActualExecution")
            }
        ]
    })
    .to_string();

    let h_latest = hydrate_thread_metadata_from_read_page(
        &page_json,
        Some("hub-studio"),
        "thr_exec_1",
        None,
        &machine_names,
    )
    .expect("hydrate real ActualExecution");

    assert!(h_latest.hydrated_from_read_page);
    // `actualExecution.machine` MUST beat Hub's `requested_node_id`!
    assert_eq!(h_latest.machine_node_id.as_deref(), Some("lidge"));
    assert_eq!(
        h_latest.machine_display_name.as_deref(),
        Some("Lidge Linux")
    );
    // `fallbackReason.defaultSelection` MUST win over transient `reply_override`!
    assert_eq!(
        h_latest.provider_instance_id.as_deref(),
        Some("claude-lidge")
    );
    assert_eq!(h_latest.model_id.as_deref(), Some("claude-opus-4-6"));
    assert_eq!(
        h_latest.model_options,
        vec![CardModelOption {
            id: "reasoningEffort".into(),
            value: "xhigh".into(),
            is_bool: false,
        }]
    );
    assert_eq!(h_latest.interaction_mode.as_deref(), Some("plan"));
    assert_eq!(h_latest.mode_seq, Some(4));

    // P2 #8 scroll-back: merging older seq 1 `thread.created` with `interactionMode: "default"`
    // MUST backfill `title` & `workspace` while preserving seq 4 `"plan"` and seq 5 model!
    let older_page = json!({
        "threadId": "thr_exec_1",
        "lines": [
            {
                "seq": 1,
                "type": "thread.created",
                "title": "Real Worker Title",
                "workspace": {
                    "mode": "worktree",
                    "root": "/srv/repo",
                    "worktreePath": "/srv/repo/.wt/exec1",
                    "preparation": "ready"
                },
                "engine": {
                    "providerInstanceId": "old-prov",
                    "cwd": "/srv/repo",
                    "interactionMode": "default",
                    "modelSelection": { "instanceId": "old-prov", "model": "old-model" }
                }
            }
        ]
    })
    .to_string();
    let h_older = hydrate_thread_metadata_from_read_page(
        &older_page,
        Some("lidge"),
        "thr_exec_1",
        None,
        &machine_names,
    )
    .expect("hydrate older");
    let merged = merge_hydrated_thread_metadata(&h_latest, &h_older);
    assert_eq!(merged.title.as_deref(), Some("Real Worker Title"));
    assert_eq!(merged.workspace_cwd.as_deref(), Some("/srv/repo/.wt/exec1"));
    assert_eq!(merged.interaction_mode.as_deref(), Some("plan"));
    assert_eq!(merged.mode_seq, Some(4));
    assert_eq!(merged.model_id.as_deref(), Some("claude-opus-4-6"));
    assert_eq!(merged.engine_seq, Some(5));

    // P1 #5: Compacted log starting at `"checkpoint"` line (no `thread.created`) + later rename.
    let checkpoint_page = json!({
        "type": "page",
        "machine": { "nodeId": "lidge", "name": "Lidge" },
        "threadId": "thr_ckpt",
        "lines": [
            {
                "seq": 100,
                "type": "checkpoint",
                "card": {
                    "id": "thr_ckpt",
                    "appliedSeq": 100,
                    "title": "Checkpoint Title",
                    "workspace": {
                        "mode": "worktree",
                        "root": "/srv/repo",
                        "worktreePath": "/srv/repo/.wt/ckpt",
                        "branch": "pr/ckpt",
                        "preparation": "ready"
                    },
                    "engine": {
                        "providerInstanceId": "codex-lidge",
                        "cwd": "/srv/repo",
                        "runtimeMode": "full-access",
                        "modelSelection": {
                            "instanceId": "codex-lidge",
                            "model": "gpt-6.1-terra",
                            "options": [{ "id": "reasoningEffort", "value": "high" }]
                        }
                    }
                },
                "fold": {}
            },
            {
                "seq": 104,
                "type": "thread.changed",
                "title": "Post-Checkpoint Renamed Title"
            }
        ]
    })
    .to_string();
    let ckpt = hydrate_thread_metadata_from_read_page(
        &checkpoint_page,
        Some("hub-studio"),
        "thr_ckpt",
        None,
        &machine_names,
    )
    .expect("hydrate checkpoint");
    assert_eq!(ckpt.title.as_deref(), Some("Post-Checkpoint Renamed Title"));
    assert_eq!(ckpt.title_seq, Some(104));
    assert_eq!(ckpt.provider_instance_id.as_deref(), Some("codex-lidge"));
    assert_eq!(ckpt.model_id.as_deref(), Some("gpt-6.1-terra"));
    assert_eq!(ckpt.workspace_cwd.as_deref(), Some("/srv/repo/.wt/ckpt"));
    assert_eq!(ckpt.engine_seq, Some(100));
}

#[test]
fn synthetic_card_never_beats_real_hub_card_and_applied_seq_separates_from_card_seq() {
    let mut indexes = CardIndexes::new(Some("hub-studio"));

    // Step 1: Hydrate missing subthread from read_page (no machine display name in payload yet).
    let read_page = json!({
        "type": "page",
        "machine": { "nodeId": "lidge", "name": "" },
        "threadId": "thr_sync_1",
        "lines": [
            {
                "seq": 500,
                "type": "thread.created",
                "title": "Hydrated Title",
                "engine": {
                    "providerInstanceId": "codex-lidge",
                    "cwd": "/srv/goat",
                    "modelSelection": { "instanceId": "codex-lidge", "model": "gpt-6.1-terra" }
                }
            }
        ]
    })
    .to_string();

    let h1 = hydrate_read_page_into_index(
        &mut indexes,
        &read_page,
        Some("hub-studio"),
        "thr_sync_1",
        Some("hub-studio"),
        &BTreeMap::new(),
        1_000,
    )
    .expect("hydrate missing");
    assert!(!h1.has_authoritative_card);
    assert_eq!(h1.machine_node_id.as_deref(), Some("lidge"));
    assert_eq!(h1.machine_display_name, None);

    // P1 #2 check: synthetic card omitted fake machine.name, so later catalog display name resolves!
    let later_names = BTreeMap::from([("lidge".to_owned(), "Lidge Real Name".to_owned())]);
    let syn_lookup = indexes
        .resolve_card_metadata(
            Some("lidge"),
            "thr_sync_1",
            Some("hub-studio"),
            &later_names,
        )
        .expect("synthesized indexed");
    assert!(syn_lookup.is_synthetic);
    assert_eq!(syn_lookup.card_seq, 0);
    assert_eq!(syn_lookup.applied_seq, Some(500));
    assert_eq!(
        syn_lookup.machine_display_name.as_deref(),
        Some("Lidge Real Name")
    );

    // Step 2: Real Hub-relayed card arrives with smaller global `card_seq = 3` and `appliedSeq = 5`.
    // Real card MUST beat synthetic card even though synthetic had log seq 500!
    let encoded = encode_remote_machine_thread_id("lidge", "thr_sync_1");
    let real_hub_card = make_shell_card(
        "hub-studio",
        &encoded,
        "Authoritative Hub Title",
        3,
        900,
        json!({
            "id": "thr_sync_1",
            "appliedSeq": 5,
            "title": "Authoritative Hub Title",
            "machine": { "nodeId": "lidge", "name": "Lidge Hub Name" },
            "engine": {
                "providerInstanceId": "claude-lidge",
                "cwd": "/srv/goat",
                "modelSelection": { "instanceId": "claude-lidge", "model": "claude-sonnet-4-6" }
            }
        }),
    );
    indexes.upsert_shell_cards(vec![real_hub_card]);

    let winner = indexes
        .resolve_card_metadata(
            Some("lidge"),
            "thr_sync_1",
            Some("hub-studio"),
            &later_names,
        )
        .expect("real card wins");
    assert!(!winner.is_synthetic);
    assert_eq!(winner.title.as_deref(), Some("Authoritative Hub Title"));
    assert_eq!(winner.card_seq, 3);
    assert_eq!(winner.applied_seq, Some(5));

    // P1 #2 + P1 #4: A fresh read_page (seq 9 > card.applied_seq 5, even if card had global
    // card_seq = 50_000) updates merged result WITHOUT clobbering the authoritative card in indexes!
    let high_global_seq_card = make_shell_card(
        "hub-studio",
        &encoded,
        "Stale Title At Applied 5",
        50_000,
        950,
        json!({
            "id": "thr_sync_1",
            "appliedSeq": 5,
            "title": "Stale Title At Applied 5",
            "machine": { "nodeId": "lidge", "name": "Lidge Hub Name" }
        }),
    );
    indexes.upsert_shell_cards(vec![high_global_seq_card]);

    let fresh_page = json!({
        "type": "page",
        "machine": { "nodeId": "lidge", "name": "Lidge Hub Name" },
        "threadId": "thr_sync_1",
        "lines": [
            { "seq": 9, "type": "thread.changed", "title": "Fresh Title At Seq 9" }
        ]
    })
    .to_string();
    let merged = hydrate_read_page_into_index(
        &mut indexes,
        &fresh_page,
        Some("hub-studio"),
        "thr_sync_1",
        Some("hub-studio"),
        &later_names,
        2_000,
    )
    .expect("reconcile against authoritative card");
    assert!(merged.has_authoritative_card);
    // Fresh seq 9 beats card's appliedSeq 5 (even though card_seq is 50_000)!
    assert_eq!(merged.title.as_deref(), Some("Fresh Title At Seq 9"));
    // Authoritative card in `indexes` was NOT clobbered by a synthetic `"idle"` record!
    let still_real = indexes
        .resolve_card_metadata(
            Some("lidge"),
            "thr_sync_1",
            Some("hub-studio"),
            &later_names,
        )
        .expect("authoritative preserved");
    assert!(!still_real.is_synthetic);
    assert_eq!(still_real.card_seq, 50_000);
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
}

#[test]
fn peer_subscription_planner_contract_phone_policy_and_duplicate_reconciliation() {
    let mut catalog = HostCatalog::new();
    let mk =
        |id: &str, name: &str, is_hub: bool, reachability: PeerReachability| CatalogHostInput {
            environment_id: id.into(),
            display_name: name.into(),
            role: if is_hub {
                HostRole::Primary
            } else {
                HostRole::Linked
            },
            connection_kind: MachineConnectionKind::Pen,
            is_hub,
            enabled: true,
            reachability,
            server_version: Some("0.2.0".into()),
            drain_state: DrainState::Active,
            route_preference: RoutePreference::Auto,
            direct_addresses: vec![],
            last_seen_ms: Some(1_000),
        };
    catalog
        .apply_snapshot(vec![
            mk(
                "hub-studio",
                "Mac Studio",
                true,
                PeerReachability::Reachable,
            ),
            mk("lidge", "Lidge Linux", false, PeerReachability::Reachable),
            mk("macmini-ts", "Mac Mini", false, PeerReachability::Offline),
        ])
        .expect("seed catalog");

    let caps = RemoteSubscriptionCapabilities::from_host_status_json(
        r#"{"type":"host_status","remoteSettings":true,"remoteArtifacts":true,"remoteMemory":true,"remoteProjects":true}"#,
    )
    .expect("parse host_status caps");

    // HubRelayed mode emits all 5 canonical `{ machine }` frames validated against real ClientFrame.
    let plan = catalog
        .plan_remote_peer_subscriptions("hub-studio", caps, &[], &[])
        .expect("plan HubRelayed");
    assert_eq!(plan.subscribe.len(), 5);
    assert!(plan.unsubscribe.is_empty());
    for frame in &plan.subscribe {
        let decoded: ClientFrame = serde_json::from_str(&frame.wire_json)
            .unwrap_or_else(|e| panic!("invalid ClientFrame {}: {e}", frame.wire_json));
        let (sub_id, machine) = match decoded {
            ClientFrame::SubscribeProviders { sub_id, machine }
            | ClientFrame::SubscribeSettings { sub_id, machine }
            | ClientFrame::SubscribeArtifacts { sub_id, machine }
            | ClientFrame::SubscribeMemory { sub_id, machine }
            | ClientFrame::SubscribeProjects { sub_id, machine } => (sub_id, machine),
            other => panic!("unexpected ClientFrame variant: {other:?}"),
        };
        assert_eq!(sub_id, frame.sub_id);
        let m = machine.expect("remote subscription must carry machine");
        assert_eq!(m.node_id, "lidge");
        assert_eq!(m.name, "Lidge Linux");
    }

    // P1 #6: PairedPhoneOneHop mode refuses `{ machine }` on phone Hub sockets (even when
    // host_status advertises remoteSettings/remoteMemory) and unsubscribes stale active ones!
    let active_all: Vec<ActiveRemoteSubscription> = plan
        .subscribe
        .iter()
        .map(|f| ActiveRemoteSubscription {
            node_id: f.node_id.clone(),
            topic: f.topic,
            sub_id: f.sub_id.clone(),
        })
        .collect();
    let phone_plan = catalog
        .plan_remote_peer_subscriptions_for_transport(
            "hub-studio",
            caps,
            &[],
            &active_all,
            RemoteSubscriptionTransportMode::PairedPhoneOneHop,
        )
        .expect("plan PairedPhoneOneHop");
    assert!(phone_plan.subscribe.is_empty());
    assert_eq!(phone_plan.unsubscribe.len(), 5);
    assert!(phone_plan.skipped.iter().any(|s| {
        s.node_id == "lidge"
            && s.topic == Some(RemoteSubscriptionTopic::Providers)
            && s.reason == RemoteSubscriptionSkipReason::PhoneOneHopRequired
    }));

    // Direct 1-hop frames (no `machine`) pass BOTH ClientFrame decoding AND validate_phone_client_frame!
    let direct_frames = plan_direct_peer_subscriptions("lidge", "Lidge Linux", &[])
        .expect("plan direct 1-hop frames");
    assert_eq!(direct_frames.len(), 5);
    for df in &direct_frames {
        let _: ClientFrame = serde_json::from_str(&df.wire_json).expect("valid direct ClientFrame");
        let check = validate_phone_client_frame(&df.frame_type, "{}");
        assert!(
            check.valid,
            "direct 1-hop {} must pass phone policy: {:?}",
            df.frame_type, check.reason
        );
    }

    // P2 #10: Duplicate active subscriptions for the same (node_id, topic) keep the canonical
    // sub_id and emit `unsubscribe` for the duplicate!
    let dup_plan = catalog
        .plan_remote_peer_subscriptions(
            "hub-studio",
            caps,
            &[RemoteSubscriptionTopic::Providers],
            &[
                ActiveRemoteSubscription {
                    node_id: "lidge".into(),
                    topic: RemoteSubscriptionTopic::Providers,
                    sub_id: "legacy-dup-sub-1".into(),
                },
                ActiveRemoteSubscription {
                    node_id: "lidge".into(),
                    topic: RemoteSubscriptionTopic::Providers,
                    sub_id: canonical_remote_sub_id(RemoteSubscriptionTopic::Providers, "lidge"),
                },
            ],
        )
        .expect("dedup active subscriptions");
    assert!(dup_plan.subscribe.is_empty());
    assert_eq!(dup_plan.unsubscribe.len(), 1);
    assert_eq!(dup_plan.unsubscribe[0].sub_id, "legacy-dup-sub-1");
    assert!(validate_phone_client_frame("unsubscribe", "{}").valid);
}

#[test]
fn peer_subscription_planner_security_utf8_sub_id_and_dos_bounds() {
    let pen_id = "abcdefghijklmnopqrstuvwxyz";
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

    // P2 #7: Multi-byte UTF-8 > 256 bytes in canonical_remote_sub_id must never panic!
    let multibyte = "한글노드".repeat(40); // 480 UTF-8 bytes
    let sub_id = canonical_remote_sub_id(RemoteSubscriptionTopic::Providers, &multibyte);
    assert!(sub_id.len() <= 256);
    assert!(sub_id.starts_with("rsub:prov:"));

    // P2 #10: Exceeding MAX_ACTIVE_REMOTE_SUBSCRIPTIONS fails closed.
    let too_many_active = vec![
        ActiveRemoteSubscription {
            node_id: "lidge".into(),
            topic: RemoteSubscriptionTopic::Providers,
            sub_id: "s".into(),
        };
        MAX_ACTIVE_REMOTE_SUBSCRIPTIONS + 1
    ];
    assert!(matches!(
        plan_remote_peer_subscriptions_for_transport(
            "hub-studio",
            &[RemoteFleetPeerInput {
                node_id: "lidge".into(),
                display_name: "Lidge".into(),
                enabled: true,
                reachability: PeerReachability::Reachable,
                is_hub: false,
            }],
            RemoteSubscriptionCapabilities::all_enabled(),
            &[],
            &too_many_active,
            RemoteSubscriptionTransportMode::HubRelayed,
        ),
        Err(SupervisorError::InvalidInput { field, .. }) if field == "active_subscriptions"
    ));
}
