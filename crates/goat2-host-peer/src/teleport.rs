//! Peer wire contracts and fail-closed refusal classification for workspace teleport
//! and cross-project thread move.

use goat2_contracts::{ClientFrame, MachineRef, ProjectId, ThreadId};
use serde::{Deserialize, Serialize};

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

/// Strict allowlist of host error codes that prove a teleport was refused BEFORE reaching the
/// destination host. Once remote transfer/start began (`reached_remote_phase == true`) or for any
/// ambiguous/internal/transport error (`timeout`, `connection_closed`, `unknown_outcome`,
/// `internal`, `protocol_error`, `cancelled`, `expired`), this returns `false` so the caller fails
/// closed into reconciliation required.
pub fn is_definite_pre_start_refusal_code(code: &str, reached_remote_phase: bool) -> bool {
    if reached_remote_phase {
        return false;
    }
    matches!(
        code,
        "not_allowed" | "thread_not_found" | "invalid_request" | "invalid_params" | "not_available"
    )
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::peer::{MESH_CAP_UI_OFFLOAD, MESH_CAP_UI_SET_PROJECT, MESH_CAPABILITIES};
    use serde_json::json;

    #[test]
    fn advertises_served_offload_and_cross_project_move_capabilities() {
        assert!(MESH_CAPABILITIES.contains(&MESH_CAP_UI_OFFLOAD));
        assert!(MESH_CAPABILITIES.contains(&MESH_CAP_UI_SET_PROJECT));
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
    fn refusal_classifier_fails_closed_for_ambiguous_and_post_remote_errors() {
        assert!(is_definite_pre_start_refusal_code("not_allowed", false));
        assert!(is_definite_pre_start_refusal_code("not_available", false));
        assert!(!is_definite_pre_start_refusal_code("not_allowed", true));
        assert!(!is_definite_pre_start_refusal_code("not_available", true));
        for ambiguous in [
            "unknown_outcome",
            "timeout",
            "connection_closed",
            "connection_error",
            "internal",
            "protocol_error",
            "cancelled",
            "expired",
        ] {
            assert!(
                !is_definite_pre_start_refusal_code(ambiguous, false),
                "{ambiguous} must fail closed as unknown"
            );
        }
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
