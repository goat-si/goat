//! Why computer use has no driver on this host, and the one explicit way to install it (#4145,
//! #4147).
//!
//! [DriverMissingCause] turns "no driver resolved" into a typed cause with a fixed,
//! platform-specific next step that works for the package this host actually runs (a GOAT 2
//! desktop app, a server archive, an unpackaged build). Every cause keeps the
//! `computer_use_driver_missing` code and the same nothing-sent semantics; only the explanation
//! and next step differ.
//!
//! [install_pinned_driver] is what `goat2 computer-use install-driver` runs on the host itself:
//! the pinned, SHA-256 verified `cua-driver` from [super::provision] installed into the host's
//! data dir. It is a local, explicit step by the person who runs the host (#4146): it never turns
//! computer use on, never grants an OS permission, and a remote agent cannot reach it. macOS is
//! refused: macOS grants Accessibility and Screen Recording only to a signed GOAT 2 app and its
//! helper, so a downloaded bare driver could never pass the host's permission attribution there.

use std::path::Path;

use super::provision::{
    ProvisionError, ProvisionOps, ProvisionRequest, ProvisionedDriver, TargetPlatform,
};

/// The code every driver-missing cause answers with (refusal routing, audit and the
/// `helper_unavailable` availability reason all key on it).
pub const DRIVER_MISSING_CODE: &str = "computer_use_driver_missing";

/// The command a person runs on the host to install the pinned driver.
pub const INSTALL_DRIVER_COMMAND: &str = "goat2 computer-use install-driver";

/// Why this host has no computer-use driver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriverMissingCause {
    /// No pinned driver exists for this operating system and CPU.
    UnsupportedPlatform,
    /// A macOS GOAT 2 app whose signed Computer Use helper is missing or failed verification.
    AppHelperMissing,
    /// macOS, but goat2-host runs outside the GOAT 2 app (a server install, a launchd service,
    /// a terminal build): GOAT currently attributes macOS permissions only to the signed GOAT 2
    /// app and its helper ([super::PermissionStatus::host_attributed]).
    MacOutsideApp,
    /// A packaged build whose bundled driver or its companions are missing or corrupt (Windows
    /// always bundles; a Linux package that carries a driver entry is verified the same way).
    BundledDriverIncomplete,
    /// Linux or an unpackaged Windows host: the pinned verified driver is not installed yet.
    NotInstalled,
    /// No host executable or data dir to judge by (test engines).
    Unknown,
}

impl DriverMissingCause {
    /// Classifies a host at `host_exe` on `platform` ([TargetPlatform::current] for this one).
    pub fn classify(host_exe: Option<&Path>, platform: Option<TargetPlatform>) -> Self {
        let Some(host_exe) = host_exe else {
            return Self::Unknown;
        };
        let Some(platform) = platform else {
            return Self::UnsupportedPlatform;
        };
        match platform {
            TargetPlatform::DarwinUniversal => {
                if super::driver::enclosing_bundle(host_exe).is_some() {
                    Self::AppHelperMissing
                } else {
                    Self::MacOutsideApp
                }
            }
            TargetPlatform::WindowsX86_64 | TargetPlatform::WindowsArm64 => {
                if super::driver::is_packaged_executable(host_exe) {
                    Self::BundledDriverIncomplete
                } else {
                    Self::NotInstalled
                }
            }
            // Packaged Linux omits the driver (glibc floor) and uses the verified installer, but
            // a package that does carry a driver entry is verified fail closed, never bypassed.
            TargetPlatform::LinuxX86_64 | TargetPlatform::LinuxArm64 => {
                let bundled_entry = host_exe
                    .parent()
                    .is_some_and(|dir| std::fs::symlink_metadata(dir.join("cua-driver")).is_ok());
                if bundled_entry && super::driver::is_packaged_executable(host_exe) {
                    Self::BundledDriverIncomplete
                } else {
                    Self::NotInstalled
                }
            }
        }
    }

    /// The cause for this process: [Self::Unknown] without a data dir (a test engine), else
    /// [Self::classify] of the running executable on this platform.
    pub fn for_this_host(has_data_dir: bool) -> Self {
        if !has_data_dir {
            return Self::Unknown;
        }
        Self::classify(
            std::env::current_exe().ok().as_deref(),
            TargetPlatform::current(),
        )
    }

    /// Stable snake_case name of the cause (logs and CLI output).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UnsupportedPlatform => "unsupported_platform",
            Self::AppHelperMissing => "app_helper_missing",
            Self::MacOutsideApp => "macos_outside_app",
            Self::BundledDriverIncomplete => "bundled_driver_incomplete",
            Self::NotInstalled => "not_installed",
            Self::Unknown => "unknown",
        }
    }

    /// What is wrong, in one sentence.
    pub const fn message(self) -> &'static str {
        match self {
            Self::UnsupportedPlatform => {
                "Computer use has no driver for this operating system and CPU."
            }
            Self::AppHelperMissing => {
                "This GOAT 2 app's signed Computer Use helper is missing or failed verification."
            }
            Self::MacOutsideApp => {
                "goat2-host runs outside the GOAT 2 app on this Mac, and GOAT accepts macOS computer use permissions only for the signed GOAT 2 app and its helper."
            }
            Self::BundledDriverIncomplete => {
                "This GOAT 2 package's bundled cua-driver or one of its companion files is missing or failed verification."
            }
            Self::NotInstalled => "The pinned computer use driver is not installed on this host.",
            Self::Unknown => "This build has no computer use driver.",
        }
    }

    /// The next step that works for this cause on this kind of install.
    pub const fn next_step(self) -> &'static str {
        match self {
            Self::UnsupportedPlatform => {
                "Use computer use on a macOS, Windows or Linux (x86_64 or arm64) host."
            }
            Self::AppHelperMissing => {
                "Reinstall a complete GOAT 2 app so its signed Computer Use helper is present, then make a new request."
            }
            Self::MacOutsideApp => {
                "A server-only install cannot run computer use on macOS yet. Open the GOAT 2 app on this Mac and use computer use from it."
            }
            Self::BundledDriverIncomplete => {
                "Reinstall the complete GOAT 2 package so cua-driver and its companion files sit beside goat2-host, then make a new request."
            }
            Self::NotInstalled => {
                "On this host, run `goat2 computer-use install-driver` (add --data-dir if the host uses another data directory) to install the pinned, SHA-256 verified driver, then make a new request. It does not turn computer use on."
            }
            Self::Unknown => "Install a GOAT 2 build that includes computer use.",
        }
    }
}

/// Why [install_pinned_driver] installed nothing.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DriverInstallError {
    /// This platform or install kind cannot use a downloaded driver.
    #[error("{}", .0.message())]
    Unsupported(DriverMissingCause),
    /// Verification, download or install failed (fail closed; nothing half-installed is used).
    #[error("{0}")]
    Failed(ProvisionError),
    /// Windows, but no goat2-host beside this CLI: a packaged Windows host uses only its bundled
    /// driver, so a download for an unknown host could never be used (fail closed).
    #[error("No goat2-host.exe was found beside this goat2, so the host's package is unknown.")]
    HostNotFound,
}

impl DriverInstallError {
    /// The next step for this refusal.
    pub fn next_step(&self) -> &'static str {
        match self {
            Self::Unsupported(cause) => cause.next_step(),
            Self::Failed(ProvisionError::PackagedDriverUnavailable(_)) => {
                DriverMissingCause::BundledDriverIncomplete.next_step()
            }
            Self::Failed(_) => {
                "Check that this host can reach github.com over HTTPS, then run `goat2 computer-use install-driver` again."
            }
            Self::HostNotFound => {
                "Run the goat2 that sits beside goat2-host.exe in the GOAT 2 install folder."
            }
        }
    }

    /// A one-line summary that never carries a host path or raw tool output (CLI output).
    pub fn safe_summary(&self) -> &'static str {
        match self {
            Self::Unsupported(cause) => cause.message(),
            Self::HostNotFound => {
                "No goat2-host.exe was found beside this goat2, so the host's package is unknown."
            }
            Self::Failed(err) => match err {
                ProvisionError::PackagedDriverUnavailable(_) => {
                    DriverMissingCause::BundledDriverIncomplete.message()
                }
                ProvisionError::InvalidUrl(_) | ProvisionError::DownloadFailed(_) => {
                    "Downloading the pinned computer use driver failed."
                }
                ProvisionError::DownloadTooLarge { .. } => {
                    "The pinned computer use driver download was larger than allowed."
                }
                ProvisionError::Sha256Mismatch { .. } => {
                    "The downloaded computer use driver failed its SHA-256 check and was discarded."
                }
                ProvisionError::UnsafeArchiveEntry(_) | ProvisionError::ExtractFailed(_) => {
                    "The downloaded computer use driver archive failed safe extraction and was discarded."
                }
                ProvisionError::MissingCompanion { .. }
                | ProvisionError::VersionMismatch { .. } => {
                    "The computer use driver failed verification (files or version) and was not installed."
                }
                ProvisionError::NotProvisioned(_)
                | ProvisionError::LockFailed(_)
                | ProvisionError::Io(_) => {
                    "Installing the computer use driver into the data directory failed."
                }
            },
        }
    }
}

/// Installs the pinned, SHA-256 verified `cua-driver` for the host whose data dir is
/// `data_dir` and whose executable is `host_exe` (the `goat2-host` beside the CLI; None when
/// there is none). A packaged Windows build verifies its bundled driver (and fails closed when it
/// is incomplete) instead of downloading one; Linux and unpackaged hosts reuse a verified cache or
/// download, verify and atomically install the pinned archive. macOS and unsupported platforms are
/// refused ([DriverInstallError::Unsupported]).
pub async fn install_pinned_driver(
    data_dir: &Path,
    host_exe: Option<&Path>,
    platform: Option<TargetPlatform>,
    ops: &dyn ProvisionOps,
) -> Result<ProvisionedDriver, DriverInstallError> {
    let Some(platform) = platform else {
        return Err(DriverInstallError::Unsupported(
            DriverMissingCause::UnsupportedPlatform,
        ));
    };
    if platform == TargetPlatform::DarwinUniversal {
        return Err(DriverInstallError::Unsupported(
            DriverMissingCause::MacOutsideApp,
        ));
    }
    if host_exe.is_none() && !platform.is_linux() {
        return Err(DriverInstallError::HostNotFound);
    }
    let packaged = host_exe.is_some_and(super::driver::is_packaged_executable);
    let request = ProvisionRequest {
        data_dir,
        host_exe,
        platform,
        packaged,
        auto_install: true,
    };
    super::provision::provision_driver(&request, ops)
        .await
        .map_err(DriverInstallError::Failed)
}

#[cfg(test)]
#[path = "driver_setup_tests.rs"]
mod tests;
