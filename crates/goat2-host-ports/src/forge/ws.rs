//! WebSocket handlers for forge & Git status reads (`git_status`, `forge_providers`,
//! `pull_request_get`, `thread_pull_request`) and the `subscribe_pull_request` visibility-lease
//! polling subscription (Part 3, lane P3-G).

use std::path::PathBuf;

#[cfg(test)]
use goat2_contracts::AgentSurfaceErrorCode;
use goat2_contracts::{ClientFrame, CommandError, CommandValue, ThreadId};
use serde_json::Value;

use super::host::{ForgeHost, ForgeHostError};
use crate::api::{Reason, WsHost, command_error};

pub mod apply_patch;
mod confinement;
mod errors;
mod pr_reads;
pub mod pr_writes;
mod reads;
mod subscriptions;

pub use confinement::{inside_known_workspace, thread_cwd_for_card, validate_cwd_and_thread};
use errors::map_list_error;
pub use errors::{map_forge_error, map_git_action_error, missing_forge_error};
pub use reads::{
    ForgeReadRequest, TakenRead, execute_read, execute_read_scoped, serve_read, take_read_frame,
};
pub use subscriptions::{
    serve_pull_request_subscription, serve_vcs_branch_subscription, serve_vcs_status_subscription,
};

#[cfg(test)]
mod tests;
