//! The [McpHost] effect behind `repo.map`: maps the caller's workspace (its own thread, a direct
//! child, or a registered project), or — when permitted by the caller's trust boundary and runtime
//! mode — an explicit absolute path outside `cwd` under GOAT's fail-closed sensitive/system/broad-root
//! denylist and data-folder guard. Also serves peer-authorized `projectId` and absolute `path`
//! mapping for full peers on the owning machine.

use std::path::{Path, PathBuf};

use goat2_host_kit::data_folders::SkipList;
use goat2_host_kit::fenced_files::FencedCaller;
use goat2_host_ports::mcp::repo_map::RepoMapArgs;
use goat2_host_ports::mcp::repo_map_policy::{
    OutsidePathError, host_repo_map_deny, precheck_outside_path, resolve_outside_root,
};
use goat2_host_ports::remote_symmetry::RemoteRepoMapTarget;
use goat2_host_search::repo_map::{RepoMapError, RepoMapRequest, RepoMapService, cache_dir};

use super::*;
use crate::mcp::fenced_paths;

#[derive(Debug, Clone, Copy)]
struct CallerRepoMapPolicy {
    can_read_registered_projects: bool,
    can_read_arbitrary_outside_paths: bool,
    is_outside_client: bool,
}

impl McpSurface {
    async fn caller_repo_map_policy(
        &self,
        caller: &Caller,
    ) -> Result<CallerRepoMapPolicy, Box<SurfaceResult>> {
        if let Some(client) = outside_client_for_caller(caller) {
            return Ok(CallerRepoMapPolicy {
                can_read_registered_projects: true,
                can_read_arbitrary_outside_paths: client.mode
                    == goat2_host_kit::auth::ClientTokenMode::FullAccess,
                is_outside_client: true,
            });
        }
        let caller_card = self.store().card(&caller.thread_id).ok_or_else(|| {
            Box::new(err(
                ErrorCode::NotFound,
                "thread_not_found",
                "calling thread not found",
            ))
        })?;
        let personal_partition = crate::bot::capabilities::board_partition(self, &caller.thread_id)
            == goat2_contracts::BoardTrustPartition::Personal
            && crate::bot::capabilities::effective_thread_capabilities(self, &caller.thread_id)
                .context_awareness;
        let trusted_personal = personal_partition
            || crate::bot::capabilities::owner_interactive_remote_launch_cross_thread(
                self,
                &caller.thread_id,
                &caller.run_id,
            )
            .await;
        let in_plan = self.is_caller_in_plan_mode(caller);
        let full_access =
            caller_card.engine.runtime_mode == goat2_contracts::RuntimeMode::FullAccess && !in_plan;
        Ok(CallerRepoMapPolicy {
            can_read_registered_projects: trusted_personal
                && (caller.kind != ThreadKind::Worker || full_access),
            can_read_arbitrary_outside_paths: trusted_personal && full_access,
            is_outside_client: false,
        })
    }

    pub(super) async fn mcp_authorize_remote_repo_map(
        &self,
        caller: &Caller,
        target: &RemoteRepoMapTarget,
    ) -> Result<(), SurfaceResult> {
        let policy = match self.caller_repo_map_policy(caller).await {
            Ok(p) => p,
            Err(e) => return Err(*e),
        };
        match target {
            RemoteRepoMapTarget::Thread(_) => Ok(()),
            RemoteRepoMapTarget::Project(_) => {
                if policy.can_read_registered_projects {
                    Ok(())
                } else {
                    Err(err(
                        ErrorCode::PermissionDenied,
                        "not_authorized",
                        "This caller is not authorized to map another machine's projects",
                    ))
                }
            }
            RemoteRepoMapTarget::ExternalPath => {
                if policy.can_read_arbitrary_outside_paths {
                    Ok(())
                } else {
                    Err(err(
                        ErrorCode::PermissionDenied,
                        "workspace_path_outside_root",
                        "Full-access personal mode is required to map an arbitrary path on another machine",
                    ))
                }
            }
        }
    }

    fn registered_project_roots(&self) -> Vec<PathBuf> {
        match self.forge_state().projects() {
            Ok(projects) => projects
                .list(false)
                .into_iter()
                .map(|p| PathBuf::from(p.workspace_root.as_str()))
                .collect(),
            Err(_) => Vec::new(),
        }
    }

    /// `repo.map` for `caller`.
    pub(super) async fn mcp_repo_map(
        &self,
        caller: &Caller,
        args: serde_json::Value,
    ) -> SurfaceResult {
        let args: RepoMapArgs = match serde_json::from_value(args) {
            Ok(args) => args,
            Err(e) => return err(ErrorCode::InvalidRequest, "invalid_params", e.to_string()),
        };
        if let Err(message) = args.validate() {
            return err(ErrorCode::InvalidRequest, "invalid_params", message);
        }
        let policy = match self.caller_repo_map_policy(caller).await {
            Ok(policy) => policy,
            Err(e) => return *e,
        };
        let fenced = fenced_paths::fenced(caller);
        // Explicit projectId: any registered project for callers with registered-project access;
        // otherwise only the caller's own project (handled by workspace_root).
        if let Some(project_id) = args.project_id.clone() {
            if policy.can_read_registered_projects {
                return self.map_registered_project(&project_id, args, fenced).await;
            }
            return self.map_confined_workspace(caller, args, fenced).await;
        }
        // Explicit threadId: always confined to that thread's workspace.
        if args.thread_id.is_some() {
            return self.map_confined_workspace(caller, args, fenced).await;
        }
        // Absolute `path` with neither threadId nor projectId: use in-workspace mapping if it sits
        // inside the thread's own cwd, otherwise apply the outside-cwd policy.
        let abs_path = args
            .path
            .as_deref()
            .map(str::trim)
            .filter(|p| Path::new(p).is_absolute())
            .map(str::to_owned);
        if let Some(abs_str) = abs_path {
            // Before the other checks, because those can tell whether a name in a hidden folder exists.
            if let Err(refusal) = check_visible(fenced.as_ref(), &abs_str).await {
                return *refusal;
            }
            if !policy.is_outside_client && self.abs_path_inside_own_cwd(caller, &abs_str).await {
                return self.map_confined_workspace(caller, args, fenced).await;
            }
            if let Err(e) = precheck_outside_path(&abs_str) {
                return outside_path_refusal(e);
            }
            if !policy.can_read_arbitrary_outside_paths && !policy.can_read_registered_projects {
                return err(
                    ErrorCode::PermissionDenied,
                    "workspace_path_outside_root",
                    "Path is outside this thread's workspace",
                );
            }
            let allowed_projects = if policy.can_read_arbitrary_outside_paths {
                None
            } else {
                Some(self.registered_project_roots())
            };
            return self
                .map_outside_abs_path(abs_str, allowed_projects, args, fenced)
                .await;
        }
        self.map_confined_workspace(caller, args, fenced).await
    }

    /// Owning-machine peer `repo.map` for `projectId` or absolute `path` (full peers only;
    /// already authorized by `handle_remote_surface`).
    pub(super) async fn mcp_peer_repo_map(
        &self,
        _peer_id: &str,
        args: serde_json::Value,
    ) -> SurfaceResult {
        let args: RepoMapArgs = match serde_json::from_value(args) {
            Ok(args) => args,
            Err(e) => return err(ErrorCode::InvalidRequest, "invalid_params", e.to_string()),
        };
        if let Err(message) = args.validate() {
            return err(ErrorCode::InvalidRequest, "invalid_params", message);
        }
        if let Some(project_id) = args.project_id.clone() {
            return self.map_registered_project(&project_id, args, None).await;
        }
        if let Some(abs_str) = args
            .path
            .as_deref()
            .map(str::trim)
            .filter(|p| Path::new(p).is_absolute())
            .map(str::to_owned)
        {
            if let Err(e) = precheck_outside_path(&abs_str) {
                return outside_path_refusal(e);
            }
            return self.map_outside_abs_path(abs_str, None, args, None).await;
        }
        err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "pass threadId, projectId, or an absolute path for remote repo.map",
        )
    }

    async fn abs_path_inside_own_cwd(&self, caller: &Caller, abs_str: &str) -> bool {
        if goat2_host_ports::mcp::repo_map_policy::has_unc_or_device_prefix(
            abs_str,
            Path::new(abs_str),
        ) {
            return false;
        }
        let Some(card) = self.store().card(&caller.thread_id) else {
            return false;
        };
        if card.workspace.is_none() && card.kind != ThreadKind::User {
            return false;
        }
        let cwd = card.resolved_cwd().to_owned();
        if cwd.trim().is_empty() {
            return false;
        }
        let target = abs_str.to_owned();
        tokio::task::spawn_blocking(move || {
            let Ok(cwd_real) = std::fs::canonicalize(&cwd) else {
                return false;
            };
            let target_path = Path::new(&target);
            // Fold lexically first so external or stalled mounts are never canonicalized here
            // before `precheck_outside_path` and `outside_path_answers` (`fs_gate::probe`).
            let folded = lexical_fold(target_path);
            let lexically_inside =
                folded.starts_with(&cwd_real) || folded.starts_with(lexical_fold(Path::new(&cwd)));
            if !lexically_inside {
                return false;
            }
            match std::fs::canonicalize(target_path) {
                Ok(target_real) => target_real.starts_with(&cwd_real),
                Err(_) => true,
            }
        })
        .await
        .unwrap_or(false)
    }

    async fn map_registered_project(
        &self,
        project_id: &goat2_contracts::ProjectId,
        args: RepoMapArgs,
        fenced: Option<FencedCaller>,
    ) -> SurfaceResult {
        use crate::mcp::workspace_path::AgentPathError;
        let root = {
            let projects = match self.forge_state().projects() {
                Ok(projects) => projects,
                Err(_) => {
                    return err(
                        ErrorCode::Unavailable,
                        "projects_unavailable",
                        "Projects service unavailable",
                    );
                }
            };
            let Some(project) = projects.get(project_id, false) else {
                return err(ErrorCode::NotFound, "not_found", "Project not found");
            };
            project.workspace_root.as_str().to_owned()
        };
        if let Err(refusal) = workspace_root_answers(&root).await {
            return refusal;
        }
        let data_dir = self.options().data_dir.clone();
        let guard_dir = data_dir.clone();
        let checked = tokio::task::spawn_blocking(move || {
            let private = private_data(&guard_dir)?;
            let Ok(root_real) = std::fs::canonicalize(&root) else {
                return Err(Box::new(agent_path_refusal(AgentPathError::Invalid)));
            };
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
        let subpath = args.path.clone();
        self.run_repo_map(root_real, subpath, args, private, &data_dir, fenced)
            .await
    }

    async fn map_outside_abs_path(
        &self,
        abs_str: String,
        allowed_projects: Option<Vec<PathBuf>>,
        args: RepoMapArgs,
        fenced: Option<FencedCaller>,
    ) -> SurfaceResult {
        if let Err(refusal) = outside_path_answers(&abs_str).await {
            return refusal;
        }
        let data_dir = self.options().data_dir.clone();
        let guard_dir = data_dir.clone();
        let checked = tokio::task::spawn_blocking(move || -> Result<_, Box<SurfaceResult>> {
            let private = private_data(&guard_dir)?;
            let (root_real, single_file) =
                resolve_outside_root(&abs_str, &guard_dir, &private, allowed_projects.as_deref())
                    .map_err(|e| Box::new(outside_path_refusal(e)))?;
            Ok((root_real, single_file, private))
        })
        .await;
        let (root_real, single_file, private) = match checked {
            Ok(Ok(checked)) => checked,
            Ok(Err(refusal)) => return *refusal,
            Err(_) => return internal("Repository map failed"),
        };
        self.run_repo_map(root_real, single_file, args, private, &data_dir, fenced)
            .await
    }

    async fn map_confined_workspace(
        &self,
        caller: &Caller,
        args: RepoMapArgs,
        fenced: Option<FencedCaller>,
    ) -> SurfaceResult {
        use crate::mcp::workspace_path::AgentPathError;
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
        let subpath = args.path.clone();
        self.run_repo_map(root_real, subpath, args, private, &data_dir, fenced)
            .await
    }

    async fn run_repo_map(
        &self,
        root_real: PathBuf,
        subpath: Option<String>,
        args: RepoMapArgs,
        private: crate::mcp::workspace_path::PrivateData,
        data_dir: &Path,
        fenced: Option<FencedCaller>,
    ) -> SurfaceResult {
        let hidden = match hidden_below(fenced, root_real.clone(), subpath.clone()).await {
            Ok(hidden) => hidden,
            Err(refusal) => return *refusal,
        };
        let request = RepoMapRequest {
            root: root_real.clone(),
            path: subpath,
            budget_tokens: args.budget_tokens,
            focus_files: args.focus_files.unwrap_or_default(),
            focus_idents: args.focus_idents.unwrap_or_default(),
            exclude_unranked: args.exclude_unranked.unwrap_or(false),
            max_files: args.max_files,
        };
        let mut deny = host_repo_map_deny(root_real, private);
        if let Some(hidden) = hidden {
            let host_deny = deny;
            deny = std::sync::Arc::new(move |path: &Path, is_dir: bool| {
                host_deny(path, is_dir) || hidden.skips(path)
            });
        }
        match RepoMapService::shared()
            .map(request, deny, &cache_dir(data_dir))
            .await
        {
            Ok(map) => SurfaceResult::ok(json!(map)),
            Err(e) => repo_map_refusal(&e),
        }
    }
}

/// Refuse an absolute path that leads a fenced caller into a hidden folder.
async fn check_visible(
    fenced: Option<&FencedCaller>,
    path: &str,
) -> Result<(), Box<SurfaceResult>> {
    let Some(caller) = fenced.cloned() else {
        return Ok(());
    };
    let path = PathBuf::from(path);
    let checked = tokio::task::spawn_blocking(move || {
        let files = caller.files();
        let files = files.map_err(|rule| Box::new(fenced_paths::rule_refusal(rule)))?;
        (files.resolve(&path).map(drop))
            .map_err(|refused| Box::new(fenced_paths::refusal(&refused)))
    });
    (checked.await).unwrap_or_else(|_| Err(Box::new(internal("Repository map failed"))))
}

/// What the map of `root` leaves out for a fenced caller. The map opens files without following links and only those that its
/// walk found, so nothing below a folder that was left out is opened.
async fn hidden_below(
    fenced: Option<FencedCaller>,
    root: PathBuf,
    path: Option<String>,
) -> Result<Option<SkipList>, Box<SurfaceResult>> {
    let Some(caller) = fenced else {
        return Ok(None);
    };
    let checked = tokio::task::spawn_blocking(move || {
        let work = fenced_paths::work_folder(&caller, &root)?;
        let path = path.unwrap_or_default();
        (work.resolve(Path::new(path.trim())))
            .and_then(|_| work.skip_list())
            .map(Some)
            .map_err(|refused| Box::new(fenced_paths::refusal(&refused)))
    });
    (checked.await).unwrap_or_else(|_| Err(Box::new(internal("Repository map failed"))))
}

fn lexical_fold(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

async fn outside_path_answers(path: &str) -> Result<(), SurfaceResult> {
    let probe = PathBuf::from(path);
    goat2_host_worktree::fs_gate::probe(path, move || probe.exists())
        .await
        .map(|_| ())
        .map_err(|failure| {
            err(
                ErrorCode::Unavailable,
                "workspace_not_responding",
                failure.to_string(),
            )
        })
}

fn outside_path_refusal(e: OutsidePathError) -> SurfaceResult {
    match e {
        OutsidePathError::NotFound => err(ErrorCode::NotFound, "not_found", "Path not found"),
        OutsidePathError::SensitivePathBlocked(msg) => {
            err(ErrorCode::PermissionDenied, "sensitive_path_blocked", msg)
        }
        OutsidePathError::ContainsHostData => err(
            ErrorCode::FailedPrecondition,
            "workspace_contains_host_data",
            "The repository map is not available in GOAT's data folder; pick a narrower workspace",
        ),
        OutsidePathError::OutsideAllowedRoot(msg) => err(
            ErrorCode::PermissionDenied,
            "workspace_path_outside_root",
            msg,
        ),
        OutsidePathError::Invalid(msg) => {
            err(ErrorCode::PermissionDenied, "invalid_workspace_path", msg)
        }
    }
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
