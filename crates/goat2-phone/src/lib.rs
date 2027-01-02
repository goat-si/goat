//! Layer-2 GOAT 2 phone automation sidecar client, SHA-256 provisioner, and hermetic
//! in-process guard/mock runtime for the standalone `agent-iphone` sidecar binary.
//!
//! Zero private Rust dependencies; `unsafe` is forbidden on Unix and strictly scoped to
//! Win32 `GetNamedPipeServerProcessId` peer verification on Windows.

#![cfg_attr(not(windows), forbid(unsafe_code))]
#![cfg_attr(windows, deny(unsafe_code))]

mod adapter;
mod adapter_helpers;
#[cfg(all(test, unix))]
mod adapter_input_tests;
pub mod adb_addr;
pub mod app_catalog;
mod assertion;
mod batch;
#[cfg(all(test, unix))]
mod build31_tests;
pub mod chunked_typing;
mod companion;
mod cover;
#[cfg(test)]
mod curtain_epoch_tests;
mod device_tools;
mod disconnect;
mod engine;
#[cfg(all(test, unix))]
mod false_pause_tests;
#[cfg(all(test, unix))]
mod fast_path_tests;
#[cfg(test)]
mod frontier_regression_tests;
#[cfg(test)]
mod frontier_tests;
#[cfg(all(test, unix))]
mod guard_defaults_tests;
mod guards;
#[cfg(all(test, unix))]
mod home_escape_tests;
#[cfg(test)]
mod inproc_foreground_toctou_tests;
mod input_budget;
pub mod ios_diagnostics;
mod keyed_text;
#[cfg(all(test, unix))]
mod open_app_tests;
#[cfg(test)]
mod pause_fence_tests;
#[cfg(all(test, unix))]
mod phone_batch_regression_tests;
pub mod pin;
mod protocol;
pub mod provision;
#[cfg(all(test, unix))]
mod provision_failure_tests;
mod refusal;
#[cfg(all(test, unix))]
mod secret_fill_refusal_tests;
#[cfg(all(test, unix))]
mod secret_fill_tests;
pub mod sidecar;
pub mod sidecar_failure;
#[cfg(test)]
mod sidecar_tests;
#[cfg(all(test, unix))]
mod surface_cause_tests;
mod swipe;
mod swipe_start;
#[cfg(all(test, unix))]
mod test_sidecar;
#[cfg(test)]
mod tests;
mod wait;
#[cfg(all(test, unix))]
mod wait_auth_tests;
#[cfg(all(test, unix))]
mod wait_sidecar_tests;
#[cfg(test)]
mod wait_stable_tests;
#[cfg(test)]
mod wait_tests;

pub use adapter::{
    DeviceDiscoveryReport, FillPlan, Goat2PhoneAdapter, Goat2PhoneConfig, Goat2PhoneRuntime,
    PauseSource, PlatformDiscoveryError, SwipeRequest, TAINT_CLEAR_REFUSED_CODE,
    command_payload_fingerprint, idempotency_key, select_preferred_device_id,
};
pub use adb_addr::{resolve_adb_server_addr, resolve_adb_server_addr_from};
pub use assertion::{AssertVerdict, ScreenAssertion};
pub use companion::{COMPANION_ID_PREFIX, CompanionDriverRegistrar, is_companion_id};
pub use cover::{CoverRecheck, FieldIdentity, RefoundField};
pub use device_tools::{
    DEFAULT_RECORD_MS, MAX_LOG_LINES, MAX_PHONE_FILE_BYTES, MAX_RECORD_MS, PhoneDeviceTools,
    PhoneSetting, PhoneToolCall, PhoneToolError, PhoneToolRequest, ScreenCheck, ToolFence,
};
pub use disconnect::{DISCONNECT_DIAGNOSTICS_FIELD, DisconnectCause};
pub use engine::{CommandEngine, MockPhoneDriver, default_sidecar_capabilities};
pub use guards::{
    ALLOW_FLAG_SECURE_ARG, ALLOW_SENSITIVE_APPS_ARG, ControlLockDenied, ControlLockLease,
    ControlLockState, ControlLockTable, CurtainEpoch, CurtainSnapshot, DEFAULT_ALLOWED_URL_SCHEMES,
    DEFAULT_SENSITIVE_PHONE_BUNDLE_PREFIXES, DEFAULT_SENSITIVE_PHONE_BUNDLES, DenylistPolicyGuard,
    EmergencyStopDeviceError, EmergencyStopReport, GOAT_APP_LINKS, HARD_BLOCKED_URL_SCHEMES,
    IMMUTABLE_PROTECTED_PHONE_BUNDLES, InMemorySecretProvider, InMemoryVault,
    LegacyProtectedAppsV1, MAX_BUNDLE_ID_LEN, MAX_CUSTOM_PROTECTED_APP_ENTRIES, MAX_OPEN_URL_BYTES,
    NeutralPolicyGuard, PROTECTED_APPS_SCHEMA_VERSION, PauseFence, PhoneGuardToggles, PixelGuard,
    PixelGuardConfig, PrivacyCurtainGate, PrivacyCurtainHold, ProtectedAppsConfig,
    ProtectedAppsMigrationResult, ResumeToken, SecretScopePolicy, SensitiveSurfaceLeak,
    SurfaceCause, TaintState, TaintTracker, UrlOpenPolicy, UrlValidationError, ValidatedOpenUrl,
    WaitAuthChallenge, WaitAuthController, WaitAuthIssue, WaitAuthRejection, WaitAuthResumed,
    detect_sensitive_surface_leak, is_hard_blocked_scheme, is_immutable_protected,
    migrate_protected_apps_once, normalize_bundle_id, relax_flag_secure, surface_cause,
    surface_field, validate_open_url,
};
pub use input_budget::{InputBudget, scope_input_budget, time_left as input_time_left};
pub use ios_diagnostics::{
    DDI_NOT_MOUNTED_CODE, DEVELOPER_MODE_DISABLED_CODE, DEVELOPER_MODE_REMEDIATION,
    is_ddi_not_mounted_code, is_developer_mode_disabled_code, is_developer_mode_disabled_error,
    is_developer_mode_disabled_text, parse_developer_mode_value,
};
pub use keyed_text::{TypedField, find_typed_text, keyed_pieces};
pub use pin::{
    ANDROID_DEX, ArchiveDescriptor, DARWIN_ARM64, LINUX_ARM64, LINUX_X86_64,
    RELEASE_DOWNLOAD_BASE_URL, RELEASE_TAG, RELEASES_REPO, SIDECAR_VERSION, WINDOWS_ARM64,
    WINDOWS_X86_64, archive_download_url, archive_for,
};
pub use protocol::{
    ActionEffect, ActionReceipt, BatchActionReceipt, BatchActionRequest, BoundingBox,
    ClipboardAction, ClipboardCapabilityScope, CommandReceipt, CommandTarget, CommandVerdict,
    DEFAULT_SCROLL_MAX_SWIPES, DEFAULT_SCROLL_MIN_VISIBLE_RATIO, DEFAULT_SCROLL_SPINNER_GRACE_MS,
    DEFAULT_SCROLL_STEP_RATIO, DeviceCapabilities, DeviceDescriptor, DigitizerEdge, DriverCommand,
    ElementRef, ExecutionJournal, FillSecretMode, ForegroundProbe, KEYBOARD_OCCLUDES_TARGET_CODE,
    KeyboardSummary, LiveInputEvent, LockStateReport, MAX_CLIPBOARD_BYTES, MAX_SCROLL_SWIPES,
    Observation, ObservationMedia, ObserveCapture, ObservedElement, Orientation, PhoneCommand,
    PhoneDriver, PhoneError, Platform, PolicyContext, PolicyDecision, PolicyGuard, ScrollDirection,
    ScrollMovement, ScrollUntilVisibleOptions, SecretAccessScope, SecretAliasMeta, SecretHandle,
    SecretProvider, SecretValue, SnapshotId, SwipeMotion, redact_secure_element_values,
};
pub use provision::{
    ANDROID_DEX_ENV, AUTO_INSTALL_ENV, DEV_BIN_ENV, LEGACY_DEV_BIN_ENV, ProvisionError,
    ProvisionOps, ProvisionRequest, ProvisionSource, ProvisionedSidecar, SystemProvisionOps,
    TargetPlatform, auto_install_enabled_from_env, auto_install_override_from_env, cache_dir_for,
    is_packaged_host, provision_sidecar, provision_sidecar_with_ops,
};
pub use refusal::{
    extract_driver_not_sent_code, extract_embedded_policy_subcode, is_transient_busy_code,
    recovery_next_step, secure_fill_refusal_code, sensitive_surface_refusal_code,
    transient_busy_code,
};
pub use sidecar::{
    GRACEFUL_SHUTDOWN_GRACE, MAX_UDS_LINE_BYTES, ObserveOptions, PhysicalIosSidecarHandle,
    SIDECAR_STDERR_RING_BYTES, SidecarCapabilities, SidecarConfig, SidecarDaemonProvider,
    SidecarTransport, StderrRingBuffer, UdsError, UdsRequest, UdsResponse,
    WIN32_ERROR_ACCESS_DENIED, WIN32_ERROR_ALREADY_EXISTS, WIN32_ERROR_FILE_NOT_FOUND,
    WIN32_ERROR_PIPE_BUSY, WINDOWS_PIPE_PREFIX, classify_windows_pipe_error,
    derive_windows_pipe_name, is_windows_pipe_busy, sanitize_launch_rejection_detail,
    sanitize_launch_rejection_reason,
};
pub use sidecar_failure::{SidecarFailure, SidecarFailureKind, classify_exit_before_ready};
pub use wait::{
    MAX_WAIT_CHANGING_NODES, MAX_WAIT_IGNORE_ENTRIES, WaitStableBounds, WaitStableChangingNode,
    WaitStableIgnore, wait_stable_receipt_is_clear, wait_stable_receipt_is_curtained,
};
