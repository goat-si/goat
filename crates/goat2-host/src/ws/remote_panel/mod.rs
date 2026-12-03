//! Remote-thread Files, terminal and Git/Version Control routing over authenticated Pen 2 peers.
//!
//! Mirrors GOAT 1's environment-routed panels (`packages/client-runtime/src/state/projectCommands.ts:143-230`,
//! `state/terminal.ts:45-105`, `state/vcs.ts`, `rpc/client.ts:188-196` @ 916b5ccc1b2):
//! - Unary panel commands and reads travel over `/mesh/rpc` (`PeerRpcBody::UiThreadPanel`).
//! - Live terminal I/O (`subscribe_terminal`, `terminal_input`, `terminal_resize`), workspace watches
//!   (`subscribe_workspace`), and pull request leases (`subscribe_pull_request`) travel over `/mesh/panel_stream`.
//! - Every peer request MUST bind to an existing local `threadId` on the owning host and confines
//!   filesystem, git, and terminal operations to that thread's workspace or terminals. Never bounces two hops.

mod stream;
mod validate;

use goat2_contracts::{ClientFrame, CommandError, CommandValue, MachineRef, ThreadId};
use serde_json::Value;
use tokio::sync::Semaphore;

use super::WsHost;
use crate::api::{Reason, command_error};
use crate::core::Host;

pub(crate) use stream::RemotePanelConn;
pub(super) use stream::handle_ui_frame;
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

const ALLOWED_PANEL_TYPES: &[&str] = &[
    "workspace_list_entries",
    "workspace_read_file",
    "workspace_write_file",
    "workspace_git_status",
    "workspace_search_entries",
    "workspace_search_contents",
    "terminal_open",
    "terminal_open_tui",
    "terminal_list",
    "terminal_close",
    "terminal_clear",
    "terminal_restart",
    "terminal_input",
    "terminal_resize",
    "vcs_diff",
    "vcs_patch",
    "list_refs",
    "git_status",
    "git_run_action",
    "git_create_branch",
    "git_checkout_branch",
    "git_delete_branch",
    "forge_providers",
    "pull_request_list",
    "pull_request_get",
    "thread_pull_request",
    "link_thread_pull_request",
    "unlink_thread_pull_request",
];

/// Closed deserializer for `PeerRpcBody::UiThreadPanel`: accepts only thread-scoped panel frames
/// and refuses any frame targeting a third host (`machine` must be absent on the owning host).
pub(crate) fn deserialize_ui_thread_panel<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Box<ClientFrame>, D::Error> {
    use serde::Deserialize;
    use serde::de::Error;
    let value = Value::deserialize(d)?;
    let object = value
        .as_object()
        .ok_or_else(|| D::Error::custom("expected UI panel frame"))?;
    let kind = object
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| D::Error::custom("missing UI panel frame type"))?;
    if !ALLOWED_PANEL_TYPES.contains(&kind) {
        return Err(D::Error::custom("unsupported UI panel frame"));
    }
    if object.contains_key("machine") {
        return Err(D::Error::custom("peer panel frame must not carry machine"));
    }
    let frame: ClientFrame = serde_json::from_value(value).map_err(D::Error::custom)?;
    if panel_thread_id(&frame).is_none() {
        return Err(D::Error::custom("peer panel frame requires threadId"));
    }
    Ok(Box::new(frame))
}

pub(crate) fn panel_thread_id(frame: &ClientFrame) -> Option<&ThreadId> {
    match frame {
        ClientFrame::WorkspaceListEntries { thread_id, .. }
        | ClientFrame::WorkspaceReadFile { thread_id, .. }
        | ClientFrame::WorkspaceAssetUrl { thread_id, .. }
        | ClientFrame::WorkspaceGitStatus { thread_id, .. }
        | ClientFrame::WorkspaceSearchEntries { thread_id, .. }
        | ClientFrame::WorkspaceSearchContents { thread_id, .. }
        | ClientFrame::SubscribeWorkspace { thread_id, .. }
        | ClientFrame::TerminalClose { thread_id, .. }
        | ClientFrame::TerminalClear { thread_id, .. }
        | ClientFrame::TerminalRestart { thread_id, .. }
        | ClientFrame::SubscribeTerminal { thread_id, .. }
        | ClientFrame::TerminalInput { thread_id, .. }
        | ClientFrame::TerminalResize { thread_id, .. }
        | ClientFrame::ListRefs { thread_id, .. }
        | ClientFrame::GitStatus { thread_id, .. }
        | ClientFrame::GitRunAction { thread_id, .. }
        | ClientFrame::GitCreateBranch { thread_id, .. }
        | ClientFrame::GitCheckoutBranch { thread_id, .. }
        | ClientFrame::GitDeleteBranch { thread_id, .. }
        | ClientFrame::ForgeProviders { thread_id, .. }
        | ClientFrame::PullRequestList { thread_id, .. }
        | ClientFrame::PullRequestGet { thread_id, .. }
        | ClientFrame::SubscribePullRequest { thread_id, .. } => thread_id.as_ref(),
        ClientFrame::WorkspaceWriteFile { thread_id, .. }
        | ClientFrame::TerminalOpen { thread_id, .. }
        | ClientFrame::TerminalOpenTui { thread_id, .. }
        | ClientFrame::TerminalList { thread_id, .. }
        | ClientFrame::VcsDiff { thread_id, .. }
        | ClientFrame::VcsPatch { thread_id, .. }
        | ClientFrame::ThreadPullRequest { thread_id, .. }
        | ClientFrame::LinkThreadPullRequest { thread_id, .. }
        | ClientFrame::UnlinkThreadPullRequest { thread_id, .. } => Some(thread_id),
        _ => None,
    }
}

pub(crate) fn panel_machine(frame: &ClientFrame) -> Option<&MachineRef> {
    match frame {
        ClientFrame::WorkspaceListEntries { machine, .. }
        | ClientFrame::WorkspaceReadFile { machine, .. }
        | ClientFrame::WorkspaceWriteFile { machine, .. }
        | ClientFrame::WorkspaceAssetUrl { machine, .. }
        | ClientFrame::WorkspaceGitStatus { machine, .. }
        | ClientFrame::WorkspaceSearchEntries { machine, .. }
        | ClientFrame::WorkspaceSearchContents { machine, .. }
        | ClientFrame::SubscribeWorkspace { machine, .. }
        | ClientFrame::TerminalOpen { machine, .. }
        | ClientFrame::TerminalOpenTui { machine, .. }
        | ClientFrame::TerminalList { machine, .. }
        | ClientFrame::TerminalClose { machine, .. }
        | ClientFrame::TerminalClear { machine, .. }
        | ClientFrame::TerminalRestart { machine, .. }
        | ClientFrame::SubscribeTerminal { machine, .. }
        | ClientFrame::TerminalInput { machine, .. }
        | ClientFrame::TerminalResize { machine, .. }
        | ClientFrame::VcsDiff { machine, .. }
        | ClientFrame::VcsPatch { machine, .. }
        | ClientFrame::ListRefs { machine, .. }
        | ClientFrame::GitStatus { machine, .. }
        | ClientFrame::GitRunAction { machine, .. }
        | ClientFrame::GitCreateBranch { machine, .. }
        | ClientFrame::GitCheckoutBranch { machine, .. }
        | ClientFrame::GitDeleteBranch { machine, .. }
        | ClientFrame::ForgeProviders { machine, .. }
        | ClientFrame::PullRequestList { machine, .. }
        | ClientFrame::PullRequestGet { machine, .. }
        | ClientFrame::ThreadPullRequest { machine, .. }
        | ClientFrame::LinkThreadPullRequest { machine, .. }
        | ClientFrame::UnlinkThreadPullRequest { machine, .. }
        | ClientFrame::SubscribePullRequest { machine, .. } => machine.as_ref(),
        _ => None,
    }
}

pub(crate) fn clear_panel_machine(frame: &mut ClientFrame) -> bool {
    match frame {
        ClientFrame::WorkspaceListEntries { machine, .. }
        | ClientFrame::WorkspaceReadFile { machine, .. }
        | ClientFrame::WorkspaceWriteFile { machine, .. }
        | ClientFrame::WorkspaceAssetUrl { machine, .. }
        | ClientFrame::WorkspaceGitStatus { machine, .. }
        | ClientFrame::WorkspaceSearchEntries { machine, .. }
        | ClientFrame::WorkspaceSearchContents { machine, .. }
        | ClientFrame::SubscribeWorkspace { machine, .. }
        | ClientFrame::TerminalOpen { machine, .. }
        | ClientFrame::TerminalOpenTui { machine, .. }
        | ClientFrame::TerminalList { machine, .. }
        | ClientFrame::TerminalClose { machine, .. }
        | ClientFrame::TerminalClear { machine, .. }
        | ClientFrame::TerminalRestart { machine, .. }
        | ClientFrame::SubscribeTerminal { machine, .. }
        | ClientFrame::TerminalInput { machine, .. }
        | ClientFrame::TerminalResize { machine, .. }
        | ClientFrame::VcsDiff { machine, .. }
        | ClientFrame::VcsPatch { machine, .. }
        | ClientFrame::ListRefs { machine, .. }
        | ClientFrame::GitStatus { machine, .. }
        | ClientFrame::GitRunAction { machine, .. }
        | ClientFrame::GitCreateBranch { machine, .. }
        | ClientFrame::GitCheckoutBranch { machine, .. }
        | ClientFrame::GitDeleteBranch { machine, .. }
        | ClientFrame::ForgeProviders { machine, .. }
        | ClientFrame::PullRequestList { machine, .. }
        | ClientFrame::PullRequestGet { machine, .. }
        | ClientFrame::ThreadPullRequest { machine, .. }
        | ClientFrame::LinkThreadPullRequest { machine, .. }
        | ClientFrame::UnlinkThreadPullRequest { machine, .. }
        | ClientFrame::SubscribePullRequest { machine, .. } => {
            *machine = None;
            true
        }
        _ => false,
    }
}

pub(crate) fn is_mutating_panel_frame(frame: &ClientFrame) -> bool {
    matches!(
        frame,
        ClientFrame::WorkspaceWriteFile { .. }
            | ClientFrame::TerminalOpen { .. }
            | ClientFrame::TerminalOpenTui { .. }
            | ClientFrame::TerminalRestart { .. }
            | ClientFrame::TerminalInput { .. }
            | ClientFrame::TerminalResize { .. }
            | ClientFrame::GitRunAction { .. }
            | ClientFrame::GitCreateBranch { .. }
            | ClientFrame::GitCheckoutBranch { .. }
            | ClientFrame::GitDeleteBranch { .. }
            | ClientFrame::LinkThreadPullRequest { .. }
            | ClientFrame::UnlinkThreadPullRequest { .. }
    )
}

fn frame_read_args(frame: &ClientFrame) -> Value {
    let mut args = serde_json::to_value(frame).unwrap_or(Value::Null);
    if let Some(obj) = args.as_object_mut() {
        obj.remove("reqId");
    }
    args
}

/// Executes one authenticated peer `UiThreadPanel` frame locally on the thread's owning host.
pub(crate) async fn execute_peer_panel_frame(
    host: &Host,
    mut frame: Box<ClientFrame>,
    allow: Option<crate::terminal::client::FrameGuard>,
) -> Result<Value, CommandError> {
    if panel_machine(&frame).is_some() {
        return Err(command_error(
            Reason::InvalidRequest,
            "peer panel frame must not carry machine",
        ));
    }
    let thread_id = panel_thread_id(&frame).cloned().ok_or_else(|| {
        command_error(Reason::InvalidRequest, "peer panel frame requires threadId")
    })?;
    clear_panel_machine(&mut frame);

    match &*frame {
        ClientFrame::WorkspaceListEntries { .. }
        | ClientFrame::WorkspaceReadFile { .. }
        | ClientFrame::WorkspaceWriteFile { .. }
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
        ClientFrame::VcsDiff { .. }
        | ClientFrame::VcsPatch { .. }
        | ClientFrame::ListRefs { .. } => {
            Box::pin(execute_vcs_panel(host, &thread_id, frame)).await
        }
        ClientFrame::GitStatus { .. }
        | ClientFrame::ForgeProviders { .. }
        | ClientFrame::PullRequestList { .. }
        | ClientFrame::PullRequestGet { .. }
        | ClientFrame::ThreadPullRequest { .. }
        | ClientFrame::GitRunAction { .. }
        | ClientFrame::GitCreateBranch { .. }
        | ClientFrame::GitCheckoutBranch { .. }
        | ClientFrame::GitDeleteBranch { .. }
        | ClientFrame::LinkThreadPullRequest { .. }
        | ClientFrame::UnlinkThreadPullRequest { .. } => {
            Box::pin(execute_forge_panel(host, &thread_id, frame)).await
        }
        _ => Err(command_error(
            Reason::InvalidRequest,
            "unsupported remote panel frame",
        )),
    }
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
            let canonical = ws.canonical_cwd;
            let listing =
                tokio::task::spawn_blocking(move || service.list(&canonical, &directory_path))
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
            let file = tokio::task::spawn_blocking(move || {
                crate::files::file_io::read(
                    &canonical,
                    &relative_path,
                    allow_missing.unwrap_or(false),
                    range,
                    internal.as_deref(),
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
        mut frame @ ClientFrame::WorkspaceWriteFile { .. } => {
            let ClientFrame::WorkspaceWriteFile { ref mut cwd, .. } = frame else {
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
            let value = Box::pin(WsHost::command(host, frame)).await?;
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
            let value = Box::pin(WsHost::command(host, frame)).await?;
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
        ClientFrame::VcsDiff {
            thread_id,
            scope,
            run_id,
            ignore_whitespace,
            base_ref,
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
            let store = host.store();
            let diff = Box::pin(crate::checkpoint::serve_diff_in_cwd(
                store.as_ref(),
                &svc,
                &thread_id,
                &ws.canonical_cwd,
                &scope,
                run_id.as_ref(),
                ignore_whitespace.unwrap_or(true),
                base_ref.as_ref().map(|b| b.as_str()),
            ))
            .await;
            serde_json::to_value(diff).map_err(|e| command_error(Reason::Internal, e.to_string()))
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
        | ClientFrame::ForgeProviders { .. }
        | ClientFrame::PullRequestList { .. }
        | ClientFrame::PullRequestGet { .. }
        | ClientFrame::ThreadPullRequest { .. }) => {
            let cwd_opt = match &frame {
                ClientFrame::GitStatus { cwd, .. }
                | ClientFrame::PullRequestList { cwd, .. }
                | ClientFrame::PullRequestGet { cwd, .. } => Some(cwd.as_str()),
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
                    | ClientFrame::PullRequestList { cwd, .. }
                    | ClientFrame::PullRequestGet { cwd, .. } => *cwd = canonical,
                    ClientFrame::ForgeProviders { cwd, .. } => *cwd = Some(canonical),
                    _ => {}
                }
            }
            let Ok(taken) = crate::forge::ws::take_read_frame(frame) else {
                return Err(command_error(Reason::InvalidRequest, "invalid forge read"));
            };
            host.reserve_read(taken.key(), taken.args()).await?;
            let forge = WsHost::forge(host).ok_or_else(|| {
                command_error(Reason::NotAvailable, "forge is not available on this host")
            })?;
            let value =
                Box::pin(crate::forge::ws::execute_read(host, &forge, taken.request)).await?;
            serde_json::to_value(value).map_err(|e| command_error(Reason::Internal, e.to_string()))
        }
        mut frame @ (ClientFrame::GitRunAction { .. }
        | ClientFrame::GitCreateBranch { .. }
        | ClientFrame::GitCheckoutBranch { .. }
        | ClientFrame::GitDeleteBranch { .. }) => {
            let cwd_str = match &frame {
                ClientFrame::GitRunAction { cwd, .. }
                | ClientFrame::GitCreateBranch { cwd, .. }
                | ClientFrame::GitCheckoutBranch { cwd, .. }
                | ClientFrame::GitDeleteBranch { cwd, .. } => cwd.as_str(),
                _ => unreachable!(),
            };
            let ws =
                validate_peer_thread_cwd(host, thread_id, Some(cwd_str), WorkspaceAccess::Write)
                    .await?
                    .ok_or_else(|| {
                        command_error(Reason::NotAvailable, "Thread has no workspace folder.")
                    })?;
            validate_peer_git_repo_boundary(&ws).await?;
            let canonical = canonical_project_text(&ws.canonical_cwd)?;
            match &mut frame {
                ClientFrame::GitRunAction { cwd, .. }
                | ClientFrame::GitCreateBranch { cwd, .. }
                | ClientFrame::GitCheckoutBranch { cwd, .. }
                | ClientFrame::GitDeleteBranch { cwd, .. } => *cwd = canonical,
                _ => unreachable!(),
            }
            let value = Box::pin(WsHost::command(host, frame)).await?;
            serde_json::to_value(value).map_err(|e| command_error(Reason::Internal, e.to_string()))
        }
        frame @ (ClientFrame::LinkThreadPullRequest { .. }
        | ClientFrame::UnlinkThreadPullRequest { .. }) => {
            validate_peer_thread_cwd(host, thread_id, None, WorkspaceAccess::Write).await?;
            let value = Box::pin(WsHost::command(host, frame)).await?;
            serde_json::to_value(value).map_err(|e| command_error(Reason::Internal, e.to_string()))
        }
        _ => Err(command_error(
            Reason::InvalidRequest,
            "unsupported remote panel frame",
        )),
    }
}

#[cfg(test)]
mod tests;
