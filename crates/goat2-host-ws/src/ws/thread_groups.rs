//! Thread group frames of the person's UI (Part 15 P15-6, capability `thread_groups/1`): `subscribe_thread_groups`
//! (every group, then again after each change to a group; member progress sends nothing), `thread_group_change`
//! and `force_stop_thread`. Answered here, outside the host's command path, through the host's MCP tool surface
//! ([WsHost::mcp_tools]), which keeps the store and the force stop.

use std::sync::Arc;

use goat2_contracts::{
    ClientFrame, CommandValue, HostFrame, ThreadGroupListInput, ThreadGroupRequest, ThreadId,
};
use goat2_host_store::thread_groups::ThreadGroupStore;

use super::{Tx, send};
use crate::api::{Reason, WsHost, command_error};

/// A `thread_group_change` or `force_stop_thread` frame taken apart.
pub(super) enum Taken {
    Change {
        req_id: String,
        client_request_id: String,
        request: ThreadGroupRequest,
    },
    ForceStop {
        req_id: String,
        thread_id: ThreadId,
        reason: Option<String>,
    },
}

/// The frame's request, or the frame back when it is neither.
#[allow(clippy::result_large_err)] // the frame back untouched, as search::ws::take_frame
pub(super) fn take_frame(frame: ClientFrame) -> Result<Taken, ClientFrame> {
    match frame {
        ClientFrame::ThreadGroupChange {
            req_id,
            client_request_id,
            request,
        } => Ok(Taken::Change {
            req_id,
            client_request_id,
            request,
        }),
        ClientFrame::ForceStopThread {
            req_id,
            thread_id,
            reason,
            ..
        } => Ok(Taken::ForceStop {
            req_id,
            thread_id,
            reason,
        }),
        frame => Err(frame),
    }
}

fn not_served() -> goat2_contracts::CommandError {
    command_error(Reason::NotAvailable, "this host keeps no thread groups")
}

/// The answer to a taken frame.
pub(super) async fn serve(host: &dyn WsHost, taken: Taken) -> HostFrame {
    let tools = host.mcp_tools();
    match taken {
        Taken::Change {
            req_id,
            client_request_id,
            request,
        } => match tools {
            Some(tools) => match tools.person_thread_group(&client_request_id, request).await {
                Ok(value) => HostFrame::command_ok(req_id, value),
                Err(error) => HostFrame::command_err(req_id, error),
            },
            None => HostFrame::command_err(req_id, not_served()),
        },
        Taken::ForceStop {
            req_id,
            thread_id,
            reason,
        } => match tools {
            Some(tools) => match tools.person_force_stop(thread_id, reason).await {
                Ok(result) => HostFrame::command_ok(
                    req_id,
                    CommandValue {
                        force_stop: Some(Box::new(result)),
                        ..CommandValue::default()
                    },
                ),
                Err(error) => HostFrame::command_err(req_id, error),
            },
            None => HostFrame::command_err(req_id, not_served()),
        },
    }
}

/// This host's thread group store, when it keeps one.
pub(super) fn store(host: &dyn WsHost) -> Option<Arc<ThreadGroupStore>> {
    host.mcp_tools()?.thread_group_store()
}

/// `subscribe_thread_groups`: the list now, then once after each change (a burst of changes sends the
/// latest list once). Holds the store, so it stays open while anyone watches.
pub(super) async fn feed(store: Arc<ThreadGroupStore>, tx: Tx, sub_id: String) {
    let mut changes = store.subscribe();
    loop {
        changes.borrow_and_update();
        send(
            &tx.unbounded(),
            HostFrame::ThreadGroups {
                sub_id: sub_id.clone(),
                groups: store.list(&ThreadGroupListInput::default()),
            },
        );
        if changes.changed().await.is_err() {
            return;
        }
    }
}

