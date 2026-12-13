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

/// Captures a read-only accessibility snapshot of `(pid, window_id)` using `read_only_capability_manifest`
/// and `McpSessionFlags { compact, read_only: true }`, refusing host-owned PIDs and attaching
/// Stage Manager / `<1280pt` layout diagnostics.
pub async fn execute_snapshot(
    data_dir: &Path,
    pid: u64,
    window_id: u64,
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
    let manifest = goat2_host_cua::manifest::read_only_capability_manifest(&[]);
    let transport = launch.default_transport();
    let driver = match goat2_host_cua::driver::CuaDriver::start_with_mcp_flags(
        &launch,
        transport,
        &manifest,
        goat2_host_cua::driver::DriverCallbacks::default(),
        &[],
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
        },
    );
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    let reply = driver
        .call_envelope("get_window_state", read_args, deadline)
        .await;
    let _ = driver.shutdown().await;
    let display_layout = goat2_host_cua::desktop::display_guard::probe_display_layout(
        &goat2_host_cua::desktop::display_guard::SystemDisplayLayoutProbe,
        None,
    );
    let mut payload = goat2_host_cua::desktop::driver_replies::driver_value(&reply.envelope)
        .cloned()
        .unwrap_or_else(|| json!({}));
    if let Some(map) = payload.as_object_mut() {
        let _ = goat2_host_cua::private_mode::scrub_secure_elements_in_tree(map);
        map.insert("compact".into(), json!(compact));
        map.insert("readOnly".into(), json!(read_only_flag || flags.read_only));
        if let Some(s) = since {
            map.insert("since".into(), json!(s));
        }
        map.insert("displayLayout".into(), display_layout.to_json());
    }
    CliOutcome::Applied(payload)
}

#[cfg(test)]
mod snapshot_cli_tests {
    use super::super::args::{CliCommand, parse};

    #[test]
    fn parses_computer_use_snapshot_with_since_compact_and_read_only() {
        let parsed = parse([
            "computer-use",
            "snapshot",
            "--pid",
            "4242",
            "--window-id",
            "99",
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
                since: Some("snap-1".to_owned()),
                compact: true,
                read_only: true,
            }
        );
    }

    #[test]
    fn rejects_snapshot_missing_pid_or_empty_since() {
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
    }
}
