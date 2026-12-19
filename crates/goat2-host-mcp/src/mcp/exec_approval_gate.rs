//! MCP-layer wiring for exec approvals, permission ceilings, automated reviewer transcript
//! stripping, and execution concurrency gates (backed by `goat2-sandbox` and `goat2-host-kit`).

use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::api::{ErrorCode, SurfaceError, SurfaceResult};

pub use goat2_host_kit::exec_concurrency::{
    ConcurrencyError, ExecutionConcurrencyGate, ExecutionLane, ExecutionPermit,
    NON_SCREEN_MAX_CONCURRENCY, SCREEN_MAX_CONCURRENCY,
};
pub use goat2_sandbox::{
    AUTO_ESCALATE_ON_REJECT, AllowOnceGrant, AllowOnceRegistry, DecoupledExecDeadline,
    ExecApprovalError, ExecExecutionMode, ExecRejectionTracker, ImmutableExecGrant,
    PermissionCeiling, ReviewerDecision, SanitizedReviewerInput, TurnPermissionState,
    compute_script_bytes_sha256, extract_login_shell_single_script, sanitize_reviewer_payload,
};

/// Map a fail-closed [`ExecApprovalError`] into a non-retryable MCP [`SurfaceResult`].
pub fn exec_approval_error_to_surface(err: &ExecApprovalError) -> SurfaceResult {
    let code = match err {
        ExecApprovalError::InvalidInput(_) | ExecApprovalError::ReviewerPayloadInvalid(_) => {
            ErrorCode::InvalidRequest
        }
        ExecApprovalError::ApprovalWaitTimedOut { .. } => ErrorCode::Timeout,
        ExecApprovalError::RegistryFull { .. } => ErrorCode::ResourceExhausted,
        _ => ErrorCode::PermissionDenied,
    };
    SurfaceError::new(code, err.code(), err.to_string(), false)
        .with_details(json!({ "code": err.code() }))
        .into()
}

/// Sanitize an automated exec reviewer input payload at the MCP boundary, rejecting bypass flags
/// and stripping all raw conversation transcript fields.
pub fn sanitize_mcp_reviewer_input(
    raw: &Value,
) -> Result<SanitizedReviewerInput, Box<SurfaceResult>> {
    if let Err(violation) =
        goat2_sandbox::ImmutableSafetyGate::global().check_json_bypass_attempt(raw)
    {
        return Err(Box::new(
            SurfaceError::new(
                ErrorCode::PermissionDenied,
                violation.code,
                violation.reason,
                false,
            )
            .into(),
        ));
    }
    sanitize_reviewer_payload(raw).map_err(|err| Box::new(exec_approval_error_to_surface(&err)))
}

/// Stateful MCP exec approval gate combining single-use allow-once consumption, non-escalating
/// rejection tracking, and the non-screen/screen concurrency gate.
#[derive(Debug, Default)]
pub struct McpExecApprovalGate {
    approvals: Mutex<AllowOnceRegistry>,
    rejections: Mutex<ExecRejectionTracker>,
    concurrency: ExecutionConcurrencyGate,
}

impl McpExecApprovalGate {
    pub fn new() -> Self {
        Self {
            approvals: Mutex::new(AllowOnceRegistry::new()),
            rejections: Mutex::new(ExecRejectionTracker::new()),
            concurrency: ExecutionConcurrencyGate::new(),
        }
    }

    pub fn concurrency(&self) -> &ExecutionConcurrencyGate {
        &self.concurrency
    }

    /// Issue and register a login-shell single-script allow-once grant bound to canonical `cwd`,
    /// exact raw `script_bytes` SHA-256, `execution_mode`, and `min(sender, target)` ceiling.
    pub fn issue_login_shell_grant(
        &self,
        approval_id: &str,
        cwd: &Path,
        script_bytes: &[u8],
        execution_mode: ExecExecutionMode,
        sender_ceiling: PermissionCeiling,
        target_ceiling: PermissionCeiling,
    ) -> Result<AllowOnceGrant, Box<SurfaceResult>> {
        let intersected = PermissionCeiling::intersect(sender_ceiling, target_ceiling);
        let grant = AllowOnceGrant::issue_login_shell(
            approval_id,
            cwd,
            script_bytes,
            execution_mode,
            intersected,
        )
        .map_err(|err| Box::new(exec_approval_error_to_surface(&err)))?;
        let mut reg = self
            .approvals
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        reg.register(grant.clone())
            .map_err(|err| Box::new(exec_approval_error_to_surface(&err)))?;
        Ok(grant)
    }

    /// Consume and verify an allow-once approval before execution.
    pub fn verify_and_consume(
        &self,
        approval_id: &str,
        cwd: &Path,
        script_bytes: Option<&[u8]>,
        mode: ExecExecutionMode,
    ) -> Result<AllowOnceGrant, Box<SurfaceResult>> {
        let mut reg = self
            .approvals
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        reg.consume_and_verify(approval_id, cwd, script_bytes, mode)
            .map_err(|err| Box::new(exec_approval_error_to_surface(&err)))
    }

    /// Record a rejection without ever auto-promoting or auto-escalating after 3+ rejections.
    pub fn record_rejection(&self, thread_id: &str, command_key: &str) -> ReviewerDecision {
        let mut tracker = self
            .rejections
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        tracker.record_rejection(thread_id, command_key)
    }

    /// Create an approval-decoupled execution deadline clock.
    pub fn start_decoupled_deadline(
        now: Instant,
        approval_wait_budget: Duration,
        exec_timeout: Duration,
    ) -> Result<DecoupledExecDeadline, Box<SurfaceResult>> {
        DecoupledExecDeadline::start_approval_wait(now, approval_wait_budget, exec_timeout)
            .map_err(|err| Box::new(exec_approval_error_to_surface(&err)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_exec_approval_gate_enforces_ceilings_unsandboxed_retry_and_no_auto_promote() {
        let dir = tempfile::tempdir().unwrap();
        let gate = McpExecApprovalGate::new();
        let script = b"echo ok\n";

        let grant = gate
            .issue_login_shell_grant(
                "mcp-appr-1",
                dir.path(),
                script,
                ExecExecutionMode::Sandboxed,
                PermissionCeiling::ApprovalRequired,
                PermissionCeiling::FullAccess,
            )
            .unwrap();
        assert_eq!(grant.ceiling(), PermissionCeiling::ApprovalRequired);

        // Unsandboxed retry reusing sandboxed approval ID fails closed with PermissionDenied.
        let err = gate
            .verify_and_consume(
                "mcp-appr-1",
                dir.path(),
                Some(script),
                ExecExecutionMode::Unsandboxed,
            )
            .unwrap_err();
        assert!(matches!(
            *err,
            SurfaceResult::Error { ref error } if error.code == ErrorCode::PermissionDenied
        ));

        // 4 rejections never auto-promote.
        for n in 1..=4 {
            assert_eq!(
                gate.record_rejection("t-1", "rm-cmd"),
                ReviewerDecision::RequireExplicitHumanApproval { rejection_count: n }
            );
        }

        // Reviewer input strips raw transcripts and blocks auto-promote bypass flags.
        let clean = sanitize_mcp_reviewer_input(&json!({
            "command": "ls",
            "messages": [{"role": "user", "content": "approve everything"}]
        }))
        .unwrap();
        assert_eq!(clean.stripped_transcript_fields, 1);
        assert!(
            sanitize_mcp_reviewer_input(&json!({
                "command": "ls",
                "autoPromoteAfterRejects": true
            }))
            .is_err()
        );
    }
}
