//! Lane goat2_p6_fleet_usage: the provider account identity rule ([usage_account_identity]),
//! `ProviderWireUsage.accountKey` / `accountLabel`, `subscribe_fleet_usage`, `fleet_usage`,
//! `fleet_usage_delta` and `FleetMachineUsage`.

use goat2_contracts::{
    ClientFrame, FleetMachineUsage, FleetProviderUsage, HostFrame, MachineRef, MachineState,
    ProviderUsageSnapshot, ProviderUsageWindow, ProviderWireUsage, UsageWindowKind, codegen,
    is_usage_account_key, usage_account_identity,
};
use serde_json::json;

fn wire(key: Option<&str>, label: Option<&str>) -> ProviderWireUsage {
    ProviderWireUsage {
        provider_instance_id: "codex".into(),
        checked_at: "2026-12-05T10:00:00Z".into(),
        windows: vec![ProviderUsageWindow {
            id: "weekly".into(),
            kind: UsageWindowKind::Weekly,
            label: "Weekly".into(),
            model_ids: None,
            used_percent: 42.0,
            resets_at: Some("2026-12-09T00:00:00Z".into()),
            window_duration_mins: Some(10080),
            exhausted: None,
            observed_at: None,
        }],
        status: None,
        status_detail: None,
        account_key: key.map(str::to_owned),
        account_label: label.map(str::to_owned),
        route: None,
        plan: None,
    }
}

fn machine_usage(node: &str, providers: usize) -> FleetMachineUsage {
    let key = usage_account_identity("codex", Some("dev@example.com"), Some("acct-1")).unwrap();
    FleetMachineUsage {
        machine: MachineRef {
            node_id: node.into(),
            name: format!("Machine {node}"),
        },
        state: MachineState::Online,
        last_seen_at: Some("2026-12-05T10:00:05Z".into()),
        providers: (0..providers)
            .map(|i| FleetProviderUsage {
                instance_id: format!("codex-{i}"),
                driver: "codex".into(),
                display_name: None,
                usage: wire(Some(&key.key), Some(&key.label)),
            })
            .collect(),
    }
}

/// Track C-2: a reading says how the instance reached its provider (`route`) and the plan the
/// provider names (`plan`), so the Usage page can tell from the host's fleet usage feed alone that
/// two OpenCodex machines likely share one upstream account. A value this build cannot read (an
/// unknown route, a plan that looks like an email, blank, padded, too long or with control
/// characters) reads as absent and never drops the reading.
#[test]
fn wire_usage_carries_route_and_plan_and_reads_bad_values_as_absent() {
    let with = |extra: serde_json::Value| {
        let mut value = json!({"providerInstanceId": "codex", "checkedAt": "2026-12-05T10:00:00Z", "windows": []});
        value.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        value
    };
    let kept: ProviderWireUsage =
        serde_json::from_value(with(json!({"route": "custom", "plan": "ChatGPT Pro"}))).unwrap();
    let back = serde_json::to_value(&kept).unwrap();
    assert_eq!(back["route"], "custom", "{back}");
    assert_eq!(back["plan"], "ChatGPT Pro", "{back}");
    let native: ProviderWireUsage = serde_json::from_value(with(json!({"route": "native"}))).unwrap();
    assert_eq!(serde_json::to_value(&native).unwrap()["route"], "native");
    for bad in [
        json!({"route": "satellite"}),
        json!({"route": 7}),
        json!({"route": null}),
        json!({"plan": "dev@example.com"}),
        json!({"plan": ""}),
        json!({"plan": " padded "}),
        json!({"plan": "x".repeat(65)}),
        json!({"plan": "a\u{7}b"}),
        json!({"plan": null}),
    ] {
        let read: ProviderWireUsage = serde_json::from_value(with(bad.clone()))
            .unwrap_or_else(|e| panic!("{bad} dropped the reading: {e}"));
        let back = serde_json::to_value(&read).unwrap();
        assert!(
            back.get("route").is_none() && back.get("plan").is_none(),
            "{bad} -> {back}"
        );
    }
}

/// The rule is pinned: a change to what goes into a key must change this vector and the prefix
/// (`acct2_`), never silently re-key every row (GOAT 1's merged/split flip-flop).
#[test]
fn account_key_is_pinned_to_rule_version_one() {
    let id = usage_account_identity("codex", Some("dev@example.com"), Some("acct-1")).unwrap();
    // python3: sha256(b"goat2.usage-account.v1\0codex\0dev@example.com\0acct-1").hexdigest()[:32]
    assert_eq!(id.key, "acct1_209ea5a025a585fb35f58fc2277231cf");
    assert_eq!(id.label, "d\u{2022}\u{2022}\u{2022}@example.com");
    assert!(is_usage_account_key(&id.key));
}

#[test]
fn same_account_gives_the_same_key_whatever_the_spelling_of_the_email() {
    let a = usage_account_identity("codex", Some("Dev@Example.com"), Some("acct-1")).unwrap();
    let b = usage_account_identity(" codex ", Some("  dev@example.com "), Some(" acct-1")).unwrap();
    assert_eq!(a, b);
}

#[test]
fn different_accounts_get_different_keys() {
    let base = usage_account_identity("codex", Some("dev@example.com"), Some("acct-1")).unwrap();
    for other in [
        usage_account_identity("codex", Some("ops@example.com"), Some("acct-1")),
        usage_account_identity("codex", Some("dev@example.com"), Some("acct-2")),
        usage_account_identity("codex", Some("dev@example.com"), None),
        usage_account_identity("claudeAgent", Some("dev@example.com"), Some("acct-1")),
    ] {
        assert_ne!(other.unwrap().key, base.key);
    }
}

#[test]
fn no_identity_without_a_usable_email() {
    for email in [
        None,
        Some(""),
        Some("   "),
        Some("no-at-sign"),
        Some("@example.com"),
        Some("dev@"),
        Some("dev @example.com"),
        Some("dev\n@example.com"),
    ] {
        assert_eq!(
            usage_account_identity("codex", email, None),
            None,
            "{email:?}"
        );
    }
    assert_eq!(
        usage_account_identity("  ", Some("dev@example.com"), None),
        None
    );
}

#[test]
fn the_label_masks_the_email_and_the_key_holds_none_of_it() {
    let id = usage_account_identity(
        "codex",
        Some("someone.private@corp.example"),
        Some("acct-9"),
    )
    .unwrap();
    assert_eq!(id.label, "s\u{2022}\u{2022}\u{2022}@corp.example");
    assert!(!id.label.contains("someone"));
    assert!(!id.key.contains("someone") && !id.key.contains("corp") && !id.key.contains("acct-9"));
    let long = format!("x@{}.example", "d".repeat(200));
    let id = usage_account_identity("codex", Some(&long), None).unwrap();
    assert_eq!(id.label.chars().count(), 96);
    assert!(id.label.ends_with('\u{2026}'));
    assert!(goat2_contracts::is_usage_account_label(&id.label));
    for raw in [
        "dev@example.com",
        "d\u{2022}\u{2022}\u{2022}@dev@example.com",
        "d\u{2022}\u{2022}\u{2022}example.com",
        "@\u{2022}\u{2022}\u{2022}@x",
        "d\u{2022}\u{2022}\u{2022}@",
        "d\u{2022}\u{2022}\u{2022}@ex ample.com",
    ] {
        assert!(!goat2_contracts::is_usage_account_label(raw), "{raw}");
    }
}

#[test]
fn wire_usage_carries_key_and_label_and_reads_bad_ones_as_absent() {
    let id = usage_account_identity("codex", Some("dev@example.com"), Some("acct-1")).unwrap();
    let value = serde_json::to_value(wire(Some(&id.key), Some(&id.label))).unwrap();
    assert_eq!(value["accountKey"], id.key);
    assert_eq!(value["accountLabel"], id.label);
    let back: ProviderWireUsage = serde_json::from_value(value).unwrap();
    assert_eq!(back.account_key.as_deref(), Some(id.key.as_str()));

    // Absent fields: an older host. Omitted on write.
    let old = serde_json::to_value(wire(None, None)).unwrap();
    assert!(old.get("accountKey").is_none() && old.get("accountLabel").is_none());
    let parsed: ProviderWireUsage = serde_json::from_value(old).unwrap();
    assert_eq!((parsed.account_key, parsed.account_label), (None, None));

    // A key or label this build cannot read is dropped, never the reading.
    for (key, label) in [
        (json!("dev@example.com"), json!("dev@example.com\u{0007}")),
        (json!("acct1_C1D23DE6B0CC4C3B26B67FA9A7B1FD59"), json!("")),
        (
            json!("acct0_c1d23de6b0cc4c3b26b67fa9a7b1fd59"),
            json!("x".repeat(97)),
        ),
        (json!("acct1_c1d23de6"), json!("   ")),
        (json!(null), json!(null)),
        (json!(42), json!(7)),
        (
            json!({"key": "acct1_209ea5a025a585fb35f58fc2277231cf"}),
            json!(["d\u{2022}\u{2022}\u{2022}@example.com"]),
        ),
        (json!(true), json!("dev@example.com")),
        (json!(false), json!("d\u{2022}\u{2022}@example.com")),
    ] {
        let mut value = serde_json::to_value(wire(None, None)).unwrap();
        value["accountKey"] = key;
        value["accountLabel"] = label;
        let parsed: ProviderWireUsage = serde_json::from_value(value).unwrap();
        assert_eq!((parsed.account_key, parsed.account_label), (None, None));
        assert_eq!(parsed.windows.len(), 1);
    }
    // A later rule version still reads (it simply never equals a version-1 key).
    let mut value = serde_json::to_value(wire(None, None)).unwrap();
    value["accountKey"] = json!("acct2_00112233445566778899aabbccddeeff");
    let parsed: ProviderWireUsage = serde_json::from_value(value).unwrap();
    assert_eq!(
        parsed.account_key.as_deref(),
        Some("acct2_00112233445566778899aabbccddeeff")
    );
}

#[test]
fn a_snapshot_never_puts_its_account_id_on_the_wire() {
    let snapshot: ProviderUsageSnapshot = serde_json::from_value(json!({
        "providerInstanceId": "codex", "accountId": "private-account",
        "checkedAt": "2026-12-05T10:00:00Z", "windows": []
    }))
    .unwrap();
    let wire = ProviderWireUsage::from(snapshot);
    assert_eq!(
        (wire.account_key.as_deref(), wire.account_label.as_deref()),
        (None, None)
    );
    assert!(
        !serde_json::to_string(&wire)
            .unwrap()
            .contains("private-account")
    );
}

#[test]
fn subscribe_fleet_usage_is_closed() {
    let schema = codegen::schema_value::<ClientFrame>();
    let validator = jsonschema::validator_for(&schema).expect("ClientFrame schema compiles");
    let valid = json!({"type": "subscribe_fleet_usage", "subId": "fu-1"});
    assert!(validator.is_valid(&valid));
    let frame: ClientFrame = serde_json::from_value(valid.clone()).unwrap();
    assert_eq!(
        frame,
        ClientFrame::SubscribeFleetUsage {
            sub_id: "fu-1".into()
        }
    );
    assert_eq!(serde_json::to_value(&frame).unwrap(), valid);
    let extra = json!({"type": "subscribe_fleet_usage", "subId": "fu-1", "machine": "x"});
    assert!(serde_json::from_value::<ClientFrame>(extra.clone()).is_err());
    assert!(!validator.is_valid(&extra));
    let empty = json!({"type": "subscribe_fleet_usage", "subId": ""});
    assert!(serde_json::from_value::<ClientFrame>(empty.clone()).is_err());
    assert!(!validator.is_valid(&empty));
}

#[test]
fn fleet_usage_frames_roundtrip_and_match_the_schema() {
    let schema = codegen::schema_value::<HostFrame>();
    let validator = jsonschema::validator_for(&schema).expect("HostFrame schema compiles");
    let whole = HostFrame::FleetUsage {
        sub_id: "fu-1".into(),
        seq: 1,
        machines: vec![machine_usage("mac-1", 2), machine_usage("mac-2", 1)],
    };
    let value = serde_json::to_value(&whole).unwrap();
    assert_eq!(value["type"], "fleet_usage");
    assert!(validator.is_valid(&value), "{value}");
    assert_eq!(serde_json::from_value::<HostFrame>(value).unwrap(), whole);

    let delta = HostFrame::FleetUsageDelta {
        sub_id: "fu-1".into(),
        seq: 2,
        updated: vec![machine_usage("mac-1", 1)],
        removed: vec!["mac-2".into()],
    };
    let value = serde_json::to_value(&delta).unwrap();
    assert_eq!(value["type"], "fleet_usage_delta");
    assert!(validator.is_valid(&value), "{value}");
    assert_eq!(serde_json::from_value::<HostFrame>(value).unwrap(), delta);

    let sparse = HostFrame::FleetUsageDelta {
        sub_id: "fu-1".into(),
        seq: 3,
        updated: vec![],
        removed: vec![],
    };
    assert_eq!(
        serde_json::to_value(&sparse).unwrap(),
        json!({"type": "fleet_usage_delta", "subId": "fu-1", "seq": 3})
    );
}

#[test]
fn a_machine_carries_at_most_64_providers() {
    let ok = serde_json::to_value(machine_usage("mac-1", 64)).unwrap();
    assert!(serde_json::from_value::<FleetMachineUsage>(ok).is_ok());
    let too_many = serde_json::to_value(machine_usage("mac-1", 65)).unwrap();
    assert!(serde_json::from_value::<FleetMachineUsage>(too_many.clone()).is_err());
    let schema = codegen::schema_value::<FleetMachineUsage>();
    let validator = jsonschema::validator_for(&schema).expect("FleetMachineUsage schema compiles");
    assert!(!validator.is_valid(&too_many));
    // Unknown fields from a newer machine are ignored (machine.rs records rule).
    let mut newer = serde_json::to_value(machine_usage("mac-1", 1)).unwrap();
    newer["future"] = json!(true);
    assert!(serde_json::from_value::<FleetMachineUsage>(newer).is_ok());
}

#[test]
fn host_status_advertises_fleet_usage_only_when_true() {
    let ts = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../packages/contracts-rs/src/generated/HostFrame.ts"
    ))
    .unwrap();
    assert!(ts.contains("fleetUsage?: boolean"));
    assert!(ts.contains("\"type\": \"fleet_usage_delta\""));
}
