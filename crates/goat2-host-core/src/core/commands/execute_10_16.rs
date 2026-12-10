//! Command parts 10 and 16 of `execute_part`, with MCP server and skill refusals and project
//! frames.

use super::*;

#[allow(unused_variables)]
pub(super) async fn execute_10(
    host: &Host,
    frame: Command,
    arrived: tokio::time::Instant,
) -> Executed {
    let store = host.inner.store.clone();
    match frame {
        // No MCP app backend on this host yet (P3-R): say so for one of this host's threads, never "not a command
        // frame". Not a McpAppRequestErrorReason: the UI would show that as a fault of the thread's provider.
        Command::McpAppRequest { thread_id, .. } => {
            if store.card(&thread_id).is_none() {
                return Err(Refused::passing(Reason::ThreadNotFound, "no such thread"));
            }
            Err(Refused::passing(
                Reason::NotAvailable,
                "MCP app requests are not served on this host yet",
            ))
        }
        Command::RemoveGlobalSkill { name, .. } => {
            let skills = host.inner.skills.clone();
            let target = name.clone();
            tokio::task::spawn_blocking(move || skills.remove(&target))
                .await
                .map_err(|e| command_error(Reason::Internal, e.to_string()))?
                .map_err(global_skill_refusal)?;
            // Best-effort: prune the removed skill name from disabled_global_skills if present.
            let _ = host.inner.settings.update(|s| {
                s.disabled_global_skills.retain(|entry| entry != &name);
            });
            let skills = host.inner.skills.clone();
            let settings = host.inner.settings.get();
            let home_dir = host.inner.opts.skills_home_dir.clone();
            let inventory = tokio::task::spawn_blocking(move || {
                skills.list_unified(&crate::skills::SkillListOptions {
                    disabled_global_skills: &settings.disabled_global_skills,
                    disabled_built_in_skills: &settings.disabled_built_in_skills,
                    cwd: None,
                    home_dir: home_dir.as_deref(),
                    include_built_in: false,
                })
            })
            .await
            .map_err(|e| command_error(Reason::Internal, e.to_string()))?;
            Ok(CommandValue {
                global_skills: Some(inventory),
                ..Default::default()
            })
        }
        Command::GitPull {
            cwd,
            thread_id,
            cwd_only_intent,
            ..
        } => {
            if thread_id.is_none() && cwd_only_intent.is_none() {
                return Err(Refused::passing_error(command_error(
                    Reason::NotAllowed,
                    "Git writes require a thread or explicit cwd-only intent.",
                )));
            }
            let cwd_path = std::path::PathBuf::from(cwd.as_str());
            if let Err(err) = crate::forge::ws::validate_cwd_and_thread(
                host,
                cwd_path.clone(),
                thread_id.as_ref(),
            )
            .await
            {
                return Err(Refused::passing_error(err));
            }
            match host.inner.forge.host().git_pull(cwd_path, thread_id).await {
                Ok(result) => Ok(CommandValue {
                    git_pull: Some(result),
                    ..Default::default()
                }),
                Err(err) => Err(crate::forge::ws::map_forge_error(err.into()).into()),
            }
        }
        Command::GitCreateBranch {
            cwd,
            branch,
            start_point,
            checkout,
            thread_id,
            cwd_only_intent,
            ..
        } => {
            if thread_id.is_none() && cwd_only_intent.is_none() {
                return Err(Refused::passing_error(command_error(
                    Reason::NotAllowed,
                    "Git writes require a thread or explicit cwd-only intent.",
                )));
            }
            let cwd_path = std::path::PathBuf::from(cwd.as_str());
            if let Err(err) = crate::forge::ws::validate_cwd_and_thread(
                host,
                cwd_path.clone(),
                thread_id.as_ref(),
            )
            .await
            {
                return Err(Refused::passing_error(err));
            }
            let input = crate::forge::git_actions::CreateBranchInput {
                cwd: cwd_path.clone(),
                branch,
                start_point,
                checkout: checkout.unwrap_or(true),
            };
            let record_root = if thread_id.is_some() {
                Some(
                    host.inner
                        .forge
                        .host()
                        .git_worktree_root(&cwd_path)
                        .await
                        .map_err(|e| {
                            Refused::passing_error(crate::forge::ws::map_forge_error(e))
                        })?,
                )
            } else {
                None
            };
            let record_cwd =
                matching_thread_checkout(host, thread_id.as_ref(), record_root.as_deref()).await;
            let repo_lock = host
                .inner
                .forge
                .host()
                .git_repository_lock(&cwd_path)
                .await
                .map_err(|e| Refused::passing_error(crate::forge::ws::map_forge_error(e)))?;
            let repo_guard = match repo_lock {
                Some(lock) => Some(lock.lock_owned().await),
                None => None,
            };
            match host
                .inner
                .forge
                .host()
                .git_create_branch_guarded(input, repo_guard.as_ref())
                .await
            {
                Ok(result) => {
                    if result.checked_out {
                        record_git_branch(
                            host,
                            thread_id.as_ref(),
                            record_cwd.as_ref(),
                            &result.branch,
                        )
                        .await
                        .map_err(store_error)?;
                    }
                    Ok(CommandValue {
                        git_create_branch: Some(result),
                        ..Default::default()
                    })
                }
                Err(err) => {
                    let passing = matches!(
                        err,
                        crate::forge::host::ForgeHostError::InvalidRequest(_)
                            | crate::forge::host::ForgeHostError::Precondition(_)
                            | crate::forge::host::ForgeHostError::NotFound(_)
                            | crate::forge::host::ForgeHostError::Unavailable(_)
                            | crate::forge::host::ForgeHostError::Disabled(_)
                    );
                    let wire = crate::forge::ws::map_forge_error(err);
                    if passing {
                        Err(Refused::passing_error(wire))
                    } else {
                        Err(wire.into())
                    }
                }
            }
        }
        Command::GitPreparePullRequestThread {
            cwd,
            reference,
            mode,
            thread_id,
            ..
        } => {
            let cwd = std::path::PathBuf::from(cwd.as_str());
            crate::forge::ws::validate_cwd_and_thread(host, cwd.clone(), thread_id.as_ref())
                .await
                .map_err(Refused::from)?;
            if let Some(thread_id) = thread_id.as_ref() {
                let ws = crate::ws::remote_panel::validate_peer_thread_cwd(
                    host,
                    thread_id,
                    cwd.to_str(),
                    crate::ws::remote_panel::WorkspaceAccess::Write,
                )
                .await
                .map_err(Refused::from)?
                .ok_or_else(|| {
                    Refused::from(command_error(
                        Reason::NotAvailable,
                        "Thread has no workspace folder.",
                    ))
                })?;
                crate::ws::remote_panel::validate_peer_git_repo_boundary(&ws)
                    .await
                    .map_err(Refused::from)?;
            }
            let store = host.inner.store.clone();
            let own_thread = thread_id.clone();
            let available = Arc::new(move |target: &std::path::Path| {
                store
                    .cards()
                    .iter()
                    .filter(|card| {
                        card.archived_at.is_none() && own_thread.as_ref() != Some(&card.id)
                    })
                    .all(|card| {
                        let other = card
                            .workspace
                            .as_ref()
                            .and_then(|workspace| workspace.worktree_path.as_deref())
                            .filter(|path| !path.is_empty())
                            .unwrap_or_else(|| card.resolved_cwd());
                        if other.is_empty() {
                            return true;
                        }
                        let other = std::fs::canonicalize(other)
                            .unwrap_or_else(|_| std::path::PathBuf::from(other));
                        let target =
                            std::fs::canonicalize(target).unwrap_or_else(|_| target.to_path_buf());
                        !other.starts_with(&target)
                    })
            });
            match host
                .inner
                .forge
                .host()
                .git_prepare_pull_request_thread(cwd, reference, mode, available)
                .await
            {
                Ok(result) => Ok(CommandValue {
                    git_prepare_pull_request_thread: Some(Box::new(result)),
                    ..Default::default()
                }),
                Err(err) => {
                    let wire = crate::forge::ws::map_forge_error(err);
                    Err(wire.into())
                }
            }
        }
        Command::GitCheckoutBranch {
            cwd,
            branch,
            thread_id,
            cwd_only_intent,
            ..
        } => {
            if thread_id.is_none() && cwd_only_intent.is_none() {
                return Err(Refused::passing_error(command_error(
                    Reason::NotAllowed,
                    "Git writes require a thread or explicit cwd-only intent.",
                )));
            }
            let cwd_path = std::path::PathBuf::from(cwd.as_str());
            if let Err(err) = crate::forge::ws::validate_cwd_and_thread(
                host,
                cwd_path.clone(),
                thread_id.as_ref(),
            )
            .await
            {
                return Err(Refused::passing_error(err));
            }
            let input = crate::forge::git_actions::CheckoutBranchInput {
                cwd: cwd_path.clone(),
                branch,
            };
            let record_root = if thread_id.is_some() {
                Some(
                    host.inner
                        .forge
                        .host()
                        .git_worktree_root(&cwd_path)
                        .await
                        .map_err(|e| {
                            Refused::passing_error(crate::forge::ws::map_forge_error(e))
                        })?,
                )
            } else {
                None
            };
            let record_cwd =
                matching_thread_checkout(host, thread_id.as_ref(), record_root.as_deref()).await;
            let repo_lock = host
                .inner
                .forge
                .host()
                .git_repository_lock(&cwd_path)
                .await
                .map_err(|e| Refused::passing_error(crate::forge::ws::map_forge_error(e)))?;
            let repo_guard = match repo_lock {
                Some(lock) => Some(lock.lock_owned().await),
                None => None,
            };
            match host
                .inner
                .forge
                .host()
                .git_checkout_branch_guarded(input, repo_guard.as_ref())
                .await
            {
                Ok(result) => {
                    record_git_branch(
                        host,
                        thread_id.as_ref(),
                        record_cwd.as_ref(),
                        &result.branch,
                    )
                    .await
                    .map_err(store_error)?;
                    Ok(CommandValue {
                        git_checkout_branch: Some(result),
                        ..Default::default()
                    })
                }
                Err(err) => {
                    let passing = matches!(
                        err,
                        crate::forge::host::ForgeHostError::InvalidRequest(_)
                            | crate::forge::host::ForgeHostError::Precondition(_)
                            | crate::forge::host::ForgeHostError::NotFound(_)
                            | crate::forge::host::ForgeHostError::Unavailable(_)
                    );
                    let wire = crate::forge::ws::map_forge_error(err);
                    if passing {
                        Err(Refused::passing_error(wire))
                    } else {
                        Err(wire.into())
                    }
                }
            }
        }
        Command::PublishRepository {
            cwd,
            provider,
            repository,
            expected_account,
            visibility,
            remote_name,
            protocol,
            thread_id,
            cwd_only_intent,
            ..
        } => {
            // Boxed: publish holds a large state across several awaits; inline it would grow every
            // command future past the debug-build stack (remote_panels overflow on 044f36fd1f).
            Box::pin(async move {
                if thread_id.is_none() && cwd_only_intent.is_none() {
                    return Err(Refused::passing_error(command_error(
                        Reason::NotAllowed,
                        "Git writes require a thread or explicit cwd-only intent.",
                    )));
                }
                let requested = std::path::PathBuf::from(cwd.as_str());
                if !requested.is_absolute() {
                    return Err(Refused::passing_error(command_error(
                        Reason::InvalidRequest,
                        "cwd must be an absolute path.",
                    )));
                }
                let cwd_path = canonical_request_folder(&requested).await?;
                if let Err(err) = crate::forge::ws::validate_cwd_and_thread(
                    host,
                    cwd_path.clone(),
                    thread_id.as_ref(),
                )
                .await
                {
                    return Err(Refused::passing_error(err));
                }
                let input = crate::forge::host::PublishRepositoryInput {
                    cwd: cwd_path,
                    provider,
                    repository,
                    expected_account,
                    visibility,
                    remote_name,
                    protocol,
                };
                match host.inner.forge.host().publish_repository(input).await {
                    Ok(result) => Ok(CommandValue {
                        publish_repository: Some(Box::new(result)),
                        ..Default::default()
                    }),
                    Err(err) => {
                        let passing = matches!(
                            err,
                            crate::forge::host::ForgeHostError::InvalidRequest(_)
                                | crate::forge::host::ForgeHostError::Precondition(_)
                                | crate::forge::host::ForgeHostError::Unavailable(_)
                        );
                        let wire = crate::forge::ws::map_forge_error(err);
                        if passing {
                            Err(Refused::passing_error(wire))
                        } else {
                            Err(wire.into())
                        }
                    }
                }
            })
            .await
        }
        Command::GitApplyPatch {
            cwd,
            thread_id,
            cwd_only_intent,
            patch,
            action,
            ..
        } => {
            if thread_id.is_none() && cwd_only_intent.is_none() {
                return Err(Refused::passing_error(command_error(
                    Reason::NotAllowed,
                    "Git writes require a thread or explicit cwd-only intent.",
                )));
            }
            let requested = std::path::PathBuf::from(cwd.as_str());
            if !requested.is_absolute() {
                return Err(Refused::passing_error(command_error(
                    Reason::InvalidRequest,
                    "cwd must be an absolute path.",
                )));
            }
            let cwd_path = canonical_request_folder(&requested).await?;
            if let Err(err) = crate::forge::ws::validate_cwd_and_thread(
                host,
                cwd_path.clone(),
                thread_id.as_ref(),
            )
            .await
            {
                return Err(Refused::passing_error(err));
            }
            match host
                .inner
                .forge
                .host()
                .git_apply_patch(cwd_path, patch, action)
                .await
            {
                Ok(result) => Ok(CommandValue {
                    git_apply_patch: Some(Box::new(result)),
                    ..Default::default()
                }),
                Err(err) => Err(Refused::passing_error(apply_patch_error(err))),
            }
        }
        Command::GitInit {
            cwd,
            thread_id,
            cwd_only_intent,
            ..
        } => {
            if thread_id.is_none() && cwd_only_intent.is_none() {
                return Err(Refused::passing_error(command_error(
                    Reason::NotAllowed,
                    "Git writes require a thread or explicit cwd-only intent.",
                )));
            }
            // git_init creates .git, so the folder is resolved once, that resolved folder is checked,
            // and the forge initializes it only while the path still resolves to itself (a symlink
            // swapped after the check is refused). An unresolvable folder keeps its path so the check
            // answers with its usual reason.
            if !std::path::Path::new(cwd.as_str()).is_absolute() {
                return Err(Refused::passing_error(command_error(
                    Reason::InvalidRequest,
                    "cwd must be an absolute path.",
                )));
            }
            let cwd_path = match canonical_bounded(std::path::Path::new(cwd.as_str())).await {
                Ok(path) => path,
                Err(err) if err.kind() == std::io::ErrorKind::TimedOut => {
                    return Err(Refused::passing_error(command_error(
                        Reason::WorkspaceNotResponding,
                        err.to_string(),
                    )));
                }
                Err(_) => std::path::PathBuf::from(cwd.as_str()),
            };
            if let Err(err) = crate::forge::ws::validate_cwd_and_thread(
                host,
                cwd_path.clone(),
                thread_id.as_ref(),
            )
            .await
            {
                return Err(Refused::passing_error(err));
            }
            match host.inner.forge.host().git_init(cwd_path).await {
                Ok(result) => Ok(CommandValue {
                    git_init: Some(result),
                    ..Default::default()
                }),
                Err(err) => {
                    let passing = matches!(
                        err,
                        crate::forge::host::ForgeHostError::InvalidRequest(_)
                            | crate::forge::host::ForgeHostError::Precondition(_)
                            | crate::forge::host::ForgeHostError::NotFound(_)
                            | crate::forge::host::ForgeHostError::Unavailable(_)
                            | crate::forge::host::ForgeHostError::Disabled(_)
                    );
                    let wire = crate::forge::ws::map_forge_error(err);
                    if passing {
                        Err(Refused::passing_error(wire))
                    } else {
                        Err(wire.into())
                    }
                }
            }
        }
        Command::GitDeleteBranch {
            cwd,
            branch,
            force,
            thread_id,
            cwd_only_intent,
            ..
        } => {
            if thread_id.is_none() && cwd_only_intent.is_none() {
                return Err(Refused::passing_error(command_error(
                    Reason::NotAllowed,
                    "Git writes require a thread or explicit cwd-only intent.",
                )));
            }
            let cwd_path = std::path::PathBuf::from(cwd.as_str());
            if let Err(err) = crate::forge::ws::validate_cwd_and_thread(
                host,
                cwd_path.clone(),
                thread_id.as_ref(),
            )
            .await
            {
                return Err(Refused::passing_error(err));
            }
            let input = crate::forge::git_actions::DeleteBranchInput {
                cwd: cwd_path,
                branch,
                force: force == Some(true),
            };
            match host.inner.forge.host().git_delete_branch(input).await {
                Ok(result) => Ok(CommandValue {
                    git_delete_branch: Some(result),
                    ..Default::default()
                }),
                Err(err) => {
                    let passing = matches!(
                        err,
                        crate::forge::host::ForgeHostError::InvalidRequest(_)
                            | crate::forge::host::ForgeHostError::Precondition(_)
                            | crate::forge::host::ForgeHostError::NotFound(_)
                            | crate::forge::host::ForgeHostError::Unavailable(_)
                            | crate::forge::host::ForgeHostError::Disabled(_)
                    );
                    let wire = crate::forge::ws::map_forge_error(err);
                    if passing {
                        Err(Refused::passing_error(wire))
                    } else {
                        Err(wire.into())
                    }
                }
            }
        }
        _ => Err(command_error(Reason::InvalidRequest, "not a command frame").into()),
    }
}

/// Partition 16: thread PR link / unlink / watch commands, isolated from `execute_10` for Linux
/// debug stack headroom.
pub(super) async fn execute_16(host: &Host, frame: Command) -> Executed {
    match frame {
        Command::LinkThreadPullRequest {
            thread_id,
            pull_request,
            url,
            ..
        } => {
            if let Some(ref raw_url) = url
                && !goat2_contracts::valid_pr_url(raw_url, &pull_request)
            {
                return Err(Refused::passing(
                    Reason::InvalidRequest,
                    "invalid pull request url",
                ));
            }
            let Some(card) = host.inner.store.card(&thread_id) else {
                return Err(Refused::passing(Reason::ThreadNotFound, "no such thread"));
            };
            if card.archived_at.is_some() {
                return Err(Refused::passing(Reason::NotAllowed, "thread is archived"));
            }
            let Some(forge) = crate::api::WsHost::forge(host) else {
                return Err(Refused::passing(
                    Reason::NotAvailable,
                    "forge is not available on this host",
                ));
            };
            let thread_cwd = Box::pin(crate::forge::ws::thread_cwd_for_card(&card))
                .await
                .map_err(Refused::passing_error)?;
            let enriched = if forge.serves_forge()
                && let Some(cwd) = thread_cwd.clone()
            {
                Box::pin(forge.pull_request_get(cwd, pull_request.clone(), false, false))
                    .await
                    .ok()
                    .map(|(summary, _)| summary)
            } else {
                None
            };
            let summary = enriched.unwrap_or_else(|| {
                let fallback_url = url
                    .filter(|u| goat2_contracts::valid_pr_url(u, &pull_request))
                    .unwrap_or_else(|| {
                        format!(
                            "https://{}/{}/pull/{}",
                            pull_request.host,
                            pull_request.repository,
                            pull_request.number.get()
                        )
                    });
                goat2_contracts::PullRequestSummary {
                    host: pull_request.host,
                    repository: pull_request.repository,
                    number: pull_request.number,
                    url: fallback_url,
                    state: goat2_contracts::PullRequestState::Open,
                    title: format!("#{}", pull_request.number.get()),
                    head_branch: String::new(),
                    base_branch: String::new(),
                    is_draft: false,
                    updated_at: None,
                    synced_at: chrono::Utc::now()
                        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                    author: None,
                    additions: None,
                    deletions: None,
                    changed_files: None,
                    review_decision: None,
                    checks_state: None,
                    mergeability: None,
                    rebase_required: None,
                    labels: None,
                    viewer_review_requested: None,
                    merged_at: None,
                    closed_at: None,
                }
            });
            {
                let _watch_lock = host.inner.forge.lock_pr_watch().await;
                forge
                    .try_link_thread_pr(
                        thread_id.clone(),
                        thread_cwd.clone().unwrap_or_default(),
                        summary,
                    )
                    .map_err(crate::forge::ws::map_forge_error)?;
            }
            host.refresh_pr_card(&thread_id);
            let status = Box::pin(forge.thread_pull_request(&thread_id, thread_cwd, false))
                .await
                .map_err(crate::forge::ws::map_forge_error)?;
            Ok(CommandValue {
                thread_pull_request: Some(Box::new(status)),
                ..Default::default()
            })
        }
        Command::UnlinkThreadPullRequest {
            thread_id,
            pull_request,
            ..
        } => {
            let Some(card) = host.inner.store.card(&thread_id) else {
                return Err(Refused::passing(Reason::ThreadNotFound, "no such thread"));
            };
            if card.archived_at.is_some() {
                return Err(Refused::passing(Reason::NotAllowed, "thread is archived"));
            }
            let Some(forge) = crate::api::WsHost::forge(host) else {
                return Err(Refused::passing(
                    Reason::NotAvailable,
                    "forge is not available on this host",
                ));
            };
            let thread_cwd = Box::pin(crate::forge::ws::thread_cwd_for_card(&card))
                .await
                .map_err(Refused::passing_error)?;
            // v1 Orchestrator.ts:3335-3347: atomically stop any active watch and tombstone the
            // PR link under pr_watch_lock, surfacing persistence errors fail-closed.
            Box::pin(crate::core::pr_watch::unlink_thread_pr_and_unwatch(
                host,
                &thread_id,
                &pull_request,
            ))
            .await?;
            let status = Box::pin(forge.thread_pull_request(&thread_id, thread_cwd, false))
                .await
                .map_err(crate::forge::ws::map_forge_error)?;
            Ok(CommandValue {
                thread_pull_request: Some(Box::new(status)),
                ..Default::default()
            })
        }
        Command::WatchThreadPullRequest {
            thread_id,
            pull_request,
            watching,
            url,
            ..
        } => {
            let Some(card) = host.inner.store.card(&thread_id) else {
                return Err(Refused::passing(Reason::ThreadNotFound, "no such thread"));
            };
            if card.archived_at.is_some() {
                return Err(Refused::passing(Reason::NotAllowed, "thread is archived"));
            }
            let Some(forge) = crate::api::WsHost::forge(host) else {
                return Err(Refused::passing(
                    Reason::NotAvailable,
                    "forge is not available on this host",
                ));
            };
            let thread_cwd = Box::pin(crate::forge::ws::thread_cwd_for_card(&card))
                .await
                .map_err(Refused::passing_error)?;
            if watching {
                let cwd = thread_cwd.clone().unwrap_or_default();
                Box::pin(crate::core::pr_watch::register_ui(
                    host,
                    thread_id.clone(),
                    cwd,
                    pull_request,
                    url,
                ))
                .await?;
            } else {
                Box::pin(crate::core::pr_watch::unregister_ui(
                    host,
                    &thread_id,
                    &pull_request,
                ))
                .await?;
            }
            let status = Box::pin(forge.thread_pull_request(&thread_id, thread_cwd, false))
                .await
                .map_err(crate::forge::ws::map_forge_error)?;
            Ok(CommandValue {
                thread_pull_request: Some(Box::new(status)),
                ..Default::default()
            })
        }
        _ => Err(command_error(Reason::InvalidRequest, "not a command frame").into()),
    }
}

pub(super) fn mcp_server_refusal(err: crate::mcp_servers::McpServerError) -> Refused {
    use crate::mcp_servers::McpServerError;
    match err {
        McpServerError::InvalidInput(msg) => command_error(Reason::InvalidRequest, msg).into(),
        McpServerError::NotFound(name) => command_error(
            Reason::McpServerNotFound,
            format!("No MCP server named '{name}'."),
        )
        .into(),
        McpServerError::Settings(msg) => command_error(Reason::NotAllowed, msg).into(),
        McpServerError::SecretStore(_) => {
            command_error(Reason::Internal, "Failed to persist MCP server secret.").into()
        }
    }
}

pub(super) fn global_skill_refusal(err: crate::skills::GlobalSkillError) -> Refused {
    use crate::skills::GlobalSkillError;
    match err {
        GlobalSkillError::InvalidName
        | GlobalSkillError::InvalidPath
        | GlobalSkillError::NotADirectory => {
            command_error(Reason::InvalidRequest, err.to_string()).into()
        }
        GlobalSkillError::NotFound => command_error(Reason::SkillNotFound, err.to_string()).into(),
        GlobalSkillError::Io(e) => {
            command_error(Reason::Internal, format!("Global skills error: {e}")).into()
        }
    }
}

/// C5-15 project frames: decoded into their tool inputs and run by [crate::projects::frames]. A host
/// whose projects.json could not be opened answers `not_available` with the reason.
pub(super) async fn project_frame(host: &Host, frame: &Command) -> Executed {
    use crate::projects::frames::{FrameAnswer, HostThreads, ProjectFrame};
    let projects = match host.inner.forge.projects() {
        Ok(projects) => projects.clone(),
        Err(why) => return Err(command_error(Reason::NotAvailable, why.clone()).into()),
    };
    let decoded = match ProjectFrame::decode(&args_of(frame)) {
        Some(decoded) => decoded.map_err(|e| Refused::from(*e))?,
        None => return Err(command_error(Reason::InvalidRequest, "not a project frame").into()),
    };
    let sync_scripts = decoded.has_explicit_scripts();
    let threads = HostThreads::new(host.clone());
    let answer = tokio::task::spawn_blocking(move || {
        let (answer, replayed) = decoded.run_with_replay(&projects, &threads)?;
        // Only fresh person-authenticated WS project commands may approve/revoke setup-script
        // digests; Bot MCP callers in `core/mcp_ops.rs` call `ProjectFrame::run` directly and
        // never pass through this WS handler, and idempotent replays never re-seed/re-sync after
        // a later revocation or update.
        if !replayed {
            match &answer {
                // Explicit `scripts` on fresh person WS create/update syncs or revokes approvals.
                FrameAnswer::Created(created) if sync_scripts => {
                    projects.sync_setup_script_approval(&created.project);
                }
                FrameAnswer::Project(project) if sync_scripts => {
                    projects.sync_setup_script_approval(project);
                }
                // Fresh person WS `create_project` without explicit `scripts` seeds `goat.json`.
                FrameAnswer::Created(created) => {
                    projects.seed_setup_script_approval_if_unapproved(&created.project);
                }
                // `open_project_folder` already seeds on `created == true` inside `Projects::open_folder`.
                FrameAnswer::Opened(_) | FrameAnswer::Project(_) => {}
            }
        }
        Ok(answer)
    })
    .await
    .map_err(|e| command_error(Reason::Internal, e.to_string()))?
    .map_err(|e: Box<crate::projects::frames::Fail>| Refused::from(*e))?;
    let mut value = CommandValue::default();
    match answer {
        FrameAnswer::Created(created) => value.project_created = Some(Box::new(created)),
        FrameAnswer::Project(project) => value.project = Some(Box::new(project)),
        FrameAnswer::Opened(opened) => value.project_opened = Some(Box::new(opened)),
    }
    Ok(value)
}

/// The command error of a refused `git_apply_patch`.
fn apply_patch_error(
    err: crate::forge::git_actions::ApplyPatchError,
) -> goat2_contracts::CommandError {
    use crate::forge::git_actions::ApplyPatchError as E;
    use goat2_contracts::AgentSurfaceErrorCode as Code;
    let (code, reason, message) = match err {
        E::InvalidRequest(message) => (Code::InvalidRequest, "invalid_request", message),
        E::NotRepository => (
            Code::FailedPrecondition,
            "not_repository",
            "The folder is not a Git repository.".to_owned(),
        ),
        E::DoesNotApply(message) => (Code::Conflict, "patch_does_not_apply", message),
        E::Git(err) => return crate::forge::ws::map_forge_error(err.into()),
    };
    goat2_contracts::CommandError {
        code,
        reason: reason.to_owned(),
        message,
        retryable: false,
        details: None,
    }
}
