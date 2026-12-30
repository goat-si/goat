//! Non-retryable MCP errors. Keep the specific reason at the call site for keyed replay.
use crate::api::{ErrorCode, SurfaceResult};

pub(crate) use goat2_host_ports::mcp::control_extended::invalid_params;

pub(crate) fn invalid(reason: &'static str, message: impl Into<String>) -> SurfaceResult {
    SurfaceResult::err(ErrorCode::InvalidRequest, reason, message, false)
}

pub(crate) fn denied(reason: &'static str, message: impl Into<String>) -> SurfaceResult {
    SurfaceResult::err(ErrorCode::PermissionDenied, reason, message, false)
}

pub(crate) fn precondition(reason: &'static str, message: impl Into<String>) -> SurfaceResult {
    SurfaceResult::err(ErrorCode::FailedPrecondition, reason, message, false)
}

pub(crate) fn not_found(reason: &'static str, message: impl Into<String>) -> SurfaceResult {
    SurfaceResult::err(ErrorCode::NotFound, reason, message, false)
}

pub(crate) fn internal(reason: &'static str, message: impl Into<String>) -> SurfaceResult {
    SurfaceResult::err(ErrorCode::Internal, reason, message, false)
}

pub(crate) fn unavailable(reason: &'static str, message: impl Into<String>) -> SurfaceResult {
    SurfaceResult::err(ErrorCode::Unavailable, reason, message, false)
}

pub(crate) fn conflict(reason: &'static str, message: impl Into<String>) -> SurfaceResult {
    SurfaceResult::err(ErrorCode::Conflict, reason, message, false)
}
