//! Host TCC responsibility attribution, cross-platform `PermissionStatus` parsing,
//! not-ready error construction, and per-session Screen Recording guide gating.

use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::{ErrorCode, SurfaceError};

use super::macos_diagnostics::{AutomationDiagnostics, PermissionDiagnostics};
#[cfg(target_os = "macos")]
use super::signature::signature_of_main_executable;
use super::signature::{
    BundleTrustMode, CodeSignatureInfo, GOAT_APP_BUNDLE_IDS, GOAT_DEVELOPER_ID_TEAM,
    evaluate_goat_identity, is_dev_goat_bundle_id,
};

/// On-disk executable identity `(path, dev, ino)` used to detect both unlinking (`ENOENT`)
/// and atomic in-place bundle replacement (`renameatx_np`, same path with a new inode).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExeIdentity {
    pub path: std::path::PathBuf,
    pub dev_ino: Option<(u64, u64)>,
}

/// Reads `(dev, ino)` via `symlink_metadata` on Unix (or existence marker on non-Unix).
pub fn read_path_dev_ino(path: &std::path::Path) -> Option<(u64, u64)> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some((meta.dev(), meta.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        Some((0, 0))
    }
}

/// Pure check that an on-disk [ExeIdentity] still matches its recorded `(dev, ino)`.
pub fn exe_identity_matches(expected: &ExeIdentity, current_dev_ino: Option<(u64, u64)>) -> bool {
    match (expected.dev_ino, current_dev_ino) {
        (Some(exp), Some(cur)) => exp == cur,
        (None, Some(_)) => true,
        (_, None) => false,
    }
}

/// Result of resolving the on-disk executable path for a running PID (`proc_pidpath`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExecutableLookup {
    /// Executable path exists on disk.
    Path(std::path::PathBuf),
    /// Executable or enclosing bundle was unlinked/moved on disk (`ENOENT`).
    Unlinked { errno: i32 },
    /// Process no longer exists (`ESRCH`).
    MissingProcess { errno: i32 },
    /// Lookup failed with another OS error.
    Failed { errno: i32 },
}

/// Whose TCC grants count for this host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostTcc {
    /// macOS: the process macOS holds responsible for the host (TCC charges it), and the bundle
    /// id + Developer ID Team ID the host itself read from that process's app bundle, accepted
    /// only when the bundle's code signature verifies, its signing identifier is that bundle id,
    /// and GOAT's Team-ID pin policy passes ([super::signed_bundle_info]; None for a bare binary, an
    /// unreadable bundle or a broken / mismatched / untrusted signature). Grants count only when
    /// this bundle is a GOAT app ([GOAT_APP_BUNDLE_IDS]) satisfying the Team-ID pin and the driver
    /// reports this same responsible pid.
    Responsible {
        pid: u32,
        bundle_id: Option<String>,
        team_id: Option<String>,
    },
    /// macOS: the responsible process's app bundle or main executable was unlinked/moved on disk
    /// while running (typically after an in-place update while an old instance stayed open).
    /// Fails closed until the user quits and reopens the app cleanly.
    UnlinkedBundle { pid: u32, last_errno: i32 },
    /// macOS, but the host could not read its own responsible process: nothing is accepted.
    Unknown,
    /// Not macOS: there is no TCC responsibility chain to prove; only the grants are read.
    NotApplicable,
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    // libsystem (the same call goat-cu's responsibility.rs makes for the driver).
    fn responsibility_get_pid_responsible_for_pid(pid: libc::pid_t) -> libc::pid_t;
}

impl HostTcc {
    /// Pure classification from a responsible PID and its [ExecutableLookup] (deterministic across all OSes).
    pub fn from_responsible_lookup(
        pid: u32,
        lookup: ExecutableLookup,
        read_sig: impl FnOnce(&std::path::Path) -> Option<CodeSignatureInfo>,
    ) -> (Self, Option<std::path::PathBuf>) {
        match lookup {
            ExecutableLookup::Path(exe) => {
                let sig = read_sig(&exe);
                (
                    HostTcc::Responsible {
                        pid,
                        bundle_id: sig.as_ref().map(|s| s.bundle_id.clone()),
                        team_id: sig.and_then(|s| s.team_id),
                    },
                    Some(exe),
                )
            }
            ExecutableLookup::Unlinked { errno } => (
                HostTcc::UnlinkedBundle {
                    pid,
                    last_errno: errno,
                },
                None,
            ),
            ExecutableLookup::MissingProcess { .. } | ExecutableLookup::Failed { .. } => (
                HostTcc::Responsible {
                    pid,
                    bundle_id: None,
                    team_id: None,
                },
                None,
            ),
        }
    }
}

#[cfg(target_os = "macos")]
static BOOT_RESPONSIBLE_EXE: std::sync::OnceLock<(u32, ExeIdentity)> = std::sync::OnceLock::new();

#[cfg(any(target_os = "macos", test))]
pub(crate) fn boot_baseline_drifted(
    boot: &(u32, ExeIdentity),
    pid: u32,
    current_path: &std::path::Path,
    current_dev_ino: Option<(u64, u64)>,
) -> bool {
    boot.0 == pid
        && (boot.1.path != current_path || !exe_identity_matches(&boot.1, current_dev_ino))
}

impl HostTcc {
    /// Captures the responsible executable's `(pid, path, dev, ino)` eagerly at host startup
    /// (before any in-place app bundle swap can happen), so even the very first CUA probe after
    /// an atomic same-path bundle replacement detects the inode drift as `UnlinkedBundle`.
    pub fn capture_boot_identity() {
        #[cfg(target_os = "macos")]
        {
            if BOOT_RESPONSIBLE_EXE.get().is_some() {
                return;
            }
            // SAFETY: reads kernel responsibility mapping for our own pid only.
            let responsible = unsafe { responsibility_get_pid_responsible_for_pid(libc::getpid()) };
            if let Ok(pid) = u32::try_from(responsible)
                && pid > 1
                && let ExecutableLookup::Path(exe) = lookup_executable_of(pid)
                && let Some(dev_ino) = read_path_dev_ino(&exe)
            {
                let _ = BOOT_RESPONSIBLE_EXE.set((
                    pid,
                    ExeIdentity {
                        path: exe,
                        dev_ino: Some(dev_ino),
                    },
                ));
            }
        }
    }

    /// Reads this process's own answer along with its responsible executable identity (path + dev/ino
    /// for cache re-verification against both unlinking and atomic in-place bundle replacement).
    pub fn current_with_path() -> (Self, Option<ExeIdentity>) {
        #[cfg(target_os = "macos")]
        {
            // SAFETY: both calls only read kernel state for a pid; getpid cannot fail and a
            // failed lookup returns <= 0, which is handled.
            let responsible = unsafe { responsibility_get_pid_responsible_for_pid(libc::getpid()) };
            match u32::try_from(responsible) {
                Ok(pid) if pid > 1 => {
                    let lookup = lookup_executable_of(pid);
                    if let ExecutableLookup::Path(ref exe) = lookup {
                        let current_dev_ino = read_path_dev_ino(exe);
                        if current_dev_ino.is_none() {
                            return (
                                HostTcc::UnlinkedBundle {
                                    pid,
                                    last_errno: libc::ENOENT,
                                },
                                None,
                            );
                        }
                        let boot = BOOT_RESPONSIBLE_EXE.get_or_init(|| {
                            (
                                pid,
                                ExeIdentity {
                                    path: exe.clone(),
                                    dev_ino: current_dev_ino,
                                },
                            )
                        });
                        if boot_baseline_drifted(boot, pid, exe, current_dev_ino) {
                            return (
                                HostTcc::UnlinkedBundle {
                                    pid,
                                    last_errno: libc::ENOENT,
                                },
                                None,
                            );
                        }
                        let (tcc, path) = Self::from_responsible_lookup(
                            pid,
                            lookup,
                            signature_of_main_executable,
                        );
                        return (
                            tcc,
                            path.map(|p| ExeIdentity {
                                path: p,
                                dev_ino: current_dev_ino,
                            }),
                        );
                    }
                    let (tcc, _) =
                        Self::from_responsible_lookup(pid, lookup, signature_of_main_executable);
                    (tcc, None)
                }
                _ => (HostTcc::Unknown, None),
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            (HostTcc::NotApplicable, None)
        }
    }

    /// This process's own answer.
    pub fn current() -> Self {
        Self::current_with_path().0
    }
}

impl HostTcc {
    /// Developer ID Team ID of the host's responsible bundle, if signed with one.
    pub fn team_id(&self) -> Option<&str> {
        match self {
            HostTcc::Responsible { team_id, .. } => team_id.as_deref(),
            _ => None,
        }
    }

    /// True when the host's responsible bundle is signed by GOAT's Developer ID Team (`U9ATA49N28`).
    pub fn is_team_signed(&self) -> bool {
        self.team_id() == Some(GOAT_DEVELOPER_ID_TEAM)
    }

    /// The trust mode derived from this host's own responsible bundle: ad-hoc dev only for an
    /// ad-hoc `.dev` app; strict Team-ID pin for Developer ID signed apps (including dev signed
    /// mode) and all release/nightly apps.
    pub fn trust_mode(&self) -> BundleTrustMode {
        match self {
            HostTcc::Responsible {
                bundle_id: Some(id),
                team_id: None,
                ..
            } if is_dev_goat_bundle_id(id) => BundleTrustMode::AllowAdHocDevOnly,
            _ => BundleTrustMode::StrictTeamPin,
        }
    }

    /// True when the responsible process is a GOAT app the host itself identified and its Team ID
    /// satisfies the GOAT signing policy (release/nightly ALWAYS require `U9ATA49N28`; `.dev`
    /// allows `U9ATA49N28` or ad-hoc and refuses arbitrary third-party teams).
    pub fn is_goat_app(&self) -> bool {
        self.is_goat_app_with_mode(BundleTrustMode::AllowAdHocDevOnly)
    }

    /// Like [HostTcc::is_goat_app], under an explicit [BundleTrustMode] (pass
    /// [BundleTrustMode::StrictTeamPin] to refuse ad-hoc `.dev` hosts too).
    pub fn is_goat_app_with_mode(&self, mode: BundleTrustMode) -> bool {
        let HostTcc::Responsible {
            bundle_id: Some(id),
            team_id,
            ..
        } = self
        else {
            return false;
        };
        if !GOAT_APP_BUNDLE_IDS.contains(&id.as_str()) {
            return false;
        }
        evaluate_goat_identity(id, team_id.as_deref(), mode).is_ok()
    }
}

/// Typed executable lookup for a running process (`proc_pidpath`), distinguishing unlinked
/// bundles (`ENOENT`) from missing processes (`ESRCH`) and other OS failures.
#[cfg(target_os = "macos")]
pub(super) fn lookup_executable_of(pid: u32) -> ExecutableLookup {
    use std::os::unix::ffi::OsStrExt;
    let Ok(pid_i32) = i32::try_from(pid) else {
        return ExecutableLookup::Failed {
            errno: libc::EINVAL,
        };
    };
    let mut buffer = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    let Ok(buf_len) = u32::try_from(buffer.len()) else {
        return ExecutableLookup::Failed {
            errno: libc::EINVAL,
        };
    };
    // SAFETY: the buffer is writable for its full length, which is passed as the size.
    let len = unsafe { libc::proc_pidpath(pid_i32, buffer.as_mut_ptr().cast(), buf_len) };
    if len <= 0 {
        let errno = std::io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or(libc::EIO);
        return match errno {
            libc::ENOENT => ExecutableLookup::Unlinked { errno },
            libc::ESRCH => ExecutableLookup::MissingProcess { errno },
            _ => ExecutableLookup::Failed { errno },
        };
    }
    let path: std::path::PathBuf = std::ffi::OsStr::from_bytes(&buffer[..(len as usize)]).into();
    match std::fs::symlink_metadata(&path) {
        Ok(_) => ExecutableLookup::Path(path),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => ExecutableLookup::Unlinked {
            errno: err.raw_os_error().unwrap_or(libc::ENOENT),
        },
        Err(_) => ExecutableLookup::Path(path),
    }
}

/// The executable of a running process (proc_pidpath).
#[cfg(all(target_os = "macos", test))]
pub(super) fn executable_of(pid: u32) -> Option<std::path::PathBuf> {
    match lookup_executable_of(pid) {
        ExecutableLookup::Path(path) => Some(path),
        _ => None,
    }
}

/// A macOS privacy grant computer use needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    /// Reading other apps' windows and sending them input.
    Accessibility,
    /// Window pictures (get_window_state screenshots, zoom, visual evidence).
    ScreenRecording,
}

impl Permission {
    /// The System Settings > Privacy & Security list the person opens on a specific macOS version:
    /// - `< 27.0`: `"Accessibility"`
    /// - `27.0–27.2`: `"Device Control and Data Access"`
    /// - `27.3+`: `"System & App Protection Override"`
    pub fn settings_pane_for_macos_version(self, version: Option<(u32, u32)>) -> &'static str {
        match self {
            Permission::Accessibility => {
                super::macos_diagnostics::MacosTccPaneKind::for_version(version).display_name()
            }
            Permission::ScreenRecording => "Screen & System Audio Recording",
        }
    }

    /// The System Settings > Privacy & Security list the person opens.
    pub fn settings_pane(self) -> &'static str {
        self.settings_pane_for_macos_version(super::macos_diagnostics::current_macos_version())
    }

    pub fn id(self) -> &'static str {
        match self {
            Permission::Accessibility => "accessibility",
            Permission::ScreenRecording => "screen_recording",
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
struct RawPermissionStatus {
    #[serde(default)]
    accessibility: Option<bool>,
    #[serde(default)]
    screen_recording: Option<bool>,
    #[serde(default)]
    automation: Option<AutomationDiagnostics>,
    #[serde(default, alias = "inputMonitoring")]
    input_monitoring: Option<bool>,
    #[serde(default)]
    source: Option<Value>,
    // Windows `check_permissions` fields (`goat-cu` `platform-windows`):
    #[serde(default)]
    elevated: Option<bool>,
    #[serde(default, alias = "helperElevated")]
    helper_elevated: Option<bool>,
    #[serde(default)]
    integrity_level: Option<String>,
    #[serde(default)]
    integrity_level_rid: Option<u32>,
    #[serde(default)]
    uia: Option<bool>,
    #[serde(default)]
    post_message: Option<bool>,
    #[serde(default, alias = "inputDesktop")]
    input_desktop: Option<String>,
    #[serde(default, alias = "connectState")]
    connect_state: Option<String>,
    #[serde(default, alias = "interactiveSession")]
    session_interactive: Option<bool>,
    // Linux `check_permissions` fields (`goat-cu` `platform-linux`):
    #[serde(default)]
    x11: Option<bool>,
    #[serde(default)]
    wayland: Option<bool>,
    #[serde(default)]
    wayland_enabled: Option<bool>,
    #[serde(default)]
    atspi: Option<bool>,
    #[serde(default, deserialize_with = "string_or_none")]
    atspi_bus_address: Option<String>,
    #[serde(default)]
    toolkit_accessibility: Option<bool>,
    // Drivers since 0.73.1-goat.9 answer a boolean; older builds a string.
    #[serde(default, deserialize_with = "string_or_bool")]
    accessibility_enabled_env: Option<String>,
    #[serde(default, deserialize_with = "string_or_none")]
    dbus_session_bus_address: Option<String>,
    #[serde(default)]
    xsend_event: Option<bool>,
    #[serde(default)]
    portal_capture: Option<bool>,
}

/// A Linux status text the driver may also send as a boolean: `true`/`false` read as "1"/"0".
fn string_or_bool<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::String(s) => Some(s),
        Value::Bool(b) => Some(if b { "1" } else { "0" }.to_owned()),
        _ => None,
    })
}

/// A Linux status text (a bus address): anything but a string reads as absent, never failing the
/// whole `check_permissions` answer.
fn string_or_none<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::String(s) => Some(s),
        _ => None,
    })
}

/// Windows-specific fields reported by `goat-cu`'s `check_permissions` (`platform-windows`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WindowsPermissionStatus {
    pub elevated: Option<bool>,
    pub helper_elevated: Option<bool>,
    pub integrity_level: Option<String>,
    pub integrity_level_rid: Option<u32>,
    pub uia: Option<bool>,
    pub post_message: Option<bool>,
    pub input_desktop: Option<String>,
    pub connect_state: Option<String>,
    pub session_interactive: Option<bool>,
}

/// Linux-specific fields reported by `goat-cu`'s `check_permissions` (`platform-linux`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LinuxPermissionStatus {
    pub x11: Option<bool>,
    pub wayland: Option<bool>,
    pub wayland_enabled: Option<bool>,
    pub atspi: Option<bool>,
    pub atspi_bus_address: Option<String>,
    pub toolkit_accessibility: Option<bool>,
    pub accessibility_enabled_env: Option<String>,
    pub dbus_session_bus_address: Option<String>,
    pub xsend_event: Option<bool>,
    pub portal_capture: Option<bool>,
}

/// The driver's `check_permissions` structuredContent (macOS TCC grants, Windows integrity/UIA
/// status, and Linux X11/Wayland/AT-SPI/portal status).
#[derive(Debug, Clone, Deserialize)]
#[serde(from = "RawPermissionStatus")]
pub struct PermissionStatus {
    pub accessibility: bool,
    pub screen_recording: bool,
    /// Explicit macOS `accessibility` value when reported by the driver (`None` on Windows/Linux).
    pub accessibility_grant: Option<bool>,
    /// Explicit macOS `screen_recording` value when reported by the driver (`None` on Windows/Linux).
    pub screen_recording_grant: Option<bool>,
    pub automation: Option<AutomationDiagnostics>,
    /// Optional Input Monitoring grant status (non-blocking; used for physical Esc emergency stop).
    pub input_monitoring: Option<bool>,
    /// Who the grants belong to (`attribution`, `embedded`, responsible process).
    pub source: Option<Value>,
    /// Populated when the driver answered with Windows `check_permissions` fields.
    pub windows: Option<Box<WindowsPermissionStatus>>,
    /// Populated when the driver answered with Linux `check_permissions` fields.
    pub linux: Option<Box<LinuxPermissionStatus>>,
    /// The helper service the driver ran under (G36), from its hello; None for a driver the
    /// host started directly. Set by the host, never read from the driver's answer.
    pub helper: Option<crate::cua::driver::HelperHello>,
}

impl From<RawPermissionStatus> for PermissionStatus {
    fn from(raw: RawPermissionStatus) -> Self {
        let has_windows = raw.elevated.is_some()
            || raw.helper_elevated.is_some()
            || raw.integrity_level.is_some()
            || raw.integrity_level_rid.is_some()
            || raw.uia.is_some()
            || raw.post_message.is_some()
            || raw.input_desktop.is_some()
            || raw.connect_state.is_some()
            || raw.session_interactive.is_some();
        let has_linux = raw.x11.is_some()
            || raw.wayland.is_some()
            || raw.wayland_enabled.is_some()
            || raw.atspi.is_some()
            || raw.atspi_bus_address.is_some()
            || raw.toolkit_accessibility.is_some()
            || raw.accessibility_enabled_env.is_some()
            || raw.dbus_session_bus_address.is_some()
            || raw.xsend_event.is_some()
            || raw.portal_capture.is_some();
        let windows = has_windows.then(|| {
            Box::new(WindowsPermissionStatus {
                elevated: raw.elevated,
                helper_elevated: raw.helper_elevated,
                integrity_level: raw.integrity_level,
                integrity_level_rid: raw.integrity_level_rid,
                uia: raw.uia,
                post_message: raw.post_message,
                input_desktop: raw.input_desktop,
                connect_state: raw.connect_state,
                session_interactive: raw.session_interactive,
            })
        });
        let linux = has_linux.then(|| {
            Box::new(LinuxPermissionStatus {
                x11: raw.x11,
                wayland: raw.wayland,
                wayland_enabled: raw.wayland_enabled,
                atspi: raw.atspi,
                atspi_bus_address: raw.atspi_bus_address,
                toolkit_accessibility: raw.toolkit_accessibility,
                accessibility_enabled_env: raw.accessibility_enabled_env,
                dbus_session_bus_address: raw.dbus_session_bus_address,
                xsend_event: raw.xsend_event,
                portal_capture: raw.portal_capture,
            })
        });
        Self {
            accessibility: raw.accessibility.unwrap_or(false),
            screen_recording: raw.screen_recording.unwrap_or(false),
            accessibility_grant: raw.accessibility,
            screen_recording_grant: raw.screen_recording,
            automation: raw.automation,
            input_monitoring: raw.input_monitoring,
            source: raw.source,
            windows,
            linux,
            helper: None,
        }
    }
}

impl PermissionStatus {
    /// True when the driver reported Windows or Linux platform fields without macOS TCC grants.
    pub fn is_non_macos_platform(&self) -> bool {
        self.accessibility_grant.is_none()
            && self.screen_recording_grant.is_none()
            && (self.windows.is_some() || self.linux.is_some())
    }

    pub fn diagnostics(&self) -> PermissionDiagnostics {
        PermissionDiagnostics {
            accessibility: self.accessibility,
            screen_recording: self.screen_recording,
            automation: self.automation.clone().unwrap_or_default(),
            gatekeeper: None,
        }
    }
    /// Missing macOS TCC grants, Accessibility first. Empty for Windows/Linux payloads that have
    /// no macOS TCC grants.
    pub fn missing(&self) -> Vec<Permission> {
        if self.is_non_macos_platform() {
            return Vec::new();
        }
        let mut missing = Vec::new();
        if !self.accessibility {
            missing.push(Permission::Accessibility);
        }
        if !self.screen_recording {
            missing.push(Permission::ScreenRecording);
        }
        missing
    }

    /// True only when the grants are provably a GOAT app's: embedded mode, host attribution, the
    /// driver's responsible process is exactly the host's own and not the driver itself, the
    /// host itself read that process's bundle id as a GOAT app's, and the driver, when it names
    /// the responsible bundle, names the same one. The driver says "host" in embedded mode
    /// whatever launched it; a launcher that disclaims responsibility makes it its own
    /// responsible process (real answer in the tests); a terminal or any other app as the
    /// responsible process says nothing about GOAT.
    ///
    /// Through the computer use helper the grants are the helper's: the host must still run in a
    /// GOAT app, the helper must have said it is an accepted GOAT helper
    /// ([crate::cua::driver::HELPER_BUNDLE_IDS], its signature checked when it was found), and the
    /// driver's responsible process must be exactly that helper service (its launcher disclaims
    /// responsibility, so the service is its own), naming the same bundle when it names one.
    pub fn host_attributed(&self, host: &HostTcc) -> bool {
        self.host_attributed_with_mode(host, BundleTrustMode::AllowAdHocDevOnly)
    }

    /// Like [PermissionStatus::host_attributed], under an explicit [BundleTrustMode] (e.g.
    /// [BundleTrustMode::StrictTeamPin] to require Developer ID `U9ATA49N28` even for `.dev`).
    pub fn host_attributed_with_mode(&self, host: &HostTcc, mode: BundleTrustMode) -> bool {
        let HostTcc::Responsible {
            pid: host_pid,
            bundle_id: Some(host_bundle),
            ..
        } = host
        else {
            return false;
        };
        if !host.is_goat_app_with_mode(mode) {
            return false;
        }
        let (expected, expected_bundle) = match &self.helper {
            None => (*host_pid, host_bundle.as_str()),
            Some(helper)
                if crate::cua::driver::HELPER_BUNDLE_IDS.contains(&helper.bundle_id.as_str()) =>
            {
                (helper.pid, helper.bundle_id.as_str())
            }
            Some(_) => return false,
        };
        self.source_attributed_to(expected, expected_bundle)
    }

    /// Shared by readiness and helper hello reconciliation. The source is driver-supplied,
    /// so neither zero nor an out-of-range macOS pid_t identifies a process.
    pub(crate) fn source_attributed_to(&self, expected: u32, bundle: &str) -> bool {
        let Some(source) = self.source.as_ref() else {
            return false;
        };
        let pid = source.get("pid").and_then(Value::as_u64);
        let responsible = source.get("responsible_pid").and_then(Value::as_u64);
        let driver_bundle_agrees = match source.get("responsible_bundle_id") {
            None | Some(Value::Null) => true,
            Some(Value::String(id)) => id == bundle,
            Some(_) => false,
        };
        source.get("embedded").and_then(Value::as_bool) == Some(true)
            && source.get("attribution").and_then(Value::as_str) == Some("host")
            && (1..=i32::MAX as u32).contains(&expected)
            && matches!((pid, responsible), (Some(pid), Some(r))
                if (1..=i32::MAX as u64).contains(&pid) && r == u64::from(expected) && r != pid)
            && driver_bundle_agrees
    }

    /// Not-ready answer when the grants are not provably `app_name`'s (macOS) or one is
    /// missing; None when computer use may run.
    pub fn not_ready(&self, app_name: &str, host: &HostTcc) -> Option<SurfaceError> {
        self.not_ready_for_os(app_name, host, std::env::consts::OS)
    }

    /// Platform-aware [Self::not_ready] for deterministic cross-OS tests (`WL-108` / `WL-210`).
    pub fn not_ready_for_os(
        &self,
        app_name: &str,
        host: &HostTcc,
        os: &str,
    ) -> Option<SurfaceError> {
        // Route UnlinkedBundle explicitly BEFORE generic host_attributed denial so an updated or
        // moved bundle never reports the misleading terminal-launch error.
        if let HostTcc::UnlinkedBundle { pid, last_errno } = *host {
            return Some(unlinked_bundle_error(pid, last_errno, app_name));
        }
        if *host != HostTcc::NotApplicable && !self.host_attributed(host) {
            return Some(identity_unverified_error(self.source.as_ref(), app_name));
        }
        let missing = self.missing();
        if missing.is_empty() {
            return None;
        }
        Some(not_ready_error_for_os(&missing, app_name, os))
    }
}

/// `computer_use_bundle_unlinked`: the app bundle was updated or moved on disk while running,
/// so `proc_pidpath` returned `ENOENT` or the binary path no longer exists on disk. Fails closed
/// until the user quits and reopens the app cleanly.
pub fn unlinked_bundle_error(pid: u32, last_errno: i32, app_name: &str) -> SurfaceError {
    let mut error = SurfaceError::new(
        ErrorCode::Unavailable,
        "computer_use_bundle_unlinked",
        format!(
            "{app_name} was updated or moved on disk while running, so its screen permissions cannot be verified; no app was touched."
        ),
        false,
    );
    error.details = Some(json!({
        "reason": "bundle_unlinked_or_moved",
        "pid": pid,
        "lastErrno": last_errno,
        "nextStep": format!("{app_name} was updated or moved on disk while running. Quit and reopen {app_name} to restore Computer Use permissions."),
    }));
    error
}

/// `computer_use_identity_unverified`: the driver is not running inside `app_name`'s
/// responsibility chain, so its permission answer says nothing about `app_name`.
pub fn identity_unverified_error(source: Option<&Value>, app_name: &str) -> SurfaceError {
    let mut error = SurfaceError::new(
        ErrorCode::Unavailable,
        "computer_use_identity_unverified",
        format!(
            "The computer use driver is not running under {app_name}, so its screen permissions cannot be checked; no app was touched."
        ),
        false,
    );
    error.details = Some(json!({
        "responsibleExecutable": source.and_then(|s| s.get("responsible_executable")).cloned(),
        "nextStep": format!("Use computer use from {app_name}, then make a new request."),
    }));
    error
}

/// `computer_use_permission_missing`: nothing ran; a person turns the grants on for `app_name`.
pub fn not_ready_error(missing: &[Permission], app_name: &str) -> SurfaceError {
    not_ready_error_for_os(missing, app_name, std::env::consts::OS)
}

/// Platform-aware `computer_use_permission_missing` error (`WL-108` / `WL-210`), ensuring Windows
/// and Linux never emit macOS or System Settings copy.
pub fn not_ready_error_for_os(missing: &[Permission], app_name: &str, os: &str) -> SurfaceError {
    let panes: Vec<&str> = missing.iter().map(|p| p.settings_pane()).collect();
    let message = match os {
        "windows" => format!(
            "{app_name} cannot access Windows desktop controls or capture ({}); no app was touched.",
            panes.join(", ")
        ),
        "linux" => format!(
            "{app_name} cannot access Linux desktop controls or capture ({}); no app was touched.",
            panes.join(", ")
        ),
        _ => format!(
            "{app_name} does not have macOS permission to use the screen ({}); no app was touched.",
            panes.join(", ")
        ),
    };
    let mut error = SurfaceError::new(
        ErrorCode::Unavailable,
        "computer_use_permission_missing",
        message,
        false,
    );
    error.details = Some(json!({
        "missing": missing.iter().map(|p| p.id()).collect::<Vec<_>>(),
        "nextStep": next_step_for_os(missing, app_name, os),
    }));
    error
}

/// `computer_use_permission_missing` enriched with the single authoritative helper bundle path,
/// exact `CFBundleDisplayName`, and per-session `showPermissionGuide` flag (`DF-703`).
pub fn not_ready_error_for_bundle(
    missing: &[Permission],
    app_name: &str,
    bundle_path: Option<&std::path::Path>,
    show_permission_guide: bool,
) -> SurfaceError {
    let mut error = not_ready_error_for_os(missing, app_name, std::env::consts::OS);
    let bundle_path_str = bundle_path.map(|p| p.display().to_string());
    let mut next = next_step_for_os(missing, app_name, std::env::consts::OS);
    if let Some(ref path) = bundle_path_str {
        next = format!("{next} Bundle path: {path}.");
    }
    error.details = Some(json!({
        "missing": missing.iter().map(|p| p.id()).collect::<Vec<_>>(),
        "displayName": app_name,
        "bundlePath": bundle_path_str,
        "settingsPanes": missing.iter().map(|p| p.settings_pane()).collect::<Vec<_>>(),
        "showPermissionGuide": show_permission_guide,
        "nextStep": next,
    }));
    error
}

/// Structured Screen Recording permission guide payload emitted by [ScreenRecordingGuideGate]
/// (`DF-703`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenRecordingGuideDetails {
    pub display_name: String,
    pub bundle_path: Option<String>,
    pub settings_pane: &'static str,
    pub next_step: String,
    /// True only on the first denied check in a session so repeated CUA calls never re-trigger
    /// macOS TCC prompt loops.
    pub show_permission_guide: bool,
}

/// Per-session 1x Screen Recording permission guide gate (`DF-703`).
///
/// When `CGPreflightScreenCaptureAccess() == false`, callers evaluate this gate so the UI shows
/// the permission guide card (naming the exact `CFBundleDisplayName` and single bundle path) at
/// most once per session instead of triggering endless OS TCC prompt loops on every CUA action.
#[derive(Debug, Default)]
pub struct ScreenRecordingGuideGate {
    shown_sessions: std::sync::Mutex<std::collections::HashSet<String>>,
}

impl ScreenRecordingGuideGate {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn evaluate(
        &self,
        session_id: &str,
        screen_recording_granted: bool,
        display_name: &str,
        bundle_path: Option<&std::path::Path>,
    ) -> Option<ScreenRecordingGuideDetails> {
        if screen_recording_granted {
            self.shown_sessions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(session_id);
            return None;
        }
        Some(self.denied_details(session_id, display_name, bundle_path))
    }

    /// The guide details for a denied screen recording permission.
    fn denied_details(
        &self,
        session_id: &str,
        display_name: &str,
        bundle_path: Option<&std::path::Path>,
    ) -> ScreenRecordingGuideDetails {
        let mut shown = self
            .shown_sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let first_in_session = shown.insert(session_id.to_owned());
        let bundle_path_str = bundle_path.map(|p| p.display().to_string());
        let mut next = next_step_for_os(&[Permission::ScreenRecording], display_name, "macos");
        if let Some(ref path) = bundle_path_str {
            next = format!("{next} Bundle path: {path}.");
        }
        ScreenRecordingGuideDetails {
            display_name: display_name.to_owned(),
            bundle_path: bundle_path_str,
            settings_pane: Permission::ScreenRecording.settings_pane(),
            next_step: next,
            show_permission_guide: first_in_session,
        }
    }

    pub fn reset_session(&self, session_id: &str) {
        let mut shown = self
            .shown_sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        shown.remove(session_id);
    }

    pub fn to_surface_error(
        &self,
        session_id: &str,
        display_name: &str,
        bundle_path: Option<&std::path::Path>,
    ) -> SurfaceError {
        let details = self.denied_details(session_id, display_name, bundle_path);
        not_ready_error_for_bundle(
            &[Permission::ScreenRecording],
            &details.display_name,
            bundle_path,
            details.show_permission_guide,
        )
    }
}

/// What a person does, in order. macOS applies a new Screen Recording grant only after the app
/// restarts.
pub fn next_step(missing: &[Permission], app_name: &str) -> String {
    next_step_for_os(missing, app_name, std::env::consts::OS)
}

/// Platform-aware [next_step] (`WL-108` / `WL-210`).
pub fn next_step_for_os(missing: &[Permission], app_name: &str, os: &str) -> String {
    let mut steps = grant_steps_for_os(missing, app_name, os);
    steps.push("Then make a new request.".into());
    steps.join(" ")
}

/// The steps that turn the `missing` grants on for `app_name` (one per pane, then the restart
/// Screen Recording needs), without the closing step.
pub fn grant_steps(missing: &[Permission], app_name: &str) -> Vec<String> {
    grant_steps_for_os(missing, app_name, std::env::consts::OS)
}

/// Platform-aware [grant_steps] (`WL-108` / `WL-210`).
pub fn grant_steps_for_os(missing: &[Permission], app_name: &str, os: &str) -> Vec<String> {
    match os {
        "windows" => {
            let mut steps = Vec::new();
            if missing.contains(&Permission::Accessibility) {
                steps.push(format!(
                    "Ensure {app_name} is running unelevated in an active Windows desktop session with UI Automation available."
                ));
            }
            if missing.contains(&Permission::ScreenRecording) {
                steps.push(format!(
                    "Unlock the Windows desktop and confirm {app_name} can capture the active screen."
                ));
            }
            steps
        }
        "linux" => {
            let mut steps = Vec::new();
            if missing.contains(&Permission::Accessibility) {
                steps.push(
                    "Enable Linux desktop accessibility (AT-SPI2: gsettings set org.gnome.desktop.interface toolkit-accessibility true)."
                        .to_owned(),
                );
            }
            if missing.contains(&Permission::ScreenRecording) {
                steps.push(format!(
                    "Confirm your X11 or Wayland session allows desktop screen capture for {app_name}."
                ));
            }
            steps
        }
        _ => grant_steps_for_macos_version(
            missing,
            app_name,
            super::macos_diagnostics::current_macos_version(),
        ),
    }
}

/// Deterministic macOS grant steps for an explicit product version (`< 27.0` Accessibility,
/// `27.0–27.2` Device Control and Data Access, `27.3+` System & App Protection Override with `+`).
pub fn grant_steps_for_macos_version(
    missing: &[Permission],
    app_name: &str,
    version: Option<(u32, u32)>,
) -> Vec<String> {
    let pane_kind = super::macos_diagnostics::MacosTccPaneKind::for_version(version);
    let mut steps: Vec<String> = missing
        .iter()
        .map(|p| match p {
            Permission::Accessibility
                if pane_kind
                    == super::macos_diagnostics::MacosTccPaneKind::SystemAndAppProtection =>
            {
                format!(
                    "Open System Settings > Privacy & Security > {} and add {app_name} with the + button.",
                    pane_kind.display_name()
                )
            }
            _ => format!(
                "Open System Settings > Privacy & Security > {} and turn on {app_name}.",
                p.settings_pane_for_macos_version(version)
            ),
        })
        .collect();
    if missing.contains(&Permission::ScreenRecording) {
        steps.push(format!(
            "Quit and reopen {app_name} so macOS applies Screen Recording."
        ));
    }
    steps
}
