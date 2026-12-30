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
    ProviderUsageSnapshot, ServerProviderAuth, ServerProviderAuthStatus, ServerProviderState,
};
use goat2_engine_api::{ProbeOutcome, ProbeUsageUpdate};
use goat2_secret_redaction::{redact_diagnostic, redact_exact_needles, replacement};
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
/// [`ProviderUsageSnapshot`]. Aside usually runs external provider connections rather than its
/// built-in subscription, so built-in weekly subscription windows are omitted (owner, 2026-12-29);
/// returns `None` unless spendable add-on credits are reported.
pub fn aside_usage_meta_to_snapshot(
    instance_id: ProviderInstanceId,
    model_meta: Option<&Value>,
    checked_at: String,
) -> Option<ProviderUsageSnapshot> {
    let usage = model_meta?.get("usage").filter(|v| v.is_object())?;
    let credits = aside_usage_credits(usage).filter(ProviderCreditsSnapshot::spendable)?;

    Some(ProviderUsageSnapshot {
        provider_instance_id: instance_id,
        account_id: None,
        checked_at,
        windows: Vec::new(),
        status: None,
        status_detail: None,
        credits: Some(Box::new(credits)),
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
                redact_diagnostic(&redact_exact_needles(
                    &failure.message,
                    configured_token.as_slice(),
                    replacement(),
                ))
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
        .map(|s| {
            redact_diagnostic(&redact_exact_needles(
                s,
                configured_token.as_slice(),
                replacement(),
            ))
        });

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
#[path = "probe_aside_tests.rs"]
mod tests;
