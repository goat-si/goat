//! Remote-thread Files, terminal and Git/Version Control routing over authenticated Pen 2 peers.
//!
//! Mirrors GOAT 1's environment-routed panels (`packages/client-runtime/src/state/projectCommands.ts:143-230`,
//! `state/terminal.ts:45-105`, `state/vcs.ts`, `rpc/client.ts:188-196` @ 916b5ccc1b2):
//! - Unary panel commands and reads travel over `/mesh/rpc` (`PeerRpcBody::UiThreadPanel`).
//! - Live terminal I/O (`subscribe_terminal`, `terminal_input`, `terminal_resize`), workspace watches
//!   (`subscribe_workspace`), and pull request leases (`subscribe_pull_request`) travel over `/mesh/panel_stream`.
//! - Every peer request MUST bind to an existing local `threadId` on the owning host and confines
//!   filesystem, git, and terminal operations to that thread's workspace or terminals. Never bounces two hops.
//!
//! This is the host half (PART_HOT Wave 2 W2-ws): the functions below take a whole `Host`. The router half (the UI
//! connection's panel streams, `stream.rs`) moved to goat2-host-ws (PART_HOT_W2 §3 rule 2); nothing of it is public,
//! only the router uses it, so this file has no glob of it.
// The peer workspace and terminal checks live in goat2-host-ports (PART_HOT Wave 2 W2-ports): the MCP remote
// dispatch and the host functions below both validate with them.
use goat2_host_ports::ws::remote_panel::validate;

use goat2_contracts::{ClientFrame, CommandError, CommandValue, ThreadId};
use serde_json::Value;
use tokio::sync::Semaphore;

use crate::api::WsHost;
use crate::api::{Reason, command_error};
use goat2_host_core::core::Host;

pub(crate) use validate::{
    WorkspaceAccess, validate_peer_git_repo_boundary, validate_peer_terminal_owner,
    validate_peer_thread_cwd,
};
use validate::{canonical_project_text, validate_peer_terminal_owner_info};

/// Headroom reserved for the `PeerRpcResponse` outer JSON wrapper so a near-cap
/// `workspace_read_file` reply never crosses `HOST_FRAME_MAX_BYTES` on `/mesh/rpc`.
const PEER_RPC_ENVELOPE_HEADROOM: usize = 256;

/// Caps concurrent peer `vcs_diff` / `vcs_patch` reads on the owning host, matching local `VCS_READS_IN_FLIGHT`.
static PEER_VCS_READS: Semaphore = Semaphore::const_new(4);

#[cfg(test)]
mod stuck_folder_tests;

// The closed peer panel-frame deserializer and its allowlist live in goat2-host-peer (PART_HOT Wave 0b).
pub(crate) use goat2_host_peer::remote_panel::{panel_machine, panel_thread_id};

// `clear_panel_machine` and `is_mutating_panel_frame` live in goat2-host-ports (PART_HOT Wave 2 W2-ports): the MCP
// remote dispatch and the host functions below both use them.
pub(crate) use goat2_host_ports::ws::remote_panel::clear_panel_machine;

fn frame_read_args(frame: &ClientFrame) -> Value {
    let mut args = serde_json::to_value(frame).unwrap_or(Value::Null);
    if let Some(obj) = args.as_object_mut() {
        obj.remove("reqId");
    }
    args
}

/// The owner's durable key for a peer's keyed panel write: stable for one (machine, id) pair, distinct
/// across machines and from any id a local client sends (hex digest, under the 256-character frame limit).
fn peer_scoped_request_id(peer_node_id: &str, client_request_id: &str) -> String {
    use sha2::Digest;
    let mut digest = sha2::Sha256::new();
    digest.update(b"goat2-peer-panel\0");
    digest.update(peer_node_id.as_bytes());
    digest.update(b"\0");
    digest.update(client_request_id.as_bytes());
    format!("peer-panel-{:x}", digest.finalize())
}

/// Executes one authenticated peer `UiThreadPanel` frame locally on the thread's owning host.
/// `peer_node_id` is the authenticated sender; it scopes the durable keys of the frames that keep one.
pub(crate) async fn execute_peer_panel_frame(
    host: &Host,
    mut frame: Box<ClientFrame>,
    allow: Option<crate::terminal::client::FrameGuard>,
    peer_node_id: &str,
) -> Result<Value, CommandError> {
    if panel_machine(&frame).is_some() {
        return Err(command_error(
            Reason::InvalidRequest,
            "peer panel frame must not carry machine",
        ));
    }
    // A PR checkout (local or worktree, MESH_CAP_UI_REMOTE_PR_WORKTREE) keeps a durable receipt by
    // clientRequestId. Scope it to the sending machine so another machine, or this machine's own UI,
    // that picks the same id never replays or conflicts with this checkout; a retry from the same
    // machine with the same id maps to the same key and replays.
    if let ClientFrame::GitPreparePullRequestThread {
        client_request_id, ..
    }
    | ClientFrame::WorkspaceCreateDirectory {
        client_request_id, ..
    } = &mut *frame
    {
        if client_request_id.trim().is_empty() {
            return Err(command_error(
                Reason::InvalidRequest,
                "clientRequestId is required",
            ));
        }
        *client_request_id = peer_scoped_request_id(peer_node_id, client_request_id);
    }
    let thread_id = panel_thread_id(&frame).cloned().ok_or_else(|| {
        command_error(Reason::InvalidRequest, "peer panel frame requires threadId")
    })?;
    clear_panel_machine(&mut frame);

    match &*frame {
        ClientFrame::WorkspaceListEntries { .. }
        | ClientFrame::WorkspaceReadFile { .. }
        | ClientFrame::WorkspaceWriteFile { .. }
        | ClientFrame::WorkspaceCreateDirectory { .. }
        | ClientFrame::WorkspaceGitStatus { .. }
        | ClientFrame::WorkspaceSearchEntries { .. }
        | ClientFrame::WorkspaceSearchContents { .. } => {
            Box::pin(execute_workspace_panel(host, &thread_id, frame)).await
        }
        ClientFrame::TerminalOpen { .. }
        | ClientFrame::TerminalOpenTui { .. }
        | ClientFrame::TerminalList { .. }
        | ClientFrame::TerminalClose { .. }
        | ClientFrame::TerminalClear { .. }
        | ClientFrame::TerminalRestart { .. }
        | ClientFrame::TerminalInput { .. }
        | ClientFrame::TerminalResize { .. } => {
            Box::pin(execute_terminal_panel(host, &thread_id, frame, allow)).await
        }
        ClientFrame::VcsCommits { .. }
        | ClientFrame::VcsDiff { .. }
        | ClientFrame::VcsPatch { .. }
        | ClientFrame::VcsDiffFileContents { .. }
        | ClientFrame::ListRefs { .. } => {
            Box::pin(execute_vcs_panel(host, &thread_id, frame)).await
        }
        ClientFrame::GitStatus { .. }
        | ClientFrame::VcsRefreshUpstream { .. }
        | ClientFrame::ForgeProviders { .. }
        | ClientFrame::PullRequestList { .. }
        | ClientFrame::PullRequestSearch { .. }
        | ClientFrame::PullRequestGet { .. }
        | ClientFrame::IssueWrite { .. }
        | ClientFrame::PullRequestRunAction { .. }
        | ClientFrame::PullRequestUpdate { .. }
        | ClientFrame::PullRequestComment { .. }
        | ClientFrame::PullRequestUpdateComment { .. }
        | ClientFrame::PullRequestSubmitReview { .. }
        | ClientFrame::PullRequestReplyThread { .. }
        | ClientFrame::PullRequestSetThreadResolution { .. }
        | ClientFrame::PullRequestSetReaction { .. }
        | ClientFrame::PullRequestSetFileViewed { .. }
        | ClientFrame::PullRequestRequestReviewers { .. }
        | ClientFrame::PullRequestSetLabels { .. }
        | ClientFrame::PullRequestSetMilestone { .. }
        | ClientFrame::PullRequestSetAssignees { .. }
        | ClientFrame::PullRequestCapabilities { .. }
        | ClientFrame::PullRequestReviewerCandidates { .. }
        | ClientFrame::PullRequestLabelCandidates { .. }
        | ClientFrame::PullRequestBaseCandidates { .. }
        | ClientFrame::PullRequestMilestoneCandidates { .. }
        | ClientFrame::PullRequestAssigneeCandidates { .. }
        | ClientFrame::PullRequestCheckLog { .. }
        | ClientFrame::IssueGet { .. }
        | ClientFrame::IssueComments { .. }
        | ClientFrame::IssueSearch { .. }
        | ClientFrame::PullRequestWorkflowRuns { .. }
        | ClientFrame::PullRequestDeployments { .. }
        | ClientFrame::PullRequestTimeline { .. }
        | ClientFrame::PullRequestViewedFiles { .. }
        | ClientFrame::PullRequestDiff { .. }
        | ClientFrame::PullRequestDiffFileContents { .. }
        | ClientFrame::PullRequestLinkedThreads { .. }
        | ClientFrame::ThreadPullRequest { .. }
        | ClientFrame::GitPull { .. }
        | ClientFrame::GitRunAction { .. }
        | ClientFrame::GitCreateBranch { .. }
        | ClientFrame::GitCheckoutBranch { .. }
        | ClientFrame::GitPreparePullRequestThread { .. }
        | ClientFrame::GitInit { .. }
        | ClientFrame::GitApplyPatch { .. }
        | ClientFrame::PublishRepository { .. }
        | ClientFrame::GitDeleteBranch { .. }
        | ClientFrame::LinkThreadPullRequest { .. }
        | ClientFrame::UnlinkThreadPullRequest { .. }
        | ClientFrame::WatchThreadPullRequest { .. } => {
            Box::pin(execute_forge_panel(host, &thread_id, frame)).await
        }
        ClientFrame::ChangeThreadWorkspace { .. } => {
            let mut error = command_error(
                Reason::NotAvailable,
                "Changing a remote thread's workspace is not available.",
            );
            error.reason = "remote_unsupported".into();
            Err(error)
        }
        // A person's composer on another machine: this thread's skills (global and workspace roots).
        // Only the thread names the workspace; a cwd from the sender is never read.
        ClientFrame::RescanGlobalSkills {
            req_id,
            client_request_id,
            include_built_in,
            ..
        } => {
            validate_peer_thread_cwd(host, &thread_id, None, WorkspaceAccess::Read).await?;
            let frame = ClientFrame::RescanGlobalSkills {
                req_id: req_id.clone(),
                client_request_id: client_request_id.clone(),
                thread_id: Some(thread_id.clone()),
                machine: None,
                cwd: None,
                include_built_in: *include_built_in,
            };
            let value = super::remote_settings::boxed_command(host, frame).await?;
            serde_json::to_value(value).map_err(|e| command_error(Reason::Internal, e.to_string()))
        }
        // Thread-scoped Codex hooks (MESH_CAP_UI_REMOTE_CODEX_HOOKS): the thread's workspace cwd
        // is resolved locally; any sender-supplied cwd is ignored.
        ClientFrame::CodexHooks { request, .. } => {
            validate_peer_thread_cwd(host, &thread_id, None, WorkspaceAccess::Read).await?;
            let own_request = match request {
                goat2_contracts::CodexHooksRequest::List {
                    instance_id,
                    force_refresh,
                    ..
                } => goat2_contracts::CodexHooksRequest::List {
                    instance_id: instance_id.clone(),
                    cwd: None,
                    thread_id: Some(thread_id.clone()),
                    force_refresh: *force_refresh,
                },
                goat2_contracts::CodexHooksRequest::Update {
                    instance_id,
                    updates,
                    ..
                } => goat2_contracts::CodexHooksRequest::Update {
                    instance_id: instance_id.clone(),
                    cwd: None,
                    thread_id: Some(thread_id.clone()),
                    updates: updates.clone(),
                },
            };
            super::remote_settings::run_filtered_codex_hooks(host, own_request).await
        }
        _ => Err(command_error(
            Reason::InvalidRequest,
            "unsupported remote panel frame",
        )),
    }
}

/// The owner side of a person's `workspace_asset_url` for one of this host's threads from another
/// machine (H3): the thread and its workspace are checked as for any peer panel read, then the file
/// is resolved and minted with the Files viewer's asset rules.
pub(crate) async fn mint_peer_workspace_asset(
    host: &Host,
    thread_id: &ThreadId,
    cwd: &str,
    relative_path: String,
) -> Result<goat2_contracts::mcp_app::AssetUrl, CommandError> {
    let ws = validate_peer_thread_cwd(host, thread_id, Some(cwd), WorkspaceAccess::Read)
        .await?
        .ok_or_else(|| command_error(Reason::NotAvailable, "Thread has no workspace folder."))?;
    let canonical = ws.canonical_cwd;
    let assets = host.asset_service().clone();
    let thread_id = thread_id.clone();
    tokio::task::spawn_blocking(move || {
        assets
            .mint_workspace_asset(&canonical, &relative_path, Some(&thread_id))
            .map_err(|failure| Box::new(failure.to_command_error()))
    })
    .await
    .map_err(|e| command_error(Reason::Internal, e.to_string()))?
    .map_err(|error| *error)
}

async fn execute_workspace_panel(
    host: &Host,
    thread_id: &ThreadId,
    frame: Box<ClientFrame>,
) -> Result<Value, CommandError> {
    let args = frame_read_args(&frame);
    match *frame {
        ClientFrame::WorkspaceListEntries {
            cwd,
            directory_path,
            ..
        } => {
            let ws = validate_peer_thread_cwd(host, thread_id, Some(&cwd), WorkspaceAccess::Read)
                .await?
                .ok_or_else(|| {
                    command_error(Reason::NotAvailable, "Thread has no workspace folder.")
                })?;
            let service = host.files();
            let internal = host.files_internal_dir();
            let scope = crate::files::policy::ThreadInternalScope::from_card(
                thread_id,
                host.store().card(thread_id).as_ref(),
            );
            let canonical = ws.canonical_cwd;
            let listing = tokio::task::spawn_blocking(move || {
                service.list_excluding_with_scope(
                    &canonical,
                    &directory_path,
                    internal.as_deref(),
                    Some(&scope),
                )
            })
            .await
            .map_err(|e| command_error(Reason::Internal, e.to_string()))?
            .map_err(|e| e.to_command_error())?;
            serde_json::to_value(CommandValue {
                workspace_listing: Some(listing),
                ..Default::default()
            })
            .map_err(|e| command_error(Reason::Internal, e.to_string()))
        }
        ClientFrame::WorkspaceReadFile {
            req_id,
            client_request_id,
            cwd,
            relative_path,
            allow_missing,
            range,
            ..
        } => {
            host.reserve_read(&client_request_id, args).await?;
            let ws = validate_peer_thread_cwd(
                host,
                thread_id,
                Some(cwd.as_str()),
                WorkspaceAccess::Read,
            )
            .await?
            .ok_or_else(|| {
                command_error(Reason::NotAvailable, "Thread has no workspace folder.")
            })?;
            let budget = crate::files::file_io::read_budget(&req_id)
                .and_then(|b| b.checked_sub(PEER_RPC_ENVELOPE_HEADROOM))
                .ok_or_else(|| {
                    command_error(
                        Reason::PayloadTooLarge,
                        "the request id leaves no room for the file",
                    )
                })?;
            let canonical = ws.canonical_cwd;
            let internal = host.files_internal_dir();
            let scope = crate::files::policy::ThreadInternalScope::from_card(
                thread_id,
                host.store().card(thread_id).as_ref(),
            );
            let file = tokio::task::spawn_blocking(move || {
                crate::files::file_io::read_with_scope(
                    &canonical,
                    &relative_path,
                    allow_missing.unwrap_or(false),
                    range,
                    internal.as_deref(),
                    Some(&scope),
                    budget,
                )
            })
            .await
            .map_err(|_| command_error(Reason::Internal, "the file read did not finish"))?
            .map_err(|e| e.to_command_error())?;
            serde_json::to_value(CommandValue {
                workspace_file: Some(file),
                ..Default::default()
            })
            .map_err(|e| command_error(Reason::Internal, e.to_string()))
        }
        // A save or New folder: the thread's folder checked for writing, then this host's own command.
        mut frame @ (ClientFrame::WorkspaceWriteFile { .. }
        | ClientFrame::WorkspaceCreateDirectory { .. }) => {
            let (ClientFrame::WorkspaceWriteFile { ref mut cwd, .. }
            | ClientFrame::WorkspaceCreateDirectory { ref mut cwd, .. }) = frame
            else {
                unreachable!()
            };
            let ws = validate_peer_thread_cwd(
                host,
                thread_id,
                Some(cwd.as_str()),
                WorkspaceAccess::Write,
            )
            .await?
            .ok_or_else(|| {
                command_error(Reason::NotAvailable, "Thread has no workspace folder.")
            })?;
            *cwd = canonical_project_text(&ws.canonical_cwd)?;
            let value = super::remote_settings::boxed_command(host, frame).await?;
            serde_json::to_value(value).map_err(|e| command_error(Reason::Internal, e.to_string()))
        }
        ClientFrame::WorkspaceGitStatus {
            client_request_id,
            cwd,
            ..
        } => {
            host.reserve_read(&client_request_id, args).await?;
            let ws = validate_peer_thread_cwd(
                host,
                thread_id,
                Some(cwd.as_str()),
                WorkspaceAccess::Read,
            )
            .await?
            .ok_or_else(|| {
                command_error(Reason::NotAvailable, "Thread has no workspace folder.")
            })?;
            validate_peer_git_repo_boundary(&ws).await?;
            let service = host.files();
            let canonical = ws.canonical_cwd;
            let list = tokio::task::spawn_blocking(move || service.git_status(&canonical))
                .await
                .map_err(|e| command_error(Reason::Internal, e.to_string()))?
                .map_err(|e| e.to_command_error())?;
            serde_json::to_value(CommandValue {
                workspace_git_status: Some(list),
                ..Default::default()
            })
            .map_err(|e| command_error(Reason::Internal, e.to_string()))
        }
        ClientFrame::WorkspaceSearchEntries {
            client_request_id,
            mut input,
            ..
        } => {
            host.reserve_read(&client_request_id, args).await?;
            let ws = validate_peer_thread_cwd(
                host,
                thread_id,
                Some(input.cwd.as_str()),
                WorkspaceAccess::Read,
            )
            .await?
            .ok_or_else(|| {
                command_error(Reason::NotAvailable, "Thread has no workspace folder.")
            })?;
            input.cwd = canonical_project_text(&ws.canonical_cwd)?;
            let service = host.files();
            let internal = host.files_internal_dir();
            let found = tokio::task::spawn_blocking(move || {
                service.search_entries_indexed(&input, internal.as_deref())
            })
            .await
            .map_err(|e| command_error(Reason::Internal, e.to_string()))?
            .map_err(|e| e.to_command_error())?;
            serde_json::to_value(CommandValue {
                workspace_search_entries: Some(found),
                ..Default::default()
            })
            .map_err(|e| command_error(Reason::Internal, e.to_string()))
        }
        ClientFrame::WorkspaceSearchContents {
            client_request_id,
            mut input,
            ..
        } => {
            host.reserve_read(&client_request_id, args).await?;
            let ws = validate_peer_thread_cwd(
                host,
                thread_id,
                Some(input.cwd.as_str()),
                WorkspaceAccess::Read,
            )
            .await?
            .ok_or_else(|| {
                command_error(Reason::NotAvailable, "Thread has no workspace folder.")
            })?;
            input.cwd = canonical_project_text(&ws.canonical_cwd)?;
            let service = host.files();
            let internal = host.files_internal_dir();
            let found = tokio::task::spawn_blocking(move || {
                service.search_contents_excluding(&input, internal.as_deref())
            })
            .await
            .map_err(|e| command_error(Reason::Internal, e.to_string()))?
            .map_err(|e| e.to_command_error())?;
            serde_json::to_value(CommandValue {
                workspace_search_contents: Some(found),
                ..Default::default()
            })
            .map_err(|e| command_error(Reason::Internal, e.to_string()))
        }
        _ => Err(command_error(
            Reason::InvalidRequest,
            "unsupported remote panel frame",
        )),
    }
}

async fn execute_terminal_panel(
    host: &Host,
    thread_id: &ThreadId,
    frame: Box<ClientFrame>,
    allow: Option<crate::terminal::client::FrameGuard>,
) -> Result<Value, CommandError> {
    match *frame {
        ClientFrame::TerminalOpen {
            client_request_id,
            thread_id,
            cwd,
            shell,
            cols,
            rows,
            ..
        } => {
            let ws = validate_peer_thread_cwd(
                host,
                &thread_id,
                cwd.as_deref(),
                WorkspaceAccess::Terminal,
            )
            .await?
            .ok_or_else(|| {
                command_error(Reason::NotAvailable, "Thread has no workspace folder.")
            })?;
            let service = host.terminals().ok_or_else(|| {
                command_error(
                    Reason::NotAvailable,
                    "terminals are not available in this host",
                )
            })?;
            let value = Box::pin(crate::terminal::ws::open(
                host,
                &service,
                &client_request_id,
                &thread_id,
                Some(ws.canonical_cwd),
                shell,
                cols,
                rows,
            ))
            .await?;
            serde_json::to_value(value).map_err(|e| command_error(Reason::Internal, e.to_string()))
        }
        frame @ ClientFrame::TerminalOpenTui { .. } => {
            validate_peer_thread_cwd(host, thread_id, None, WorkspaceAccess::Terminal).await?;
            let value = super::remote_settings::boxed_command(host, frame).await?;
            serde_json::to_value(value).map_err(|e| command_error(Reason::Internal, e.to_string()))
        }
        ClientFrame::TerminalList { thread_id, .. } => {
            validate_peer_thread_cwd(host, &thread_id, None, WorkspaceAccess::Read).await?;
            let service = host.terminals().ok_or_else(|| {
                command_error(
                    Reason::NotAvailable,
                    "terminals are not available in this host",
                )
            })?;
            let list = service
                .list(thread_id.as_str())
                .await
                .map_err(crate::terminal::ws::command_err)?;
            serde_json::to_value(CommandValue {
                thread_id: Some(thread_id),
                terminals: Some(list.into_iter().map(crate::terminal::ws::summary).collect()),
                ..Default::default()
            })
            .map_err(|e| command_error(Reason::Internal, e.to_string()))
        }
        ClientFrame::TerminalClose { terminal_id, .. } => {
            let service = validate_peer_terminal_owner(host, thread_id, &terminal_id).await?;
            service
                .close(&terminal_id)
                .await
                .map_err(crate::terminal::ws::command_err)?;
            serde_json::to_value(CommandValue {
                accepted: Some(true),
                ..Default::default()
            })
            .map_err(|e| command_error(Reason::Internal, e.to_string()))
        }
        ClientFrame::TerminalClear { terminal_id, .. } => {
            let service = validate_peer_terminal_owner(host, thread_id, &terminal_id).await?;
            service
                .clear(&terminal_id)
                .await
                .map_err(crate::terminal::ws::command_err)?;
            serde_json::to_value(CommandValue {
                accepted: Some(true),
                ..Default::default()
            })
            .map_err(|e| command_error(Reason::Internal, e.to_string()))
        }
        ClientFrame::TerminalRestart {
            client_request_id,
            terminal_id,
            cols,
            rows,
            ..
        } => {
            let (service, info) =
                validate_peer_terminal_owner_info(host, thread_id, &terminal_id).await?;
            let ws = validate_peer_thread_cwd(
                host,
                thread_id,
                Some(&info.cwd),
                WorkspaceAccess::Terminal,
            )
            .await?
            .ok_or_else(|| {
                command_error(Reason::NotAvailable, "Thread has no workspace folder.")
            })?;
            let value = Box::pin(crate::terminal::ws::restart_in_cwd(
                host,
                &service,
                &client_request_id,
                &terminal_id,
                cols,
                rows,
                Some(&ws.canonical_cwd),
            ))
            .await?;
            serde_json::to_value(value).map_err(|e| command_error(Reason::Internal, e.to_string()))
        }
        ClientFrame::TerminalInput {
            terminal_id, data, ..
        } => {
            if let Some(problem) = crate::terminal::ws::input_problem(&data) {
                return Err(command_error(Reason::InvalidRequest, problem));
            }
            let service = validate_peer_terminal_owner(host, thread_id, &terminal_id).await?;
            if let Some(guard) = allow {
                if !guard() {
                    return Err(command_error(
                        Reason::NotAllowed,
                        "Peer is not permitted to access thread panels on this machine",
                    ));
                }
                service
                    .write_guarded(&terminal_id, data.as_bytes(), guard)
                    .await
                    .map_err(crate::terminal::ws::command_err)?;
            } else {
                service
                    .write(&terminal_id, data.as_bytes())
                    .await
                    .map_err(crate::terminal::ws::command_err)?;
            }
            serde_json::to_value(CommandValue {
                accepted: Some(true),
                ..Default::default()
            })
            .map_err(|e| command_error(Reason::Internal, e.to_string()))
        }
        ClientFrame::TerminalResize {
            terminal_id,
            cols,
            rows,
            ..
        } => {
            if let Some(problem) = crate::terminal::ws::grid_problem(cols, rows) {
                return Err(command_error(Reason::InvalidRequest, problem));
            }
            let service = validate_peer_terminal_owner(host, thread_id, &terminal_id).await?;
            if let Some(guard) = allow {
                if !guard() {
                    return Err(command_error(
                        Reason::NotAllowed,
                        "Peer is not permitted to access thread panels on this machine",
                    ));
                }
                service
                    .resize_guarded(&terminal_id, cols, rows, guard)
                    .await
                    .map_err(crate::terminal::ws::command_err)?;
            } else {
                service
                    .resize(&terminal_id, cols, rows)
                    .await
                    .map_err(crate::terminal::ws::command_err)?;
            }
            serde_json::to_value(CommandValue {
                accepted: Some(true),
                ..Default::default()
            })
            .map_err(|e| command_error(Reason::Internal, e.to_string()))
        }
        _ => Err(command_error(
            Reason::InvalidRequest,
            "unsupported remote panel frame",
        )),
    }
}

async fn execute_vcs_panel(
    host: &Host,
    thread_id: &ThreadId,
    frame: Box<ClientFrame>,
) -> Result<Value, CommandError> {
    match *frame {
        ClientFrame::VcsCommits {
            thread_id, run_id, ..
        } => {
            let ws =
                validate_peer_thread_cwd(host, &thread_id, None, WorkspaceAccess::ReadWorkspace)
                    .await?
                    .ok_or_else(|| {
                        command_error(Reason::NotAvailable, "Thread has no workspace folder.")
                    })?;
            validate_peer_git_repo_boundary(&ws).await?;
            let _permit = PEER_VCS_READS.try_acquire().map_err(|_| CommandError {
                code: goat2_contracts::AgentSurfaceErrorCode::Unavailable,
                reason: "busy".into(),
                message: "too many diff reads in flight".into(),
                retryable: true,
                details: None,
            })?;
            let svc = host
                .checkpoints()
                .ok_or_else(|| command_error(Reason::NotAvailable, "this host serves no diffs"))?;
            let list = svc
                .local_commits(&thread_id, &ws.canonical_cwd, run_id.as_ref())
                .await
                .map_err(|e| command_error(Reason::NotAvailable, e.to_string()))?;
            serde_json::to_value(list).map_err(|e| command_error(Reason::Internal, e.to_string()))
        }
        ClientFrame::VcsDiff {
            thread_id,
            scope,
            run_id,
            ignore_whitespace,
            base_ref,
            commit_sha,
            ..
        } => {
            let res: Result<serde_json::Value, CommandError> = async {
                crate::checkpoint::validate_commit_selector(&scope, commit_sha.as_deref())
                    .map_err(|(_, message)| command_error(Reason::InvalidRequest, message))?;
                let ws = validate_peer_thread_cwd(
                    host,
                    &thread_id,
                    None,
                    WorkspaceAccess::ReadWorkspace,
                )
                .await?
                .ok_or_else(|| {
                    command_error(
                        Reason::NotAvailable,
                        "Thread has no workspace folder (missing_file).",
                    )
                })?;
                validate_peer_git_repo_boundary(&ws).await?;
                let _permit = PEER_VCS_READS.try_acquire().map_err(|_| CommandError {
                    code: goat2_contracts::AgentSurfaceErrorCode::Unavailable,
                    reason: "busy".to_owned(),
                    message: "too many diff reads in flight".to_owned(),
                    retryable: true,
                    details: None,
                })?;
                let svc = host.checkpoints().ok_or_else(|| {
                    command_error(Reason::NotAvailable, "this host serves no diffs")
                })?;
                let store = host.store();
                let mut diff = if let Some(sha) = commit_sha.as_deref() {
                    svc.commit_diff(
                        &thread_id,
                        &ws.canonical_cwd,
                        run_id.as_ref(),
                        sha,
                        ignore_whitespace.unwrap_or(true),
                    )
                    .await
                    .map_err(|e| command_error(Reason::NotAvailable, e.to_string()))?
                } else {
                    Box::pin(crate::checkpoint::serve_diff_in_cwd(
                        store.as_ref(),
                        &svc,
                        &thread_id,
                        &ws.canonical_cwd,
                        &scope,
                        run_id.as_ref(),
                        ignore_whitespace.unwrap_or(true),
                        base_ref.as_ref().map(|b| b.as_str()),
                    ))
                    .await
                };
                let disk_critical = host
                    .host_status()
                    .is_some_and(|s| s.disk.level == goat2_contracts::HostPressureLevel::Critical);
                goat2_host_ports::ws::remote_panel::finalize_remote_vcs_diff(
                    &thread_id,
                    &scope,
                    &mut diff,
                    disk_critical,
                );
                serde_json::to_value(diff)
                    .map_err(|e| command_error(Reason::Internal, e.to_string()))
            }
            .await;
            if let Err(ref err) = res {
                goat2_host_ports::ws::remote_panel::log_remote_vcs_diff_error(
                    &thread_id, &scope, "vcs_diff", err,
                );
            }
            res
        }
        ClientFrame::VcsPatch {
            thread_id,
            from,
            to,
            paths,
            ignore_whitespace,
            ..
        } => {
            let ws =
                validate_peer_thread_cwd(host, &thread_id, None, WorkspaceAccess::ReadWorkspace)
                    .await?
                    .ok_or_else(|| {
                        command_error(Reason::NotAvailable, "Thread has no workspace folder.")
                    })?;
            validate_peer_git_repo_boundary(&ws).await?;
            let _permit = PEER_VCS_READS.try_acquire().map_err(|_| CommandError {
                code: goat2_contracts::AgentSurfaceErrorCode::Unavailable,
                reason: "busy".to_owned(),
                message: "too many diff reads in flight".to_owned(),
                retryable: true,
                details: None,
            })?;
            let svc = host
                .checkpoints()
                .ok_or_else(|| command_error(Reason::NotAvailable, "this host serves no diffs"))?;
            let patch = Box::pin(crate::checkpoint::serve_patch_in_cwd(
                &svc,
                &thread_id,
                &ws.canonical_cwd,
                &from,
                &to,
                &paths,
                ignore_whitespace.unwrap_or(true),
            ))
            .await
            .map_err(|(code, message)| CommandError {
                code: goat2_contracts::AgentSurfaceErrorCode::FailedPrecondition,
                reason: code.to_string(),
                message,
                retryable: false,
                details: None,
            })?;
            serde_json::to_value(patch).map_err(|e| command_error(Reason::Internal, e.to_string()))
        }
        ClientFrame::VcsDiffFileContents {
            thread_id,
            from,
            to,
            old_path,
            new_path,
            change_type,
            ..
        } => {
            let ws =
                validate_peer_thread_cwd(host, &thread_id, None, WorkspaceAccess::ReadWorkspace)
                    .await?
                    .ok_or_else(|| {
                        command_error(Reason::NotAvailable, "Thread has no workspace folder.")
                    })?;
            validate_peer_git_repo_boundary(&ws).await?;
            let _permit = PEER_VCS_READS.try_acquire().map_err(|_| CommandError {
                code: goat2_contracts::AgentSurfaceErrorCode::Unavailable,
                reason: "busy".to_owned(),
                message: "too many diff reads in flight".to_owned(),
                retryable: true,
                details: None,
            })?;
            let svc = host
                .checkpoints()
                .ok_or_else(|| command_error(Reason::NotAvailable, "this host serves no diffs"))?;
            let contents = Box::pin(crate::checkpoint::serve_diff_file_contents_in_cwd(
                &svc,
                &thread_id,
                &ws.canonical_cwd,
                &from,
                &to,
                &old_path,
                &new_path,
                change_type,
            ))
            .await
            .map_err(|(code, message)| CommandError {
                code: if code == "payload_too_large" {
                    goat2_contracts::AgentSurfaceErrorCode::ResourceExhausted
                } else {
                    goat2_contracts::AgentSurfaceErrorCode::FailedPrecondition
                },
                reason: code.to_string(),
                message,
                retryable: false,
                details: None,
            })?;
            serde_json::to_value(contents)
                .map_err(|e| command_error(Reason::Internal, e.to_string()))
        }
        frame @ ClientFrame::ListRefs { .. } => {
            let ClientFrame::ListRefs { ref cwd, .. } = frame else {
                unreachable!()
            };
            let ws = validate_peer_thread_cwd(
                host,
                thread_id,
                Some(cwd.as_str()),
                WorkspaceAccess::Read,
            )
            .await?
            .ok_or_else(|| {
                command_error(Reason::NotAvailable, "Thread has no workspace folder.")
            })?;
            validate_peer_git_repo_boundary(&ws).await?;
            let Ok((_req_id, _machine, mut request)) = crate::vcs_refs::take_frame(frame) else {
                return Err(command_error(Reason::InvalidRequest, "invalid list_refs"));
            };
            request.cwd = ws.canonical_cwd;
            let list = tokio::task::spawn_blocking(move || crate::vcs_refs::list_refs(&request))
                .await
                .map_err(|e| command_error(Reason::Internal, e.to_string()))?
                .map_err(|e| crate::vcs_refs::error_reply(&e))?;
            serde_json::to_value(CommandValue {
                list_refs: Some(list),
                ..Default::default()
            })
            .map_err(|e| command_error(Reason::Internal, e.to_string()))
        }
        _ => Err(command_error(
            Reason::InvalidRequest,
            "unsupported remote panel frame",
        )),
    }
}

async fn execute_forge_panel(
    host: &Host,
    thread_id: &ThreadId,
    frame: Box<ClientFrame>,
) -> Result<Value, CommandError> {
    match *frame {
        mut frame @ (ClientFrame::GitStatus { .. }
        | ClientFrame::VcsRefreshUpstream { .. }
        | ClientFrame::ForgeProviders { .. }
        | ClientFrame::PullRequestList { .. }
        | ClientFrame::PullRequestSearch { .. }
        | ClientFrame::PullRequestGet { .. }
        | ClientFrame::PullRequestCapabilities { .. }
        | ClientFrame::PullRequestReviewerCandidates { .. }
        | ClientFrame::PullRequestLabelCandidates { .. }
        | ClientFrame::PullRequestBaseCandidates { .. }
        | ClientFrame::PullRequestMilestoneCandidates { .. }
        | ClientFrame::PullRequestAssigneeCandidates { .. }
        | ClientFrame::PullRequestCheckLog { .. }
        | ClientFrame::IssueGet { .. }
        | ClientFrame::IssueComments { .. }
        | ClientFrame::IssueSearch { .. }
        | ClientFrame::IssueWrite { .. }
        | ClientFrame::PullRequestWorkflowRuns { .. }
        | ClientFrame::PullRequestDeployments { .. }
        | ClientFrame::PullRequestTimeline { .. }
        | ClientFrame::PullRequestViewedFiles { .. }
        | ClientFrame::PullRequestDiff { .. }
        | ClientFrame::PullRequestDiffFileContents { .. }
        | ClientFrame::PullRequestLinkedThreads { .. }
        | ClientFrame::ThreadPullRequest { .. })
            if !matches!(&frame, ClientFrame::IssueWrite { input, .. } if input.is_mutation()) =>
        {
            let cwd_opt = match &frame {
                ClientFrame::GitStatus { cwd, .. }
                | ClientFrame::VcsRefreshUpstream { cwd, .. }
                | ClientFrame::PullRequestList { cwd, .. }
                | ClientFrame::PullRequestSearch { cwd, .. }
                | ClientFrame::PullRequestGet { cwd, .. }
                | ClientFrame::PullRequestCapabilities { cwd, .. }
                | ClientFrame::PullRequestReviewerCandidates { cwd, .. }
                | ClientFrame::PullRequestLabelCandidates { cwd, .. }
                | ClientFrame::PullRequestBaseCandidates { cwd, .. }
                | ClientFrame::PullRequestMilestoneCandidates { cwd, .. }
                | ClientFrame::PullRequestAssigneeCandidates { cwd, .. }
                | ClientFrame::PullRequestCheckLog { cwd, .. }
                | ClientFrame::IssueGet { cwd, .. }
                | ClientFrame::IssueComments { cwd, .. }
                | ClientFrame::IssueSearch { cwd, .. }
                | ClientFrame::IssueWrite { cwd, .. }
                | ClientFrame::PullRequestWorkflowRuns { cwd, .. }
                | ClientFrame::PullRequestDeployments { cwd, .. }
                | ClientFrame::PullRequestTimeline { cwd, .. }
                | ClientFrame::PullRequestViewedFiles { cwd, .. }
                | ClientFrame::PullRequestDiff { cwd, .. }
                | ClientFrame::PullRequestDiffFileContents { cwd, .. }
                | ClientFrame::PullRequestLinkedThreads { cwd, .. } => Some(cwd.as_str()),
                ClientFrame::ForgeProviders { cwd, .. } => cwd.as_ref().map(|c| c.as_str()),
                ClientFrame::ThreadPullRequest { .. } => None,
                _ => None,
            };
            if let Some(ws) =
                validate_peer_thread_cwd(host, thread_id, cwd_opt, WorkspaceAccess::Read).await?
            {
                validate_peer_git_repo_boundary(&ws).await?;
                let canonical = canonical_project_text(&ws.canonical_cwd)?;
                match &mut frame {
                    ClientFrame::GitStatus { cwd, .. }
                    | ClientFrame::VcsRefreshUpstream { cwd, .. }
                    | ClientFrame::PullRequestList { cwd, .. }
                    | ClientFrame::PullRequestSearch { cwd, .. }
                    | ClientFrame::PullRequestGet { cwd, .. }
                    | ClientFrame::PullRequestCapabilities { cwd, .. }
                    | ClientFrame::PullRequestReviewerCandidates { cwd, .. }
                    | ClientFrame::PullRequestLabelCandidates { cwd, .. }
                    | ClientFrame::PullRequestBaseCandidates { cwd, .. }
                    | ClientFrame::PullRequestMilestoneCandidates { cwd, .. }
                    | ClientFrame::PullRequestAssigneeCandidates { cwd, .. }
                    | ClientFrame::PullRequestCheckLog { cwd, .. }
                    | ClientFrame::IssueGet { cwd, .. }
                    | ClientFrame::IssueComments { cwd, .. }
                    | ClientFrame::IssueSearch { cwd, .. }
                    | ClientFrame::IssueWrite { cwd, .. }
                    | ClientFrame::PullRequestWorkflowRuns { cwd, .. }
                    | ClientFrame::PullRequestDeployments { cwd, .. }
                    | ClientFrame::PullRequestTimeline { cwd, .. }
                    | ClientFrame::PullRequestViewedFiles { cwd, .. }
                    | ClientFrame::PullRequestDiff { cwd, .. }
                    | ClientFrame::PullRequestDiffFileContents { cwd, .. }
                    | ClientFrame::PullRequestLinkedThreads { cwd, .. } => *cwd = canonical,
                    ClientFrame::ForgeProviders { cwd, .. } => *cwd = Some(canonical),
                    _ => {}
                }
            }
            let Ok(taken) = crate::forge::ws::take_read_frame(frame) else {
                return Err(command_error(Reason::InvalidRequest, "invalid forge read"));
            };
            host.reserve_read(taken.key(), taken.args()).await?;
            let forge = WsHost::forge(host)
                .ok_or_else(|| crate::forge::ws::missing_forge_error(&taken.request))?;
            let value = Box::pin(crate::forge::ws::execute_read_scoped(
                host,
                &forge,
                taken.request,
                Some(thread_id),
            ))
            .await?;
            serde_json::to_value(value).map_err(|e| command_error(Reason::Internal, e.to_string()))
        }
        mut frame @ (ClientFrame::GitPull { .. }
        | ClientFrame::IssueWrite { .. }
        | ClientFrame::PullRequestRunAction { .. }
        | ClientFrame::PullRequestUpdate { .. }
        | ClientFrame::PullRequestComment { .. }
        | ClientFrame::PullRequestUpdateComment { .. }
        | ClientFrame::PullRequestSubmitReview { .. }
        | ClientFrame::PullRequestReplyThread { .. }
        | ClientFrame::PullRequestSetThreadResolution { .. }
        | ClientFrame::PullRequestSetReaction { .. }
        | ClientFrame::PullRequestSetFileViewed { .. }
        | ClientFrame::PullRequestRequestReviewers { .. }
        | ClientFrame::PullRequestSetLabels { .. }
        | ClientFrame::PullRequestSetMilestone { .. }
        | ClientFrame::PullRequestSetAssignees { .. }
        | ClientFrame::GitRunAction { .. }
        | ClientFrame::GitCreateBranch { .. }
        | ClientFrame::GitCheckoutBranch { .. }
        | ClientFrame::GitPreparePullRequestThread { .. }
        | ClientFrame::GitInit { .. }
        | ClientFrame::GitApplyPatch { .. }
        | ClientFrame::PublishRepository { .. }
        | ClientFrame::GitDeleteBranch { .. }) => {
            // The pull request checkout checks the Git boundary in its durable command handler, after
            // its reservation is persisted; other panel writes check it here.
            let checks_boundary =
                !matches!(&frame, ClientFrame::GitPreparePullRequestThread { .. });
            let cwd = match &mut frame {
                ClientFrame::GitPull { cwd, .. }
                | ClientFrame::GitRunAction { cwd, .. }
                | ClientFrame::IssueWrite { cwd, .. }
                | ClientFrame::PullRequestRunAction { cwd, .. }
                | ClientFrame::PullRequestUpdate { cwd, .. }
                | ClientFrame::PullRequestComment { cwd, .. }
                | ClientFrame::PullRequestUpdateComment { cwd, .. }
                | ClientFrame::PullRequestSubmitReview { cwd, .. }
                | ClientFrame::PullRequestReplyThread { cwd, .. }
                | ClientFrame::PullRequestSetThreadResolution { cwd, .. }
                | ClientFrame::PullRequestSetReaction { cwd, .. }
                | ClientFrame::PullRequestSetFileViewed { cwd, .. }
                | ClientFrame::PullRequestRequestReviewers { cwd, .. }
                | ClientFrame::PullRequestSetLabels { cwd, .. }
                | ClientFrame::PullRequestSetMilestone { cwd, .. }
                | ClientFrame::PullRequestSetAssignees { cwd, .. }
                | ClientFrame::GitCreateBranch { cwd, .. }
                | ClientFrame::GitCheckoutBranch { cwd, .. }
                | ClientFrame::GitPreparePullRequestThread { cwd, .. }
                | ClientFrame::GitInit { cwd, .. }
                | ClientFrame::GitApplyPatch { cwd, .. }
                | ClientFrame::PublishRepository { cwd, .. }
                | ClientFrame::GitDeleteBranch { cwd, .. } => cwd,
                _ => unreachable!(),
            };
            let ws = validate_peer_thread_cwd(
                host,
                thread_id,
                Some(cwd.as_str()),
                WorkspaceAccess::Write,
            )
            .await?
            .ok_or_else(|| {
                command_error(Reason::NotAvailable, "Thread has no workspace folder.")
            })?;
            if checks_boundary {
                validate_peer_git_repo_boundary(&ws).await?;
            }
            *cwd = canonical_project_text(&ws.canonical_cwd)?;
            let value = super::remote_settings::boxed_command(host, frame).await?;
            serde_json::to_value(value).map_err(|e| command_error(Reason::Internal, e.to_string()))
        }
        frame @ (ClientFrame::LinkThreadPullRequest { .. }
        | ClientFrame::UnlinkThreadPullRequest { .. }
        | ClientFrame::WatchThreadPullRequest { .. }) => {
            validate_peer_thread_cwd(host, thread_id, None, WorkspaceAccess::Write).await?;
            let value = super::remote_settings::boxed_command(host, frame).await?;
            serde_json::to_value(value).map_err(|e| command_error(Reason::Internal, e.to_string()))
        }
        _ => Err(command_error(
            Reason::InvalidRequest,
            "unsupported remote panel frame",
        )),
    }
}

#[cfg(test)]
mod forge_unavailable_tests {
    use super::*;

    #[test]
    fn remote_pr_read_without_forge_uses_disabled_reason() {
        let frame: ClientFrame = serde_json::from_value(serde_json::json!({"type":"pull_request_timeline","reqId":"r","clientRequestId":"c","cwd":"/repo","threadId":"t","pullRequest":{"host":"github.com","repository":"owner/repo","number":1}})).unwrap();
        let taken = crate::forge::ws::take_read_frame(frame).unwrap();
        assert_eq!(
            crate::forge::ws::missing_forge_error(&taken.request).reason,
            "forge_disabled"
        );
        let git: ClientFrame = serde_json::from_value(serde_json::json!({"type":"git_status","reqId":"r","clientRequestId":"c","cwd":"/repo","threadId":"t"})).unwrap();
        let taken = crate::forge::ws::take_read_frame(git).unwrap();
        assert_eq!(
            crate::forge::ws::missing_forge_error(&taken.request).reason,
            "not_available"
        );
    }
}
