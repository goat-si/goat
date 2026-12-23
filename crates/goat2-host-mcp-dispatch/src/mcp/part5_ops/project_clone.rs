//! `project.clone` MCP operation: the clone destination, staged clone cleanup and project registration.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use goat2_contracts::{ProjectCloneInput, ProjectText};
use serde_json::{Value, json};

use crate::api::{Caller, ErrorCode, SurfaceError, SurfaceResult};
use crate::core::Host;
use crate::core::commands::worktree_handoff::invalid_params;
use crate::projects::{
    ProjectCreate,
    clone::{
        Claim, CloneEffect, CloneOptions, ClonePathPolicy, StagedCloneResult,
        admit_clone_with_policy, execute_admitted_clone_staged, redact_url_credentials,
    },
    clone_cleanup::{StagedCloneHandle, clamp_leftover_notice_bytes, format_error_with_leftover},
    frames::project_error,
    infer_project_title_from_path,
};
use crate::worktree::directory::managed_worktrees_directories;

use goat2_host_ports::mcp::part5_ops::*;

use super::{
    derived_project_id, make_project_key, mcp_command_key, require_bot_caller, require_full_access,
    resolve_contained_target_dir,
};

// ------------------------------------------------------------------ 3. project.clone

pub(super) fn default_clone_destination(projects_root: &Path, repo_name: &str) -> PathBuf {
    let sanitized: String = repo_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let folder_name = if sanitized.is_empty() || sanitized == "." || sanitized == ".." {
        "repo".to_owned()
    } else {
        sanitized
    };
    let candidate = projects_root.join(&folder_name);
    if !candidate.exists() {
        return candidate;
    }
    let suffix = crate::util::new_id("clone");
    projects_root.join(format!("{folder_name}-{suffix}"))
}

pub(super) async fn cleanup_staged_clone(
    staged: Option<StagedCloneHandle>,
    claim: Arc<Claim>,
    policy: ClonePathPolicy,
) -> Option<String> {
    let Some(handle) = staged else {
        drop(claim);
        return None;
    };
    if handle.is_published() {
        let redacted = redact_url_credentials(&handle.dest_display_path().display().to_string());
        drop(claim);
        return Some(format!("Cloned repository remains on disk at {redacted}."));
    }
    match tokio::task::spawn_blocking(move || {
        let _claim = claim;
        handle.discard(&policy)
    })
    .await
    {
        Ok(Ok(())) => None,
        Ok(Err(err)) => {
            let redacted =
                redact_url_credentials(err.leftover_notice.as_deref().unwrap_or(&err.detail));
            tracing::warn!(detail = %redacted, "Could not clean up aborted MCP clone staging directory");
            Some(redacted)
        }
        Err(_) => {
            tracing::warn!("Could not clean up aborted MCP clone staging directory");
            None
        }
    }
}

/// Attach a redacted cleanup leftover notice to an MCP error result, placing the leftover notice
/// first and clamping long notices so the identifying path tail survives outbound 256-byte error
/// compaction (`outbound::preserved_error`).
pub(super) fn attach_cleanup_leftover(
    res: SurfaceResult,
    leftover: Option<String>,
) -> SurfaceResult {
    let Some(note) = leftover else {
        return res;
    };
    let compact_note = clamp_leftover_notice_bytes(&note, 220);
    match res {
        SurfaceResult::Error { error: mut err } => {
            let redacted_msg = redact_url_credentials(err.message.trim());
            let combined = if redacted_msg.is_empty() {
                compact_note
            } else if compact_note.is_empty() {
                redacted_msg
            } else {
                format!("{compact_note} {redacted_msg}")
            };
            err.message = format_error_with_leftover(
                &combined,
                "",
                goat2_contracts::PROJECT_CLONE_ERROR_MAX_LENGTH,
            );
            SurfaceResult::Error { error: err }
        }
        other => other,
    }
}

// discipline-allow: suppression-reason moved unchanged from goat2-host-core mcp/part5_ops.rs
#[allow(clippy::too_many_arguments)]
pub(super) async fn clone_and_register_destination(
    host: &Host,
    caller: &Caller,
    projects: Arc<crate::projects::Projects>,
    projects_root: &Path,
    remote_url: &str,
    target_dir: &Path,
    explicit_title: Option<&str>,
    client_request_id: &str,
    clone_opts: CloneOptions,
) -> SurfaceResult {
    // Check caller run liveness before starting git clone, then drop across network/disk I/O.
    if let Err(e) = host.fence(caller).await {
        return *e;
    }

    let clone_input: ProjectCloneInput = match serde_json::from_value(json!({
        "remoteUrl": remote_url,
        "destinationPath": target_dir.to_string_lossy(),
    })) {
        Ok(v) => v,
        Err(err) => return invalid_params(format!("invalid clone input: {err}")),
    };
    let home = goat2_engine_api::home::host_home();
    let data_dir = host.options().data_dir.clone();
    let managed_worktrees =
        managed_worktrees_directories("", &[], &data_dir.join("worktrees"), home.as_deref());
    let policy = ClonePathPolicy::new(
        home,
        vec![projects_root.to_path_buf()],
        data_dir,
        projects_root.to_path_buf(),
        managed_worktrees,
    );
    let permit = match admit_clone_with_policy(&clone_input, policy.clone()) {
        Ok(permit) => permit,
        Err(err) => {
            return SurfaceResult::err(
                ErrorCode::FailedPrecondition,
                "clone_failed",
                redact_url_credentials(&err.detail),
                false,
            );
        }
    };
    let StagedCloneResult {
        result: cloned,
        staged,
        claim,
    } = match execute_admitted_clone_staged(permit, clone_opts).await {
        Ok(res) => res,
        Err((err, staged, claim)) => {
            let leftover = if err.effect != CloneEffect::None {
                cleanup_staged_clone(staged, claim, policy).await
            } else {
                drop(claim);
                None
            };
            return attach_cleanup_leftover(
                SurfaceResult::err(
                    ErrorCode::FailedPrecondition,
                    "clone_failed",
                    redact_url_credentials(&err.detail),
                    false,
                ),
                leftover,
            );
        }
    };

    // Hold the run liveness fence across title validation, idempotency key derivation, atomic
    // publication, and project registration so the run cannot end in between.
    let fence_guard = match host.fence(caller).await {
        Ok(guard) => guard,
        Err(e) => {
            let leftover = cleanup_staged_clone(staged, claim, policy).await;
            return attach_cleanup_leftover(*e, leftover);
        }
    };

    let raw_title = explicit_title
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| infer_project_title_from_path(cloned.cwd.as_str()));
    let title = match ProjectText::parse(&raw_title) {
        Ok(t) => t,
        Err(_) => {
            drop(fence_guard);
            let leftover = cleanup_staged_clone(staged, claim, policy).await;
            return attach_cleanup_leftover(
                invalid_params("derived project title is empty"),
                leftover,
            );
        }
    };

    let key_str = mcp_command_key(caller, "project.clone", client_request_id);
    let project_id = derived_project_id("project.clone", &key_str);
    let project_key = match make_project_key(
        &key_str,
        &json!({
            "repository": remote_url,
            "workspaceRoot": cloned.cwd.as_str(),
            "title": title.as_str(),
        }),
    ) {
        Ok(k) => k,
        Err(res) => {
            drop(fence_guard);
            let leftover = cleanup_staged_clone(staged, claim, policy).await;
            return attach_cleanup_leftover(*res, leftover);
        }
    };

    let workspace_root_str = cloned.cwd.as_str().to_owned();
    let publish_policy = policy.clone();
    let created = tokio::task::spawn_blocking(move || {
        let mut staged = staged;
        let fallback_path = PathBuf::from(&workspace_root_str);
        let res = projects.create_with_publish(
            ProjectCreate {
                project_id,
                title,
                workspace_root: workspace_root_str,
                create_workspace_root_if_missing: false,
                scripts: None,
                key: Some(project_key),
            },
            |expected_path| match expected_path {
                None => match staged.as_ref() {
                    Some(handle) => handle.verify_publish_path(&publish_policy),
                    None => Ok(fallback_path.clone()),
                },
                Some(expected) => match staged.as_mut() {
                    Some(handle) => handle.publish_at(&publish_policy, Some(expected)),
                    None => Ok(expected.to_path_buf()),
                },
            },
        );
        (res, staged, claim)
    })
    .await;
    drop(fence_guard);

    match created {
        Ok((Ok(Ok(project)), staged, claim)) => {
            // If an idempotency replay succeeded without publishing the fresh stage, discard the
            // unused private staging directory cleanly instead of leaking it on disk.
            if staged.as_ref().is_some_and(|h| !h.is_published()) {
                let _ = cleanup_staged_clone(staged, claim, policy).await;
            } else {
                drop(claim);
            }
            SurfaceResult::ok(json!({
                "project": project,
                "workspaceRoot": project.workspace_root,
                "remoteUrl": cloned.remote_url,
            }))
        }
        Ok((Err(publish_err), staged, claim)) => {
            let leftover = cleanup_staged_clone(staged, claim, policy).await;
            attach_cleanup_leftover(
                SurfaceResult::err(
                    ErrorCode::FailedPrecondition,
                    "clone_failed",
                    redact_url_credentials(&publish_err.detail),
                    false,
                ),
                leftover,
            )
        }
        Ok((Ok(Err(err)), staged, claim)) => {
            let leftover = cleanup_staged_clone(staged, claim, policy).await;
            let cmd_err = project_error(err);
            let res: SurfaceResult = SurfaceError {
                code: cmd_err.code,
                reason: cmd_err.reason,
                message: cmd_err.message,
                retryable: cmd_err.retryable,
                details: cmd_err.details,
            }
            .into();
            attach_cleanup_leftover(res, leftover)
        }
        Err(err) => SurfaceResult::err(ErrorCode::Internal, "internal", err.to_string(), false),
    }
}

pub(super) async fn handle_project_clone(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    let args: ProjectCloneArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if let Err(err) = require_bot_caller(caller, "bots_only", "Only bots can clone projects.") {
        return (*err).into();
    }
    if let Err(err) = require_full_access(host, caller, "Project cloning") {
        return (*err).into();
    }
    let normalized = match validate_and_normalize_repository(&args.repository) {
        Ok(n) => n,
        Err(msg) => return invalid_params(msg),
    };
    let projects = match host.forge_state().projects() {
        Ok(p) => p.clone(),
        Err(reason) => {
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "projects_unavailable",
                format!("Projects service unavailable: {reason}"),
                false,
            );
        }
    };
    let projects_root = projects.named_projects_root();
    let root_for_resolve = projects_root.clone();
    let opt_target = args.target_dir.clone();
    let repo_name = normalized.repo_name.clone();
    let target_dir = match tokio::task::spawn_blocking(move || {
        let candidate = match opt_target {
            Some(raw) => raw,
            None => default_clone_destination(&root_for_resolve, &repo_name)
                .to_string_lossy()
                .into_owned(),
        };
        resolve_contained_target_dir(&root_for_resolve, &candidate)
    })
    .await
    {
        Ok(Ok(p)) => p,
        Ok(Err(err)) => return (*err).into(),
        Err(err) => {
            return SurfaceResult::err(ErrorCode::Internal, "internal", err.to_string(), false);
        }
    };

    clone_and_register_destination(
        host,
        caller,
        projects,
        &projects_root,
        &normalized.clone_url,
        &target_dir,
        args.title.as_deref(),
        &args.client_request_id,
        CloneOptions::default(),
    )
    .await
}
