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
