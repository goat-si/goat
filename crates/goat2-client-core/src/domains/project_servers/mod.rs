//! The local servers of a project on a phone: what each one looks like, what a person can do with it, the command for each step
//! and the end of its output.
//!
//! The functions are pure and return codes, never display text. The host decides every step again
//! (`goat2-host-projects`, `project_servers`). `tests/fixtures/project-servers.json` holds the cases that Rust, Swift and Kotlin
//! share.

mod logs;
mod request;
mod view;

#[cfg(test)]
mod tests;

pub use logs::{LOG_BYTES, LOG_LINES, ProjectServerLogs, project_server_logs};
pub use request::{ProjectServerCommand, project_server_request};
pub use view::{
    ProjectServerActionView, ProjectServerStatusView, ProjectServerTone, ProjectServerView,
    ProjectServersView, project_servers,
};

use serde::Deserialize;
use serde::de::DeserializeOwned;

/// Version of the JSON this module returns.
pub const PROJECT_SERVERS_SCHEMA_VERSION: i32 = 1;
/// The longest input that is read. A computer sends at most 64 KiB of output and a few servers.
const MAX_INPUT_BYTES: usize = 1024 * 1024;

/// Input that cannot be used. The text names a place in the input and never repeats its content.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProjectServersError {
    #[error("{0}")]
    InvalidReply(String),
    #[error("{0}")]
    InvalidRequest(String),
}

impl ProjectServersError {
    /// Stable code for the FFI envelope.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InvalidReply(_) => "invalid_reply",
            Self::InvalidRequest(_) => "invalid_request",
        }
    }
}

/// What the person's pairing lets this phone do on the computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProjectServersAccess {
    /// `orchestration:operate`
    pub can_operate: bool,
    /// `settings:write`
    pub can_write_settings: bool,
}

/// serde's own message can quote the input, so only the position is kept.
fn read<T: DeserializeOwned>(what: &str, json: &str) -> Result<T, String> {
    if json.len() > MAX_INPUT_BYTES {
        return Err(format!("{what} is too long"));
    }
    serde_json::from_str(json).map_err(|error| {
        let (line, column) = (error.line(), error.column());
        format!("{what} is not valid at line {line} column {column}")
    })
}

/// Whether the computer that sent this `host_status` keeps local servers for projects.
pub fn project_servers_available(host_status_json: &str) -> bool {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Status {
        #[serde(default)]
        project_servers: bool,
    }
    read::<Status>("the host status", host_status_json).is_ok_and(|status| status.project_servers)
}

/// What the `code` of a failed step means. The list is read again after every one of them, because a restart or a stop of all can end
/// halfway.
///
/// - `not_allowed`: the computer does not let this phone do it. For the list that means there is nothing to show.
/// - `gone`: the server is not on the list any more.
/// - `refused`: the computer said no and why.
/// - `unsure`: nobody said whether it happened. A code this version does not know is one of these.
pub fn project_server_failure(code: Option<&str>) -> &'static str {
    match code.map(str::trim).unwrap_or_default() {
        "permission_denied" => "not_allowed",
        "not_found" => "gone",
        "invalid_request"
        | "unauthenticated"
        | "failed_precondition"
        | "resource_exhausted"
        | "conflict" => "refused",
        _ => "unsure",
    }
}
