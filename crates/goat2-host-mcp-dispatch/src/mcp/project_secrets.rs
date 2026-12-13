//! `project.secrets_check` MCP/RPC handler (P15-PR5): checks whether each configured secret
//! binding of a project (or task-folder member) can be read on this machine. Never returns
//! secret values—only key, source, status, and redacted diagnostic reason.

use goat2_contracts::ProjectId;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::McpSurface;
use crate::api::{Caller, ErrorCode, McpHost, SurfaceResult};

pub(crate) fn handles(path: &str) -> bool {
    path == "project.secrets_check"
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SecretsCheckArgs {
    project_id: ProjectId,
    #[serde(default)]
    member_id: Option<String>,
    #[serde(default)]
    host: Option<String>,
}

pub(crate) async fn handle_host(
    surface: &McpSurface,
    caller: &Caller,
    path: &str,
    args: Value,
) -> Option<SurfaceResult> {
    if !handles(path) {
        return None;
    }
    let parsed: SecretsCheckArgs = match serde_json::from_value(args.clone()) {
        Ok(v) => v,
        Err(e) => {
            return Some(SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_arguments",
                format!("invalid project.secrets_check arguments: {e}"),
                false,
            ));
        }
    };
    let host: &crate::core::Host = surface;
    let _fenced = match host.fence(caller).await {
        Ok(guard) => guard,
        Err(e) => return Some(*e),
    };
    if let Ok(Some(peer)) =
        crate::mcp::remote_dispatch::resolve_target_host(surface, parsed.host.as_deref())
    {
        let stripped = goat2_host_ports::remote_symmetry::without_host(args);
        return Some(
            crate::mcp::remote_dispatch::project_remote(
                surface,
                caller,
                &peer,
                "project.secrets_check",
                stripped,
            )
            .await,
        );
    }
    let projects = match surface.forge_state().projects() {
        Ok(p) => p,
        Err(reason) => {
            return Some(SurfaceResult::err(
                ErrorCode::Unavailable,
                "projects_unavailable",
                format!("Projects service unavailable: {reason}"),
                false,
            ));
        }
    };
    let Some(project) = projects.get(&parsed.project_id, false) else {
        return Some(SurfaceResult::err(
            ErrorCode::NotFound,
            "not_found",
            format!("Project {} not found", parsed.project_id),
            false,
        ));
    };
    let Some(data_dir) = surface.data_dir() else {
        return Some(SurfaceResult::err(
            ErrorCode::Unavailable,
            "data_dir_unavailable",
            "Host data directory is unavailable for project.secrets_check",
            false,
        ));
    };
    let reader = goat2_host_secrets::HostReferenceReader::from_data_dir(&data_dir);
    match goat2_host_ports::check_project_secrets(&project, parsed.member_id.as_deref(), &reader)
        .await
    {
        Ok(checks) => Some(SurfaceResult::ok(json!({
            "projectId": parsed.project_id,
            "memberId": parsed.member_id,
            "checks": checks,
        }))),
        Err(e) => Some(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "secrets_check_failed",
            e.to_string(),
            false,
        )),
    }
}
