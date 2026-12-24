//! Whether the app the host runs in may use the screen: the driver's `check_permissions` answer
//! turned into GOAT's not-ready + next step (the same shape `screen_run` uses, P3-S).
//!
//! In embedded mode the driver reads the HOST app's TCC grants (it is a child in the host's
//! responsibility chain) and never raises a prompt, so a missing grant is something a person
//! turns on in System Settings for that app.
//!
//! "The host app" is proved, never assumed: the host asks macOS for its own responsible process
//! ([HostTcc::current]) and accepts the driver's answer only when the driver reports that same
//! responsible process. A driver that is its own responsible process, or whose responsible
//! process is a terminal or any other app, is refused.

use serde_json::Value;

#[cfg(target_os = "linux")]
pub(crate) mod linux_display;
#[cfg(target_os = "linux")]
pub(crate) use linux_display::LinuxDisplay;
mod linux_gnome;
mod linux_preflight;
mod macos_diagnostics;
mod signature;
mod status;
mod windows_preflight;

pub use self::linux_gnome::{gnome_winrects_extension_installed, parse_gnome_shell_major};
pub use self::linux_preflight::*;
pub use self::macos_diagnostics::*;
pub use self::signature::*;
pub use self::status::*;
pub use self::windows_preflight::*;

#[cfg(target_os = "linux")]
pub(crate) use self::linux_gnome::probe_gnome_shell_major_for_env;
#[cfg(any(target_os = "linux", test))]
pub(crate) use self::linux_gnome::{GNOME_WITHOUT_WINRECTS, gnome_winrects_present};
pub(crate) use self::linux_preflight::linux_preflight_task_failed;
#[cfg(all(unix, test))]
pub(crate) use self::linux_preflight::probe_linux_preflight_from_env;
#[cfg(target_os = "linux")]
pub(crate) use self::linux_preflight::{
    is_linux_blocking_code, linux_gate_join_error, merge_linux_gate_preflight,
    probe_linux_session_gate,
};

#[cfg(test)]
use self::signature::parse_plist_xml_string;
#[cfg(all(target_os = "macos", test))]
use self::signature::{plist_value, wait_bounded};
#[cfg(all(target_os = "macos", test))]
use self::status::executable_of;

/// Cross-OS preflight diagnostics surfaced alongside permission status on Windows and Linux.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlatformPreflightDiagnostics {
    /// Issues that prevent computer use from operating reliably in the current session.
    pub blocking_issues: Vec<String>,
    /// Non-blocking environment or companion guidance.
    pub advisory_notes: Vec<String>,
    /// Primary actionable next step when a blocking issue is present.
    pub next_step: Option<String>,
    /// True when a Windows secure desktop / lock screen / UAC prompt (`inputDesktop != "Default"`)
    /// is currently active (`WL-105` / `WL-108`).
    pub secure_desktop: bool,
    /// Typed refusal code of the first blocking issue when it has one (Linux: `no_display`,
    /// `display_unavailable`, `dbus_session_unavailable`, `xdg_runtime_dir_invalid`,
    /// `wayland_session_unsupported`, `wayland_backend_disabled`), so readiness answers with it
    /// and its own next step instead of a generic `computer_use_unavailable`.
    pub blocking_code: Option<&'static str>,
    /// Linux: the desktop session checks Settings shows (display server, session, AT-SPI,
    /// capture, input), read from the session itself whether or not a driver is installed yet.
    pub linux_session: Option<goat2_contracts::ComputerUseLinuxSession>,
}

impl PlatformPreflightDiagnostics {
    pub fn is_empty(&self) -> bool {
        self.blocking_issues.is_empty() && self.advisory_notes.is_empty()
    }

    pub fn has_blocking(&self) -> bool {
        !self.blocking_issues.is_empty()
    }

    /// Single combined diagnostic line suitable for `ComputerUsePermissions.diagnostic_reason`.
    pub fn diagnostic_note(&self) -> Option<String> {
        let mut all = Vec::with_capacity(self.blocking_issues.len() + self.advisory_notes.len());
        all.extend(self.blocking_issues.iter().cloned());
        all.extend(self.advisory_notes.iter().cloned());
        (!all.is_empty()).then(|| all.join("; "))
    }
}

/// Probes platform-specific preflight diagnostics on Windows and Linux (empty on macOS).
pub fn probe_platform_preflight(
    driver_exe: Option<&std::path::Path>,
    driver_source: Option<&Value>,
) -> PlatformPreflightDiagnostics {
    #[cfg(target_os = "windows")]
    {
        probe_windows_preflight(driver_exe, driver_source)
    }
    #[cfg(target_os = "linux")]
    {
        probe_linux_preflight(driver_exe, driver_source)
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        let _ = (driver_exe, driver_source);
        PlatformPreflightDiagnostics::default()
    }
}

/// Probes platform-specific preflight diagnostics wiring top-level [PermissionStatus] fields
/// (`windows`, `linux`, `source`) directly (`WL-102` / `WL-105` / `WL-203` / `WL-206` / `WL-209`).
pub fn probe_platform_preflight_with_status(
    driver_exe: Option<&std::path::Path>,
    status: Option<&PermissionStatus>,
) -> PlatformPreflightDiagnostics {
    let source = status.and_then(|s| s.source.as_ref());
    #[cfg(target_os = "windows")]
    {
        probe_windows_preflight_with_status(
            driver_exe,
            source,
            status.and_then(|s| s.windows.as_deref()),
        )
    }
    #[cfg(target_os = "linux")]
    {
        probe_linux_preflight_with_status(
            driver_exe,
            source,
            status.and_then(|s| s.linux.as_deref()),
        )
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        let _ = (driver_exe, source);
        PlatformPreflightDiagnostics::default()
    }
}

#[cfg(test)]
mod tests;
