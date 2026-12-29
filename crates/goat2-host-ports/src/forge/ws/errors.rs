//! Wire error mappings for forge and git WebSocket commands and reads.

use goat2_contracts::{AgentSurfaceErrorCode, CommandError};

use super::super::ForgeError;
use super::super::host::{ForgeHostError, GitRunActionError, PullRequestListError};
use super::ForgeReadRequest;
use crate::api::{Reason, command_error};

/// Map [`ForgeHostError`] to a wire [`CommandError`] (v1 `AgentSurfaceError` shape).
pub fn map_forge_error(err: ForgeHostError) -> CommandError {
    match err {
        ForgeHostError::InvalidRequest(msg) => command_error(Reason::InvalidRequest, msg),
        ForgeHostError::Precondition(msg) => CommandError {
            code: AgentSurfaceErrorCode::FailedPrecondition,
            reason: "failed_precondition".to_owned(),
            message: msg,
            retryable: false,
            details: None,
        },
        ForgeHostError::RetryablePrecondition(msg) => CommandError {
            code: AgentSurfaceErrorCode::FailedPrecondition,
            reason: "failed_precondition".to_owned(),
            message: msg,
            retryable: true,
            details: None,
        },
        ForgeHostError::NotFound(msg) => CommandError {
            code: AgentSurfaceErrorCode::NotFound,
            reason: "not_found".to_owned(),
            message: msg,
            retryable: false,
            details: None,
        },
        ForgeHostError::NotAllowed(msg) => command_error(Reason::NotAllowed, msg),
        ForgeHostError::Unavailable(msg) => command_error(Reason::NotAvailable, msg),
        ForgeHostError::Disabled(msg) => {
            let mut error = command_error(Reason::NotAvailable, msg);
            error.reason = "forge_disabled".into();
            error
        }
        ForgeHostError::RateLimited { retry_at } => CommandError {
            code: AgentSurfaceErrorCode::ResourceExhausted,
            reason: "rate_limited".into(),
            message: "Forge rate limit reached".into(),
            retryable: true,
            details: retry_at.map(|n| serde_json::json!({"retryAt":n})),
        },
        ForgeHostError::Busy(msg) => CommandError {
            code: AgentSurfaceErrorCode::ResourceExhausted,
            reason: "busy".to_owned(),
            message: msg,
            retryable: true,
            details: None,
        },
        ForgeHostError::Timeout(msg) => CommandError {
            code: AgentSurfaceErrorCode::Timeout,
            reason: "timeout".to_owned(),
            message: msg,
            retryable: true,
            details: None,
        },
        ForgeHostError::Failed(msg) => command_error(Reason::Internal, msg),
        ForgeHostError::PartialRerunUnknown { accepted_runs } => {
            let mut error = command_error(Reason::UnknownOutcome, "The rerun outcome is unknown.");
            error.retryable = false;
            error.details = Some(serde_json::json!({"acceptedRuns": accepted_runs}));
            error
        }
        ForgeHostError::Partial { message, recovery } => CommandError {
            code: AgentSurfaceErrorCode::FailedPrecondition,
            reason: "partial_checkout".into(),
            message: if recovery.is_empty() {
                message
            } else {
                format!("{message} {}", recovery.join(" "))
            },
            retryable: false,
            details: Some(serde_json::json!({"partial": true, "recovery": recovery})),
        },
    }
}

pub(super) fn map_list_error(err: PullRequestListError) -> CommandError {
    let err = match err {
        PullRequestListError::ChosenAccount(message) => {
            return CommandError {
                code: AgentSurfaceErrorCode::Unauthenticated,
                reason: "authentication_required".into(),
                message,
                retryable: false,
                details: None,
            };
        }
        PullRequestListError::Forge(error) => error,
    };
    match err {
        ForgeError::PayloadTooLarge => CommandError {
            code: AgentSurfaceErrorCode::InvalidRequest,
            reason: "payload_too_large".into(),
            message: "Pull request list is too large; narrow it with filters.".into(),
            retryable: false,
            details: None,
        },
        ForgeError::BadRequest => CommandError {
            code: AgentSurfaceErrorCode::InvalidRequest,
            reason: "bad_request".into(),
            message: "Invalid pull request list request.".into(),
            retryable: false,
            details: None,
        },
        ForgeError::Unauthenticated => CommandError {
            code: AgentSurfaceErrorCode::Unauthenticated,
            reason: "authentication_required".into(),
            message: "Forge authentication required. Sign in with `gh auth login` on this host (or set GH_TOKEN), then retry.".into(),
            retryable: false,
            details: None,
        },
        ForgeError::Forbidden => CommandError {
            code: AgentSurfaceErrorCode::PermissionDenied,
            reason: "forbidden".into(),
            message: "Forge access forbidden".into(),
            retryable: false,
            details: None,
        },
        ForgeError::NoRepository => CommandError {
            code: AgentSurfaceErrorCode::Unavailable,
            reason: "no_repository".into(),
            message: "No supported repository origin found.".into(),
            retryable: false,
            details: None,
        },
        other => map_forge_error(other.into()),
    }
}

/// Map [`GitRunActionError`] to a wire [`CommandError`], preserving `completed` step details on
/// partial failure after repository mutation.
pub fn map_git_action_error(err: GitRunActionError) -> CommandError {
    let mut mapped = map_forge_error(err.error);
    if err.completed.is_some() {
        mapped.details = err.completed;
    }
    mapped
}

/// Shared local and peer mapping when no forge coordinator is available.
pub fn missing_forge_error(request: &ForgeReadRequest) -> CommandError {
    if matches!(
        request,
        ForgeReadRequest::PullRequestList { .. }
            | ForgeReadRequest::PullRequestSearch { .. }
            | ForgeReadRequest::PullRequestGet { .. }
            | ForgeReadRequest::PrRead { .. }
            | ForgeReadRequest::PrWriteRead(..)
            | ForgeReadRequest::ThreadPullRequest { .. }
    ) {
        map_forge_error(ForgeHostError::Disabled(
            "forge service is not configured on this host".into(),
        ))
    } else {
        command_error(Reason::NotAvailable, "forge is not available on this host")
    }
}
