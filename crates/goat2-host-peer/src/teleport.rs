//! Peer wire contract, capability negotiation, and fail-closed split-brain outcome
//! classification for agent-initiated workspace teleport and cross-project thread move.

use goat2_contracts::{ClientFrame, MachineRef, ProjectId, ThreadId};
use goat2_host_api::{ErrorCode, SurfaceResult};
use serde::{Deserialize, Serialize};

use crate::peer::{MESH_CAP_UI_OFFLOAD, MESH_CAP_UI_SET_PROJECT};

/// Maximum UTF-8 byte length of a `--continue-with` handoff note on the peer wire.
pub const TELEPORT_MAX_CONTINUE_WITH_BYTES: usize = 16 * 1024;
/// Minimum grace shutdown window in seconds.
pub const TELEPORT_MIN_GRACE_SECS: u64 = 1;
/// Maximum grace shutdown window in seconds.
pub const TELEPORT_MAX_GRACE_SECS: u64 = 300;

/// Peer wire validation errors (fail-closed).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{code}: {message}")]
pub struct TeleportWireError {
    pub code: &'static str,
    pub message: String,
}

impl TeleportWireError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

/// Closed wire request for a confirmation-gated workspace teleport between peers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TeleportWireRequest {
    pub teleport_id: String,
    pub thread_id: ThreadId,
    pub source_node_id: String,
    pub target_node_id: String,
    /// Must be explicitly `true`; absent or `false` is refused fail-closed.
    #[serde(default)]
    pub confirm: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continue_with: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grace_shutdown_secs: Option<u64>,
}

fn valid_wire_id(raw: &str) -> bool {
    let trimmed = raw.trim();
    !trimmed.is_empty() && trimmed.len() <= 256 && !trimmed.chars().any(char::is_control)
}

impl TeleportWireRequest {
    /// Fail-closed validation of confirmation, identifiers, `--continue-with` note, and grace window.
    pub fn validate(&self) -> Result<(), TeleportWireError> {
        if !self.confirm {
            return Err(TeleportWireError::new(
                "teleport_unconfirmed",
                "Workspace teleport wire request requires confirm=true; refused fail-closed.",
            ));
        }
        if !valid_wire_id(&self.teleport_id)
            || !valid_wire_id(self.thread_id.as_str())
            || !valid_wire_id(&self.source_node_id)
            || !valid_wire_id(&self.target_node_id)
        {
            return Err(TeleportWireError::new(
                "invalid_teleport_request",
                "teleportId, threadId, sourceNodeId, and targetNodeId must be non-empty printable identifiers.",
            ));
        }
        if self.source_node_id == self.target_node_id {
            return Err(TeleportWireError::new(
                "invalid_teleport_request",
                "sourceNodeId and targetNodeId must be distinct peers.",
            ));
        }
        if let Some(note) = &self.continue_with {
            let trimmed = note.trim();
            if trimmed.is_empty() || trimmed.len() > TELEPORT_MAX_CONTINUE_WITH_BYTES {
                return Err(TeleportWireError::new(
                    "invalid_continue_with",
                    format!(
                        "continueWith must be 1..={TELEPORT_MAX_CONTINUE_WITH_BYTES} non-empty UTF-8 bytes."
                    ),
                ));
            }
            if trimmed
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
            {
                return Err(TeleportWireError::new(
                    "invalid_continue_with",
                    "continueWith must not contain non-whitespace control characters.",
                ));
            }
        }
        if let Some(secs) = self.grace_shutdown_secs
            && !(TELEPORT_MIN_GRACE_SECS..=TELEPORT_MAX_GRACE_SECS).contains(&secs)
        {
            return Err(TeleportWireError::new(
                "invalid_teleport_request",
                format!(
                    "graceShutdownSecs must be within {TELEPORT_MIN_GRACE_SECS}..={TELEPORT_MAX_GRACE_SECS}."
                ),
            ));
        }
        Ok(())
    }

    /// Converts a validated wire request into a `ClientFrame::OffloadThread` command frame.
    pub fn to_offload_frame(
        &self,
        req_id: impl Into<String>,
        client_request_id: impl Into<String>,
        machine: Option<MachineRef>,
    ) -> Result<ClientFrame, TeleportWireError> {
        self.validate()?;
        Ok(ClientFrame::OffloadThread {
            req_id: req_id.into(),
            client_request_id: client_request_id.into(),
            thread_id: self.thread_id.clone(),
            machine,
            source_node_id: self.source_node_id.clone(),
            target_node_id: Some(self.target_node_id.clone()),
            abandon: None,
        })
    }
}

/// Post-dispatch classification of a destination peer reply.
/// Any ambiguous/transport-dropped reply maps fail-closed to `UnknownReconciliationRequired`
/// with `source_archived: true` and `auto_resume_prohibited: true`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "status",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum TeleportWireOutcome {
    Completed {
        destination_thread_id: ThreadId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        destination_worktree: Option<String>,
    },
    RefusedBeforeStart {
        code: String,
        message: String,
    },
    UnknownReconciliationRequired {
        dispatch_request_id: String,
        source_archived: bool,
        auto_resume_prohibited: bool,
        reason: String,
    },
}

impl TeleportWireOutcome {
    /// Returns true if the source host MUST NOT auto-resume or restart execution.
    pub fn prohibits_source_auto_resume(&self) -> bool {
        matches!(
            self,
            Self::Completed { .. } | Self::UnknownReconciliationRequired { .. }
        )
    }
}

/// Strictly allowlisted error codes that prove the destination host rejected the request BEFORE
/// starting execution. Every other code (`UnknownOutcome`, `Timeout`, `Unavailable`, `Internal`,
/// `Cancelled`, `Expired`, `ResourceExhausted`, etc.) fails closed as unknown.
fn is_definite_pre_start_refusal(code: ErrorCode, reason: &str) -> bool {
    let definite_code = matches!(
        code,
        ErrorCode::InvalidRequest
            | ErrorCode::PermissionDenied
            | ErrorCode::FailedPrecondition
            | ErrorCode::Conflict
            | ErrorCode::NotFound
    );
    let ambiguous_reason = matches!(
        reason,
        "" | "unknown_outcome"
            | "timeout"
            | "connection_closed"
            | "connection_error"
            | "transport_error"
            | "internal"
            | "cancelled"
            | "expired"
    );
    definite_code && !ambiguous_reason
}

/// Classifies a peer RPC reply received AFTER the destination dispatch was placed on the wire.
/// Only strictly allowlisted pre-start refusals clear the guard; every ambiguous, internal,
/// cancelled, timeout, unavailable, or missing-threadId reply fails closed into
/// [`TeleportWireOutcome::UnknownReconciliationRequired`].
pub fn classify_post_dispatch_surface_result(
    dispatch_request_id: &str,
    result: &SurfaceResult,
) -> TeleportWireOutcome {
    match result {
        SurfaceResult::Ok { value, .. } => {
            let thread_id = value
                .get("threadId")
                .or_else(|| value.get("newThreadId"))
                .and_then(serde_json::Value::as_str)
                .filter(|s| valid_wire_id(s));
            match thread_id {
                Some(id) => TeleportWireOutcome::Completed {
                    destination_thread_id: ThreadId::new(id),
                    destination_worktree: value
                        .get("worktreePath")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned),
                },
                None => TeleportWireOutcome::UnknownReconciliationRequired {
                    dispatch_request_id: dispatch_request_id.to_owned(),
                    source_archived: true,
                    auto_resume_prohibited: true,
                    reason:
                        "destination acknowledged dispatch without naming a continuation threadId"
                            .to_owned(),
                },
            }
        }
        SurfaceResult::Error { error } => {
            if is_definite_pre_start_refusal(error.code, error.reason.as_str()) {
                TeleportWireOutcome::RefusedBeforeStart {
                    code: error.reason.clone(),
                    message: error.message.clone(),
                }
            } else {
                TeleportWireOutcome::UnknownReconciliationRequired {
                    dispatch_request_id: dispatch_request_id.to_owned(),
                    source_archived: true,
                    auto_resume_prohibited: true,
                    reason: error.message.clone(),
                }
            }
        }
        SurfaceResult::NeedsHuman { handoff, .. } => TeleportWireOutcome::RefusedBeforeStart {
            code: "approval_required".to_owned(),
            message: handoff.title.clone(),
        },
    }
}

/// Closed wire request for moving an existing thread into another project's workspace while
/// preserving full thread history and metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CrossProjectMoveWireRequest {
    pub req_id: String,
    pub client_request_id: String,
    pub thread_id: ThreadId,
    #[serde(default)]
    pub project_id: Option<ProjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<MachineRef>,
}

impl CrossProjectMoveWireRequest {
    pub fn into_client_frame(self) -> Result<ClientFrame, TeleportWireError> {
        if !valid_wire_id(&self.req_id)
            || !valid_wire_id(&self.client_request_id)
            || !valid_wire_id(self.thread_id.as_str())
        {
            return Err(TeleportWireError::new(
                "invalid_move_request",
                "reqId, clientRequestId, and threadId must be non-empty printable identifiers.",
            ));
        }
        if self
            .project_id
            .as_ref()
            .is_some_and(|p| !valid_wire_id(p.as_str()))
        {
            return Err(TeleportWireError::new(
                "invalid_move_request",
                "projectId must be a non-empty printable identifier when set.",
            ));
        }
        Ok(ClientFrame::SetThreadProject {
            req_id: self.req_id,
            client_request_id: self.client_request_id,
            thread_id: self.thread_id,
            project_id: self.project_id,
            machine: self.machine,
        })
    }
}

/// Whether a peer advertises workspace offload/teleport (`ui_thread_control.offload/1`).
pub fn supports_workspace_teleport(capabilities: &[String]) -> bool {
    capabilities.iter().any(|cap| cap == MESH_CAP_UI_OFFLOAD)
}

/// Whether a peer advertises cross-project thread move (`ui_thread_control.set_project/1`).
pub fn supports_cross_project_move(capabilities: &[String]) -> bool {
    capabilities
        .iter()
        .any(|cap| cap == MESH_CAP_UI_SET_PROJECT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::peer::MESH_CAPABILITIES;
    use serde_json::json;

    #[test]
    fn advertises_served_offload_and_cross_project_move_capabilities() {
        assert!(MESH_CAPABILITIES.contains(&MESH_CAP_UI_OFFLOAD));
        assert!(MESH_CAPABILITIES.contains(&MESH_CAP_UI_SET_PROJECT));
        let advertised: Vec<String> = MESH_CAPABILITIES.iter().map(|s| (*s).to_owned()).collect();
        assert!(supports_workspace_teleport(&advertised));
        assert!(supports_cross_project_move(&advertised));
    }

    #[test]
    fn wire_request_refuses_unconfirmed_and_unknown_fields_fail_closed() {
        let req = TeleportWireRequest {
            teleport_id: "tp-1".to_owned(),
            thread_id: ThreadId::new("thr-1"),
            source_node_id: "node-a".to_owned(),
            target_node_id: "node-b".to_owned(),
            confirm: false,
            continue_with: Some("Run cargo test".to_owned()),
            grace_shutdown_secs: Some(30),
        };
        assert_eq!(
            req.validate().expect_err("must reject unconfirmed").code,
            "teleport_unconfirmed"
        );

        let with_unknown = json!({
            "teleportId": "tp-1",
            "threadId": "thr-1",
            "sourceNodeId": "node-a",
            "targetNodeId": "node-b",
            "confirm": true,
            "extraField": true
        });
        assert!(serde_json::from_value::<TeleportWireRequest>(with_unknown).is_err());
    }

    #[test]
    fn post_dispatch_unknown_internal_and_timeout_errors_prohibit_source_auto_resume() {
        for (label, result) in [
            (
                "unknown outcome",
                SurfaceResult::err(
                    ErrorCode::UnknownOutcome,
                    "unknown_outcome",
                    "peer socket closed after write",
                    false,
                ),
            ),
            (
                "timeout",
                SurfaceResult::err(
                    ErrorCode::Timeout,
                    "timeout",
                    "timed out waiting for destination start",
                    true,
                ),
            ),
            (
                "unavailable drop",
                SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "connection_closed",
                    "pen stream dropped",
                    true,
                ),
            ),
            (
                "internal error",
                SurfaceResult::err(ErrorCode::Internal, "internal", "host crashed", false),
            ),
            (
                "cancelled",
                SurfaceResult::err(ErrorCode::Cancelled, "cancelled", "call cancelled", false),
            ),
            ("missing thread id in ok", SurfaceResult::ok(json!({}))),
        ] {
            let outcome = classify_post_dispatch_surface_result("disp-1", &result);
            assert!(
                outcome.prohibits_source_auto_resume(),
                "{label} must prohibit source auto-resume"
            );
            assert!(
                matches!(
                    outcome,
                    TeleportWireOutcome::UnknownReconciliationRequired {
                        source_archived: true,
                        auto_resume_prohibited: true,
                        ..
                    }
                ),
                "{label} must map to UnknownReconciliationRequired"
            );
        }

        let refused = SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "project_missing",
            "target does not have project",
            false,
        );
        let outcome = classify_post_dispatch_surface_result("disp-2", &refused);
        assert!(!outcome.prohibits_source_auto_resume());
        assert!(matches!(
            outcome,
            TeleportWireOutcome::RefusedBeforeStart { .. }
        ));
    }

    #[test]
    fn cross_project_move_wire_request_builds_set_thread_project_frame() {
        let req = CrossProjectMoveWireRequest {
            req_id: "req-1".to_owned(),
            client_request_id: "key-1".to_owned(),
            thread_id: ThreadId::new("thr-move-1"),
            project_id: Some(ProjectId::new("proj-target")),
            machine: None,
        };
        let frame = req.into_client_frame().expect("valid frame");
        assert!(matches!(
            frame,
            ClientFrame::SetThreadProject {
                ref thread_id,
                project_id: Some(ref proj),
                ..
            } if thread_id.as_str() == "thr-move-1" && proj.as_str() == "proj-target"
        ));
    }
}
