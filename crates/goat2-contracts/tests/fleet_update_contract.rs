use goat2_contracts::{
    ClientFrame, CommandValue, FleetApplyItemResult, FleetApplyItemStatus, FleetAutoUpdateOutcome,
    FleetAutoUpdateState, FleetMachineAutoUpdate, FleetRuntimeKind, FleetRuntimeUpdateEntry,
    FleetServerKind, FleetServerUpdateEntry, FleetUpdateApplyResult, FleetUpdateCheckResult,
    OpenCodexHostSyncFailure, OpenCodexRole, OpenCodexSyncResult, ProviderCliDiagnosis,
    SshHostPrepareResult, SshHostPrepareStage, SshHostPrepareStatus,
};
use serde_json::{Value, json};

#[test]
fn fleet_update_and_ssh_prepare_client_frames_are_closed_and_roundtrip() {
    let schema = serde_json::to_value(schemars::schema_for!(ClientFrame)).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();

    let frames = vec![
        json!({
            "type": "ssh_host_prepare",
            "reqId": "r1",
            "clientRequestId": "c1",
            "host": "build-linux-1",
            "dataDir": "~/.goat2",
            "port": 3773,
            "forceUpgrade": true
        }),
        json!({
            "type": "fleet_update_check",
            "reqId": "r2",
            "clientRequestId": "c2",
            "includeRuntimes": true,
            "force": true,
            "hosts": ["local", "build-linux-1"]
        }),
        json!({
            "type": "fleet_update_apply",
            "reqId": "r3",
            "clientRequestId": "c3",
            "serverIds": ["build-linux-1:server"],
            "runtimeIds": ["local:opencodex", "build-linux-1:opencodex"]
        }),
        json!({
            "type": "opencodex_sync",
            "reqId": "r4",
            "clientRequestId": "c4",
            "hosts": ["local", "build-linux-1"]
        }),
    ];

    for mut frame in frames {
        assert!(
            validator.is_valid(&frame),
            "schema rejected valid frame: {frame}"
        );
        let parsed: ClientFrame = serde_json::from_value(frame.clone()).expect("decode frame");
        assert!(parsed.client_request_id().is_some());
        let reencoded = serde_json::to_value(&parsed).expect("encode frame");
        assert_eq!(reencoded, frame);

        // Closed frames must reject unknown fields without echoing them.
        frame["unknown_sentinel"] = json!("secret_sentinel");
        assert!(
            !validator.is_valid(&frame),
            "schema must reject unknown field on {frame}"
        );
        let err = serde_json::from_value::<ClientFrame>(frame)
            .unwrap_err()
            .to_string();
        assert_eq!(err, "invalid client frame");
    }
}

#[test]
fn command_value_payloads_have_exact_wire_shapes() {
    let prepare = SshHostPrepareResult {
        host: "build-linux-1".into(),
        status: SshHostPrepareStatus::Ready,
        stage: SshHostPrepareStage::Complete,
        version: Some("0.2.0".into()),
        os: Some("linux".into()),
        arch: Some("x64".into()),
        server_healthy: true,
        providers_diagnosed: vec![ProviderCliDiagnosis {
            provider: "codex".into(),
            installed: true,
            version: Some("0.167.2".into()),
            path: Some("/usr/local/bin/codex".into()),
            healthy: true,
            detail: None,
        }],
        error: None,
        service_mode: None,
    };
    let check = FleetUpdateCheckResult {
        checked_at: "2026-12-02T13:00:00Z".into(),
        checking_more: false,
        app_and_servers: vec![FleetServerUpdateEntry {
            id: "local:server".into(),
            host: "local".into(),
            machine_label: "This machine".into(),
            platform: "linux-x64".into(),
            is_local: true,
            is_home: false,
            kind: FleetServerKind::HostServer,
            current_version: Some("0.1.0".into()),
            available_version: Some("0.2.0".into()),
            update_available: true,
            selectable: true,
            reason: None,
        }],
        runtimes: vec![
            FleetRuntimeUpdateEntry {
                id: "local:codex".into(),
                host: "local".into(),
                machine_label: "This machine".into(),
                runtime: "codex".into(),
                kind: FleetRuntimeKind::ProviderCli,
                open_codex_role: None,
                current_version: Some("0.167.0".into()),
                available_version: Some("0.167.2".into()),
                update_available: true,
                selectable: true,
                reason: None,
                migrate_from: None,
            },
            FleetRuntimeUpdateEntry {
                id: "local:opencodex".into(),
                host: "local".into(),
                machine_label: "This machine".into(),
                runtime: "opencodex".into(),
                kind: FleetRuntimeKind::Opencodex,
                open_codex_role: Some(OpenCodexRole::Home),
                current_version: Some("2.97.0".into()),
                available_version: Some("2.98.0".into()),
                update_available: true,
                selectable: true,
                reason: None,
                migrate_from: None,
            },
        ],
        timed_out_hosts: vec![],
        errors: vec![],
        auto_update: vec![FleetMachineAutoUpdate {
            host: "local".into(),
            state: FleetAutoUpdateState {
                runtimes: true,
                servers: false,
                follows_home: Some("mac-studio".into()),
                outcome: FleetAutoUpdateOutcome::Updated,
                detail: Some("Codex 0.42.0 → 0.43.1".into()),
                at: Some("2026-12-04T13:00:00Z".into()),
                next_attempt_at: None,
                needs_person: None,
            },
        }],
    };
    let apply = FleetUpdateApplyResult {
        open_codex_order_enforced: true,
        servers: vec![],
        runtimes: vec![FleetApplyItemResult {
            id: "local:opencodex".into(),
            host: "local".into(),
            target: "opencodex".into(),
            status: FleetApplyItemStatus::Updated,
            from_version: Some("2.97.0".into()),
            to_version: Some("2.98.0".into()),
            open_codex_role: Some(OpenCodexRole::Home),
            error: None,
            waiting: None,
        }],
        succeeded: 1,
        failed: 0,
        skipped: 0,
    };
    let sync = OpenCodexSyncResult {
        deferred_hosts: Vec::new(),
        unknown_hosts: Vec::new(),
        home_host: Some("local".into()),
        synced_hosts: vec!["local".into(), "build-linux-1".into()],
        failed_hosts: vec![OpenCodexHostSyncFailure {
            link_mismatch: None,
            host: "offline-child".into(),
            role: Some(OpenCodexRole::Child),
            error: "host unreachable".into(),
        }],
        models_loaded: 14,
    };

    let value = CommandValue {
        ssh_host_prepare: Some(Box::new(prepare)),
        fleet_update_check: Some(Box::new(check)),
        fleet_update_apply: Some(Box::new(apply)),
        opencodex_sync: Some(Box::new(sync)),
        ..CommandValue::default()
    };
    let encoded = serde_json::to_value(&value).unwrap();
    assert_eq!(encoded["sshHostPrepare"]["status"], "ready");
    assert_eq!(encoded["sshHostPrepare"]["serverHealthy"], true);
    assert_eq!(encoded["fleetUpdateCheck"]["checkingMore"], false);
    assert_eq!(
        encoded["fleetUpdateCheck"]["runtimes"][0]["kind"],
        "provider_cli"
    );
    assert_eq!(
        encoded["fleetUpdateCheck"]["runtimes"][0]["openCodexRole"],
        Value::Null
    );
    assert_eq!(
        encoded["fleetUpdateCheck"]["runtimes"][1]["kind"],
        "opencodex"
    );
    assert_eq!(
        encoded["fleetUpdateCheck"]["runtimes"][1]["openCodexRole"],
        "home"
    );
    assert_eq!(encoded["fleetUpdateApply"]["openCodexOrderEnforced"], true);
    assert_eq!(encoded["opencodexSync"]["homeHost"], "local");
    assert_eq!(encoded["opencodexSync"]["modelsLoaded"], 14);

    let decoded: CommandValue = serde_json::from_value(encoded).unwrap();
    assert_eq!(decoded, value);
}

#[test]
fn opencodex_child_sync_outcomes_are_typed_and_old_results_still_read() {
    use goat2_contracts::{
        OpenCodexChildSyncOutcome, OpenCodexHostSyncDeferral, OpenCodexHostSyncUnknown,
        OpenCodexLinkMismatchReason, OpenCodexSyncDeferral, OpenCodexSyncUnknownCause,
    };

    // A host before P1-03.1 sends neither list and no linkMismatch: both read as empty / absent.
    let old: OpenCodexSyncResult = serde_json::from_value(json!({
        "homeHost": "local", "syncedHosts": ["local"],
        "failedHosts": [{"host": "c", "role": "child", "error": "x"}], "modelsLoaded": 3
    }))
    .unwrap();
    assert!(old.deferred_hosts.is_empty() && old.unknown_hosts.is_empty());
    assert_eq!(old.failed_hosts[0].link_mismatch, None);

    let result = OpenCodexSyncResult {
        home_host: Some("local".into()),
        synced_hosts: vec!["local".into()],
        failed_hosts: vec![OpenCodexHostSyncFailure {
            host: "linked-elsewhere".into(),
            role: Some(OpenCodexRole::Child),
            error: "refused: other_link".into(),
            link_mismatch: Some(OpenCodexLinkMismatchReason::OtherLink),
        }],
        models_loaded: 3,
        deferred_hosts: vec![OpenCodexHostSyncDeferral {
            host: "busy-child".into(),
            reason: OpenCodexSyncDeferral::Busy,
            busy_threads: Some(2),
        }],
        unknown_hosts: vec![OpenCodexHostSyncUnknown {
            host: "slow-child".into(),
            cause: OpenCodexSyncUnknownCause::TimedOut,
        }],
    };
    let encoded = serde_json::to_value(&result).unwrap();
    assert_eq!(encoded["failedHosts"][0]["linkMismatch"], "other_link");
    assert_eq!(
        encoded["deferredHosts"][0],
        json!({"host": "busy-child", "reason": "busy", "busyThreads": 2})
    );
    assert_eq!(
        encoded["unknownHosts"][0],
        json!({"host": "slow-child", "cause": "timed_out"})
    );
    assert_eq!(
        serde_json::from_value::<OpenCodexSyncResult>(encoded).unwrap(),
        result
    );

    // The Child's answer to the mesh RPC: one tagged outcome.
    for (outcome, wire) in [
        (
            OpenCodexChildSyncOutcome::Synced { models_loaded: 9 },
            json!({"outcome": "synced", "modelsLoaded": 9}),
        ),
        (
            OpenCodexChildSyncOutcome::Deferred {
                reason: OpenCodexSyncDeferral::ActivityUnknown,
                busy_threads: None,
            },
            json!({"outcome": "deferred", "reason": "activity_unknown"}),
        ),
        (
            OpenCodexChildSyncOutcome::LinkMismatch {
                reason: OpenCodexLinkMismatchReason::Disconnected,
            },
            json!({"outcome": "link_mismatch", "reason": "disconnected"}),
        ),
        (
            OpenCodexChildSyncOutcome::Unknown {
                cause: OpenCodexSyncUnknownCause::TimedOut,
            },
            json!({"outcome": "unknown", "cause": "timed_out"}),
        ),
        (
            OpenCodexChildSyncOutcome::Failed {
                error: "ocx exited 1".into(),
            },
            json!({"outcome": "failed", "error": "ocx exited 1"}),
        ),
    ] {
        assert_eq!(serde_json::to_value(&outcome).unwrap(), wire);
        assert_eq!(
            serde_json::from_value::<OpenCodexChildSyncOutcome>(wire).unwrap(),
            outcome
        );
    }
    // A reason a newer OpenCodex or GOAT adds stays readable, never an error.
    let newer: OpenCodexChildSyncOutcome =
        serde_json::from_value(json!({"outcome": "link_mismatch", "reason": "brand_new"})).unwrap();
    assert!(
        matches!(newer, OpenCodexChildSyncOutcome::LinkMismatch { reason } if !reason.is_known())
    );
}
