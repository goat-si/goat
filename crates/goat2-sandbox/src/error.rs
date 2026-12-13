//! Error types for sandbox policy validation, compilation, and enforcement.

use std::io;
use thiserror::Error;

/// Fail-closed error type returned by sandbox policy parsing, validation,
/// profile compilation, and OS-level enforcement.
#[derive(Debug, Error)]
pub enum SandboxError {
    /// Policy schema version does not match [`crate::POLICY_VERSION`].
    #[error("unsupported sandbox policy version {actual} (expected {expected})")]
    UnsupportedVersion { expected: u32, actual: u32 },

    /// Raw policy payload exceeded [`crate::MAX_POLICY_BYTES`].
    #[error("sandbox policy payload of {actual} bytes exceeds limit of {limit} bytes")]
    PolicyTooLarge { limit: usize, actual: usize },

    /// Policy JSON failed to deserialize (including unknown fields).
    #[error("failed to parse sandbox policy JSON: {0}")]
    PolicyParse(String),

    /// A filesystem path in the policy violated safety invariants.
    #[error("invalid path in `{field}` ({path:?}): {reason}")]
    InvalidPath {
        field: &'static str,
        path: String,
        reason: &'static str,
    },

    /// Network policy configuration is invalid or unsafe.
    #[error("invalid network policy: {0}")]
    InvalidNetworkPolicy(String),

    /// Environment variable key is malformed or forbidden.
    #[error("invalid environment key {key:?}: {reason}")]
    InvalidEnvKey { key: String, reason: &'static str },

    /// Environment variable value is malformed.
    #[error("invalid environment value for key {key:?}: {reason}")]
    InvalidEnvValue { key: String, reason: &'static str },

    /// Resource limit configuration is invalid.
    #[error("invalid resource limit `{field}`: {reason}")]
    InvalidResourceLimit {
        field: &'static str,
        reason: &'static str,
    },

    /// Policy file descriptor number is invalid or unusable.
    #[error("invalid policy file descriptor: {0}")]
    InvalidPolicyFd(i32),

    /// Input string cannot be safely represented in a Seatbelt SBPL expression.
    #[error("cannot encode string for Seatbelt profile: {0}")]
    SbplEscapeError(String),

    /// Current operating system or architecture is unsupported for enforcement.
    #[error("sandbox enforcement is unsupported on this platform: {0}")]
    PlatformUnsupported(&'static str),

    /// OS sandbox or resource-limit enforcement failed.
    #[error("sandbox enforcement failed at `{stage}`: {detail}")]
    EnforcementFailed { stage: &'static str, detail: String },

    /// POSIX exec hijacking check rejected an unsafe executable or `PATH`.
    #[error("POSIX exec hijacking blocked: {detail}")]
    ExecHijackBlocked { detail: String },

    /// Immutable safety gate rejected an attempt to weaken or bypass security controls.
    #[error("immutable safety gate denied ({invariant}): {detail}")]
    SafetyGateDenied {
        invariant: &'static str,
        detail: String,
    },

    /// Low-level I/O error during policy loading or sandbox setup.
    #[error("sandbox I/O error at `{stage}`: {source}")]
    Io {
        stage: &'static str,
        #[source]
        source: io::Error,
    },
}
