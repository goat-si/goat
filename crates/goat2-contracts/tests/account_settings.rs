//! Account settings and account health (docs/design/devlog/2026-12-22-multi-account-detection-core.md): no
//! bytes at their defaults, person-made values survive the settings file, and a newer build's values read.
use goat2_contracts::{
    AccountHealthStatus, ClientFrame, HostSettings, HostSettingsFile, ProviderAccountHealth,
    RunningSessionSwitchPolicy,
};
use serde_json::{Value, json};

const KEYS: [&str; 8] = [
    "driverDefaultAccounts",
    "providerAccountOrder",
    "pausedAccounts",
    "automaticAccountSwitching",
    "excludeApiKeysFromAutoSwitch",
    "codexAllowExtraCredits",
    "runningSessionSwitchPolicy",
    "claudeOAuthUsageChecks",
];

fn file(extra: Value) -> HostSettings {
    let mut settings = json!({});
    settings
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    serde_json::from_value::<HostSettingsFile>(json!({"version": 1, "settings": settings}))
        .unwrap()
        .settings
}

#[test]
fn defaults_cost_no_bytes_and_an_older_file_reads_as_the_defaults() {
    let wire = serde_json::to_value(HostSettings::default()).unwrap();
    for key in KEYS {
        assert!(wire.get(key).is_none(), "{key}");
    }
    let old = file(json!({}));
    assert!(old.automatic_account_switching && old.exclude_api_keys_from_auto_switch);
    assert!(!old.codex_allow_extra_credits);
    assert!(!old.claude_oauth_usage_checks && old.running_session_switch_policy.is_none());
}

#[test]
fn every_value_survives_the_settings_file() {
    let settings = HostSettings {
        driver_default_accounts: [("codex".to_owned(), "codex_work".to_owned())].into(),
        provider_account_order: [("codex".to_owned(), vec!["b".to_owned(), "a".to_owned()])].into(),
        paused_accounts: [("codex".to_owned(), vec!["c".to_owned()])].into(),
        automatic_account_switching: false,
        exclude_api_keys_from_auto_switch: false,
        codex_allow_extra_credits: true,
        running_session_switch_policy: Some(RunningSessionSwitchPolicy::Ask),
        claude_oauth_usage_checks: true,
        ..HostSettings::default()
    };
    let raw = serde_json::to_value(HostSettingsFile {
        version: 1,
        settings: settings.clone(),
    })
    .unwrap();
    for key in KEYS {
        assert!(raw["settings"].get(key).is_some(), "{key}");
    }
    let back: HostSettingsFile = serde_json::from_value(raw).unwrap();
    assert_eq!(back.settings, settings);
}

/// On by default: an older file or peer that leaves it out reads as on, and turning it off is kept.
#[test]
fn automatic_switching_is_on_until_a_person_turns_it_off() {
    assert!(HostSettings::default().automatic_account_switching);
    let peer = |raw: Value| serde_json::from_value::<HostSettings>(raw).unwrap();
    let mut wire = serde_json::to_value(HostSettings::default()).unwrap();
    assert!(wire.get("automaticAccountSwitching").is_none());
    assert!(peer(wire.clone()).automatic_account_switching);
    wire["automaticAccountSwitching"] = json!(false);
    let off = peer(wire);
    assert!(!off.automatic_account_switching);
    let sent = serde_json::to_value(&off).unwrap();
    assert_eq!(sent["automaticAccountSwitching"], json!(false));
    assert!(!file(json!({"automaticAccountSwitching": false})).automatic_account_switching);
    assert!(file(json!({"automaticAccountSwitching": true})).automatic_account_switching);
}

#[test]
fn a_hand_edited_file_reads_and_an_invalid_update_is_refused() {
    let read = file(json!({
        "driverDefaultAccounts": {"codex": "ok", "claudeAgent": "../home"},
        "providerAccountOrder": {"codex": ["a", "a", "not valid"], "grok": []},
        "runningSessionSwitchPolicy": "from_a_newer_build",
    }));
    assert_eq!(
        read.driver_default_accounts,
        [("codex".to_owned(), "ok".to_owned())].into()
    );
    assert_eq!(
        read.provider_account_order,
        [("codex".to_owned(), vec!["a".to_owned()])].into()
    );
    assert_eq!(read.running_session_switch_policy, None);
    let update = |key: &str, value: Value| {
        let mut raw = json!({"type": "update_settings", "reqId": "r", "clientRequestId": "c"});
        raw[key] = value;
        serde_json::from_value::<ClientFrame>(raw)
    };
    assert!(update("driverDefaultAccounts", json!({"codex": "codex_work"})).is_ok());
    assert!(
        update("driverDefaultAccounts", json!({})).is_ok(),
        "an empty map clears it"
    );
    for (key, value) in [
        ("driverDefaultAccounts", json!({"codex": "../home"})),
        ("driverDefaultAccounts", Value::Null),
        ("pausedAccounts", json!({"codex": ["a", "a"]})),
        ("codexAllowExtraCredits", Value::Null),
        ("runningSessionSwitchPolicy", json!("sometimes")),
    ] {
        assert!(update(key, value.clone()).is_err(), "{key} {value}");
    }
}

#[test]
fn health_of_a_newer_build_still_reads() {
    let health: ProviderAccountHealth =
        serde_json::from_value(json!({"status": "resting", "closedReason": "tea_time"})).unwrap();
    assert_eq!(
        health.status,
        AccountHealthStatus::Unknown("resting".into())
    );
    let open: ProviderAccountHealth = serde_json::from_value(json!({"status": "open"})).unwrap();
    assert_eq!(
        serde_json::to_value(open).unwrap(),
        json!({"status": "open"})
    );
}
