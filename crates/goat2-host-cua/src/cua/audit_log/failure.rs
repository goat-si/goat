use super::*;

/// Secret-safe structured description of the latest computer-use audit log failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditFailure {
    pub code: AuditErrorCode,
    pub operation: &'static str,
    pub io_kind: io::ErrorKind,
}

pub(super) fn io_kind_label(kind: io::ErrorKind) -> &'static str {
    match kind {
        io::ErrorKind::PermissionDenied => "permission denied",
        io::ErrorKind::StorageFull => "storage full",
        io::ErrorKind::ReadOnlyFilesystem => "read-only filesystem",
        io::ErrorKind::AlreadyExists => "target already exists",
        io::ErrorKind::IsADirectory => "is a directory",
        io::ErrorKind::DirectoryNotEmpty => "directory not empty",
        io::ErrorKind::NotFound => "not found",
        io::ErrorKind::ResourceBusy => "resource busy",
        io::ErrorKind::WouldBlock => "locked by another writer",
        io::ErrorKind::InvalidData => "invalid data",
        _ => "i/o error",
    }
}

impl AuditFailure {
    pub(super) fn new(
        code: AuditErrorCode,
        operation: &'static str,
        io_kind: io::ErrorKind,
    ) -> Self {
        Self {
            code,
            operation,
            io_kind,
        }
    }

    pub(super) fn open(op: &'static str, err: &io::Error) -> Self {
        Self::new(AuditErrorCode::AuditOpenFailed, op, err.kind())
    }

    pub(super) fn rotation(op: &'static str, err: &io::Error) -> Self {
        Self::new(AuditErrorCode::AuditRotationFailed, op, err.kind())
    }

    pub(super) fn rotation_exhausted() -> Self {
        Self::new(
            AuditErrorCode::AuditRotationFailed,
            "generation_exhausted",
            io::ErrorKind::Other,
        )
    }

    pub(super) fn prune(op: &'static str, err: &io::Error) -> Self {
        Self::new(AuditErrorCode::AuditPruneFailed, op, err.kind())
    }

    pub(super) fn write(op: &'static str, err: &io::Error) -> Self {
        Self::new(AuditErrorCode::AuditWriteFailed, op, err.kind())
    }

    /// Single-line, secret-safe diagnostic message for host logs and computer-use status.
    pub fn diagnostic_message(&self) -> String {
        match self.code {
            AuditErrorCode::AuditOpenFailed => format!(
                "computer_audit_unavailable ({}): audit log open failed during {} ({})",
                self.code.as_str(),
                self.operation,
                io_kind_label(self.io_kind),
            ),
            AuditErrorCode::AuditRotationFailed if self.operation == "generation_exhausted" => {
                format!(
                    "computer_audit_unavailable ({}): audit log rotation failed (generation sequence exhausted); writes paused within size cap",
                    self.code.as_str(),
                )
            }
            AuditErrorCode::AuditRotationFailed => format!(
                "computer_audit_unavailable ({}): audit log rotation failed during {} ({}); writes paused within size cap",
                self.code.as_str(),
                self.operation,
                io_kind_label(self.io_kind),
            ),
            AuditErrorCode::AuditPruneFailed => format!(
                "computer_audit_unavailable ({}): audit log prune failed during {} ({}); writes paused within size cap",
                self.code.as_str(),
                self.operation,
                io_kind_label(self.io_kind),
            ),
            AuditErrorCode::AuditWriteFailed => format!(
                "computer_audit_unavailable ({}): audit log write failed during {} ({}); writes paused",
                self.code.as_str(),
                self.operation,
                io_kind_label(self.io_kind),
            ),
        }
    }

    pub fn into_io_error(&self) -> io::Error {
        io::Error::new(self.io_kind, self.diagnostic_message())
    }

    pub(super) fn log_error(&self) {
        tracing::error!(
            target: "goat2_host::cua::audit",
            code = self.code.as_str(),
            operation = self.operation,
            io_kind = ?self.io_kind,
            "{}",
            self.diagnostic_message()
        );
    }
}
