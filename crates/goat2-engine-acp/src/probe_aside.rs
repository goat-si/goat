//! Status and live model/source discovery for the first-class `Aside` (`aside-acp`) driver.
//!
//! 4-state readiness probe:
//! 1. `aside-acp` bridge binary missing -> `installed: false`, `Error`.
//! 2. Neither `aside` CLI installed nor `ASIDE_API_TOKEN` configured -> `installed: false`,
//!    `Warning`, sign-in `Unknown`, actionable install/token guidance.
//! 3. Live ACP probe session opened via `factory.clone().for_probe()` against `aside-acp`,
//!    models + `providerSources` + verification metadata extracted, probe session closed cleanly
//!    within a bounded teardown timeout -> `Ready` ONLY when verified (`remote_control` when a
//!    token is configured, or live CLI verification otherwise).
//! 4. Probe session fails or falls back unverified / rejects configured token -> `installed: true`,
//!    `Warning`, with exact-value token + pattern redaction. `Unauthenticated` only when Aside or the
//!    token's service said so, else `Unknown` with the reason.

use std::ffi::OsString;
use std::path::PathBuf;

use goat2_contracts::{
    CatalogFreshness, ProviderCreditsSnapshot, ProviderInstanceId, ProviderLoginState,
    ProviderProbeResult, ProviderUsageSnapshot, ServerProviderAuth, ServerProviderAuthStatus,
    ServerProviderState,
};
use goat2_engine_api::{ProbeOutcome, ProbeUsageUpdate, aside_cli};
use goat2_secret_redaction::{redact_diagnostic, redact_exact_needles, replacement};
use serde_json::Value;

use super::models::{
    ACP_SESSION_MODE_OPTION_ID, LEGACY_ACP_SESSION_MODE_OPTION_ID, descriptor_id,
    models_from_discovery, normalize_live_configuration, parse_probe_modes,
};
use super::registry::normalize_registry_commands;
use super::support::{
    auth_status, command_environments, env_get, resolve_executable, resolve_provider_probe_timeout,
    safe_process_cwd,
};
use super::{ProbeConfig, checked_at_now, effective_command, probe_spec};
use crate::engine::AcpEngineFactory;
use crate::stderr::{home_directories, sanitize_stderr_excerpt};
use crate::wire::find_model_config_option;

/// Longer than the bridge waits for Remote Control and then for the CLI (goat2-aside-acp remote.rs
/// 17 s, status.rs 19 s), and 6 s under the host's bound on one check.
const ASIDE_PROBE_TIMEOUT_MS: u64 = 38_000;
const MAX_CREDIT_BALANCE_CHARS: usize = 32;
const MAX_REASON_CHARS: usize = 240;
const ACCOUNT_SIGNED_OUT: &str = "This Aside account is signed out";

/// Whether a row, also one of another machine, says that turns on connected providers still work while
/// the account is signed out. The text tells it from a check that still runs and from older hosts, whose
/// rows for a closed Aside have the same states.
pub fn account_signed_out(probe: &ProviderProbeResult) -> bool {
    probe.installed
        && probe.status == ServerProviderState::Warning
        && probe.auth.status == ServerProviderAuthStatus::Unknown
        && (probe.message.as_deref()).is_some_and(|text| text.starts_with(ACCOUNT_SIGNED_OUT))
}

fn empty_probe(
    installed: bool,
    status: ServerProviderState,
    mut auth: ServerProviderAuth,
    message: Option<String>,
    binary_path: Option<String>,
) -> ProviderProbeResult {
    // A check that failed is no sign-out.
    auth.login_state = installed.then_some(ProviderLoginState::Error);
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

/// The first line of what the CLI said, without addresses and home folders.
fn cli_reason(text: &str) -> String {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty());
    let line = sanitize_stderr_excerpt(line.unwrap_or_default(), &home_directories());
    let words = line
        .split_whitespace()
        .map(|word| match word.contains('@') {
            true => "[redacted]",
            false => word,
        });
    let reason = words.collect::<Vec<_>>().join(" ");
    reason.chars().take(MAX_REASON_CHARS).collect()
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

/// "Aside Pro · u1 · 12.5 add-on credits": the plan, the Aside account in use, and the credits the bridge read.
fn account_label(source: &str, model_meta: Option<&Value>) -> String {
    let source = match used_account(model_meta) {
        Some(account) => format!("{source} · {account}"),
        None => source.to_owned(),
    };
    let credits = model_meta
        .and_then(|meta| meta.pointer("/usage/addOnCredits"))
        .and_then(Value::as_number)
        .filter(|credits| credits.as_f64().is_some_and(|amount| amount > 0.0));
    match credits {
        Some(credits) => format!("{source} · {credits} add-on credits"),
        None => source,
    }
}

/// The account of local turns, without the browser profile a selector can name.
fn used_account(model_meta: Option<&Value>) -> Option<&str> {
    let account = model_meta?.get("account")?.as_str()?.split(':').next()?;
    let digits = account.strip_prefix('u')?;
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())).then_some(account)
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

    let variables = |name: &str| env_get(&environment, name).map(OsString::from);
    if aside_cli::find(&variables).is_none() && !has_token {
        let message = if aside_cli::app_installed(&variables) {
            "The Aside app is installed, but its CLI is not. Install the CLI in Aside under Settings > Developers, then check again."
        } else {
            "Install the Aside desktop app and CLI from https://aside.com, or paste an Aside Remote Control API token in Settings > Providers > Aside."
        };
        return ProbeOutcome {
            probe: empty_probe(
                false,
                ServerProviderState::Warning,
                auth_status(ServerProviderAuthStatus::Unknown),
                Some(message.to_owned()),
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
                    auth_status(ServerProviderAuthStatus::Unknown),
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

    let reason = model_meta
        .and_then(|m| m.pointer("/diagnostic/message"))
        .and_then(Value::as_str)
        .map(cli_reason)
        .filter(|reason| !reason.is_empty());

    // Aside's own version. The bridge's says nothing to a person.
    let version = model_meta
        .and_then(|m| m.get("cliVersion"))
        .and_then(Value::as_str)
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

    let signed_out = token_rejected || matches!(diagnostic, Some("signed_out" | "auth_required"));
    // Turns on a connected provider still work, and GOAT cannot see every one, so this blocks nothing.
    let account_signed_out = matches!(
        diagnostic,
        Some("account_signed_out" | "other_account_signed_in")
    );
    let mut auth = if ready {
        auth_status(ServerProviderAuthStatus::Authenticated)
    } else if signed_out {
        auth_status(ServerProviderAuthStatus::Unauthenticated)
    } else {
        auth_status(ServerProviderAuthStatus::Unknown)
    };
    if auth.status == ServerProviderAuthStatus::Unknown {
        // Unset, the host would call each of these a sign-out.
        auth.login_state = Some(match account_signed_out {
            true => ProviderLoginState::LoggedOut,
            false => ProviderLoginState::Error,
        });
    }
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
    } else if ready {
        None
    } else {
        let used = used_account(model_meta).map(|account| format!(" ({account})"));
        let used = used.unwrap_or_default();
        Some(match (diagnostic, reason) {
            (Some("not_set_up"), _) => {
                "Aside is not set up on this machine yet. Open Aside, sign in and connect a provider, then check again."
                    .to_owned()
            }
            (Some("browser_closed"), _) => {
                "The Aside browser is closed. Open Aside, then check again.".to_owned()
            }
            (Some("signed_out"), _) => {
                "Aside is signed out. Sign in inside Aside, or run `aside login` for a remote host, then check again."
                    .to_owned()
            }
            (Some("account_signed_out"), _) => {
                format!("{ACCOUNT_SIGNED_OUT}{used}. Models of connected providers still work. Sign in inside Aside to use Aside's own models.")
            }
            (Some("other_account_signed_in"), _) => {
                format!("{ACCOUNT_SIGNED_OUT}{used}, but another account on this machine is signed in. Choose that one in Settings > Providers > Aside, or sign in to this one again. Models of connected providers still work.")
            }
            (Some("cli_outdated"), Some(reason)) => reason,
            (Some(_), Some(reason)) => format!("GOAT could not check the Aside account: {reason}"),
            _ => "Aside is installed, but no active model source could be verified. Enable Remote Control in Aside Settings > Developers and set ASIDE_API_TOKEN, or sign in via `aside login`."
                .to_owned(),
        })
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
    } else if signed_out || account_signed_out {
        ProbeUsageUpdate::Clear
    } else {
        ProbeUsageUpdate::Unchanged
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
