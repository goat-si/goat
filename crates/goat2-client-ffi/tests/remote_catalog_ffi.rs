//! Integration tests for `remote_catalog_ffi` UniFFI exports (`Wave 19-R / R-19B`).

use goat2_client_core::contract_verify::validate_phone_client_frame;
use goat2_client_core::indexes::encode_remote_machine_thread_id;
use goat2_client_ffi::{
    CardIndexes, FfiActiveRemoteSubscription, FfiCardModelOption, FfiRemoteCatalogError,
    FfiRemoteFleetPeerInput, FfiRemotePeerReachability, FfiRemoteSubscriptionSkipReason,
    FfiRemoteSubscriptionTopic, FfiRemoteSubscriptionTransportMode, FfiShellCardRecord,
    remote_catalog_hydrate_read_page, remote_catalog_hydrate_read_page_into_indexes,
    remote_catalog_lookup_card_metadata, remote_catalog_merge_hydrated_metadata,
    remote_catalog_parse_card_metadata_json, remote_catalog_parse_host_status_capabilities,
    remote_catalog_plan_direct_peer_subscriptions, remote_catalog_plan_peer_subscriptions,
    remote_catalog_synthesize_shell_card,
};
use goat2_contracts::subscribe::ClientFrame;
use serde_json::json;

#[test]
fn ffi_lookup_and_stateless_card_parser_resolve_relayed_and_direct_metadata() {
    let indexes = CardIndexes::new(Some("hub-studio".into()));
    let encoded_tid = encode_remote_machine_thread_id("lidge", "thr_ffi_1");
    let card_payload = json!({
        "id": "thr_ffi_1",
        "appliedSeq": 14,
        "title": "Remote FFI Thread",
        "projectId": "proj-lidge",
        "machine": { "nodeId": "lidge", "name": "Lidge" },
        "effectiveCwd": "/srv/goat/wt-1",
        "workspace": {
            "mode": "worktree",
            "root": "/srv/goat",
            "worktreePath": "/srv/goat/wt-1",
            "branch": "pr/ffi"
        },
        "engine": {
            "providerInstanceId": "codex-lidge",
            "cwd": "/srv/goat",
            "runtimeMode": "full-access",
            "modelSelection": {
                "instanceId": "codex-lidge",
                "model": "gpt-6.1-terra",
                "options": [{ "id": "reasoningEffort", "value": "xhigh" }]
            }
        }
    });

    indexes
        .upsert_shell_cards(vec![FfiShellCardRecord {
            machine_id: "hub-studio".into(),
            thread_id: encoded_tid.clone(),
            project_id: "proj-lidge".into(),
            parent_thread_id: None,
            title: "Remote FFI Thread".into(),
            status: "idle".into(),
            running: false,
            needs_you: false,
            archived: false,
            updated_at_ms: 5_000,
            card_seq: 7,
            payload: serde_json::to_vec(&card_payload).expect("serialize card"),
            launcher_key: None,
            is_root: true,
            priority_flags: 0,
        }])
        .expect("upsert relayed card");

    let resolved = remote_catalog_lookup_card_metadata(
        indexes.clone(),
        Some("hub-studio".into()),
        encoded_tid,
        Some("hub-studio".into()),
        Some(r#"{"lidge":"Lidge Fallback"}"#.into()),
    )
    .expect("lookup succeeds")
    .expect("card found");

    assert_eq!(resolved.node_id, "lidge");
    assert_eq!(resolved.raw_thread_id, "thr_ffi_1");
    assert_eq!(resolved.applied_seq, Some(14));
    assert!(!resolved.is_synthetic);
    assert_eq!(resolved.title.as_deref(), Some("Remote FFI Thread"));
    assert_eq!(resolved.machine_display_name.as_deref(), Some("Lidge"));
    assert_eq!(resolved.workspace_cwd.as_deref(), Some("/srv/goat/wt-1"));
    assert_eq!(
        resolved.provider_instance_id.as_deref(),
        Some("codex-lidge")
    );
    assert_eq!(resolved.model_id.as_deref(), Some("gpt-6.1-terra"));
    assert!(resolved.is_relayed);

    let parsed = remote_catalog_parse_card_metadata_json(
        card_payload.to_string(),
        Some("hub-studio".into()),
        Some("hub-studio".into()),
        7,
        5_000,
        None,
    )
    .expect("parse card json")
    .expect("parsed present");
    assert_eq!(parsed, resolved);

    // P3: control characters in machine_names_json are rejected in stateless parser too.
    let no_name_card = json!({ "id": "thr_x" }).to_string();
    let sanitized = remote_catalog_parse_card_metadata_json(
        no_name_card,
        Some("lidge".into()),
        None,
        1,
        10,
        Some(r#"{"lidge":"bad\u0007name"}"#.into()),
    )
    .expect("parse")
    .expect("present");
    assert_eq!(sanitized.machine_display_name, None);
}

#[test]
fn ffi_read_page_hydration_reconciles_atomically_and_merges_scrollback() {
    let indexes = CardIndexes::new(Some("hub-studio".into()));
    let page_latest = json!({
        "type": "page",
        "machine": { "nodeId": "lidge", "name": "Lidge" },
        "threadId": "thr_sub_99",
        "lines": [
            {
                "seq": 20,
                "type": "provider.switched",
                "providerInstanceId": "claude-lidge",
                "modelSelection": {
                    "instanceId": "claude-lidge",
                    "model": "claude-opus-4-6",
                    "options": [{ "id": "reasoningEffort", "value": "high" }]
                }
            }
        ]
    })
    .to_string();

    let hydrated = remote_catalog_hydrate_read_page_into_indexes(
        indexes.clone(),
        page_latest,
        Some("hub-studio".into()),
        "thr_sub_99".into(),
        Some("hub-studio".into()),
        None,
        9_000,
    )
    .expect("hydrate into indexes");
    assert_eq!(hydrated.machine_node_id.as_deref(), Some("lidge"));
    assert_eq!(hydrated.model_id.as_deref(), Some("claude-opus-4-6"));
    assert_eq!(
        hydrated.model_options,
        vec![FfiCardModelOption {
            id: "reasoningEffort".into(),
            value: "high".into(),
            is_bool: false,
        }]
    );

    // Synthesized record is now resolvable via CardIndexes lookup (card_seq == 0, is_synthetic == true).
    let cached = remote_catalog_lookup_card_metadata(
        indexes.clone(),
        Some("lidge".into()),
        "thr_sub_99".into(),
        Some("hub-studio".into()),
        None,
    )
    .expect("lookup synthesized")
    .expect("present");
    assert!(cached.is_synthetic);
    assert_eq!(cached.card_seq, 0);
    assert_eq!(cached.applied_seq, Some(20));

    // Scroll-back older page backfills title while preserving seq 20 model.
    let page_older = json!({
        "threadId": "thr_sub_99",
        "lines": [
            {
                "seq": 1,
                "type": "thread.created",
                "title": "Subthread Real Title",
                "engine": {
                    "providerInstanceId": "pi-default",
                    "cwd": "/srv/work",
                    "modelSelection": { "instanceId": "pi-default", "model": "pi-1" }
                }
            }
        ]
    })
    .to_string();
    let older = remote_catalog_hydrate_read_page(
        page_older,
        Some("lidge".into()),
        "thr_sub_99".into(),
        None,
        None,
    )
    .expect("hydrate older");
    let merged = remote_catalog_merge_hydrated_metadata(hydrated, older);
    assert_eq!(merged.title.as_deref(), Some("Subthread Real Title"));
    assert_eq!(merged.model_id.as_deref(), Some("claude-opus-4-6"));
    assert_eq!(merged.workspace_cwd.as_deref(), Some("/srv/work"));

    let synthesized =
        remote_catalog_synthesize_shell_card(merged, 9_500).expect("synthesizes shell card record");
    assert_eq!(synthesized.machine_id, "lidge");
    assert_eq!(synthesized.thread_id, "thr_sub_99");
    assert_eq!(synthesized.card_seq, 0);
    assert_eq!(synthesized.title, "Subthread Real Title");
}

#[test]
fn ffi_remote_peer_subscription_planner_transport_modes_and_errors() {
    let caps = remote_catalog_parse_host_status_capabilities(
        r#"{"remoteSettings":true,"remoteArtifacts":true,"remoteMemory":true,"remoteProjects":true}"#.into(),
    )
    .expect("parse host_status caps");

    let peers = vec![
        FfiRemoteFleetPeerInput {
            node_id: "hub-studio".into(),
            display_name: "Studio Hub".into(),
            enabled: true,
            reachability: FfiRemotePeerReachability::Reachable,
            is_hub: true,
        },
        FfiRemoteFleetPeerInput {
            node_id: "lidge".into(),
            display_name: "Lidge".into(),
            enabled: true,
            reachability: FfiRemotePeerReachability::Reachable,
            is_hub: false,
        },
    ];

    let plan = remote_catalog_plan_peer_subscriptions(
        "hub-studio".into(),
        peers.clone(),
        caps,
        vec![],
        vec![FfiActiveRemoteSubscription {
            node_id: "stale-box".into(),
            topic: FfiRemoteSubscriptionTopic::Providers,
            sub_id: "rsub:prov:stale-box".into(),
        }],
        FfiRemoteSubscriptionTransportMode::HubRelayed,
    )
    .expect("plan HubRelayed subscriptions");

    assert_eq!(plan.subscribe.len(), 5);
    assert_eq!(plan.unsubscribe.len(), 1);
    assert!(plan.skipped.iter().any(|s| {
        s.node_id == "hub-studio" && s.reason == FfiRemoteSubscriptionSkipReason::SelfMachine
    }));
    for f in &plan.subscribe {
        let _: ClientFrame = serde_json::from_str(&f.wire_json).expect("valid ClientFrame");
    }

    // PairedPhoneOneHop gates `{ machine }` frames; direct 1-hop frames pass validate_phone_client_frame.
    let phone_plan = remote_catalog_plan_peer_subscriptions(
        "hub-studio".into(),
        peers,
        caps,
        vec![],
        vec![],
        FfiRemoteSubscriptionTransportMode::PairedPhoneOneHop,
    )
    .expect("plan PairedPhoneOneHop");
    assert!(phone_plan.subscribe.is_empty());
    assert!(phone_plan.skipped.iter().any(|s| {
        s.node_id == "lidge" && s.reason == FfiRemoteSubscriptionSkipReason::PhoneOneHopRequired
    }));

    let direct = remote_catalog_plan_direct_peer_subscriptions(
        "lidge".into(),
        "Lidge".into(),
        vec![FfiRemoteSubscriptionTopic::Providers],
    )
    .expect("plan direct 1-hop");
    assert_eq!(direct.len(), 1);
    let _: ClientFrame = serde_json::from_str(&direct[0].wire_json).expect("valid ClientFrame");
    assert!(validate_phone_client_frame(&direct[0].frame_type, "{}").valid);

    // Malformed machine_names_json fails closed with InvalidJson.
    let bad_names = remote_catalog_hydrate_read_page(
        "{}".into(),
        None,
        "thr_1".into(),
        None,
        Some("[not-an-object]".into()),
    );
    assert!(matches!(
        bad_names,
        Err(FfiRemoteCatalogError::InvalidJson { .. })
    ));

    // Conflated Pen ID fails closed with InvalidInput.
    let bad_transport = remote_catalog_plan_peer_subscriptions(
        "abcdefghijklmnopqrstuvwxyz".into(),
        vec![],
        caps,
        vec![],
        vec![],
        FfiRemoteSubscriptionTransportMode::HubRelayed,
    );
    assert!(matches!(
        bad_transport,
        Err(FfiRemoteCatalogError::InvalidInput { .. })
    ));
}
