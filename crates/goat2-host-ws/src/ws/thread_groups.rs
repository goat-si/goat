//! The person's thread group frames (Part 15 P15-6, capability `thread_groups/1`): `subscribe_thread_groups`
//! (every group, then again after each change to a group; member progress sends nothing) and
//! `orchestration_change` (a group change or a force stop). Answered here, outside the host's command path,
//! through [crate::ws::WsOptions::orchestration].

use std::sync::Arc;

use goat2_contracts::{ClientFrame, HostFrame, OrchestrationRequest, ThreadGroupListInput};
use goat2_host_store::thread_groups::ThreadGroupStore;

use super::{Tx, send};
use crate::api::{OrchestrationUi, thread_groups_not_served};

/// An `orchestration_change` frame taken apart.
pub(super) struct Taken {
    req_id: String,
    client_request_id: String,
    request: OrchestrationRequest,
}

/// The frame's request, or the frame back when it is not `orchestration_change`.
#[allow(clippy::result_large_err)] // the frame back untouched, as search::ws::take_frame
pub(super) fn take_frame(frame: ClientFrame) -> Result<Taken, ClientFrame> {
    match frame {
        ClientFrame::OrchestrationChange {
            req_id,
            client_request_id,
            request,
        } => Ok(Taken {
            req_id,
            client_request_id,
            request,
        }),
        frame => Err(frame),
    }
}

/// The answer to a taken frame.
pub(super) async fn serve(ui: Option<&dyn OrchestrationUi>, taken: Taken) -> HostFrame {
    let Some(ui) = ui else {
        return HostFrame::command_err(taken.req_id, thread_groups_not_served());
    };
    match ui
        .person_orchestration(&taken.client_request_id, taken.request)
        .await
    {
        Ok(value) => HostFrame::command_ok(taken.req_id, value),
        Err(error) => HostFrame::command_err(taken.req_id, error),
    }
}

/// This host's thread group store, or why there is none.
pub(super) fn store(ui: Option<&dyn OrchestrationUi>) -> Result<Arc<ThreadGroupStore>, String> {
    match ui {
        Some(ui) => ui.thread_group_store(),
        None => Err(thread_groups_not_served().message),
    }
}

/// Bounded page size for `subscribe_thread_groups` snapshots so large orchestration boards never
/// emit a single unbounded WebSocket frame.
pub const THREAD_GROUPS_SNAPSHOT_PAGE_SIZE: usize = 64;

/// `subscribe_thread_groups`: the list now (paginated in bounded chunks), then once after each change
/// (a burst of changes sends the latest list once). Holds the store, so it stays open while anyone watches.
pub(super) async fn feed(store: Arc<ThreadGroupStore>, tx: Tx, sub_id: String) {
    let mut changes = store.subscribe();
    loop {
        changes.borrow_and_update();
        let all = store.list(&ThreadGroupListInput::default());
        if all.len() <= THREAD_GROUPS_SNAPSHOT_PAGE_SIZE {
            send(
                &tx.unbounded(),
                HostFrame::ThreadGroups {
                    sub_id: sub_id.clone(),
                    groups: all,
                    cursor: None,
                    next_cursor: None,
                    has_more: None,
                },
            );
        } else {
            let mut offset = 0usize;
            while offset < all.len() {
                let end = offset
                    .saturating_add(THREAD_GROUPS_SNAPSHOT_PAGE_SIZE)
                    .min(all.len());
                let has_more = end < all.len();
                send(
                    &tx.unbounded(),
                    HostFrame::ThreadGroups {
                        sub_id: sub_id.clone(),
                        groups: all[offset..end].to_vec(),
                        cursor: (offset > 0).then(|| offset.to_string()),
                        next_cursor: has_more.then(|| end.to_string()),
                        has_more: has_more.then_some(true),
                    },
                );
                offset = end;
            }
        }
        if changes.changed().await.is_err() {
            return;
        }
    }
}
