//! Host-side execution of a person's Add project from another machine's UI (lane RP, owner P0
//! 2026-12-07): authenticated peer `PeerRpcBody::UiProjects` frames
//! (`MESH_CAP_UI_REMOTE_ADD_PROJECT`, `PeerCapability::ControlThreads`). `browse_directory` reads this
//! machine's folders as the local Add project does; `open_project_folder` and `create_project` run as this
//! host's own project commands (their checks, receipts and `subscribe_projects` updates). Never bounces
//! two hops: a frame that still names a machine is refused. `subscribe_projects`
//! (`MESH_CAP_UI_REMOTE_PROJECTS`) answers one snapshot of this host's projects, the list its own feed sends, with
//! this host's secrets redacted from each project's folder and its scripts' names and commands.

use goat2_contracts::{ClientFrame, CommandError, CommandValue, Project, ProjectText};
use serde_json::Value;

use crate::api::{Reason, WsHost, command_error};
use crate::core::Host;
use crate::ws::remote_settings::PeerSecretFilter;

pub(crate) use goat2_host_peer::remote_projects::{
    clear_projects_machine, is_mutating_projects_frame, projects_machine,
};

/// Executes one authenticated peer `UiProjects` frame on this host.
pub(crate) async fn execute_peer_projects_frame(
    host: &Host,
    mut frame: Box<ClientFrame>,
    peer_node_id: &str,
) -> Result<Value, CommandError> {
    if projects_machine(&frame).is_some()
        || goat2_host_peer::remote_projects::projects_feed_machine(&frame).is_some()
    {
        return Err(command_error(
            Reason::InvalidRequest,
            "peer project frame must not carry machine",
        ));
    }
    // The sender's request key is scoped to the Pen-proved peer, so another machine (or this one) can
    // never replay or collide with it here (lane L6's P1 on peer worktree checkouts).
    if let ClientFrame::OpenProjectFolder {
        client_request_id, ..
    }
    | ClientFrame::CreateProject {
        client_request_id, ..
    }
    | ClientFrame::CreateDirectory {
        client_request_id, ..
    } = &mut *frame
    {
        *client_request_id = peer_project_request_id(peer_node_id, client_request_id);
    }
    let value = match *frame {
        ClientFrame::SubscribeProjects { .. } => {
            let projects = host
                .watch_projects()
                .map_err(|why| command_error(Reason::NotAvailable, why))?
                .borrow()
                .clone();
            let filter = PeerSecretFilter::new(host);
            let projects: Vec<Project> = projects
                .into_iter()
                .map(|project| redact_project(&filter, project))
                .collect();
            return Ok(serde_json::json!({ "projects": projects }));
        }
        ClientFrame::BrowseDirectory {
            partial_path, cwd, ..
        } => {
            // A read: answered afresh on a blocking thread (a slow share or symlink), as the local
            // `browse_directory` is (goat2-host-ws files/ws.rs).
            let listing = tokio::task::spawn_blocking(move || {
                goat2_host_assets::files::browse::browse(&partial_path, cwd.as_deref())
            })
            .await
            .map_err(|_| command_error(Reason::Internal, "browsing did not finish"))?
            .map_err(|e| e.to_command_error())?;
            CommandValue {
                directory_browse: Some(listing),
                ..Default::default()
            }
        }
        // New folder: this host's own command (its checks and durable receipt), as create_project.
        frame @ (ClientFrame::OpenProjectFolder { .. }
        | ClientFrame::CreateProject { .. }
        | ClientFrame::CreateDirectory { .. }) => Box::pin(WsHost::command(host, frame)).await?,
        _ => {
            return Err(command_error(
                Reason::InvalidRequest,
                "unsupported remote project frame",
            ));
        }
    };
    serde_json::to_value(value).map_err(|e| command_error(Reason::Internal, e.to_string()))
}

/// A peer's request key for an Add project command on this host: bound to the Pen-proved sender.
fn peer_project_request_id(peer_node_id: &str, request_id: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update((peer_node_id.len() as u64).to_be_bytes());
    hash.update(peer_node_id.as_bytes());
    hash.update(request_id.as_bytes());
    format!("peer-project:{:x}", hash.finalize())
}

/// One project as another machine sees it: its title, its folder and every script's name and command pass through
/// this host's secret filter (a script line can carry a token); the project itself is always sent.
fn redact_project(filter: &PeerSecretFilter<'_>, mut project: Project) -> Project {
    let redact = |text: &ProjectText| -> ProjectText {
        let redacted = filter.redact_str(text.as_str());
        if redacted == text.as_str() {
            return text.clone();
        }
        ProjectText::parse(&redacted).unwrap_or_else(|_| {
            ProjectText::parse("[REDACTED]").expect("the redaction marker is a valid project text")
        })
    };
    project.title = redact(&project.title);
    project.workspace_root = redact(&project.workspace_root);
    for script in &mut project.scripts {
        script.name = redact(&script.name);
        script.command = redact(&script.command);
    }
    project
}

#[cfg(test)]
#[path = "remote_projects_tests.rs"]
mod tests;
