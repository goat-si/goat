//! Project clone progress, adapted from v1 projectClone.ts at 916b5ccc1b2.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ProjectId;

pub const PROJECT_CLONE_DETAIL_MAX_LENGTH: usize = 200;
pub const PROJECT_CLONE_ERROR_MAX_LENGTH: usize = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "snake_case")]
pub enum ProjectCloneStage {
    Connecting,
    Counting,
    Receiving,
    Resolving,
    Checkout,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "snake_case")]
pub enum ProjectClonePhase {
    Running,
    Done,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "snake_case")]
pub enum ProjectCloneFailureReason {
    AuthenticationFailed,
    HostKeyUnverified,
    RemoteUnreachable,
    PathAlreadyExists,
    InvalidUrl,
    DestinationOutsideAllowedRoots,
    DestinationNotEmpty,
    DestinationNotDirectory,
    CloneInProgress,
    ProjectConflict,
    GitUnavailable,
    Timeout,
    Cancelled,
    CloneFailed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProjectCloneSnapshot {
    pub clone_id: String,
    #[ts(optional = nullable)]
    pub project_id: Option<ProjectId>,
    pub remote_url: String,
    pub destination_path: String,
    pub phase: ProjectClonePhase,
    pub stage: ProjectCloneStage,
    pub percent: Option<u8>,
    pub detail: Option<String>,
    pub stalled: bool,
    pub error: Option<String>,
    pub error_reason: Option<ProjectCloneFailureReason>,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub sequence: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProjectCloneStarted {
    pub clone_id: String,
    pub snapshot: ProjectCloneSnapshot,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProjectCloneActionResult {
    pub applied: bool,
}
