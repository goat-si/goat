// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cua AI, Inc.

//! Platform-neutral contract types for Tier 2 isolated background sessions.
//!
//! Tier 2 sessions complement Tier 1 shared-desktop background automation by
//! running workloads inside an OS-isolated display server, nested compositor,
//! lightweight VM, or dedicated interactive session. They are strictly opt-in
//! via [`ISOLATED_SESSION_ENABLE_ENV`] so default Tier 1 behavior incurs zero
//! regressions and zero startup overhead.

use crate::Platform;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Opt-in environment variable that enables Tier 2 isolated background session
/// lifecycle operations. Disabled by default so Tier 1 behavior is unchanged.
pub const ISOLATED_SESSION_ENABLE_ENV: &str = "CUA_DRIVER_RS_ENABLE_ISOLATED_SESSIONS";

/// Hard Apple Silicon kernel/licensing quota for concurrent macOS guest VMs
/// (`VZErrorVirtualMachineLimitExceeded`, code 6).
pub const MACOS_MAX_CONCURRENT_VM_GUESTS: u32 = 2;

/// Default concurrent session ceiling for lightweight host-kernel display
/// backends (Linux Xvnc/Xpra/nested compositor).
pub const DEFAULT_LINUX_MAX_CONCURRENT_SESSIONS: u32 = 8;

/// Default concurrent session ceiling for Windows isolated RDS/desktop
/// backends.
pub const DEFAULT_WINDOWS_MAX_CONCURRENT_SESSIONS: u32 = 4;

/// Default minimum available memory (MiB) required before launching a
/// lightweight display-isolated session.
pub const DEFAULT_ISOLATED_SESSION_MIN_MEMORY_MIB: u64 = 512;

/// Default minimum available disk space (MiB) required before launching a
/// lightweight display-isolated session.
pub const DEFAULT_ISOLATED_SESSION_MIN_DISK_MIB: u64 = 1024;

/// Default minimum available memory (MiB) required before launching a macOS
/// `Virtualization.framework` guest VM.
pub const MACOS_VM_DEFAULT_MIN_MEMORY_MIB: u64 = 4096;

/// Default minimum available disk space (MiB) required before launching a macOS
/// `Virtualization.framework` guest VM.
pub const MACOS_VM_DEFAULT_MIN_DISK_MIB: u64 = 8192;

/// Default display geometry for virtual/isolated sessions.
pub const DEFAULT_ISOLATED_DISPLAY_WIDTH: u32 = 1280;
pub const DEFAULT_ISOLATED_DISPLAY_HEIGHT: u32 = 800;
pub const DEFAULT_ISOLATED_DISPLAY_DEPTH: u8 = 24;

/// Default bounded readiness timeout when waiting for an isolated backend
/// child process or socket to become ready.
pub const DEFAULT_READINESS_TIMEOUT_MS: u64 = 10_000;

/// Maximum permitted readiness timeout.
pub const MAX_READINESS_TIMEOUT_MS: u64 = 120_000;

/// Concrete Tier 2 isolation backend identifier.
#[derive(
    Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[serde(rename_all = "snake_case")]
pub enum IsolatedSessionBackendKind {
    /// Linux headless `Xvnc` server bound to a `0600` Unix RFB socket with
    /// TCP disabled and optional lightweight window manager.
    LinuxXvnc,
    /// Linux rootless `Xpra` server bound to a private `0600` Unix control
    /// socket.
    LinuxXpra,
    /// Linux nested/headless Wayland compositor (`cua-compositor`, headless
    /// `weston`, `sway`, or `cage`).
    LinuxNestedCompositor,
    /// Linux Wayland secondary seat via `ext-transient-seat-v1` on supporting
    /// wlroots compositors (Sway 1.11+, river 0.5+, Jay 1.14+).
    LinuxTransientSeat,
    /// macOS Apple Silicon lightweight guest VM via `Virtualization.framework`
    /// (hard limit: 2 concurrent macOS guests).
    MacosVirtualizationVm,
    /// Windows dedicated interactive RDS / multi-session terminal session.
    WindowsRdsSession,
    /// Windows hidden Win32 desktop (`CreateDesktopW`) strictly scoped to
    /// worker containment (`UIA` / `PostMessageW` / `PrintWindow`; never
    /// `SendInput`).
    WindowsIsolatedDesktop,
}

impl IsolatedSessionBackendKind {
    /// All known backend variants in canonical order.
    pub const ALL: [Self; 7] = [
        Self::LinuxXvnc,
        Self::LinuxXpra,
        Self::LinuxNestedCompositor,
        Self::LinuxTransientSeat,
        Self::MacosVirtualizationVm,
        Self::WindowsRdsSession,
        Self::WindowsIsolatedDesktop,
    ];

    /// Stable snake_case wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LinuxXvnc => "linux_xvnc",
            Self::LinuxXpra => "linux_xpra",
            Self::LinuxNestedCompositor => "linux_nested_compositor",
            Self::LinuxTransientSeat => "linux_transient_seat",
            Self::MacosVirtualizationVm => "macos_virtualization_vm",
            Self::WindowsRdsSession => "windows_rds_session",
            Self::WindowsIsolatedDesktop => "windows_isolated_desktop",
        }
    }

    /// Parse a wire name into a backend kind.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "linux_xvnc" => Some(Self::LinuxXvnc),
            "linux_xpra" => Some(Self::LinuxXpra),
            "linux_nested_compositor" => Some(Self::LinuxNestedCompositor),
            "linux_transient_seat" => Some(Self::LinuxTransientSeat),
            "macos_virtualization_vm" => Some(Self::MacosVirtualizationVm),
            "windows_rds_session" => Some(Self::WindowsRdsSession),
            "windows_isolated_desktop" => Some(Self::WindowsIsolatedDesktop),
            _ => None,
        }
    }

    /// Host operating system that owns this backend.
    pub const fn platform(self) -> Platform {
        match self {
            Self::LinuxXvnc
            | Self::LinuxXpra
            | Self::LinuxNestedCompositor
            | Self::LinuxTransientSeat => Platform::Linux,
            Self::MacosVirtualizationVm => Platform::Macos,
            Self::WindowsRdsSession | Self::WindowsIsolatedDesktop => Platform::Windows,
        }
    }

    /// Honest OS-level isolation guarantee provided by this backend.
    pub const fn default_isolation_level(self) -> IsolatedSessionIsolationLevel {
        match self {
            Self::MacosVirtualizationVm | Self::WindowsRdsSession => {
                IsolatedSessionIsolationLevel::FullOsAndInput
            }
            Self::LinuxXvnc | Self::LinuxXpra | Self::LinuxNestedCompositor => {
                IsolatedSessionIsolationLevel::DisplayAndInput
            }
            Self::LinuxTransientSeat => IsolatedSessionIsolationLevel::SeatOnly,
            Self::WindowsIsolatedDesktop => IsolatedSessionIsolationLevel::DesktopContainmentOnly,
        }
    }

    /// Default concurrency limit for this backend.
    pub const fn default_max_concurrent(self) -> u32 {
        match self {
            Self::MacosVirtualizationVm => MACOS_MAX_CONCURRENT_VM_GUESTS,
            Self::LinuxXvnc
            | Self::LinuxXpra
            | Self::LinuxNestedCompositor
            | Self::LinuxTransientSeat => DEFAULT_LINUX_MAX_CONCURRENT_SESSIONS,
            Self::WindowsRdsSession | Self::WindowsIsolatedDesktop => {
                DEFAULT_WINDOWS_MAX_CONCURRENT_SESSIONS
            }
        }
    }

    /// Minimum available memory (MiB) required by default before launch.
    pub const fn default_min_memory_mib(self) -> u64 {
        match self {
            Self::MacosVirtualizationVm => MACOS_VM_DEFAULT_MIN_MEMORY_MIB,
            _ => DEFAULT_ISOLATED_SESSION_MIN_MEMORY_MIB,
        }
    }

    /// Minimum available disk space (MiB) required by default before launch.
    pub const fn default_min_disk_mib(self) -> u64 {
        match self {
            Self::MacosVirtualizationVm => MACOS_VM_DEFAULT_MIN_DISK_MIB,
            _ => DEFAULT_ISOLATED_SESSION_MIN_DISK_MIB,
        }
    }
}

/// Truthful isolation guarantee provided by an isolated session backend.
///
/// Mechanisms that only hide windows visually without isolating input queues
/// are never labelled `FullOsAndInput` or `DisplayAndInput`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum IsolatedSessionIsolationLevel {
    /// Separate OS kernel/window server or full interactive terminal session
    /// with 100% visual, input, focus, and clipboard separation.
    FullOsAndInput,
    /// Separate display server or nested compositor on the same host kernel
    /// with independent display, pointer, focus, and clipboard state.
    DisplayAndInput,
    /// Independent input seat (`wl_seat`) inside an existing compositor;
    /// shares compositor outputs and cannot migrate existing windows.
    SeatOnly,
    /// Process/window-station containment only (e.g., Windows hidden `HDESK`
    /// where `SendInput` fails with `ERROR_ACCESS_DENIED` and WGC stalls; only
    /// UIA / `PostMessageW` / `PrintWindow` helpers operate inside).
    DesktopContainmentOnly,
}

/// Disk persistence boundary for isolated sessions (especially VMs).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum IsolatedSessionDiskMode {
    /// Ephemeral per-session scratch directory deleted on teardown/reap.
    #[default]
    EphemeralScratch,
    /// Read-only persistent base image paired with an isolated ephemeral
    /// scratch overlay under the approved scratch root.
    PersistentBaseWithScratchOverlay,
}

/// Lifecycle state of one isolated background session.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum IsolatedSessionStatus {
    Creating,
    Ready,
    Attached,
    Degraded,
    Terminating,
    Stopped,
    Failed,
}

impl IsolatedSessionStatus {
    /// Whether this session still occupies a concurrency slot.
    pub const fn occupies_slot(self) -> bool {
        matches!(
            self,
            Self::Creating | Self::Ready | Self::Attached | Self::Degraded | Self::Terminating
        )
    }
}

/// Machine-readable error code for Tier 2 isolated session operations.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum IsolatedSessionErrorCode {
    FeatureDisabled,
    BackendUnavailable,
    ConcurrencyLimitReached,
    InsufficientMemory,
    InsufficientDisk,
    SecurityBoundaryViolation,
    InvalidSpec,
    SessionNotFound,
    AlreadyAttached,
    LaunchTimeout,
    ProcessExitedEarly,
    TeardownFailed,
}

impl IsolatedSessionErrorCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FeatureDisabled => "feature_disabled",
            Self::BackendUnavailable => "backend_unavailable",
            Self::ConcurrencyLimitReached => "concurrency_limit_reached",
            Self::InsufficientMemory => "insufficient_memory",
            Self::InsufficientDisk => "insufficient_disk",
            Self::SecurityBoundaryViolation => "security_boundary_violation",
            Self::InvalidSpec => "invalid_spec",
            Self::SessionNotFound => "session_not_found",
            Self::AlreadyAttached => "already_attached",
            Self::LaunchTimeout => "launch_timeout",
            Self::ProcessExitedEarly => "process_exited_early",
            Self::TeardownFailed => "teardown_failed",
        }
    }
}

/// Structured, content-free error returned by Tier 2 isolated session
/// operations.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct IsolatedSessionError {
    pub code: IsolatedSessionErrorCode,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostic: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub install_hints: Vec<String>,
    pub retryable: bool,
}

impl IsolatedSessionError {
    pub fn new(code: IsolatedSessionErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            diagnostic: None,
            install_hints: Vec::new(),
            retryable: matches!(
                code,
                IsolatedSessionErrorCode::ConcurrencyLimitReached
                    | IsolatedSessionErrorCode::LaunchTimeout
                    | IsolatedSessionErrorCode::ProcessExitedEarly
            ),
        }
    }

    pub fn with_diagnostic(mut self, diagnostic: impl Into<String>) -> Self {
        self.diagnostic = Some(diagnostic.into());
        self
    }

    pub fn with_install_hints(mut self, hints: Vec<String>) -> Self {
        self.install_hints = hints;
        self
    }

    pub fn with_retryable(mut self, retryable: bool) -> Self {
        self.retryable = retryable;
        self
    }
}

impl std::fmt::Display for IsolatedSessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.message)
    }
}

impl std::error::Error for IsolatedSessionError {}

/// Creation specification for an isolated background session.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct IsolatedSessionSpec {
    /// Preferred backend; when omitted, the host platform selects the highest
    /// priority available backend.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<IsolatedSessionBackendKind>,
    /// Optional human-readable label (alphanumeric, `-`, `_`, `.`, max 64 chars).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Virtual display width in pixels.
    #[serde(default = "default_width")]
    pub width: u32,
    /// Virtual display height in pixels.
    #[serde(default = "default_height")]
    pub height: u32,
    /// Color depth in bits per pixel (16, 24, or 32).
    #[serde(default = "default_depth")]
    pub depth: u8,
    /// Optional override for minimum required free host memory (MiB).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_memory_mib: Option<u64>,
    /// Optional override for minimum required free disk space (MiB).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_disk_mib: Option<u64>,
    /// Disk persistence mode (ephemeral scratch vs. read-only persistent base
    /// image with scratch overlay).
    #[serde(default)]
    pub disk_mode: IsolatedSessionDiskMode,
    /// Optional read-only persistent base image path (used by VM backends when
    /// `disk_mode == PersistentBaseWithScratchOverlay`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_image_path: Option<String>,
    /// Optional scratch root override; subject to strict canonical security
    /// boundary validation on backends that enforce scratch roots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scratch_root: Option<String>,
    /// Bounded readiness wait timeout in milliseconds.
    #[serde(default = "default_readiness_timeout_ms")]
    pub readiness_timeout_ms: u64,
    /// Optional target Windows RDS session ID to attach/validate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_session_id: Option<u32>,
    /// Optional desktop name for Windows isolated desktop containment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desktop_name: Option<String>,
}

const fn default_width() -> u32 {
    DEFAULT_ISOLATED_DISPLAY_WIDTH
}

const fn default_height() -> u32 {
    DEFAULT_ISOLATED_DISPLAY_HEIGHT
}

const fn default_depth() -> u8 {
    DEFAULT_ISOLATED_DISPLAY_DEPTH
}

const fn default_readiness_timeout_ms() -> u64 {
    DEFAULT_READINESS_TIMEOUT_MS
}

impl Default for IsolatedSessionSpec {
    fn default() -> Self {
        Self {
            backend: None,
            label: None,
            width: DEFAULT_ISOLATED_DISPLAY_WIDTH,
            height: DEFAULT_ISOLATED_DISPLAY_HEIGHT,
            depth: DEFAULT_ISOLATED_DISPLAY_DEPTH,
            min_memory_mib: None,
            min_disk_mib: None,
            disk_mode: IsolatedSessionDiskMode::EphemeralScratch,
            base_image_path: None,
            scratch_root: None,
            readiness_timeout_ms: DEFAULT_READINESS_TIMEOUT_MS,
            target_session_id: None,
            desktop_name: None,
        }
    }
}

impl IsolatedSessionSpec {
    /// Validate invariants that are independent of host OS probes.
    pub fn validate(&self) -> Result<(), IsolatedSessionError> {
        if !(320..=7680).contains(&self.width) || !(240..=4320).contains(&self.height) {
            return Err(IsolatedSessionError::new(
                IsolatedSessionErrorCode::InvalidSpec,
                format!(
                    "display geometry {}x{} is outside supported bounds (320x240..=7680x4320)",
                    self.width, self.height
                ),
            ));
        }
        if !matches!(self.depth, 16 | 24 | 32) {
            return Err(IsolatedSessionError::new(
                IsolatedSessionErrorCode::InvalidSpec,
                format!(
                    "color depth {} is unsupported; expected 16, 24, or 32",
                    self.depth
                ),
            ));
        }
        if self.readiness_timeout_ms == 0 || self.readiness_timeout_ms > MAX_READINESS_TIMEOUT_MS {
            return Err(IsolatedSessionError::new(
                IsolatedSessionErrorCode::InvalidSpec,
                format!(
                    "readiness_timeout_ms {} must be in 1..={MAX_READINESS_TIMEOUT_MS}",
                    self.readiness_timeout_ms
                ),
            ));
        }
        if let Some(label) = self.label.as_deref() {
            if label.is_empty()
                || label.len() > 64
                || !label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            {
                return Err(IsolatedSessionError::new(
                    IsolatedSessionErrorCode::InvalidSpec,
                    "session label must be 1..=64 ASCII characters matching [A-Za-z0-9._-]",
                ));
            }
        }
        if self.disk_mode == IsolatedSessionDiskMode::PersistentBaseWithScratchOverlay
            && self
                .base_image_path
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
        {
            return Err(IsolatedSessionError::new(
                IsolatedSessionErrorCode::InvalidSpec,
                "persistent_base_with_scratch_overlay requires a non-empty base_image_path",
            ));
        }
        if let Some(name) = self.desktop_name.as_deref() {
            if name.is_empty()
                || name.len() > 64
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            {
                return Err(IsolatedSessionError::new(
                    IsolatedSessionErrorCode::InvalidSpec,
                    "desktop_name must be 1..=64 ASCII characters matching [A-Za-z0-9_-]",
                ));
            }
        }
        Ok(())
    }

    /// Resolve effective minimum memory requirement for a selected backend.
    pub fn effective_min_memory_mib(&self, backend: IsolatedSessionBackendKind) -> u64 {
        self.min_memory_mib
            .unwrap_or_else(|| backend.default_min_memory_mib())
    }

    /// Resolve effective minimum disk requirement for a selected backend.
    pub fn effective_min_disk_mib(&self, backend: IsolatedSessionBackendKind) -> u64 {
        self.min_disk_mib
            .unwrap_or_else(|| backend.default_min_disk_mib())
    }
}

/// Capability probe report for one Tier 2 isolation backend on this host.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct IsolatedSessionCapability {
    pub backend: IsolatedSessionBackendKind,
    pub platform: Platform,
    pub available: bool,
    pub isolation_level: IsolatedSessionIsolationLevel,
    pub max_concurrent_sessions: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_requirements: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub install_hints: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub security_notes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostic_code: Option<String>,
}

/// Connection/binding coordinates for a live isolated session.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct IsolatedSessionEndpoint {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wayland_display: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control_socket: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rfb_socket: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dbus_session_address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wts_session_id: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desktop_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scratch_dir: Option<String>,
}

/// Durable summary of one active or recently ended isolated session.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct IsolatedSessionRecord {
    pub session_id: String,
    pub backend: IsolatedSessionBackendKind,
    pub status: IsolatedSessionStatus,
    pub isolation_level: IsolatedSessionIsolationLevel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    pub owner_pid: u32,
    pub epoch: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attached_lifecycle_session: Option<String>,
    pub endpoint: IsolatedSessionEndpoint,
    pub created_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_health_check_ms: Option<u64>,
}

/// Health snapshot of one isolated session.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct IsolatedSessionHealth {
    pub session_id: String,
    pub healthy: bool,
    pub status: IsolatedSessionStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    pub uptime_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostic: Option<String>,
}

/// Summary of an orphan-recovery pass over persisted lease files and sockets.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct IsolatedSessionReapReport {
    pub scanned_entries: u32,
    pub reaped_sessions: u32,
    pub removed_sockets: u32,
    pub removed_leases: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backend_kind_roundtrips_and_enforces_honest_isolation_levels() {
        for kind in IsolatedSessionBackendKind::ALL {
            assert_eq!(IsolatedSessionBackendKind::parse(kind.as_str()), Some(kind));
        }
        assert_eq!(
            IsolatedSessionBackendKind::MacosVirtualizationVm.default_max_concurrent(),
            MACOS_MAX_CONCURRENT_VM_GUESTS
        );
        assert_eq!(MACOS_MAX_CONCURRENT_VM_GUESTS, 2);
        assert_eq!(
            IsolatedSessionBackendKind::WindowsIsolatedDesktop.default_isolation_level(),
            IsolatedSessionIsolationLevel::DesktopContainmentOnly
        );
        assert_eq!(
            IsolatedSessionBackendKind::WindowsRdsSession.default_isolation_level(),
            IsolatedSessionIsolationLevel::FullOsAndInput
        );
        assert_eq!(
            IsolatedSessionBackendKind::LinuxXvnc.default_isolation_level(),
            IsolatedSessionIsolationLevel::DisplayAndInput
        );
        assert_eq!(
            IsolatedSessionBackendKind::LinuxTransientSeat.default_isolation_level(),
            IsolatedSessionIsolationLevel::SeatOnly
        );
    }

    #[test]
    fn spec_validation_rejects_invalid_geometry_depth_label_and_disk_mode() {
        let valid = IsolatedSessionSpec::default();
        assert!(valid.validate().is_ok());

        let bad_geom = IsolatedSessionSpec {
            width: 100,
            ..Default::default()
        };
        assert_eq!(
            bad_geom.validate().unwrap_err().code,
            IsolatedSessionErrorCode::InvalidSpec
        );

        let bad_depth = IsolatedSessionSpec {
            depth: 8,
            ..Default::default()
        };
        assert_eq!(
            bad_depth.validate().unwrap_err().code,
            IsolatedSessionErrorCode::InvalidSpec
        );

        let bad_label = IsolatedSessionSpec {
            label: Some("../escape".into()),
            ..Default::default()
        };
        assert_eq!(
            bad_label.validate().unwrap_err().code,
            IsolatedSessionErrorCode::InvalidSpec
        );

        let missing_base = IsolatedSessionSpec {
            disk_mode: IsolatedSessionDiskMode::PersistentBaseWithScratchOverlay,
            base_image_path: None,
            ..Default::default()
        };
        assert_eq!(
            missing_base.validate().unwrap_err().code,
            IsolatedSessionErrorCode::InvalidSpec
        );

        let bad_desktop = IsolatedSessionSpec {
            desktop_name: Some("Win\\logon".into()),
            ..Default::default()
        };
        assert_eq!(
            bad_desktop.validate().unwrap_err().code,
            IsolatedSessionErrorCode::InvalidSpec
        );
    }

    #[test]
    fn contract_types_serialize_and_generate_json_schemas() {
        let record = IsolatedSessionRecord {
            session_id: "iso-1".into(),
            backend: IsolatedSessionBackendKind::LinuxXvnc,
            status: IsolatedSessionStatus::Ready,
            isolation_level: IsolatedSessionIsolationLevel::DisplayAndInput,
            pid: Some(4242),
            owner_pid: 1000,
            epoch: 1,
            attached_lifecycle_session: None,
            endpoint: IsolatedSessionEndpoint {
                display: Some(":20".into()),
                rfb_socket: Some("/tmp/rfb.sock".into()),
                ..Default::default()
            },
            created_at_ms: 1_700_000_000_000,
            last_health_check_ms: None,
        };
        let encoded = serde_json::to_string(&record).expect("serialize record");
        let decoded: IsolatedSessionRecord =
            serde_json::from_str(&encoded).expect("deserialize record");
        assert_eq!(decoded, record);

        let schema = schemars::schema_for!(IsolatedSessionCapability);
        let value = serde_json::to_value(schema).expect("schema json");
        assert!(value.is_object());
    }
}
