//! Long-running local servers of a project (development servers and the like). They belong to the project, not to the
//! thread that started them, and listen on this machine's loopback address only.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{ProjectId, ThreadId};

pub const PROJECT_SERVER_DEFAULT_IDLE_MINUTES: u32 = 30;
pub const PROJECT_SERVER_DEFAULT_MAX_PER_PROJECT: u32 = 3;
pub const PROJECT_SERVER_DEFAULT_MAX_GLOBAL: u32 = 8;
pub const PROJECT_SERVER_DEFAULT_MEMORY_CAP_MIB: u32 = 2048;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProjectServerStatus {
    /// Started, and nothing listens yet.
    Starting,
    Running,
    /// Ended on purpose: a stop, the idle limit, or its own successful exit.
    Stopped,
    /// Ended by itself or for breaking a rule. It stays listed until it is removed or started again.
    Crashed,
}

/// What a link to a server needs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectServerRef {
    pub server_id: String,
    pub project_id: ProjectId,
    pub name: String,
    pub url: String,
    pub status: ProjectServerStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectServer {
    #[serde(flatten)]
    pub server: ProjectServerRef,
    /// Redacted.
    pub command: String,
    pub cwd: String,
    pub port: u16,
    /// Only a person sets it. The idle limit and an agent's stop of all servers then leave the server alone.
    pub keep_running: bool,
    #[serde(with = "crate::serde_util::safe_i64")]
    #[ts(as = "i64")]
    #[schemars(with = "i64")]
    pub last_used_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub creator_thread_id: Option<ThreadId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub exit_signal: Option<i32>,
    /// Why it ended, as a code such as idle_timeout, loopback_violation or memory_limit_exceeded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub exit_reason: Option<String>,
    /// The memory of all its processes at the last look.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_nonnull"
    )]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "u64")]
    pub rss_bytes: Option<u64>,
}

/// Answer of every project_server_* command.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectServersReply {
    /// The servers the command names, as they are now. Empty after a remove.
    pub servers: Vec<ProjectServer>,
    /// Redacted output of the server, its end. Only for project_server_logs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub logs: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProjectServerAction {
    /// The person opens its address: counts as use.
    Open,
    Restart,
    Stop,
    /// Stops it and takes it off the list.
    Remove,
}
