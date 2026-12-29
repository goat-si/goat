use super::*;

#[test]
fn settings_file_keeps_only_valid_distinct_provider_order_ids() {
    let mut ids: Vec<String> = ["omo", "../etc", "omo", "", "pi"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    ids.extend((0..200).map(|i| format!("p{i}")));
    let file = serde_json::json!({ "version": 1, "settings": { "providerOrder": ids } });
    let read: HostSettingsFile = serde_json::from_value(file).expect("settings file reads");
    let order = read.settings.provider_order;
    assert_eq!(order.len(), MAX_PROVIDER_ORDER);
    assert_eq!(&order[..3], ["omo", "pi", "p0"]);
    assert!(provider_order::clean(order).is_ok());
}

fn favorite(provider: &str, model: &str) -> ModelFavorite {
    ModelFavorite {
        provider: provider.into(),
        model: model.into(),
    }
}

fn change(provider: &str, model: &str, favorite: bool) -> ModelFavoriteChange {
    ModelFavoriteChange {
        provider: provider.into(),
        model: model.into(),
        favorite,
    }
}

#[test]
fn model_favorite_changes_apply_in_order_like_v1() {
    let mut list = vec![favorite("codex", "gpt-6-luna")];
    model_favorites::apply(
        &mut list,
        &[
            change("claudeAgent", "opus", true),
            change("codex", "gpt-6-luna", true),
            change("codex", "gpt-6-luna", false),
            change("grok", "never-starred", false),
            change("codex", "gpt-6-luna", true),
        ],
    )
    .expect("applies");
    assert_eq!(
        list,
        [
            favorite("claudeAgent", "opus"),
            favorite("codex", "gpt-6-luna")
        ]
    );

    let mut full: Vec<ModelFavorite> = (0..MAX_MODEL_FAVORITES)
        .map(|i| favorite("codex", &format!("m{i}")))
        .collect();
    let before = full.clone();
    assert!(model_favorites::apply(&mut full, &[change("codex", "more", true)]).is_err());
    assert_eq!(full, before, "a refused change leaves the list as it was");
    model_favorites::apply(
        &mut full,
        &[change("codex", "m0", false), change("codex", "more", true)],
    )
    .expect("room made in the same change");
    assert_eq!(full.last(), Some(&favorite("codex", "more")));
}

#[test]
fn update_settings_refuses_null_and_malformed_model_favorite_changes() {
    let frame = |changes: serde_json::Value| {
        serde_json::from_value::<crate::ClientFrame>(serde_json::json!({
            "type": "update_settings",
            "reqId": "r1",
            "clientRequestId": "c1",
            "setModelFavorites": changes,
        }))
    };
    let ok = frame(
        serde_json::json!([{ "provider": "codex", "model": "gpt-6-luna", "favorite": true }]),
    )
    .expect("valid change decodes");
    let crate::ClientFrame::UpdateSettings {
        set_model_favorites,
        ..
    } = ok
    else {
        panic!("update_settings");
    };
    assert_eq!(
        set_model_favorites,
        Some(vec![change("codex", "gpt-6-luna", true)])
    );
    let too_many: Vec<_> = (0..=MAX_MODEL_FAVORITES)
        .map(|i| serde_json::json!({ "provider": "codex", "model": format!("m{i}"), "favorite": true }))
        .collect();
    for bad in [
        serde_json::json!(null),
        serde_json::json!([{ "provider": "../etc", "model": "m", "favorite": true }]),
        serde_json::json!([{ "provider": "codex", "model": " m", "favorite": true }]),
        serde_json::json!([{ "provider": "codex", "model": "", "favorite": true }]),
        serde_json::json!([{ "provider": "codex", "model": "a\u{7}b", "favorite": true }]),
        serde_json::json!([{ "provider": "codex", "model": "x".repeat(257), "favorite": true }]),
        serde_json::json!([{ "provider": "codex", "model": "m" }]),
        serde_json::Value::Array(too_many),
    ] {
        assert!(frame(bad.clone()).is_err(), "{bad}");
    }
}

#[test]
fn settings_file_keeps_only_valid_distinct_model_favorites() {
    let mut entries = vec![
        serde_json::json!({ "provider": "codex", "model": "gpt-6-luna" }),
        serde_json::json!({ "provider": "codex", "model": "gpt-6-luna" }),
        serde_json::json!({ "provider": "../etc", "model": "m" }),
        serde_json::json!("not a favorite"),
        serde_json::json!({ "provider": "claudeAgent", "model": "opus" }),
    ];
    entries.extend(
        (0..300).map(|i| serde_json::json!({ "provider": "codex", "model": format!("m{i}") })),
    );
    let file = serde_json::json!({ "version": 1, "settings": { "modelFavorites": entries } });
    let read: HostSettingsFile = serde_json::from_value(file).expect("settings file reads");
    let list = read.settings.model_favorites;
    assert_eq!(list.len(), MAX_MODEL_FAVORITES);
    assert_eq!(
        &list[..3],
        [
            favorite("codex", "gpt-6-luna"),
            favorite("claudeAgent", "opus"),
            favorite("codex", "m0")
        ]
    );
    let empty: HostSettingsFile =
        serde_json::from_str(r#"{"version":1,"settings":{}}"#).expect("older file reads");
    assert!(empty.settings.model_favorites.is_empty());
    // Left out while empty, so the boot settings frame keeps its size.
    let written = serde_json::to_value(HostSettings::default()).expect("serializes");
    assert!(written.get("modelFavorites").is_none(), "{written}");
}

/// The switch between the Go and the Rust Pen node is gone. A file that still has its choice opens, and drops it.
#[test]
fn a_retired_pen_choice_is_read_and_dropped() {
    for choice in ["\"go\"", "\"rust\"", "null"] {
        let raw = format!(r#"{{"version":1,"settings":{{"penImpl":{choice}}}}}"#);
        let file: HostSettingsFile = serde_json::from_str(&raw).expect("an older settings.json");
        assert_eq!(file.settings, HostSettings::default(), "{choice}");
        let written = serde_json::to_string(&file).unwrap();
        assert!(!written.contains("penImpl"), "{written}");
    }
}

#[test]
fn legacy_v1_settings_file_defaults_routing_fields() {
    let raw = r#"{"version":1,"settings":{}}"#;
    let file: HostSettingsFile = serde_json::from_str(raw).expect("parse legacy v1 settings");
    assert_eq!(file.version, HOST_SETTINGS_FILE_VERSION);
    assert!(!file.settings.tailscale_proxy_routing);
    assert!(!file.settings.cli_proxy_enabled);
    assert_eq!(file.settings.cli_proxy_endpoint, None);
}

#[test]
fn routing_settings_round_trip_and_accept_null_endpoint() {
    let raw_null = r#"{"version":1,"settings":{"tailscaleProxyRouting":true,"cliProxyEnabled":false,"cliProxyEndpoint":null}}"#;
    let parsed: HostSettingsFile =
        serde_json::from_str(raw_null).expect("parse null cliProxyEndpoint");
    assert!(parsed.settings.tailscale_proxy_routing);
    assert!(!parsed.settings.cli_proxy_enabled);
    assert_eq!(parsed.settings.cli_proxy_endpoint, None);

    let mut file = HostSettingsFile {
        version: HOST_SETTINGS_FILE_VERSION,
        settings: HostSettings::default(),
    };
    file.settings.tailscale_proxy_routing = true;
    file.settings.cli_proxy_enabled = true;
    file.settings.cli_proxy_endpoint = Some("http://127.0.0.1:8317".to_owned());
    let json = serde_json::to_string(&file).expect("serialize settings");
    assert!(json.contains("\"tailscaleProxyRouting\":true"));
    assert!(json.contains("\"cliProxyEnabled\":true"));
    assert!(json.contains("\"cliProxyEndpoint\":\"http://127.0.0.1:8317\""));
    let back: HostSettingsFile = serde_json::from_str(&json).expect("round-trip settings");
    assert_eq!(back, file);
}

#[test]
fn dream_authorized_providers_accepts_opt_out_and_wildcard_and_rejects_bad_entries() {
    let cleaned = dream_authorized_providers::clean(vec![
        " codex ".to_owned(),
        "!antigravity".to_owned(),
        "!*".to_owned(),
        "!antigravity".to_owned(),
    ])
    .expect("valid opt-out tokens pass");
    assert_eq!(cleaned, vec!["codex", "!antigravity", "!*"]);

    for bad in ["!", "!123", "!codex/bad", "bad space", "!*", "\n"] {
        if bad == "!*" {
            continue;
        }
        assert!(
            dream_authorized_providers::clean(vec![bad.to_owned()]).is_err(),
            "must reject invalid dream provider token: {bad:?}"
        );
    }

    let file = serde_json::json!({
        "version": 1,
        "settings": {
            "memoryDreamAuthorizedProviders": ["!codex", "!*", "bad token", "claudeAgent", "!codex"]
        }
    });
    let read: HostSettingsFile = serde_json::from_value(file).expect("settings file loads");
    assert_eq!(
        read.settings.memory_dream_authorized_providers,
        vec!["!codex", "!*", "claudeAgent"]
    );
}
