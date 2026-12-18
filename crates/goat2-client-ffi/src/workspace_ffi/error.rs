//! Error taxonomy and foreign wake-signal listener for `M1-D` (`WorkspaceHandle`).

use goat2_client_core::workspace::WorkspaceError;

/// Fallible error surface for `WorkspaceHandle` exported to Swift and Kotlin.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiWorkspaceError {
    #[error("invalid workspace query `{field}`: {reason}")]
    InvalidQuery { field: String, reason: String },
    #[error("workspace item `{id}` was not found")]
    NotFound { id: String },
    #[error("stale base revision for `{scope}`: expected {expected_base}, got {got_base}")]
    StaleBase {
        scope: String,
        expected_base: u64,
        got_base: u64,
    },
    #[error("batch of {count} items exceeds maximum of {max}")]
    BatchTooLarge { count: u64, max: u64 },
    #[error("a workspace change listener is already subscribed")]
    ChangeListenerTaken,
    #[error("workspace contract error: {reason}")]
    Contract { reason: String },
    #[error("workspace handle stopped after an internal panic; rebuild and resync")]
    Poisoned,
    #[error("workspace internal error: {reason}")]
    Internal { reason: String },
}

impl From<WorkspaceError> for FfiWorkspaceError {
    fn from(error: WorkspaceError) -> Self {
        match error {
            WorkspaceError::InvalidQuery { field, reason } => Self::InvalidQuery { field, reason },
            WorkspaceError::NotFound { id } => Self::NotFound { id },
            WorkspaceError::StaleBase {
                scope,
                expected_base,
                got_base,
            } => Self::StaleBase {
                scope,
                expected_base,
                got_base,
            },
            WorkspaceError::Contract(inner) => Self::Contract {
                reason: inner.to_string(),
            },
        }
    }
}

/// Error returned by a foreign Swift/Kotlin [`WorkspaceChangeListener`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiWorkspaceListenerError {
    #[error("workspace listener failed: {reason}")]
    Failed { reason: String },
}

impl From<uniffi::UnexpectedUniFFICallbackError> for FfiWorkspaceListenerError {
    fn from(_error: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Failed {
            reason: "foreign listener raised an unexpected exception".to_owned(),
        }
    }
}

/// Lock-free wake-up signal delivered once per drain cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiWorkspaceChangeSignal {
    pub revision: u64,
    pub pending_changes: u64,
}

/// Foreign Swift 6 / Kotlin JNA consumer of the workspace pull-drain queue.
///
/// Calls arrive unlocked so listeners may safely schedule or call `drain_changes` without
/// deadlocking. Throwing or panicking re-arms the wake signal and increments `listener_failures`.
#[uniffi::export(foreign)]
pub trait WorkspaceChangeListener: Send + Sync {
    fn on_changes_available(
        &self,
        signal: FfiWorkspaceChangeSignal,
    ) -> Result<(), FfiWorkspaceListenerError>;
}
