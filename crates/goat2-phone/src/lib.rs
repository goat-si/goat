//! Layer-2 GOAT 2 phone automation adapter over `lidge-jun/agent-iphone`.
//!
//! Provides a thread-safe [`Goat2PhoneAdapter`] (aliased as [`Goat2PhoneRuntime`])
//! coordinating [`phone_daemon::CommandEngine`], [`phone_daemon::PrivacyCurtainGate`],
//! [`phone_ios::PhysicalIosDriver`], [`phone_sim::SimDriver`],
//! [`phone_android::AndroidDriver`], and [`phone_vision::VisionPipeline`].
//!
//! Zero `idevice::*` wire types are exposed through this crate.

mod adapter;
mod swipe;
#[cfg(test)]
mod tests;

pub use adapter::{
    DeviceDiscoveryReport, Goat2PhoneAdapter, Goat2PhoneConfig, Goat2PhoneRuntime,
    PlatformDiscoveryError, SwipeRequest,
};

pub use phone_android::{AndroidDriver, AndroidDriverConfig};
pub use phone_daemon::engine::{CommandEngine, CommandTarget};
pub use phone_daemon::{
    ControlLockDenied, ControlLockLease, ControlLockState, ControlLockTable,
    EmergencyStopDeviceError, EmergencyStopReport, InMemorySecretProvider, MockPhoneDriver,
    PrivacyCurtainGate, PrivacyCurtainHold, default_ocr_provider,
};
pub use phone_guards::{
    InMemoryVault, NeutralPolicyGuard, PixelGuard, SecretScopePolicy, WaitAuthChallenge,
    WaitAuthIssue,
};
pub use phone_ios::{IosDriverConfig, PhysicalIosDriver};
pub use phone_protocol::{
    ActionEffect, ActionReceipt, BatchActionReceipt, BatchActionRequest, BoundingBox,
    CommandReceipt, CommandVerdict, DeviceCapabilities, DeviceDescriptor, DigitizerEdge,
    DriverCommand, ElementRef, ExecutionJournal, FillSecretMode, LiveInputEvent, LockStateReport,
    Observation, ObservationMedia, ObservedElement, Orientation, PhoneCommand, PhoneDriver,
    PhoneError, Platform, PolicyContext, PolicyDecision, PolicyGuard, SecretAccessScope,
    SecretAliasMeta, SecretHandle, SecretProvider, SecretValue, SnapshotId, SwipeMotion,
};
pub use phone_sim::{SimDriver, SimDriverConfig};
pub use phone_vision::{OcrProvider, VisionPipeline};
