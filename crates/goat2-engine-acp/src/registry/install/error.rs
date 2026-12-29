//! What a failed install reports.

use std::fmt;
use std::io;

use super::super::contracts::{
    AcpRegistryOperationError, AcpRegistryOperationErrorReason as Reason,
};

/// v1 `AcpRegistrySupport.ts:209-217` `AcpRegistryError`: a reason and the user-facing detail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryError {
    pub reason: Reason,
    pub detail: String,
}

impl RegistryError {
    pub fn new(reason: Reason, detail: impl Into<String>) -> Self {
        Self {
            reason,
            detail: detail.into(),
        }
    }
    /// The install itself failed.
    pub(super) fn install_failed(detail: impl Into<String>) -> Self {
        Self::new(Reason::InstallFailed, detail)
    }
    /// The archive is not one GOAT may install.
    pub(super) fn archive_invalid(detail: impl Into<String>) -> Self {
        Self::new(Reason::ArchiveInvalid, detail)
    }
    /// v1 `AcpRegistrySupport.ts:219-225`.
    pub fn to_operation_error(&self) -> AcpRegistryOperationError {
        AcpRegistryOperationError {
            reason: self.reason,
            message: self.detail.clone(),
            auth_methods: None,
            auth_action: None,
        }
    }
}

impl fmt::Display for RegistryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.detail)
    }
}

impl std::error::Error for RegistryError {}

/// A registry error, or an unexpected failure the caller names (v1's
/// `isAcpRegistryError(cause) ? cause : new AcpRegistryError(...)` pattern).
#[derive(Debug)]
pub(crate) enum Fault {
    Registry(RegistryError),
    Other,
}

impl From<RegistryError> for Fault {
    fn from(e: RegistryError) -> Self {
        Self::Registry(e)
    }
}

impl From<io::Error> for Fault {
    fn from(_: io::Error) -> Self {
        Self::Other
    }
}

pub(crate) trait OrRegistry<T> {
    fn or_registry(self, reason: Reason, detail: impl Into<String>) -> Result<T, RegistryError>;
}

impl<T> OrRegistry<T> for Result<T, Fault> {
    fn or_registry(self, reason: Reason, detail: impl Into<String>) -> Result<T, RegistryError> {
        self.map_err(|f| match f {
            Fault::Registry(e) => e,
            Fault::Other => RegistryError::new(reason, detail),
        })
    }
}
