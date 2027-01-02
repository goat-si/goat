//! Host-backed MCP handlers for the server.* tools: the local servers of the calling thread's project.

use crate::mcp::refusal;
use goat2_contracts::{ProjectId, ProjectServer};
use goat2_host_projects::project_servers::{ProjectServerError, StartRequest};
use serde_json::{Value, json};

use super::*;

const DEFAULT_LOG_BYTES: u32 = 16 * 1024;
const MAX_LOG_BYTES: u32 = 64 * 1024;

fn refused(error: ProjectServerError) -> SurfaceResult {
    let retryable = error.code == "unavailable";
    SurfaceResult::err(error.surface_code(), error.code, error.message, retryable)
}

fn answer(server: &ProjectServer) -> SurfaceResult {
    SurfaceResult::ok(json!({ "server": server }))
}

/// An agent reaches the servers of its own project only.
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' refusal type
fn project_of(host: &Host, caller: &Caller) -> Result<(ThreadCard, ProjectId), SurfaceResult> {
    let card = host
        .store()
        .card(&caller.thread_id)
        .ok_or_else(|| refusal::not_found("thread_not_found", "calling thread not found"))?;
    let project = card.project_id.clone().ok_or_else(|| {
        refusal::precondition(
            "project_required",
            "Servers belong to a project, and this thread has none. Use process.run.",
        )
    })?;
    Ok((card, project))
}

pub(super) async fn handle(host: &Host, caller: &Caller, path: &str, args: Value) -> SurfaceResult {
    run(host, caller, path, args)
        .await
        .unwrap_or_else(|refusal| refusal)
}

#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' refusal type
async fn run(
    host: &Host,
    caller: &Caller,
    path: &str,
    args: Value,
) -> Result<SurfaceResult, SurfaceResult> {
    let bad = |error: serde_json::Error| invalid_params(error.to_string());
    let (card, project) = project_of(host, caller)?;
    let servers = host.project_servers();
    Ok(match path {
        "server.start" => {
            let args: ServerStartArgs = serde_json::from_value(args).map_err(bad)?;
            let workspace = crate::worktree::wiring::resolve_thread_cwd(&card)
                .await
                .map_err(|error| refusal::unavailable("worktree_missing", error.to_string()))?;
            let mut extra = vec![PathBuf::from(&workspace)];
            if let Some(sub) = args.cwd.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                let candidate = PathBuf::from(sub);
                extra.push(if candidate.is_absolute() {
                    candidate
                } else {
                    PathBuf::from(&workspace).join(candidate)
                });
            }
            crate::core::mcp_ops::pre_program_checkpoint::snapshot_before_tool(
                host,
                caller,
                "server.start",
                &extra,
            )
            .await;
            if let Some(refusal) = crate::bot::pool_brain::call_deadline_refusal() {
                return Err(refusal);
            }
            let request = StartRequest {
                project_id: project,
                thread_id: caller.thread_id.clone(),
                workspace: workspace.into(),
                cwd: args.cwd,
                command: args.command,
                name: args.name,
            };
            let started = servers.start(request).await.map_err(refused)?;
            SurfaceResult::ok(
                json!({ "server": started.server, "deduplicated": started.deduplicated }),
            )
        }
        "server.list" => {
            serde_json::from_value::<ServerListArgs>(args).map_err(bad)?;
            let list = servers.list(Some(&project)).map_err(refused)?;
            SurfaceResult::ok(json!({ "servers": list }))
        }
        "server.open" => {
            let args: ServerOpenArgs = serde_json::from_value(args).map_err(bad)?;
            answer(
                &servers
                    .open(&args.server_id, Some(&project))
                    .map_err(refused)?,
            )
        }
        "server.logs" => {
            let args: ServerLogsArgs = serde_json::from_value(args).map_err(bad)?;
            let max = args
                .tail_bytes
                .unwrap_or(DEFAULT_LOG_BYTES)
                .clamp(1, MAX_LOG_BYTES);
            let logs = servers.logs(&args.server_id, Some(&project)).await;
            let (server, logs) = logs.map_err(refused)?;
            let mut start = logs.len().saturating_sub(max as usize);
            while !logs.is_char_boundary(start) {
                start += 1;
            }
            SurfaceResult::ok(
                json!({ "server": server, "logs": logs[start..], "truncated": start > 0 }),
            )
        }
        "server.restart" => {
            let args: ServerWriteArgs = serde_json::from_value(args).map_err(bad)?;
            let extra: Vec<PathBuf> = servers
                .open(&args.server_id, Some(&project))
                .ok()
                .map(|server| PathBuf::from(server.cwd))
                .into_iter()
                .collect();
            crate::core::mcp_ops::pre_program_checkpoint::snapshot_before_tool(
                host,
                caller,
                "server.restart",
                &extra,
            )
            .await;
            if let Some(refusal) = crate::bot::pool_brain::call_deadline_refusal() {
                return Err(refusal);
            }
            let server = servers.restart(&args.server_id, Some(&project)).await;
            answer(&server.map_err(refused)?)
        }
        "server.stop" => {
            let args: ServerWriteArgs = serde_json::from_value(args).map_err(bad)?;
            answer(
                &servers
                    .stop(&args.server_id, Some(&project))
                    .await
                    .map_err(refused)?,
            )
        }
        "server.stop_all" => {
            serde_json::from_value::<ServerStopAllArgs>(args).map_err(bad)?;
            let all = servers
                .stop_all(Some(&project), false)
                .await
                .map_err(refused)?;
            SurfaceResult::ok(json!({
                "stopped": all.stopped,
                "skippedKeepRunningIds": all.skipped_keep_running,
            }))
        }
        _ => invalid_params(format!("{path} is not a server tool")),
    })
}

/// What a write says before a person is asked, or refuses without asking.
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' refusal type
pub(super) fn check_write(
    host: &Host,
    caller: &Caller,
    path: &str,
    args: &Value,
) -> Result<(), SurfaceResult> {
    let (_, project) = project_of(host, caller)?;
    let bad = |error: serde_json::Error| invalid_params(error.to_string());
    let key = match path {
        "server.start" => {
            let args: ServerStartArgs = serde_json::from_value(args.clone()).map_err(bad)?;
            goat2_host_projects::project_servers::check_command(&args.command).map_err(refused)?;
            args.client_request_id
        }
        "server.stop_all" => {
            serde_json::from_value::<ServerStopAllArgs>(args.clone())
                .map_err(bad)?
                .client_request_id
        }
        _ => {
            let args: ServerWriteArgs = serde_json::from_value(args.clone()).map_err(bad)?;
            let list = host
                .project_servers()
                .list(Some(&project))
                .map_err(refused)?;
            if !list
                .iter()
                .any(|server| server.server.server_id == args.server_id)
            {
                return Err(refused(ProjectServerError::not_found()));
            }
            args.client_request_id
        }
    };
    if key.trim().is_empty() || key.encode_utf16().count() > 256 {
        return Err(invalid_params(
            "clientRequestId must be 1 to 256 non-blank characters",
        ));
    }
    Ok(())
}
