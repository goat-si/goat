//! The [McpHost] effect behind `repo.map`: the caller's workspace (its own thread, a direct child or
//! its own project, as `workspace.search`), refused when it holds GOAT's data folder, then the
//! process-wide repository map service with the host's sensitive-path policy and data-folder guard
//! on every folder and file it walks.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use goat2_host_ports::mcp::repo_map::RepoMapArgs;
use goat2_host_search::repo_map::{
    DenyFn, RepoMapError, RepoMapRequest, RepoMapService, cache_dir,
};

use super::*;

impl McpSurface {
    /// `repo.map` for `caller`.
    pub(super) async fn mcp_repo_map(
        &self,
        caller: &Caller,
        args: serde_json::Value,
    ) -> SurfaceResult {
        use crate::mcp::workspace_path::AgentPathError;
        let args: RepoMapArgs = match serde_json::from_value(args) {
            Ok(args) => args,
            Err(e) => return err(ErrorCode::InvalidRequest, "invalid_params", e.to_string()),
        };
        if let Err(message) = args.validate() {
            return err(ErrorCode::InvalidRequest, "invalid_params", message);
        }
        let (root, known) = match self
            .workspace_root(caller, args.thread_id.as_ref(), args.project_id.as_ref())
            .await
        {
            Ok(v) => v,
            Err(e) => return *e,
        };
        if let Err(refusal) = workspace_root_answers(&root).await {
            return refusal;
        }
        let data_dir = self.options().data_dir.clone();
        let guard_dir = data_dir.clone();
        let checked = tokio::task::spawn_blocking(move || {
            if !crate::files::file_io::known_workspace(&root, &known) {
                return Err(Box::new(err(
                    ErrorCode::PermissionDenied,
                    "workspace_path_outside_root",
                    "Unknown workspace",
                )));
            }
            let private = private_data(&guard_dir)?;
            let Ok(root_real) = std::fs::canonicalize(&root) else {
                return Err(Box::new(agent_path_refusal(AgentPathError::Invalid)));
            };
            // A workspace holding the data folder (or inside it, other than a managed worktree) is
            // never mapped.
            if private.contains(&root_real, &root_real) {
                return Err(Box::new(err(
                    ErrorCode::FailedPrecondition,
                    "workspace_contains_host_data",
                    "The repository map is not available in GOAT's data folder; pick a narrower workspace",
                )));
            }
            Ok((root_real, private))
        })
        .await;
        let (root_real, private) = match checked {
            Ok(Ok(checked)) => checked,
            Ok(Err(refusal)) => return *refusal,
            Err(_) => return internal("Repository map failed"),
        };
        let request = RepoMapRequest {
            root: root_real.clone(),
            path: args.path,
            budget_tokens: args.budget_tokens,
            focus_files: args.focus_files.unwrap_or_default(),
            focus_idents: args.focus_idents.unwrap_or_default(),
            exclude_unranked: args.exclude_unranked.unwrap_or(false),
            max_files: args.max_files,
        };
        let deny = host_deny(root_real, private);
        match RepoMapService::shared()
            .map(request, deny, &cache_dir(&data_dir))
            .await
        {
            Ok(map) => SurfaceResult::ok(json!(map)),
            Err(e) => repo_map_refusal(&e),
        }
    }
}

/// The host's refusals on top of the map's own: GOAT's sensitive-path policy for workspace-confined
/// reads on every folder and file, and the data folder (by identity) on every folder.
fn host_deny(root: PathBuf, private: crate::mcp::workspace_path::PrivateData) -> DenyFn {
    use crate::files::policy::{AccessPurpose, is_sensitive_path};
    Arc::new(move |path: &Path, is_dir: bool| {
        is_sensitive_path(path, AccessPurpose::WorkspaceConfined)
            || (is_dir && private.contains(&root, path))
    })
}

fn repo_map_refusal(e: &RepoMapError) -> SurfaceResult {
    let code = match e {
        RepoMapError::InvalidRequest(_) => ErrorCode::InvalidRequest,
        RepoMapError::NotFound => ErrorCode::NotFound,
        RepoMapError::OutsideRoot | RepoMapError::SensitivePath => ErrorCode::PermissionDenied,
        RepoMapError::Io(_) => ErrorCode::Unavailable,
    };
    err(code, e.reason(), e.to_string())
}

#[cfg(test)]
mod tests {
    use goat2_host_ports::mcp::repo_map as ports;
    use goat2_host_search::repo_map as map;

    /// The router's bounds, the crate's and the catalog's input schema stay in step.
    #[test]
    fn argument_bounds_match_the_crate_and_the_catalog() {
        assert_eq!(ports::MIN_BUDGET_TOKENS, map::MIN_BUDGET_TOKENS);
        assert_eq!(ports::MAX_BUDGET_TOKENS, map::MAX_BUDGET_TOKENS);
        assert_eq!(ports::DEFAULT_BUDGET_TOKENS, map::DEFAULT_BUDGET_TOKENS);
        assert_eq!(ports::MAX_FILES, map::MAX_FILES_LIMIT);
        assert_eq!(ports::MAX_FOCUS_ENTRIES, map::MAX_FOCUS_ENTRIES);
        let entry = goat2_host_mcp_catalog::entry("repo.map").unwrap();
        let schema = &entry["inputSchema"]["properties"];
        assert_eq!(schema["budgetTokens"]["minimum"], ports::MIN_BUDGET_TOKENS);
        assert_eq!(schema["budgetTokens"]["maximum"], ports::MAX_BUDGET_TOKENS);
        assert_eq!(
            schema["budgetTokens"]["default"],
            ports::DEFAULT_BUDGET_TOKENS
        );
        assert_eq!(schema["maxFiles"]["maximum"], ports::MAX_FILES);
        assert_eq!(schema["focusFiles"]["maxItems"], ports::MAX_FOCUS_ENTRIES);
        assert_eq!(schema["focusIdents"]["maxItems"], ports::MAX_FOCUS_ENTRIES);
        assert_eq!(
            schema["focusIdents"]["items"]["maxLength"],
            ports::MAX_IDENT_BYTES
        );
        assert_eq!(schema["path"]["maxLength"], ports::MAX_PATH_BYTES);
    }
}
