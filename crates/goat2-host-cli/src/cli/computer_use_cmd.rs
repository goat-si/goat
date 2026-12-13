//! Local `goat2 computer-use install-driver` (#4145): installs the pinned, SHA-256 verified
//! computer use driver for the host on this machine.
//!
//! It runs on the host's own machine, by the person who runs the host, without the host's
//! WebSocket API, so a remote caller cannot trigger it (#4146). It never turns computer use on
//! and never grants an OS permission: `goat2 computer-use on` and the OS prompts stay separate
//! steps. macOS and unsupported platforms are refused with the reason and the step that works.

use std::path::{Path, PathBuf};

use goat2_host_cua::driver_setup::{DriverInstallError, install_pinned_driver};
use goat2_host_cua::pin;
use goat2_host_cua::provision::{ProvisionSource, SystemProvisionOps, TargetPlatform};
use serde_json::json;

use super::CliOutcome;

/// The `goat2-host` beside this CLI (server archives ship both in one folder), if there is one.
fn sibling_host_exe() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "goat2-host.exe"
    } else {
        "goat2-host"
    };
    let exe = std::env::current_exe().ok()?.parent()?.join(name);
    exe.is_file().then_some(exe)
}

fn source_name(source: ProvisionSource) -> &'static str {
    match source {
        ProvisionSource::Bundled => "bundled",
        ProvisionSource::BundledMaterialized => "bundledMaterialized",
        ProvisionSource::VerifiedCache => "verifiedCache",
        ProvisionSource::AutoInstalled => "installed",
    }
}

/// Installs (or verifies) the pinned driver for the host whose data dir is `data_dir`.
pub async fn execute_install_driver(data_dir: &Path) -> CliOutcome {
    let host_exe = sibling_host_exe();
    install_driver_outcome(
        install_pinned_driver(
            data_dir,
            host_exe.as_deref(),
            TargetPlatform::current(),
            &SystemProvisionOps,
        )
        .await,
    )
}

/// The CLI outcome for one install result (paths stay out of the output).
pub(crate) fn install_driver_outcome(
    result: Result<goat2_host_cua::provision::ProvisionedDriver, DriverInstallError>,
) -> CliOutcome {
    match result {
        Ok(driver) => CliOutcome::Applied(json!({
            "driverInstalled": true,
            "driverVersion": pin::DRIVER_VERSION,
            "platform": driver.platform.key(),
            "source": source_name(driver.source),
            "nextStep": "Computer use stays as it was set. Turn it on with `goat2 computer-use on` if you want agents to use desktop apps on this host.",
        })),
        Err(err) => {
            let code = match &err {
                DriverInstallError::Unsupported(_) | DriverInstallError::HostNotFound => {
                    "computer_use_unsupported"
                }
                DriverInstallError::Failed(_) => "computer_use_driver_install_failed",
            };
            // The typed summary only: raw provisioning errors can name host paths.
            CliOutcome::error(code, format!("{} {}", err.safe_summary(), err.next_step()))
        }
    }
}

/// Resolves the target application identity (`AdmittedApp` and optional bundle/app key) from
/// `--app` or live process inspection, failing closed for excluded apps or unresolved targets.
fn resolve_snapshot_target_app(
    pid: u64,
    app_hint: Option<&str>,
) -> Result<(goat2_host_cua::manifest::AdmittedApp, Option<String>), CliOutcome> {
    let raw_id = if let Some(hint) = app_hint.map(str::trim).filter(|s| !s.is_empty()) {
        hint.to_owned()
    } else if let Some(identity) = u32::try_from(pid)
        .ok()
        .and_then(goat2_host_cua::pid_ownership::inspect_live_pid)
        && let Some(exe) = identity.executable_path.filter(|p| !p.trim().is_empty())
    {
        exe
    } else {
        return Err(CliOutcome::error(
            "app_not_resolved",
            "Could not resolve target application for --pid; pass --app <bundle_id_or_path>.",
        ));
    };
    if goat2_host_cua::manifest::is_excluded_application(&raw_id) {
        return Err(CliOutcome::error(
            "app_excluded",
            "This application is excluded from desktop snapshots by safety policy.",
        ));
    }
    let admitted = goat2_host_cua::manifest::admitted_app_from_id(raw_id.clone());
    let bundle_hint = (!goat2_host_cua::manifest::is_executable_path(&raw_id)).then_some(raw_id);
    Ok((admitted, bundle_hint))
}

/// Captures a read-only accessibility snapshot of `(pid, window_id)` using
/// `read_only_capability_manifest`, `DisplayMaskPolicy` privacy gates,
/// `McpSessionFlags { compact, read_only: true }`, and persisted scrubbed `SnapshotDeltaStore`
/// baselines for `--since`.
pub async fn execute_snapshot(
    data_dir: &Path,
    pid: u64,
    window_id: u64,
    app_hint: Option<&str>,
    since: Option<&str>,
    compact: bool,
    read_only_flag: bool,
) -> CliOutcome {
    if u32::try_from(pid).is_ok_and(goat2_host_cua::pid_ownership::is_host_owned_pid) {
        return CliOutcome::error(
            "app_excluded",
            "GOAT's own process tree is excluded from desktop snapshots.",
        );
    }
    let (admitted_app, bundle_hint) = match resolve_snapshot_target_app(pid, app_hint) {
        Ok(target) => target,
        Err(outcome) => return outcome,
    };
    let mask_policy = goat2_host_cua::private_mode::DisplayMaskPolicy::default_security(
        goat2_host_cua::private_mode::is_private_mode_enabled_from_env(),
    )
    .with_allowed_pids(u32::try_from(pid).ok());
    let os_secure = goat2_host_cua::engine::secure_input_active();
    if let goat2_host_cua::private_mode::CapturePrivacyVerdict::Refused { code, reason } =
        goat2_host_cua::private_mode::evaluate_capture_privacy(
            &mask_policy,
            pid,
            bundle_hint.as_deref(),
            None,
            os_secure,
        )
    {
        return CliOutcome::error(code, reason);
    }
    let (launch, diagnostic) = goat2_host_cua::driver::DriverLaunch::resolve_for_host(
        data_dir,
        data_dir.join("cua"),
        false,
    )
    .await;
    let Some(launch) = launch else {
        let detail =
            diagnostic.unwrap_or_else(|| "computer use driver is not installed".to_owned());
        return CliOutcome::error("computer_use_driver_missing", detail);
    };
    // Snapshots always enforce read-only mode at both manifest and transport layers.
    let flags = goat2_host_cua::driver::McpSessionFlags {
        compact,
        read_only: true,
    };
    let manifest = goat2_host_cua::manifest::read_only_capability_manifest(&[admitted_app]);
    let mask_env = mask_policy.to_driver_env();
    let transport = launch.default_transport();
    let driver = match goat2_host_cua::driver::CuaDriver::start_with_mcp_flags(
        &launch,
        transport,
        &manifest,
        goat2_host_cua::driver::DriverCallbacks::default(),
        &mask_env,
        flags,
    )
    .await
    {
        Ok(d) => d,
        Err(err) => {
            return CliOutcome::error(
                "computer_use_unavailable",
                format!("Failed to start read-only snapshot driver: {err}"),
            );
        }
    };
    let mut read_args = goat2_host_cua::desktop::bound::build_desktop_read_args(
        pid,
        window_id,
        false,
        false,
        false,
        goat2_host_cua::desktop::observe_read::READ_BOUNDS[0],
        None,
        since,
    );
    goat2_host_cua::desktop::bound::apply_desktop_read_extras(
        &mut read_args,
        &goat2_host_cua::desktop::bound::DesktopReadExtras {
            diff_from_snapshot_id: since.map(str::to_owned),
            compact_tree: compact,
            settle_before_read_ms: None,
            query_role: None,
            include_ocr: None,
        },
    );
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    let reply = driver
        .call_envelope("get_window_state", read_args, deadline)
        .await;
    let _ = driver.shutdown().await;

    if let Some(err) = goat2_host_cua::desktop::driver_replies::driver_error(
        &reply.envelope,
        Some("get_window_state"),
        None,
    ) {
        return CliOutcome::error(err.code, err.next_step);
    }
    if let Some(refusal) =
        goat2_host_cua::desktop::driver_replies::driver_refusal_code(&reply.envelope)
    {
        return CliOutcome::error(
            refusal,
            format!("Snapshot refused by computer use driver ({refusal})."),
        );
    }
    let Some(mut payload) =
        goat2_host_cua::desktop::driver_replies::driver_value(&reply.envelope).cloned()
    else {
        return CliOutcome::error(
            "downstream_failure",
            "Computer use driver returned no snapshot state.",
        );
    };
    let Some(map) = payload.as_object_mut() else {
        return CliOutcome::error(
            "downstream_failure",
            "Computer use driver returned a non-object snapshot state.",
        );
    };
    let window_title = map
        .get("window_title")
        .or_else(|| map.get("title"))
        .and_then(serde_json::Value::as_str);
    if let goat2_host_cua::private_mode::CapturePrivacyVerdict::Refused { code, reason } =
        goat2_host_cua::private_mode::evaluate_capture_privacy(
            &mask_policy,
            pid,
            bundle_hint.as_deref(),
            window_title,
            goat2_host_cua::engine::secure_input_active(),
        )
    {
        return CliOutcome::error(code, reason);
    }
    let _ = goat2_host_cua::private_mode::scrub_secure_elements_in_tree(map);
    let parsed =
        goat2_host_cua::desktop::tree_state::parse_desktop_tree_state(map, false, None, false);
    let entries: Vec<serde_json::Map<String, serde_json::Value>> = map
        .get("elements")
        .and_then(serde_json::Value::as_array)
        .map(|arr| arr.iter().filter_map(|v| v.as_object().cloned()).collect())
        .unwrap_or_default();
    let guard_map =
        goat2_host_cua::desktop::guards::inspect_tree_elements(&entries, &parsed.rows, None, None);
    let digests = goat2_host_cua::desktop::snapshot_delta::SnapshotRowDigest::build_list(
        &parsed.rows,
        |tok| guard_map.get(tok).map(|g| g.subrole.as_str()),
        |row, sub| {
            goat2_host_cua::private_mode::is_secure_role_or_subrole(&row.role, sub.unwrap_or(""))
        },
    );
    let is_partial = map.get("degraded") == Some(&serde_json::Value::Bool(true))
        || map.get("truncated") == Some(&serde_json::Value::Bool(true))
        || map.get("elements_complete") == Some(&serde_json::Value::Bool(false));
    let snapshot_id = map
        .get("snapshot_id")
        .or_else(|| map.get("snapshotId"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_owned();
    let cache_path = data_dir.join("cua").join("cli-snapshot-baselines.json");
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let mut store =
        goat2_host_cua::desktop::snapshot_delta::SnapshotDeltaStore::load_from_file(&cache_path);
    if let Some(since_id) = since {
        let since_key = goat2_host_cua::desktop::snapshot_delta::SnapshotScopeKey {
            thread_id: "cli".to_owned(),
            pid,
            window_id,
            snapshot_id: since_id.to_owned(),
        };
        let delta_val =
            match store.diff_since(&since_key, &snapshot_id, &digests, is_partial, now_ms) {
                Ok(delta) => delta.to_json(),
                Err(not_found) => not_found.to_json(),
            };
        map.insert("snapshotDelta".into(), delta_val);
        map.insert("since".into(), json!(since_id));
    }
    if !is_partial && !snapshot_id.is_empty() {
        let key = goat2_host_cua::desktop::snapshot_delta::SnapshotScopeKey {
            thread_id: "cli".to_owned(),
            pid,
            window_id,
            snapshot_id,
        };
        if store.record_full_baseline(key, digests, now_ms) {
            let _ = store.save_to_file(&cache_path);
        }
    }
    let display_layout = goat2_host_cua::desktop::display_guard::probe_display_layout(
        &goat2_host_cua::desktop::display_guard::SystemDisplayLayoutProbe,
        None,
    );
    map.insert("compact".into(), json!(compact));
    map.insert("readOnly".into(), json!(read_only_flag || flags.read_only));
    map.insert("displayLayout".into(), display_layout.to_json());
    CliOutcome::Applied(payload)
}

#[cfg(test)]
mod snapshot_cli_tests {
    use super::super::args::{CliCommand, parse};
    use super::resolve_snapshot_target_app;

    #[test]
    fn parses_computer_use_snapshot_with_since_compact_and_read_only() {
        let parsed = parse([
            "computer-use",
            "snapshot",
            "--pid",
            "4242",
            "--window-id",
            "99",
            "--app",
            "com.apple.TextEdit",
            "--since",
            "snap-1",
            "--compact",
            "--read-only",
        ])
        .expect("valid snapshot command");
        assert_eq!(
            parsed.command,
            CliCommand::ComputerUseSnapshot {
                pid: 4242,
                window_id: 99,
                app: Some("com.apple.TextEdit".to_owned()),
                since: Some("snap-1".to_owned()),
                compact: true,
                read_only: true,
            }
        );
    }

    #[test]
    fn rejects_snapshot_missing_pid_excluded_app_or_empty_since() {
        assert!(parse(["computer-use", "snapshot", "--window-id", "99"]).is_err());
        assert!(
            parse([
                "computer-use",
                "snapshot",
                "--pid",
                "42",
                "--window-id",
                "99",
                "--since",
                "   ",
            ])
            .is_err()
        );
        assert!(
            parse([
                "computer-use",
                "snapshot",
                "--pid",
                "1",
                "--window-id",
                "99",
            ])
            .is_err()
        );
        // Excluded apps (password managers / GOAT itself) fail closed.
        assert!(resolve_snapshot_target_app(42, Some("com.1password.1password")).is_err());
        assert!(resolve_snapshot_target_app(42, Some("com.apple.TextEdit")).is_ok());
    }
}
