//! Status and live model/source discovery for the first-class `Aside` (`aside-acp`) driver.
//!
//! 4-state readiness probe:
//! 1. `aside-acp` bridge binary missing -> `installed: false`, `Error`.
//! 2. Neither `aside` CLI installed nor `ASIDE_API_TOKEN` configured -> `installed: false`,
//!    `Warning`, actionable install/token guidance.
//! 3. Live ACP probe session opened against `aside-acp`, models + `providerSources` extracted,
//!    probe session closed & deleted cleanly -> `Ready` (or `Warning` if no available source).
//! 4. Probe session fails (Aside offline / unauthenticated / bridge error) -> `installed: true`,
//!    redacted error message.

use std::path::PathBuf;

use goat2_contracts::{
    CatalogFreshness, ProviderProbeResult, ServerProviderAuth, ServerProviderAuthStatus,
    ServerProviderState,
};
use goat2_secret_redaction::redact_diagnostic;

use super::models::{models_from_discovery, normalize_live_configuration, parse_probe_modes};
use super::registry::normalize_registry_commands;
use super::support::{
    auth_status, command_environments, resolve_executable, resolve_provider_probe_timeout,
    safe_process_cwd,
};
use super::{ProbeConfig, checked_at_now, effective_command, probe_spec};
use crate::engine::AcpEngineFactory;

const ASIDE_PROBE_TIMEOUT_MS: u64 = 15_000;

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

fn has_aside_api_token(
    cmd_env: &[(String, String)],
    env_map: &std::collections::BTreeMap<String, String>,
) -> bool {
    cmd_env
        .iter()
        .any(|(k, v)| k == "ASIDE_API_TOKEN" && !v.trim().is_empty())
        || env_map
            .get("ASIDE_API_TOKEN")
            .is_some_and(|v| !v.trim().is_empty())
}

pub async fn check_aside_provider_status(
    factory: &AcpEngineFactory,
    config: &ProbeConfig,
) -> ProviderProbeResult {
    let cwd = config
        .cwd
        .clone()
        .or_else(safe_process_cwd)
        .unwrap_or_else(|| PathBuf::from("."));
    let command = match effective_command(factory, config, &cwd) {
        Ok(cmd) => cmd,
        Err(err) => {
            return empty_probe(
                false,
                ServerProviderState::Error,
                auth_status(ServerProviderAuthStatus::Unknown),
                Some(redact_diagnostic(&err.to_string())),
                None,
            );
        }
    };
    let environment = command_environments(&command).1;
    let bridge_path = resolve_executable(&command.program, Some(&cwd), &environment);
    let Some(resolved_bridge) = bridge_path else {
        return empty_probe(
            false,
            ServerProviderState::Error,
            auth_status(ServerProviderAuthStatus::Unknown),
            Some(
                "aside-acp bridge executable was not found beside goat2-host or on PATH. Reinstall GOAT or configure binaryPath in Settings > Providers > Aside."
                    .to_owned(),
            ),
            None,
        );
    };
    let bridge_display = resolved_bridge.to_string_lossy().into_owned();

    let aside_cli = resolve_executable(std::path::Path::new("aside"), Some(&cwd), &environment);
    let has_token = has_aside_api_token(&command.env, &environment);
    if aside_cli.is_none() && !has_token {
        return empty_probe(
            false,
            ServerProviderState::Warning,
            auth_status(ServerProviderAuthStatus::Unauthenticated),
            Some(
                "Install the Aside desktop app and CLI from https://aside.com, or paste an Aside Remote Control API token in Settings > Providers > Aside."
                    .to_owned(),
            ),
            Some(bridge_display),
        );
    }

    let timeout = resolve_provider_probe_timeout("aside", ASIDE_PROBE_TIMEOUT_MS, &environment);
    let spec = probe_spec(&cwd, config.launch.clone());
    let probe = match tokio::time::timeout(timeout, factory.open_probe(spec)).await {
        Ok(Ok(probe)) => probe,
        Ok(Err(failure)) => {
            let detail = if failure.timed_out {
                "Timed out while querying Aside. Make sure Aside is running or check your Remote Control token."
                    .to_owned()
            } else {
                redact_diagnostic(&failure.message)
            };
            return empty_probe(
                true,
                ServerProviderState::Warning,
                auth_status(ServerProviderAuthStatus::Unauthenticated),
                Some(detail),
                Some(bridge_display),
            );
        }
        Err(_) => {
            return empty_probe(
                true,
                ServerProviderState::Warning,
                auth_status(ServerProviderAuthStatus::Unauthenticated),
                Some(
                    "Timed out while querying Aside. Make sure Aside is running or check your Remote Control token."
                        .to_owned(),
                ),
                Some(bridge_display),
            );
        }
    };

    let init = probe.session.initialize_info();
    let setup = probe.session.session_setup();
    let available_commands = probe.session.available_commands().unwrap_or_default();
    probe.close().await;

    let modes = parse_probe_modes(&setup.raw);
    let live = normalize_live_configuration(
        &setup.config_options,
        modes.as_ref(),
        setup.raw.get("models"),
        true,
    );
    let models = models_from_discovery(Some(&live), &config.custom_models, &[]);
    let (slash_commands, skills) = normalize_registry_commands(&available_commands).to_wire();

    let version = init
        .agent_version
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned);
    let has_available_source = live.provider_sources.is_empty()
        || live.provider_sources.iter().any(|source| source.available);
    let primary_source = live
        .provider_sources
        .iter()
        .find(|source| source.available)
        .or_else(|| live.provider_sources.first());
    let mut auth = if has_available_source && !models.is_empty() {
        auth_status(ServerProviderAuthStatus::Authenticated)
    } else {
        auth_status(ServerProviderAuthStatus::Unauthenticated)
    };
    if let Some(source) = primary_source {
        auth.label = Some(source.label.clone());
    }
    auth.auth_type = Some(if has_token {
        "remoteControl".to_owned()
    } else {
        "cli".to_owned()
    });

    let status = if has_available_source && !models.is_empty() {
        ServerProviderState::Ready
    } else {
        ServerProviderState::Warning
    };
    let message = if status == ServerProviderState::Warning {
        Some(
            "Aside is installed, but no active model source is ready. Enable Remote Control in Aside Settings > Developers and set ASIDE_API_TOKEN, or sign in via `aside login`."
                .to_owned(),
        )
    } else {
        None
    };

    let now = checked_at_now();
    ProviderProbeResult {
        installed: true,
        version,
        installed_version: None,
        cli: None,
        binary_path: Some(bridge_display),
        status,
        auth,
        models,
        provider_sources: (!live.provider_sources.is_empty()).then_some(live.provider_sources),
        slash_commands: (!slash_commands.is_empty()).then_some(slash_commands),
        skills: (!skills.is_empty()).then_some(skills),
        checked_at: now.clone(),
        message,
        catalog_freshness: Some(CatalogFreshness::Live),
        catalog_fetched_at: Some(now),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::aside::Aside;
    use goat2_engine_api::LaunchSpec;
    use std::collections::BTreeMap;
    use std::sync::Arc;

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
            assert!(res.message.unwrap_or_default().contains("https://aside.com"));
        }
    }
}
