//! The caller side of remote thread dispatch: `thread.launch`, `task.create`, `origin.report`, `thread.unwatch`,
//! the artifact pulls and pushes, and send, wait, stop, interrupt, organize, resend and read for a thread on another
//! machine. The peer side, the dispatch state and the completion watchers are goat2-host-core's
//! `mcp::remote_dispatch`, re-exported here so both halves keep one path.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::limits::{BLOB_THRESHOLD_BYTES, CARD_TITLE_MAX_CHARS};
use goat2_contracts::text::clamp_chars;
use goat2_contracts::{
    BotWorkKindKnown, EngineConfig, InputMode, InputSource, LaunchLineage, LaunchLineageKind,
    LaunchLineageVia, LogEvent, ModelSelection, ProjectId, ProjectText, RunId, RuntimeMode,
    StartMode, ThreadCard, ThreadId, ThreadKind, ThreadStartMcpIsolation, ThreadStatus,
    WorkspaceStrategy,
};
use goat2_host_peer::access::PeerAccess;
use goat2_host_peer::peer::{Peer, PeerCapability};
use goat2_host_ports::mcp::remote_dispatch::thread_frames::{encode_ui_reply, ui_reply_surface};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::Message;

use crate::api::{
    Caller, ErrorCode, OriginReportArgs, OriginReportStatus, ReportDeliveryMode, SurfaceResult,
    TaskCreateArgs, ThreadLaunchArgs, ThreadListArgs, ThreadReadArgs, ThreadSendArgs,
    ThreadStartMcpInput, ThreadStartMcpTarget, ThreadWaitArgs, WsHost,
};
use crate::bot::models::unoffered_model;
use crate::core::Host;
use crate::core::actor::{InputAck, Msg, NewInput};
use crate::core::commands::{NewThread, create_thread_with_workspace, start_runtime_mode};
use crate::util::{new_id, now_rfc3339};

use completion_gate::{
    CompletionGate, completion_delivered, completion_wakes, is_terminal_report,
    wakes_without_delivery,
};
pub use goat2_host_core::mcp::remote_dispatch::*;

/// The root is depth zero. A peer owns its own ancestry. Follow only local
/// links, with a bounded walk so cycles and missing ancestors fail closed.
pub(crate) fn local_nesting_refusal(host: &Host, caller: &ThreadCard) -> Option<SurfaceResult> {
    const MAX_LOCAL_DEPTH: usize = 5;
    let local_parent = |card: &ThreadCard| {
        card.parent
            .as_ref()
            .map(|p| p.thread_id.clone())
            .or_else(|| {
                let launch = card
                    .launched_by
                    .as_ref()
                    .filter(|link| link.environment_id.is_none())?;
                Some(ThreadId::new(launch.thread_id.as_str()))
            })
    };
    let mut parent = local_parent(caller);
    for _ in 1..MAX_LOCAL_DEPTH {
        let Some(card) = host.store().card(parent.as_ref()?) else {
            break;
        };
        parent = local_parent(&card);
    }
    parent?;
    Some(SurfaceResult::err(
        ErrorCode::PermissionDenied,
        "nesting_depth_exceeded",
        format!(
            "Local thread ancestry is incomplete or exceeds the maximum depth of {MAX_LOCAL_DEPTH}."
        ),
        false,
    ))
}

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

// The owner side: what this machine does for an authenticated peer. goat2-host-core reaches it through
// [goat2_host_core::core::PeerToolSurface::peer_rpc].
mod peer_entry;
pub use peer_entry::*;

mod peer_dispatch;
pub use peer_dispatch::handle_peer_rpc_body;

mod peer_auth;
pub use peer_auth::*;

mod peer_ui_owner;
use peer_ui_owner::*;

mod board_rpc;

mod decisions_owner;
use decisions_owner::*;

mod peer_launch;
pub use peer_launch::*;

mod peer_send;
use peer_send::*;

mod peer_thread_ops;
use peer_thread_ops::*;

mod deliver_report;
pub use deliver_report::handle_deliver_origin_report;

mod remote_diagnostics;
use remote_diagnostics::handle_remote_diagnostics;
pub use remote_diagnostics::host_diagnostics_remote;

pub mod remote_queue;
use remote_queue::{handle_remote_projects, handle_remote_queue};
pub use remote_queue::{project_remote, queue_remote};

mod remote_surface;
pub use remote_surface::{handle_remote_surface, surface_with_host};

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
mod options_tests;
#[cfg(test)]
mod peer_send_tests;
#[cfg(test)]
mod remote_diagnostics_tests;
#[cfg(test)]
mod repo_map_surface_tests;
#[cfg(test)]
mod security_tests;
#[cfg(test)]
mod surface_tests;
#[cfg(test)]
mod symmetry_tests;
#[cfg(test)]
mod unwatch_tests;
