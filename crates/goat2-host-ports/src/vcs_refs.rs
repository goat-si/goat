//! The WebSocket half of `vcs_refs` (PART_HOT Wave 2 W2-mesh split it; W2-ports moved it here). The `list_refs` reader moved to
//! goat2-host-mesh and is re-exported here, so `crate::vcs_refs::...` keeps resolving; only
//! [reply_for_host], which takes a `WsHost`, stays in the facade (W2-ports moves it to goat2-host-ports).

pub use goat2_host_mesh::vcs_refs::*;

use goat2_contracts::{CommandValue, HostFrame};

/// Answers one `list_refs` frame either locally or via the target peer machine.
pub async fn reply_for_host(
    host: &dyn crate::api::WsHost,
    req_id: String,
    machine: Option<goat2_contracts::MachineRef>,
    request: ListRefsRequest,
) -> HostFrame {
    let Some(machine) = machine else {
        return reply(req_id, request).await;
    };
    match host.remote_list_refs(&machine, request).await {
        Ok(list) => HostFrame::command_ok(
            req_id,
            CommandValue {
                list_refs: Some(list),
                ..Default::default()
            },
        ),
        Err(error) => HostFrame::command_err(req_id, error),
    }
}
