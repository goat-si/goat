//! Status and live model/source discovery for the first-class `Aside` (`aside-acp`) driver.
//!
//! 4-state readiness probe:
//! 1. `aside-acp` bridge binary missing -> `installed: false`, `Error`.
//! 2. Neither `aside` CLI installed nor `ASIDE_API_TOKEN` configured -> `installed: false`,
//!    `Warning`, actionable install/token guidance.
//! 3. Live ACP probe session opened via `factory.clone().for_probe()` against `aside-acp`,
//!    models + `providerSources` + verification metadata extracted, probe session closed cleanly
//!    within a bounded teardown timeout -> `Ready` ONLY when verified (`remote_control` when a
//!    token is configured, or live CLI verification otherwise).
//! 4. Probe session fails or falls back unverified / rejects configured token -> `installed: true`,
//!    `Warning`, `Unauthenticated`, with exact-value token + pattern redaction.

use std::path::PathBuf;

use goat2_contracts::{
    CatalogFreshness, ProviderCreditsSnapshot, ProviderInstanceId, ProviderProbeResult,
    ProviderUsageSnapshot, ProviderUsageWindow, ServerProviderAuth, ServerProviderAuthStatus,
    ServerProviderState, UsageWindowKind,
};
use goat2_engine_api::{ProbeOutcome, ProbeUsageUpdate};
use goat2_secret_redaction::redact_diagnostic;
use serde_json::Value;

use super::models::{
    ACP_SESSION_MODE_OPTION_ID, LEGACY_ACP_SESSION_MODE_OPTION_ID, descriptor_id,
    models_from_discovery, normalize_live_configuration, parse_probe_modes,
};
use super::registry::normalize_registry_commands;
use super::support::{
    auth_status, command_environments, resolve_executable, resolve_provider_probe_timeout,
    safe_process_cwd,
};
use super::{ProbeConfig, checked_at_now, effective_command, probe_spec};
use crate::engine::AcpEngineFactory;
use crate::wire::find_model_config_option;

/// Longer than the bridge waits for Remote Control and then for `aside usage` (goat2-aside-acp remote.rs
/// 17 s, cli.rs 19 s), and 6 s under the host's bound on one check.
const ASIDE_PROBE_TIMEOUT_MS: u64 = 38_000;
const ASIDE_WEEKLY_WINDOW_MINS: u64 = 7 * 24 * 60;
const MAX_PLAN_LABEL_CHARS: usize = 64;
const MAX_CREDIT_BALANCE_CHARS: usize = 32;

fn empty_probe(
    installed: bool,
    status: ServerProviderState,
    auth: ServerProviderAuth,
    message: Option<String>,
    binary_path: Option<String>,
) -> ProviderProbeResult {
    ProviderProbeResult {
        installed,
        version: None,
        installed_version: None,
        cli: None,
        binary_path,
        status,
        auth,
        models: Vec::new(),
        provider_sources: None,
        slash_commands: None,
        skills: None,
        checked_at: checked_at_now(),
        message,
        catalog_freshness: None,
        catalog_fetched_at: None,
    }
}

fn configured_aside_api_token(
    cmd_env: &[(String, String)],
    env_map: &std::collections::BTreeMap<String, String>,
) -> Option<String> {
    cmd_env
        .iter()
        .rev()
        .find_map(|(k, v)| {
            (k == "ASIDE_API_TOKEN" && !v.trim().is_empty()).then(|| v.trim().to_owned())
        })
        .or_else(|| {
            env_map
                .get("ASIDE_API_TOKEN")
                .map(|v| v.trim())
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
        })
}

/// Scrub exact configured token value first (handles opaque tokens) before pattern redaction.
fn redact_aside_text(raw: &str, token: Option<&str>) -> String {
    let scrubbed = match token.filter(|t| !t.is_empty()) {
        Some(secret) => raw.replace(secret, "[REDACTED]"),
        None => raw.to_owned(),
    };
    redact_diagnostic(&scrubbed)
}

/// "Aside Pro · 12.5 add-on credits": the account's label with the credits the bridge read.
fn account_label(source: &str, model_meta: Option<&Value>) -> String {
    let credits = model_meta
        .and_then(|meta| meta.pointer("/usage/addOnCredits"))
        .and_then(Value::as_number)
        .filter(|credits| credits.as_f64().is_some_and(|amount| amount > 0.0));
    match credits {
        Some(credits) => format!("{source} · {credits} add-on credits"),
        None => source.to_owned(),
    }
}

fn usage_field<'a>(usage: &'a Value, names: &[&str]) -> Option<&'a Value> {
    names
        .iter()
        .find_map(|name| usage.get(*name).filter(|v| !v.is_null()))
}

fn is_hidden_format_char(c: char) -> bool {
    matches!(
        c,
        '\u{061C}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
            | '\u{FEFF}'
    )
}

fn aside_usage_plan_label(usage: &Value) -> Option<String> {
    let raw = usage_field(usage, &["planName", "plan_name"])?.as_str()?;
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control() && !is_hidden_format_char(*c))
        .take(MAX_PLAN_LABEL_CHARS)
        .collect();
    let name = cleaned.trim();
    if name.is_empty() {
        return None;
    }
    let is_trial =
        usage_field(usage, &["isTrial", "is_trial"]).and_then(Value::as_bool) == Some(true);
    let named_trial = name.to_ascii_lowercase().contains("trial");
    Some(if is_trial && !named_trial {
        format!("{name} Trial")
    } else {
        name.to_owned()
    })
}

fn aside_usage_credits(usage: &Value) -> Option<ProviderCreditsSnapshot> {
    let value = usage_field(usage, &["addOnCredits", "add_on_credits"])?;
    let shown = match value {
        Value::Number(number) => number.to_string(),
        Value::String(text) => text.trim().to_owned(),
        _ => return None,
    };
    if shown.is_empty() || shown.len() > MAX_CREDIT_BALANCE_CHARS {
        return None;
    }
    let numeric = shown.strip_prefix('$').unwrap_or(&shown);
    if numeric.starts_with('-') || numeric.starts_with('+') {
        return None;
    }
    let amount = numeric
        .replace(',', "")
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && !v.is_sign_negative())?;
    Some(ProviderCreditsSnapshot {
        has_credits: amount > 0.0,
        unlimited: false,
        balance: Some(shown),
    })
}

/// Convert `aside-acp`'s `model._meta.usage` (`AsideUsageSummary`) into a GOAT 2 Usage Dashboard
/// [`ProviderUsageSnapshot`]. Returns `None` when `usage` is absent or reports neither a weekly
/// quota percentage nor spendable add-on credits.
pub fn aside_usage_meta_to_snapshot(
    instance_id: ProviderInstanceId,
    model_meta: Option<&Value>,
    checked_at: String,
) -> Option<ProviderUsageSnapshot> {
    let usage = model_meta?.get("usage").filter(|v| v.is_object())?;
    let percent = |names: &[&str]| {
        usage_field(usage, names)
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(0.0, 100.0))
    };
    let used_percent = percent(&["usedPercent", "used_percent"])
        .or_else(|| percent(&["remainingPercent", "remaining_percent"]).map(|left| 100.0 - left));
    let resets_at = usage_field(usage, &["resetsAt", "resets_at"])
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| goat2_usage::time::parse_rfc3339_ms(s).filter(|&ms| ms > 0))
        .map(goat2_usage::time::rfc3339_ms);

    let mut windows = Vec::new();
    if let Some(used_percent) = used_percent {
        let label = match aside_usage_plan_label(usage) {
            Some(plan) => format!("{plan} · Weekly"),
            None => "Weekly".to_owned(),
        };
        windows.push(ProviderUsageWindow {
            id: "weekly".to_owned(),
            kind: UsageWindowKind::Weekly,
            label,
            model_ids: None,
            used_percent,
            resets_at,
            window_duration_mins: Some(ASIDE_WEEKLY_WINDOW_MINS),
            exhausted: None,
            observed_at: None,
        });
    }

    let credits = aside_usage_credits(usage);
    if windows.is_empty()
        && !credits
            .as_ref()
            .is_some_and(ProviderCreditsSnapshot::spendable)
    {
        return None;
    }

    Some(ProviderUsageSnapshot {
        provider_instance_id: instance_id,
        account_id: None,
        checked_at,
        windows,
        status: None,
        status_detail: None,
        credits: credits.map(Box::new),
        reset_credits: None,
    })
}

pub async fn check_aside_provider_status(
    factory: &AcpEngineFactory,
    config: &ProbeConfig,
) -> ProviderProbeResult {
    let instance_id = ProviderInstanceId::new(config.instance_id.as_deref().unwrap_or("aside"));
    check_aside_provider_status_with_usage(factory, config, &instance_id)
        .await
        .probe
}

/// Probe Aside readiness, live models/sources, and Usage Dashboard quota snapshot in a single
/// bounded ACP probe session.
pub async fn check_aside_provider_status_with_usage(
    factory: &AcpEngineFactory,
    config: &ProbeConfig,
    instance_id: &ProviderInstanceId,
) -> ProbeOutcome {
    if !config.enabled {
        return ProbeOutcome {
            probe: empty_probe(
                false,
                ServerProviderState::Disabled,
                auth_status(ServerProviderAuthStatus::Unknown),
                Some("Disabled in settings.".to_owned()),
                None,
            ),
            usage: ProbeUsageUpdate::Clear,
        };
    }
    let cwd = config
        .cwd
        .clone()
        .or_else(safe_process_cwd)
        .unwrap_or_else(|| PathBuf::from("."));
    let command = match effective_command(factory, config, &cwd) {
        Ok(cmd) => cmd,
        Err(err) => {
            return ProbeOutcome {
                probe: empty_probe(
                    false,
                    ServerProviderState::Error,
                    auth_status(ServerProviderAuthStatus::Unknown),
                    Some(redact_diagnostic(&err.to_string())),
                    None,
                ),
                usage: ProbeUsageUpdate::Clear,
            };
        }
    };
    let environment = command_environments(&command).1;
    let configured_token = configured_aside_api_token(&command.env, &environment);
    let has_token = configured_token.is_some();

    let bridge_path = resolve_executable(&command.program, Some(&cwd), &environment);
    let Some(resolved_bridge) = bridge_path else {
        return ProbeOutcome {
            probe: empty_probe(
                false,
                ServerProviderState::Error,
                auth_status(ServerProviderAuthStatus::Unknown),
                Some(
                    "aside-acp bridge executable was not found beside goat2-host or on PATH. Reinstall GOAT or configure binaryPath in Settings > Providers > Aside."
                        .to_owned(),
                ),
                None,
            ),
            usage: ProbeUsageUpdate::Clear,
        };
    };
    let bridge_display = resolved_bridge.to_string_lossy().into_owned();

    let aside_cli = resolve_executable(std::path::Path::new("aside"), Some(&cwd), &environment);
    if aside_cli.is_none() && !has_token {
        return ProbeOutcome {
            probe: empty_probe(
                false,
                ServerProviderState::Warning,
                auth_status(ServerProviderAuthStatus::Unauthenticated),
                Some(
                    "Install the Aside desktop app and CLI from https://aside.com, or paste an Aside Remote Control API token in Settings > Providers > Aside."
                        .to_owned(),
                ),
                Some(bridge_display),
            ),
            usage: ProbeUsageUpdate::Clear,
        };
    }

    let timeout = resolve_provider_probe_timeout("aside", ASIDE_PROBE_TIMEOUT_MS, &environment);
    let spec = probe_spec(&cwd, config.launch.clone());
    let probe_factory = factory.clone().for_probe();
    let mut launched = None;
    let probe = match probe_factory
        .open_probe_reporting_program(spec, timeout, &mut launched)
        .await
    {
        Ok(probe) => probe,
        Err(failure) => {
            let detail = if failure.timed_out {
                "Timed out while querying Aside. Make sure Aside is running or check your Remote Control token."
                    .to_owned()
            } else {
                redact_aside_text(&failure.message, configured_token.as_deref())
            };
            let usage = if failure.timed_out {
                ProbeUsageUpdate::Unchanged
            } else {
                ProbeUsageUpdate::Clear
            };
            return ProbeOutcome {
                probe: empty_probe(
                    true,
                    ServerProviderState::Warning,
                    auth_status(ServerProviderAuthStatus::Unauthenticated),
                    Some(detail),
                    Some(bridge_display),
                ),
                usage,
            };
        }
    };

    let actual_binary = launched
        .as_deref()
        .filter(|path| path.is_absolute())
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or(bridge_display);

    let init = probe.session.initialize_info();
    let setup = probe.session.session_setup();
    let available_commands = probe.session.available_commands().unwrap_or_default();
    probe.close().await;

    let modes = parse_probe_modes(&setup.raw);
    let mut live = normalize_live_configuration(
        &setup.config_options,
        modes.as_ref(),
        setup.raw.get("models"),
        true,
    );
    // GOAT's permission control sets Aside's session mode (agents/aside.rs mode_write).
    live.config_options.retain(|option| {
        !matches!(
            descriptor_id(option),
            "mode" | ACP_SESSION_MODE_OPTION_ID | LEGACY_ACP_SESSION_MODE_OPTION_ID
        )
    });
    let models = models_from_discovery(Some(&live), &config.custom_models, &[]);
    let (slash_commands, skills) = normalize_registry_commands(&available_commands).to_wire();

    let model_meta =
        find_model_config_option(&setup.config_options).and_then(|opt| opt.get("_meta"));
    let reported_transport = model_meta
        .and_then(|m| m.get("transport"))
        .and_then(Value::as_str);
    let catalog_verified = model_meta
        .and_then(|m| m.get("catalogVerified"))
        .and_then(Value::as_bool);
    let remote_error = model_meta
        .and_then(|m| m.get("remoteError"))
        .and_then(Value::as_str)
        .map(|s| redact_aside_text(s, configured_token.as_deref()));

    let diagnostic = model_meta
        .and_then(|m| m.pointer("/diagnostic/kind"))
        .and_then(Value::as_str);

    let version = init
        .agent_version
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned);
    let has_available_source = live.provider_sources.iter().any(|source| source.available);
    let has_live_models = !live.models.is_empty();
    // The label names the Aside account, whichever connected provider is listed first.
    let primary_source = live
        .provider_sources
        .iter()
        .find(|source| source.available && source.id == "aside")
        .or_else(|| live.provider_sources.iter().find(|source| source.available))
        .or_else(|| live.provider_sources.first());

    // Fail closed on unverified/missing catalog verification, empty sources/models, or rejected tokens.
    let token_rejected = has_token && reported_transport != Some("remote_control");
    let unverified_fallback = catalog_verified != Some(true);
    let ready = has_available_source && has_live_models && !token_rejected && !unverified_fallback;

    // A closed browser says nothing about the sign-in.
    let browser_closed = !ready && !token_rejected && diagnostic == Some("browser_closed");
    let mut auth = if ready {
        auth_status(ServerProviderAuthStatus::Authenticated)
    } else if browser_closed {
        auth_status(ServerProviderAuthStatus::Unknown)
    } else {
        auth_status(ServerProviderAuthStatus::Unauthenticated)
    };
    if let Some(source) = primary_source {
        auth.label = Some(account_label(&source.label, model_meta));
    }
    auth.auth_type = Some(if reported_transport == Some("remote_control") {
        "remoteControl".to_owned()
    } else {
        "cli".to_owned()
    });

    let status = if ready {
        ServerProviderState::Ready
    } else {
        ServerProviderState::Warning
    };
    let message = if token_rejected {
        Some(remote_error.unwrap_or_else(|| {
            "Aside Remote Control token could not be verified. Check your token in Settings > Providers > Aside and ensure Remote Control is enabled in Aside."
                .to_owned()
        }))
    } else if browser_closed {
        Some("The Aside browser is closed. Open Aside, then check again.".to_owned())
    } else if !ready && diagnostic == Some("signed_out") {
        Some(
            "Aside is signed out. Sign in inside Aside or run `aside login`, then check again."
                .to_owned(),
        )
    } else if unverified_fallback || status == ServerProviderState::Warning {
        Some(
            "Aside is installed, but no active model source could be verified. Enable Remote Control in Aside Settings > Developers and set ASIDE_API_TOKEN, or sign in via `aside login`."
                .to_owned(),
        )
    } else {
        None
    };

    let now = checked_at_now();
    let usage = if ready {
        match aside_usage_meta_to_snapshot(instance_id.clone(), model_meta, now.clone()) {
            Some(snapshot) => ProbeUsageUpdate::Snapshot(snapshot),
            None if model_meta
                .and_then(|m| m.get("usage"))
                .is_some_and(Value::is_object) =>
            {
                ProbeUsageUpdate::Clear
            }
            None => ProbeUsageUpdate::Unchanged,
        }
    } else if browser_closed {
        ProbeUsageUpdate::Unchanged
    } else {
        ProbeUsageUpdate::Clear
    };
    let probe = ProviderProbeResult {
        installed: true,
        version,
        installed_version: None,
        cli: None,
        binary_path: Some(actual_binary),
        status,
        auth,
        models,
        provider_sources: (!live.provider_sources.is_empty()).then_some(live.provider_sources),
        slash_commands: (!slash_commands.is_empty()).then_some(slash_commands),
        skills: (!skills.is_empty()).then_some(skills),
        checked_at: now.clone(),
        message,
        catalog_freshness: Some(if ready {
            CatalogFreshness::Live
        } else {
            CatalogFreshness::CuratedFallback
        }),
        catalog_fetched_at: ready.then_some(now),
    };
    ProbeOutcome { probe, usage }
}

#[cfg(test)]
mod tests {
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

    #[test]
    fn redact_aside_text_scrubs_opaque_token_exact_value() {
        let opaque = "opaque_custom_value_99887766";
        let scrubbed = redact_aside_text(
            &format!("remote error echoing {opaque} on stderr"),
            Some(opaque),
        );
        assert!(!scrubbed.contains(opaque));
        assert!(scrubbed.contains("[REDACTED]"));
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
    fn aside_usage_meta_to_snapshot_parses_weekly_plan_resets_and_credits() {
        let id = ProviderInstanceId::new("aside");
        let checked_at = "2026-12-29T12:00:00.000Z".to_owned();

        // Full AsideUsageSummary with trial flag and add-on credits.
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
        let snap =
            aside_usage_meta_to_snapshot(id.clone(), Some(&full), checked_at.clone()).unwrap();
        assert_eq!(snap.provider_instance_id, id);
        assert_eq!(snap.checked_at, checked_at);
        assert_eq!(snap.status, None);
        assert_eq!(snap.windows.len(), 1);
        assert_eq!(snap.windows[0].id, "weekly");
        assert_eq!(snap.windows[0].kind, UsageWindowKind::Weekly);
        assert_eq!(snap.windows[0].label, "Pro Trial · Weekly");
        assert_eq!(snap.windows[0].used_percent, 37.0);
        assert_eq!(
            snap.windows[0].resets_at.as_deref(),
            Some("2026-12-31T00:00:00.000Z")
        );
        assert_eq!(snap.windows[0].window_duration_mins, Some(10_080));
        let credits = snap.credits.as_deref().unwrap();
        assert!(credits.has_credits);
        assert!(!credits.unlimited);
        assert_eq!(credits.balance.as_deref(), Some("12.5"));

        // remainingPercent-only fallback, already-trial plan name (no duplicate "Trial"),
        // and invalid/epoch resetsAt rejected.
        let remaining_only = serde_json::json!({
            "usage": {
                "planName": "Pro Trial",
                "isTrial": true,
                "remainingPercent": 25.5,
                "resetsAt": "1970-01-01T00:00:00Z"
            }
        });
        let snap2 =
            aside_usage_meta_to_snapshot(id.clone(), Some(&remaining_only), checked_at.clone())
                .unwrap();
        assert_eq!(snap2.windows[0].label, "Pro Trial · Weekly");
        assert_eq!(snap2.windows[0].used_percent, 74.5);
        assert_eq!(snap2.windows[0].resets_at, None);
        assert_eq!(snap2.credits, None);

        // Spendable add-on credits alone (without weekly percent) still emit a snapshot.
        let credits_only = serde_json::json!({
            "usage": { "addOnCredits": "8.25" }
        });
        let snap3 =
            aside_usage_meta_to_snapshot(id.clone(), Some(&credits_only), checked_at.clone())
                .unwrap();
        assert!(snap3.windows.is_empty());
        assert_eq!(
            snap3.credits.as_deref(),
            Some(&ProviderCreditsSnapshot {
                has_credits: true,
                unlimited: false,
                balance: Some("8.25".to_owned()),
            })
        );

        // Missing usage, empty usage, or non-spendable/malformed credits without weekly quota -> None.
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
        ] {
            assert_eq!(
                aside_usage_meta_to_snapshot(id.clone(), Some(&meta), checked_at.clone()),
                None,
                "{meta}"
            );
        }

        // Bidi/zero-width format characters in planName are stripped, and "-0" credits dropped.
        let sanitized = serde_json::json!({
            "usage": {
                "planName": "\u{202E}Pro\u{200B}",
                "usedPercent": 10,
                "addOnCredits": "-0"
            }
        });
        let snap4 = aside_usage_meta_to_snapshot(id.clone(), Some(&sanitized), checked_at).unwrap();
        assert_eq!(snap4.windows[0].label, "Pro · Weekly");
        assert_eq!(snap4.credits, None);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn check_aside_provider_status_with_usage_tracks_ready_closed_and_unauthenticated_states()
    {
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
        let closed =
            check_aside_provider_status_with_usage(&closed_factory, &base_config, &id).await;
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
    }
}
