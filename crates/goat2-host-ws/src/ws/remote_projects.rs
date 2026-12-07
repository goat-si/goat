//! A person's Add project on another machine of this fleet, on the UI socket (lane RP, owner P0
//! 2026-12-07): `browse_directory`, `open_project_folder` and `create_project` that name a machine go to
//! that machine over Pen 2 (`PeerRpcBody::UiProjects`, `ui_remote_panels.add_project/1`); the same frames
//! naming this machine run here as if they named none.

use std::sync::Arc;

use goat2_contracts::{ClientFrame, CommandValue, HostFrame};
use goat2_host_peer::remote_projects::{clear_projects_machine, projects_machine};

use crate::api::{Reason, command_error};
use crate::ws::{Tx, WsHost, send};

/// Routes an Add project frame naming another machine to it and answers on `tx` (returns `None`);
/// any other frame comes back (`Some`), with `machine` cleared when it names this machine.
pub(in crate::ws) fn handle_ui_frame(
    mut frame: ClientFrame,
    host: &Arc<dyn WsHost>,
    tx: &Tx,
) -> Option<ClientFrame> {
    let Some(machine) = projects_machine(&frame).cloned() else {
        return Some(frame);
    };
    if !crate::ws::remote_thread::is_remote(&**host, Some(&machine)) {
        clear_projects_machine(&mut frame);
        return Some(frame);
    }
    let req_id = match &frame {
        ClientFrame::BrowseDirectory { req_id, .. }
        | ClientFrame::OpenProjectFolder { req_id, .. }
        | ClientFrame::CreateProject { req_id, .. } => req_id.clone(),
        _ => return Some(frame),
    };
    let (host, tx) = (host.clone(), tx.clone());
    goat2_host_mesh::caller_authority::spawn(async move {
        let reply = match Box::pin(host.remote_projects_rpc(&machine, frame)).await {
            Ok(value) => match serde_json::from_value::<CommandValue>(value) {
                Ok(value) => HostFrame::command_ok(req_id, value),
                Err(_) => HostFrame::command_err(
                    req_id,
                    command_error(
                        Reason::Internal,
                        format!(
                            "{} returned an invalid project result",
                            if machine.name.trim().is_empty() {
                                &machine.node_id
                            } else {
                                machine.name.trim()
                            }
                        ),
                    ),
                ),
            },
            Err(error) => HostFrame::command_err(req_id, error),
        };
        send(&tx, reply);
    });
    None
}
