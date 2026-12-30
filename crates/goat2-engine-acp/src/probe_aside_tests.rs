use super::*;
use crate::agents::aside::Aside;
#[cfg(unix)]
use crate::wire::ModeState;
#[cfg(unix)]
use goat2_contracts::RuntimeMode;
#[cfg(unix)]
use goat2_engine_api::LaunchSpec;
#[cfg(unix)]
use std::collections::BTreeMap;
use std::sync::Arc;

#[cfg(unix)]
#[tokio::test]
async fn probe_failure_scrubs_opaque_token_exact_value_from_initialize_error() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let opaque = "opaque_custom_value_99887766";
    let failing_bridge = dir.path().join("aside-acp-fail");
    let script = format!(
        r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | /usr/bin/awk -F'"id":' '{{split($2,a,/[,}}]/); gsub(/^[[:space:]]+|[[:space:]]+$/,"",a[1]); print a[1]}}')
  [ -n "$id" ] || continue
  printf '{{"jsonrpc":"2.0","id":%s,"error":{{"code":-32000,"message":"remote error echoing {opaque}"}}}}\n' "$id"
  exit 0
done
"#
    );
    std::fs::write(&failing_bridge, script).unwrap();
    std::fs::set_permissions(&failing_bridge, std::fs::Permissions::from_mode(0o755)).unwrap();
    let factory = AcpEngineFactory::new(Arc::new(Aside {
        binary_path: Some(failing_bridge),
        ..Aside::default()
    }));
    let config = ProbeConfig {
        launch: Some(LaunchSpec {
            binary: None,
            args: Vec::new(),
            env: BTreeMap::from([("ASIDE_API_TOKEN".into(), opaque.into())]),
        }),
        ..ProbeConfig::default()
    };
    let res = check_aside_provider_status(&factory, &config).await;
    assert_eq!(res.status, ServerProviderState::Warning);
    let msg = res.message.unwrap_or_default();
    assert!(!msg.contains(opaque), "opaque token leaked: {msg}");
    assert!(
        msg.to_ascii_lowercase().contains("[redacted]"),
        "expected redaction marker: {msg}"
    );
}

#[tokio::test]
async fn probe_reports_missing_bridge_and_missing_cli_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let missing_bin = dir.path().join("no-such-aside-acp");
    let factory = AcpEngineFactory::new(Arc::new(Aside {
        binary_path: Some(missing_bin),
        ..Aside::default()
    }));
    let res = check_aside_provider_status(&factory, &ProbeConfig::default()).await;
    assert!(!res.installed);
    assert_eq!(res.status, ServerProviderState::Error);
    assert!(res.message.unwrap_or_default().contains("aside-acp"));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let fake_bridge = dir.path().join("aside-acp");
        std::fs::write(&fake_bridge, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&fake_bridge, std::fs::Permissions::from_mode(0o755)).unwrap();
        let empty_bin_dir = dir.path().join("empty-path");
        std::fs::create_dir_all(&empty_bin_dir).unwrap();
        let factory = AcpEngineFactory::new(Arc::new(Aside {
            binary_path: Some(fake_bridge),
            ..Aside::default()
        }));
        let config = ProbeConfig {
            launch: Some(LaunchSpec {
                binary: None,
                args: Vec::new(),
                env: BTreeMap::from([
                    ("PATH".into(), empty_bin_dir.display().to_string()),
                    ("ASIDE_API_TOKEN".into(), String::new()),
                ]),
            }),
            ..ProbeConfig::default()
        };
        let res = check_aside_provider_status(&factory, &config).await;
        assert!(!res.installed);
        assert_eq!(res.status, ServerProviderState::Warning);
        assert!(
            res.message
                .unwrap_or_default()
                .contains("https://aside.com")
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn probe_fails_closed_on_unverified_fallback_and_rejected_token_with_redaction() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let fake_aside_cli = dir.path().join("aside");
    std::fs::write(&fake_aside_cli, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&fake_aside_cli, std::fs::Permissions::from_mode(0o755)).unwrap();

    let write_fake_bridge = |name: &str, meta_json: &str| {
        let path = dir.path().join(name);
        let script = format!(
            r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | /usr/bin/awk -F'"id":' '{{split($2,a,/[,}}]/); gsub(/^[[:space:]]+|[[:space:]]+$/,"",a[1]); print a[1]}}')
  [ -n "$id" ] || continue
  case "$line" in
*'"initialize"'*)
  printf '{{"jsonrpc":"2.0","id":%s,"result":{{"protocolVersion":1,"agentInfo":{{"name":"aside-acp","version":"0.1.0"}},"agentCapabilities":{{"loadSession":false,"sessionCapabilities":{{"delete":{{}}}}}},"authMethods":[]}}}}\n' "$id"
  ;;
*'"session/new"'*)
  printf '{{"jsonrpc":"2.0","id":%s,"result":{{"sessionId":"acp_probe_1","modes":{{"currentModeId":"full-access","availableModes":[{{"id":"guard","name":"Guard"}},{{"id":"full-access","name":"Full Access"}}]}},"configOptions":[{{"id":"model","name":"Model","category":"model","type":"select","currentValue":"aside/normal","options":[{{"group":"Aside","name":"Aside","options":[{{"value":"aside/normal","name":"Normal","_meta":{{"subProvider":"Aside","sourceId":"aside"}}}}]}}],"_meta":{meta_json}}}]}}}}\n' "$id"
  ;;
*)
  printf '{{"jsonrpc":"2.0","id":%s,"result":{{}}}}\n' "$id"
  ;;
  esac
done
"#
        );
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    };

    // 1. Unverified fallback without token must report Warning / Unauthenticated, never Ready.
    let unverified_bridge = write_fake_bridge(
        "aside-acp-unverified",
        r#"{"providerSources":[{"id":"aside","label":"Aside","available":true}],"transport":"cli_fallback","catalogVerified":false}"#,
    );
    let factory = AcpEngineFactory::new(Arc::new(Aside {
        binary_path: Some(unverified_bridge),
        ..Aside::default()
    }))
    .with_advertisement_graces(std::time::Duration::ZERO, std::time::Duration::ZERO);
    let config = ProbeConfig {
        launch: Some(LaunchSpec {
            binary: None,
            args: Vec::new(),
            env: BTreeMap::from([
                (
                    "PATH".into(),
                    format!("{}:/usr/bin:/bin", dir.path().display()),
                ),
                ("ASIDE_API_TOKEN".into(), String::new()),
            ]),
        }),
        ..ProbeConfig::default()
    };
    let res = check_aside_provider_status(&factory, &config).await;
    assert!(res.installed, "msg={:?}", res.message);
    assert_eq!(
        res.status,
        ServerProviderState::Warning,
        "msg={:?}",
        res.message
    );
    assert_eq!(res.auth.status, ServerProviderAuthStatus::Unauthenticated);
    assert_eq!(
        res.catalog_freshness,
        Some(CatalogFreshness::CuratedFallback)
    );

    // 2. Configured opaque token that fell back to CLI must fail closed and redact the token.
    let opaque_token = "opaque_test_token_77665544";
    let rejected_bridge = write_fake_bridge(
        "aside-acp-rejected",
        &format!(
            r#"{{"providerSources":[{{"id":"aside","label":"Aside","available":true}}],"transport":"cli_fallback","catalogVerified":true,"remoteError":"401 Unauthorized for {opaque_token}"}}"#
        ),
    );
    let factory_rejected = AcpEngineFactory::new(Arc::new(Aside {
        binary_path: Some(rejected_bridge),
        ..Aside::default()
    }))
    .with_advertisement_graces(std::time::Duration::ZERO, std::time::Duration::ZERO);
    let config_rejected = ProbeConfig {
        launch: Some(LaunchSpec {
            binary: None,
            args: Vec::new(),
            env: BTreeMap::from([
                (
                    "PATH".into(),
                    format!("{}:/usr/bin:/bin", dir.path().display()),
                ),
                ("ASIDE_API_TOKEN".into(), opaque_token.into()),
            ]),
        }),
        ..ProbeConfig::default()
    };
    let res_rejected = check_aside_provider_status(&factory_rejected, &config_rejected).await;
    assert_eq!(res_rejected.status, ServerProviderState::Warning);
    assert_eq!(
        res_rejected.auth.status,
        ServerProviderAuthStatus::Unauthenticated
    );
    let msg = res_rejected.message.unwrap_or_default();
    assert!(!msg.contains(opaque_token), "opaque token leaked: {msg}");
    assert!(
        msg.contains("[REDACTED]"),
        "expected redaction marker: {msg}"
    );

    // 3. Missing catalogVerified must also fail closed (never treated as verified).
    let missing_verified_bridge = write_fake_bridge(
        "aside-acp-missing-verified",
        r#"{"providerSources":[{"id":"aside","label":"Aside","available":true}],"transport":"cli_fallback"}"#,
    );
    let factory_missing = AcpEngineFactory::new(Arc::new(Aside {
        binary_path: Some(missing_verified_bridge),
        ..Aside::default()
    }))
    .with_advertisement_graces(std::time::Duration::ZERO, std::time::Duration::ZERO);
    let res_missing = check_aside_provider_status(&factory_missing, &config).await;
    assert_eq!(res_missing.status, ServerProviderState::Warning);
    assert_eq!(
        res_missing.auth.status,
        ServerProviderAuthStatus::Unauthenticated
    );

    // 4. Empty providerSources must fail closed even when catalogVerified is true.
    let empty_sources_bridge = write_fake_bridge(
        "aside-acp-empty-sources",
        r#"{"providerSources":[],"transport":"remote_control","catalogVerified":true}"#,
    );
    let factory_empty = AcpEngineFactory::new(Arc::new(Aside {
        binary_path: Some(empty_sources_bridge),
        ..Aside::default()
    }))
    .with_advertisement_graces(std::time::Duration::ZERO, std::time::Duration::ZERO);
    let res_empty = check_aside_provider_status(&factory_empty, &config_rejected).await;
    assert_eq!(res_empty.status, ServerProviderState::Warning);
    assert_eq!(
        res_empty.auth.status,
        ServerProviderAuthStatus::Unauthenticated
    );

    // 5. Verified remote_control catalog reports Ready / Authenticated / Live + provider_sources.
    let verified_bridge = write_fake_bridge(
        "aside-acp-verified",
        r#"{"providerSources":[{"id":"opencodex","label":"Opencodex","available":true}],"transport":"remote_control","catalogVerified":true}"#,
    );
    let factory_ok = AcpEngineFactory::new(Arc::new(Aside {
        binary_path: Some(verified_bridge),
        ..Aside::default()
    }))
    .with_advertisement_graces(std::time::Duration::ZERO, std::time::Duration::ZERO);
    let res_ok = check_aside_provider_status(&factory_ok, &config_rejected).await;
    assert_eq!(res_ok.status, ServerProviderState::Ready);
    assert_eq!(res_ok.auth.status, ServerProviderAuthStatus::Authenticated);
    assert_eq!(res_ok.catalog_freshness, Some(CatalogFreshness::Live));
    assert_eq!(res_ok.provider_sources.as_ref().map(Vec::len), Some(1));
}

/// The permission control of the composer sets Aside's mode, so the model picker must not offer it again.
#[cfg(unix)]
#[tokio::test]
async fn the_model_picker_offers_no_session_mode_and_runtime_modes_still_map() {
    use crate::flavor::{AcpFlavor, ModeContext, ModeWrite};
    use std::os::unix::fs::PermissionsExt;

    let mode_option = serde_json::json!({
        "id": "mode", "name": "Permissions", "category": "mode", "type": "select",
        "currentValue": "full-access",
        "options": [{"value": "guard", "name": "Guard"}, {"value": "full-access", "name": "Full Access"}]
    });
    let real_options = serde_json::json!([
        {
            "id": "model", "name": "Model", "category": "model", "type": "select",
            "currentValue": "aside/normal",
            "options": [
                {"value": "aside/normal", "name": "Normal"},
                {"value": "aside/instant", "name": "Instant"}
            ],
            "_meta": {
                "providerSources": [
                    {"id": "opencodex", "label": "Opencodex", "available": true},
                    {"id": "aside", "label": "Aside Pro", "available": true}
                ],
                "transport": "cli_fallback", "catalogVerified": true,
                "usage": {"addOnCredits": 5}
            }
        },
        {
            "id": "thought_level", "name": "Thinking", "category": "thought_level", "type": "select",
            "currentValue": "high",
            "options": [{"value": "low", "name": "Low"}, {"value": "high", "name": "High"}]
        },
        {
            "id": "serviceTier", "name": "Speed", "category": "speed", "type": "select",
            "currentValue": "standard",
            "options": [{"value": "standard", "name": "Standard"}, {"value": "fast", "name": "Fast"}]
        }
    ]);
    // With the option (id "mode") and without it (the probe then builds one from "modes").
    for with_mode_option in [true, false] {
        let mut options = real_options.as_array().unwrap().clone();
        if with_mode_option {
            options.push(mode_option.clone());
        }
        let session = serde_json::json!({
            "sessionId": "acp_probe_1",
            "modes": {
                "currentModeId": "full-access",
                "availableModes": [
                    {"id": "guard", "name": "Guard"}, {"id": "full-access", "name": "Full Access"}
                ]
            },
            "configOptions": options
        });
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("session.json"), session.to_string()).unwrap();
        for (name, body) in [
            ("aside", "exit 0".to_owned()),
            (
                "aside-acp",
                format!(
                    r#"while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | awk -F'"id":' '{{split($2,a,/[,}}]/); print a[1]}}')
  [ -n "$id" ] || continue
  case "$line" in
*'"initialize"'*) result='{{"protocolVersion":1,"agentCapabilities":{{}},"authMethods":[]}}' ;;
*'"session/new"'*) result=$(cat "{}/session.json") ;;
*) result='{{}}' ;;
  esac
  printf '{{"jsonrpc":"2.0","id":%s,"result":%s}}\n' "$id" "$result"
done"#,
                    dir.path().display()
                ),
            ),
        ] {
            let path = dir.path().join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let factory = AcpEngineFactory::new(Arc::new(Aside {
            binary_path: Some(dir.path().join("aside-acp")),
            ..Aside::default()
        }))
        .with_advertisement_graces(std::time::Duration::ZERO, std::time::Duration::ZERO);
        let config = ProbeConfig {
            launch: Some(LaunchSpec {
                binary: None,
                args: Vec::new(),
                env: BTreeMap::from([
                    (
                        "PATH".into(),
                        format!("{}:/usr/bin:/bin", dir.path().display()),
                    ),
                    ("ASIDE_API_TOKEN".into(), String::new()),
                ]),
            }),
            ..ProbeConfig::default()
        };
        let result = check_aside_provider_status(&factory, &config).await;
        assert_eq!(
            result.status,
            ServerProviderState::Ready,
            "{:?}",
            result.message
        );
        assert_eq!(result.models.len(), 2);
        for model in &result.models {
            let descriptors = model
                .capabilities
                .as_ref()
                .and_then(|c| c.option_descriptors.as_ref())
                .unwrap();
            let mut ids: Vec<&str> = descriptors.iter().map(descriptor_id).collect();
            ids.retain(|id| *id != "thought_level");
            assert_eq!(
                ids,
                ["serviceTier"],
                "{}: with option {with_mode_option}",
                model.slug
            );
        }
        // Credits belong to the Aside account, whichever source is listed first.
        assert_eq!(
            result.auth.label.as_deref(),
            Some("Aside Pro · 5 add-on credits")
        );
    }

    let flavor = Aside::default();
    let options = [mode_option];
    for (runtime, wire, current) in [
        (RuntimeMode::FullAccess, "full-access", "guard"),
        (RuntimeMode::ApprovalRequired, "guard", "full-access"),
    ] {
        let modes = ModeState {
            current_mode_id: current.into(),
            ..ModeState::default()
        };
        let context = ModeContext {
            modes: Some(&modes),
            config_options: &options,
            first_write: true,
            before_full_access: None,
        };
        let ModeWrite::Config(write) = flavor.mode_write(runtime, &context) else {
            panic!("expected a mode write");
        };
        assert_eq!(
            (write.config_id.as_str(), &write.value),
            ("mode", &serde_json::json!(wire))
        );
    }
}

#[test]
fn aside_usage_meta_to_snapshot_suppresses_weekly_windows_and_keeps_spendable_credits() {
    let id = ProviderInstanceId::new("aside");
    let checked_at = "2026-12-29T12:00:00.000Z".to_owned();

    // Full AsideUsageSummary with weekly quota + add-on credits: built-in weekly quota window is
    // omitted so Aside never triggers blocking subscription banners, while spendable add-on credits
    // are preserved.
    let full = serde_json::json!({
        "usage": {
            "planSlug": "pro",
            "planName": "Pro",
            "remainingPercent": 63,
            "usedPercent": 37,
            "resetsAt": "2026-12-31T00:00:00+00:00",
            "addOnCredits": 12.5,
            "isTrial": true
        }
    });
    let snap = aside_usage_meta_to_snapshot(id.clone(), Some(&full), checked_at.clone()).unwrap();
    assert_eq!(snap.provider_instance_id, id);
    assert_eq!(snap.checked_at, checked_at);
    assert_eq!(snap.status, None);
    assert!(snap.windows.is_empty());
    let credits = snap.credits.as_deref().unwrap();
    assert!(credits.has_credits);
    assert!(!credits.unlimited);
    assert_eq!(credits.balance.as_deref(), Some("12.5"));

    // Exhausted Free · Weekly (or remainingPercent-only) without spendable add-on credits -> None
    // (which causes check_aside_provider_status_with_usage to emit ProbeUsageUpdate::Clear).
    for weekly_only in [
        serde_json::json!({
            "usage": {
                "planSlug": "free",
                "planName": "Free",
                "usedPercent": 100,
                "remainingPercent": 0,
                "resetsAt": "2027-01-01T00:00:00Z"
            }
        }),
        serde_json::json!({
            "usage": {
                "planName": "Pro Trial",
                "isTrial": true,
                "remainingPercent": 25.5,
                "resetsAt": "1970-01-01T00:00:00Z"
            }
        }),
    ] {
        assert_eq!(
            aside_usage_meta_to_snapshot(id.clone(), Some(&weekly_only), checked_at.clone()),
            None,
            "{weekly_only}"
        );
    }

    // Spendable add-on credits alone still emit a snapshot with no weekly windows.
    let credits_only = serde_json::json!({
        "usage": { "addOnCredits": "8.25" }
    });
    let snap3 =
        aside_usage_meta_to_snapshot(id.clone(), Some(&credits_only), checked_at.clone()).unwrap();
    assert!(snap3.windows.is_empty());
    assert_eq!(
        snap3.credits.as_deref(),
        Some(&ProviderCreditsSnapshot {
            has_credits: true,
            unlimited: false,
            balance: Some("8.25".to_owned()),
        })
    );

    // Missing usage, empty usage, or non-spendable/malformed credits -> None.
    for meta in [
        serde_json::json!({}),
        serde_json::json!({"usage": null}),
        serde_json::json!({"usage": {"planName": "Free"}}),
        serde_json::json!({"usage": {"addOnCredits": 0}}),
        serde_json::json!({"usage": {"addOnCredits": "-0"}}),
        serde_json::json!({"usage": {"addOnCredits": "+5"}}),
        serde_json::json!({"usage": {"addOnCredits": "$$12.50"}}),
        serde_json::json!({"usage": {"addOnCredits": -5}}),
        serde_json::json!({"usage": {"addOnCredits": "not-a-number"}}),
        serde_json::json!({"usage": {"planName": "\u{202E}Pro\u{200B}", "usedPercent": 10, "addOnCredits": "-0"}}),
    ] {
        assert_eq!(
            aside_usage_meta_to_snapshot(id.clone(), Some(&meta), checked_at.clone()),
            None,
            "{meta}"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn check_aside_provider_status_with_usage_tracks_ready_closed_and_unauthenticated_states() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let fake_aside_cli = dir.path().join("aside");
    std::fs::write(&fake_aside_cli, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&fake_aside_cli, std::fs::Permissions::from_mode(0o755)).unwrap();

    let run_with_meta = |name: &str, meta_json: &str| {
        let session_path = dir.path().join(format!("{name}.json"));
        let session_json = format!(
            r#"{{"sessionId":"acp_probe_u","configOptions":[{{"id":"model","name":"Model","category":"model","type":"select","currentValue":"aside/normal","options":[{{"value":"aside/normal","name":"Normal"}}],"_meta":{meta_json}}}]}}"#
        );
        std::fs::write(&session_path, session_json).unwrap();
        let path = dir.path().join(name);
        let script = format!(
            r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | /usr/bin/awk -F'"id":' '{{split($2,a,/[,}}]/); gsub(/^[[:space:]]+|[[:space:]]+$/,"",a[1]); print a[1]}}')
  [ -n "$id" ] || continue
  case "$line" in
*'"initialize"'*)
  printf '{{"jsonrpc":"2.0","id":%s,"result":{{"protocolVersion":1,"agentCapabilities":{{}},"authMethods":[]}}}}\n' "$id"
  ;;
*'"session/new"'*)
  result=$(cat "{}")
  printf '{{"jsonrpc":"2.0","id":%s,"result":%s}}\n' "$id" "$result"
  ;;
*)
  printf '{{"jsonrpc":"2.0","id":%s,"result":{{}}}}\n' "$id"
  ;;
  esac
done
"#,
            session_path.display()
        );
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    };

    let id = ProviderInstanceId::new("aside");
    let base_config = ProbeConfig {
        launch: Some(LaunchSpec {
            binary: None,
            args: Vec::new(),
            env: BTreeMap::from([
                (
                    "PATH".into(),
                    format!("{}:/usr/bin:/bin", dir.path().display()),
                ),
                ("ASIDE_API_TOKEN".into(), String::new()),
            ]),
        }),
        ..ProbeConfig::default()
    };

    // 1. Browser closed -> Unknown auth, Unchanged usage (never wipes cached dashboard).
    let closed_bin = run_with_meta(
        "aside-acp-closed",
        r#"{"providerSources":[{"id":"aside","label":"Aside","available":true}],"transport":"cli_fallback","catalogVerified":false,"diagnostic":{"kind":"browser_closed","message":"Aside isn't running"}}"#,
    );
    let closed_factory = AcpEngineFactory::new(Arc::new(Aside {
        binary_path: Some(closed_bin),
        ..Aside::default()
    }))
    .with_advertisement_graces(std::time::Duration::ZERO, std::time::Duration::ZERO);
    let closed = check_aside_provider_status_with_usage(&closed_factory, &base_config, &id).await;
    assert_eq!(closed.probe.auth.status, ServerProviderAuthStatus::Unknown);
    assert_eq!(closed.usage, ProbeUsageUpdate::Unchanged);

    // 2. Signed out -> Unauthenticated, Clear usage.
    let signed_out_bin = run_with_meta(
        "aside-acp-signed-out",
        r#"{"providerSources":[{"id":"aside","label":"Aside","available":true}],"transport":"cli_fallback","catalogVerified":false,"diagnostic":{"kind":"signed_out","message":"Sign in first"}}"#,
    );
    let signed_out_factory = AcpEngineFactory::new(Arc::new(Aside {
        binary_path: Some(signed_out_bin),
        ..Aside::default()
    }))
    .with_advertisement_graces(std::time::Duration::ZERO, std::time::Duration::ZERO);
    let signed_out =
        check_aside_provider_status_with_usage(&signed_out_factory, &base_config, &id).await;
    assert_eq!(
        signed_out.probe.auth.status,
        ServerProviderAuthStatus::Unauthenticated
    );
    assert_eq!(signed_out.usage, ProbeUsageUpdate::Clear);

    // 3. Ready without `usage` object -> Unchanged (preserves prior snapshot on omitted billing).
    let no_usage_bin = run_with_meta(
        "aside-acp-no-usage",
        r#"{"providerSources":[{"id":"aside","label":"Aside","available":true}],"transport":"cli_fallback","catalogVerified":true}"#,
    );
    let no_usage_factory = AcpEngineFactory::new(Arc::new(Aside {
        binary_path: Some(no_usage_bin),
        ..Aside::default()
    }))
    .with_advertisement_graces(std::time::Duration::ZERO, std::time::Duration::ZERO);
    let no_usage =
        check_aside_provider_status_with_usage(&no_usage_factory, &base_config, &id).await;
    assert_eq!(no_usage.probe.status, ServerProviderState::Ready);
    assert_eq!(no_usage.usage, ProbeUsageUpdate::Unchanged);

    // 4. Ready with empty `usage: {}` -> Clear (account explicitly reports no weekly/credit quota).
    let empty_usage_bin = run_with_meta(
        "aside-acp-empty-usage",
        r#"{"providerSources":[{"id":"aside","label":"Aside","available":true}],"transport":"cli_fallback","catalogVerified":true,"usage":{}}"#,
    );
    let empty_usage_factory = AcpEngineFactory::new(Arc::new(Aside {
        binary_path: Some(empty_usage_bin),
        ..Aside::default()
    }))
    .with_advertisement_graces(std::time::Duration::ZERO, std::time::Duration::ZERO);
    let empty_usage =
        check_aside_provider_status_with_usage(&empty_usage_factory, &base_config, &id).await;
    assert_eq!(empty_usage.probe.status, ServerProviderState::Ready);
    assert_eq!(empty_usage.usage, ProbeUsageUpdate::Clear);

    // 5. Ready with exhausted built-in Free · Weekly and no add-on credits -> Ready + Authenticated,
    //    Clear usage (never emits blocking weekly window; clears stale windows from older host runs).
    let free_exhausted_bin = run_with_meta(
        "aside-acp-free-exhausted",
        r#"{"providerSources":[{"id":"anthropic","label":"Anthropic","available":true},{"id":"aside","label":"Aside Free","available":true}],"transport":"cli_fallback","catalogVerified":true,"usage":{"planSlug":"free","planName":"Free","usedPercent":100,"remainingPercent":0,"resetsAt":"2027-01-01T00:00:00Z"}}"#,
    );
    let free_exhausted_factory = AcpEngineFactory::new(Arc::new(Aside {
        binary_path: Some(free_exhausted_bin),
        ..Aside::default()
    }))
    .with_advertisement_graces(std::time::Duration::ZERO, std::time::Duration::ZERO);
    let free_exhausted =
        check_aside_provider_status_with_usage(&free_exhausted_factory, &base_config, &id).await;
    assert_eq!(free_exhausted.probe.status, ServerProviderState::Ready);
    assert_eq!(
        free_exhausted.probe.auth.status,
        ServerProviderAuthStatus::Authenticated
    );
    assert_eq!(free_exhausted.usage, ProbeUsageUpdate::Clear);
}
