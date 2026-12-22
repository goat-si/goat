//! The caller side of remote thread dispatch: `thread.launch`, `task.create`, `origin.report`, `thread.unwatch`,
//! the artifact pulls and pushes, and send, wait, stop, interrupt, organize, resend and read for a thread on another
//! machine. The peer side, the dispatch state and the completion watchers are goat2-host-core's
//! `mcp::remote_dispatch`, re-exported here so both halves keep one path.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::text::clamp_chars;
use goat2_contracts::{
    BotWorkKindKnown, EngineConfig, InputMode, InputSource, LaunchLineage, LaunchLineageKind,
    LaunchLineageVia, LogEvent, ModelSelection, ProjectId, ProjectText, RunId, RuntimeMode,
    StartMode, ThreadCard, ThreadId, ThreadKind, ThreadStartMcpIsolation, ThreadStatus,
    WorkspaceStrategy,
};
use goat2_host_peer::peer::PeerCapability;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio_tungstenite::tungstenite::Message;

use crate::api::{
    Caller, ErrorCode, OriginReportArgs, ReportDeliveryMode, SurfaceResult, TaskCreateArgs,
    ThreadLaunchArgs, ThreadReadArgs, ThreadSendArgs, ThreadStartMcpInput, ThreadStartMcpTarget,
    ThreadWaitArgs, WsHost,
};
use crate::core::Host;
use crate::core::actor::{InputAck, NewInput};
use crate::core::commands::{NewThread, start_runtime_mode};
use crate::util::{new_id, now_rfc3339};

use completion_gate::{CompletionGate, completion_delivered, completion_wakes, is_terminal_report};
pub use goat2_host_core::mcp::remote_dispatch::*;

mod thread_launch;
pub use thread_launch::*;

mod task_create;
pub use task_create::*;

mod remote_launch;
use remote_launch::*;

mod remote_control;
pub use remote_control::*;

mod remote_task_cancel;
pub use remote_task_cancel::*;

mod remote_read;
pub use remote_read::*;

mod external_mailbox_watch;
pub use external_mailbox_watch::*;

mod origin_report;
pub use origin_report::*;

mod unwatch;
pub use unwatch::thread_unwatch;

pub mod artifact_transfer;

// Tests of goat2-host-core's remote dispatch that call McpHost on a whole Host.
#[cfg(test)]
mod agent_files_tests;
#[cfg(test)]
mod brain_tests;
#[cfg(test)]
mod cancel_pending_start_tests;
#[cfg(test)]
mod inbox_tests;
#[cfg(test)]
mod launch_recovery_tests;
#[cfg(test)]
mod repo_map_surface_tests;
#[cfg(test)]
mod surface_tests;
#[cfg(test)]
mod symmetry_tests;
#[cfg(test)]
mod unwatch_tests;
