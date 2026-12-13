//! Layer-2 GOAT 2 phone automation sidecar client, SHA-256 provisioner, and hermetic
//! in-process guard/mock runtime for the standalone `agent-iphone` sidecar binary.
//!
//! Zero private Rust dependencies and zero `unsafe` code.

#![forbid(unsafe_code)]

mod adapter;
mod adapter_helpers;
#[cfg(all(test, unix))]
mod adapter_input_tests;
mod batch;
mod cover;
mod engine;
mod guards;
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
mod swipe;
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
    DeviceDiscoveryReport, Goat2PhoneAdapter, Goat2PhoneConfig, Goat2PhoneRuntime,
    PlatformDiscoveryError, SwipeRequest, select_preferred_device_id,
};
pub use cover::CoverRecheck;
pub use engine::{CommandEngine, MockPhoneDriver, default_sidecar_capabilities};
pub use guards::{
    ControlLockDenied, ControlLockLease, ControlLockState, ControlLockTable, CurtainSnapshot,
    DEFAULT_SENSITIVE_PHONE_BUNDLE_PREFIXES, DEFAULT_SENSITIVE_PHONE_BUNDLES, DenylistPolicyGuard,
    EmergencyStopDeviceError, EmergencyStopReport, InMemorySecretProvider, InMemoryVault,
    NeutralPolicyGuard, PixelGuard, PixelGuardConfig, PrivacyCurtainGate, PrivacyCurtainHold,
    ResumeToken, SecretScopePolicy, TaintState, TaintTracker, WaitAuthChallenge,
    WaitAuthController, WaitAuthIssue, WaitAuthRejection, WaitAuthResumed,
};
pub use pin::{
    ANDROID_DEX, ArchiveDescriptor, DARWIN_ARM64, LINUX_ARM64, LINUX_X86_64,
    RELEASE_DOWNLOAD_BASE_URL, RELEASE_TAG, RELEASES_REPO, SIDECAR_VERSION, WINDOWS_ARM64,
    WINDOWS_X86_64, archive_download_url, archive_for,
};
pub use protocol::{
    ActionEffect, ActionReceipt, BatchActionReceipt, BatchActionRequest, BoundingBox,
    CommandReceipt, CommandTarget, CommandVerdict, DeviceCapabilities, DeviceDescriptor,
    DigitizerEdge, DriverCommand, ElementRef, ExecutionJournal, FillSecretMode, LiveInputEvent,
    LockStateReport, Observation, ObservationMedia, ObserveCapture, ObservedElement, Orientation,
    PhoneCommand, PhoneDriver, PhoneError, Platform, PolicyContext, PolicyDecision, PolicyGuard,
    SecretAccessScope, SecretAliasMeta, SecretHandle, SecretProvider, SecretValue, SnapshotId,
    SwipeMotion, redact_secure_element_values,
};
pub use provision::{
    ANDROID_DEX_ENV, AUTO_INSTALL_ENV, DEV_BIN_ENV, LEGACY_DEV_BIN_ENV, ProvisionError,
    ProvisionOps, ProvisionRequest, ProvisionSource, ProvisionedSidecar, SystemProvisionOps,
    TargetPlatform, auto_install_enabled_from_env, auto_install_override_from_env, cache_dir_for,
    is_packaged_host, provision_sidecar, provision_sidecar_with_ops,
};
pub use refusal::secure_fill_refusal_code;
pub use sidecar::{
    MAX_UDS_LINE_BYTES, PhysicalIosSidecarHandle, SidecarCapabilities, SidecarConfig,
    SidecarDaemonProvider, SidecarTransport, UdsError, UdsRequest, UdsResponse,
};
pub use sidecar_failure::{SidecarFailure, SidecarFailureKind};
pub use wait::{wait_stable_receipt_is_clear, wait_stable_receipt_is_curtained};
