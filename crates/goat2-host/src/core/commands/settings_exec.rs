use crate::api::{Command, CommandValue, Reason, command_error};
use crate::core::Host;
use crate::core::actor::Msg;

use super::dedupe::{Executed, Refused, args_of};
use super::thread_helpers::{ask, thread_value};
use super::turn_item::get_turn_item;

pub(super) async fn execute_11(host: &Host, frame: Command) -> Executed {
    let mem = &host.inner.memory;
    let res = match frame {
        Command::MemoryListFiles {
            prefix,
            include_conflicts,
            ..
        } => crate::memory::commands::list_files(mem, prefix, include_conflicts).await,
        Command::MemoryReadFile {
            path,
            include_history,
            ..
        } => crate::memory::commands::read_file(mem, path, include_history).await,
        Command::MemoryWriteFile {
            path,
            content,
            base_revision,
            allow_shrink,
            ..
        } => {
            crate::memory::commands::write_file(mem, path, content, base_revision, allow_shrink)
                .await
        }
        Command::MemorySearch {
            query,
            scope,
            project_key,
            thread_id,
            limit,
            ..
        } => {
            crate::memory::commands::search(mem, query, scope, project_key, thread_id, limit).await
        }
        Command::MemoryForget {
            memory_id,
            sentence,
            source_id,
            path,
            ..
        } => crate::memory::commands::forget(mem, memory_id, sentence, source_id, path).await,
        Command::MemorySyncNow { device_id, .. } => {
            crate::memory::commands::sync_now(mem, device_id).await
        }
        Command::MemoryCompact { .. } => crate::memory::commands::compact(mem).await,
        Command::MemoryRebuildIndex { .. } => crate::memory::commands::rebuild_index(mem).await,
        _ => Err(command_error(
            Reason::InvalidRequest,
            "unexpected memory command",
        )),
    };
    res.map_err(Into::into)
}
#[allow(unused_variables)]
pub(super) async fn execute_8(
    host: &Host,
    frame: Command,
    arrived: tokio::time::Instant,
) -> Executed {
    let store = host.inner.store.clone();
    match frame {
        // C5-27: with runId, that run's item (request_not_found if it has none, never another
        // run's); without it, the newest with the id (older clients).
        Command::GetTurnItem {
            thread_id,
            item_id,
            run_id,
            ..
        } => get_turn_item(host, &thread_id, &item_id, run_id.as_ref())
            .await
            .map_err(Into::into),
        // P3-R asset service: a URL for one of the thread's kept files (html-render, McpApp).
        Command::CreateAssetUrl {
            thread_id,
            attachment_id,
            ..
        } => {
            use crate::assets::{AssetError, AssetSource};
            let assets = host.inner.assets.clone();
            let thread_known = host.inner.store.card(&thread_id).is_some();
            if !thread_known {
                return Err(command_error(Reason::ThreadNotFound, "thread not found").into());
            }
            let minted = tokio::task::spawn_blocking(move || {
                assets.mint(AssetSource::ThreadBlob {
                    thread_id,
                    attachment_id,
                })
            })
            .await
            .map_err(|_| command_error(Reason::Internal, "the asset could not be prepared"))?;
            match minted {
                Ok(url) => Ok(CommandValue {
                    asset_url: Some(url),
                    ..Default::default()
                }),
                Err(AssetError::NotFound | AssetError::InvalidId) => Err(command_error(
                    Reason::AttachmentNotFound,
                    "this attachment is no longer available",
                )
                .into()),
                Err(_) => {
                    Err(command_error(Reason::Internal, "the asset could not be prepared").into())
                }
            }
        }
        Command::MarkRead { thread_id, seq, .. } => {
            crate::bot::commands::mark_read(host, &thread_id, seq).map_err(Refused::from)
        }
        Command::RetryThread { thread_id, .. } => {
            ask(host, &thread_id, Msg::RetryPreparation).await?;
            Ok(thread_value(&thread_id))
        }
        Command::ChangeThreadWorkspace { .. } | Command::HandoffWorktree { .. } => {
            Err(Refused::passing(
                Reason::NotAvailable,
                "this command is not available in this host build yet",
            ))
        }
        // C5-15 project commands for the UI (lane P5-P), over the projects module on a blocking thread.
        Command::CreateProject { .. }
        | Command::UpdateProject { .. }
        | Command::DeleteProject { .. }
        | Command::OpenProjectFolder { .. } => project_frame(host, &frame).await,
        _ => Err(command_error(Reason::InvalidRequest, "not a command frame").into()),
    }
}

#[allow(unused_variables)]
pub(super) async fn execute_9(
    host: &Host,
    frame: Command,
    arrived: tokio::time::Instant,
) -> Executed {
    let store = host.inner.store.clone();
    match frame {
        // docs/structure/71 I-2: absent fields stay; the change is saved before it is published to
        // subscribe_settings, which carries the new value (the answer has none).
        Command::UpdateSettings {
            goat_bot_alerts,
            new_worktrees_start_from_origin,
            text_generation_model_selection,
            thread_title_instructions,
            disabled_global_skills,
            agent_tool_listing,
            enable_agent_theme_writes,
            disabled_built_in_skills,
            storage_cleanup,
            worktree_cleanup,
            snooze_presets,
            snooze_limited_threads,
            auto_resume_limited_threads,
            keep_awake_while_agents_work,
            computer_use_enabled,
            show_agent_cursor,
            cursor_name_label,
            cursor_window_border,
            memory_enabled,
            memory_sync_enabled,
            ..
        } => {
            let mut next_memory_flags = None;
            host.inner
                .settings
                .update(|s| {
                    if let Some(mode) = goat_bot_alerts {
                        s.goat_bot_alerts = mode.into();
                    }
                    if let Some(on) = new_worktrees_start_from_origin {
                        s.new_worktrees_start_from_origin = on;
                    }
                    if let Some(selection) = text_generation_model_selection {
                        s.text_generation_model_selection = selection;
                    }
                    if let Some(text) = thread_title_instructions {
                        s.thread_title_instructions = text;
                    }
                    if let Some(disabled) = disabled_global_skills {
                        s.disabled_global_skills = disabled;
                    }
                    if let Some(listing) = agent_tool_listing {
                        s.agent_tool_listing = listing;
                    }
                    if let Some(on) = enable_agent_theme_writes {
                        s.enable_agent_theme_writes = on;
                    }
                    if let Some(disabled) = disabled_built_in_skills {
                        s.disabled_built_in_skills = disabled;
                    }
                    if let Some(patch) = storage_cleanup {
                        patch.apply(&mut s.storage_cleanup);
                    }
                    if let Some(patch) = worktree_cleanup {
                        use goat2_contracts::storage_cleanup::{
                            WorktreeCleanup, WorktreeCleanupPatch, WorktreeCleanupRules,
                        };
                        s.worktree_cleanup = match patch {
                            None => None,
                            Some(WorktreeCleanupPatch::Off) => Some(WorktreeCleanup::Off),
                            Some(WorktreeCleanupPatch::Custom { rules }) => {
                                let mut current = match s.worktree_cleanup.take() {
                                    Some(WorktreeCleanup::Custom { rules }) => rules,
                                    _ => WorktreeCleanupRules::from(&s.storage_cleanup),
                                };
                                rules.apply(&mut current);
                                Some(WorktreeCleanup::Custom { rules: current })
                            }
                        };
                    }
                    // C5-32: snooze presets and usage-limit snooze settings (v1 SnoozeSettingsPatchFields).
                    if let Some(presets) = snooze_presets {
                        s.snooze_presets = presets.into_iter().map(Into::into).collect();
                    }
                    if let Some(on) = snooze_limited_threads {
                        s.snooze_limited_threads = on;
                    }
                    if let Some(on) = auto_resume_limited_threads {
                        s.auto_resume_limited_threads = on;
                    }
                    // C5-35: a person's setting; this UI-socket frame is the only way to change it.
                    if let Some(on) = keep_awake_while_agents_work {
                        s.keep_awake_while_agents_work = on;
                    }
                    // Computer Use master toggle (default true; persisted in settings.json).
                    if let Some(on) = computer_use_enabled {
                        s.computer_use_enabled = on;
                    }
                    if let Some(on) = show_agent_cursor {
                        s.show_agent_cursor = on;
                    }
                    if let Some(label) = cursor_name_label {
                        s.cursor_name_label = label;
                    }
                    if let Some(on) = cursor_window_border {
                        s.cursor_window_border = on;
                    }
                    if let Some(on) = memory_enabled {
                        s.memory_enabled = on;
                    }
                    if let Some(on) = memory_sync_enabled {
                        s.memory_sync_enabled = on;
                    }
                    next_memory_flags = Some((s.memory_enabled, s.memory_sync_enabled));
                })
                .map_err(|why| command_error(Reason::NotAllowed, why))?;
            if let Some((mem_on, sync_on)) = next_memory_flags {
                host.inner.memory.update_settings(mem_on, sync_on);
            }
            Ok(CommandValue::default())
        }
        Command::UpsertMcpServer { name, server, .. } => {
            let mcp_servers = match &host.inner.mcp_servers {
                Ok(store) => store.clone(),
                Err(why) => return Err(command_error(Reason::NotAvailable, why.clone()).into()),
            };
            let inner = host.inner.clone();
            let config = tokio::task::spawn_blocking(move || {
                mcp_servers.upsert(&inner.settings, &name, server)
            })
            .await
            .map_err(|e| command_error(Reason::Internal, e.to_string()))?
            .map_err(mcp_server_refusal)?;
            Ok(CommandValue {
                mcp_server: Some(config),
                ..Default::default()
            })
        }
        Command::RemoveMcpServer { name, .. } => {
            let mcp_servers = match &host.inner.mcp_servers {
                Ok(store) => store.clone(),
                Err(why) => return Err(command_error(Reason::NotAvailable, why.clone()).into()),
            };
            let inner = host.inner.clone();
            tokio::task::spawn_blocking(move || mcp_servers.remove(&inner.settings, &name))
                .await
                .map_err(|e| command_error(Reason::Internal, e.to_string()))?
                .map_err(mcp_server_refusal)?;
            Ok(CommandValue::default())
        }
        Command::RescanGlobalSkills {
            thread_id,
            cwd,
            include_built_in,
            ..
        } => {
            let skills = host.inner.skills.clone();
            let settings = host.inner.settings.get();
            let home_dir = host.inner.opts.skills_home_dir.clone();
            let resolved_cwd = thread_id
                .as_ref()
                .and_then(|tid| host.inner.store.card(tid))
                .and_then(|card| {
                    (!card.engine.cwd.is_empty()).then(|| std::path::PathBuf::from(card.engine.cwd))
                })
                .or_else(|| {
                    cwd.as_deref()
                        .map(str::trim)
                        .filter(|p| !p.is_empty())
                        .map(std::path::PathBuf::from)
                        .filter(|p| p.is_absolute())
                });
            let include_built_in = include_built_in == Some(true);
            let inventory = tokio::task::spawn_blocking(move || {
                skills.list_unified(&crate::skills::SkillListOptions {
                    disabled_global_skills: &settings.disabled_global_skills,
                    disabled_built_in_skills: &settings.disabled_built_in_skills,
                    cwd: resolved_cwd.as_deref(),
                    home_dir: home_dir.as_deref(),
                    include_built_in,
                })
            })
            .await
            .map_err(|e| command_error(Reason::Internal, e.to_string()))?;
            Ok(CommandValue {
                global_skills: Some(inventory),
                ..Default::default()
            })
        }
        _ => Err(command_error(Reason::InvalidRequest, "not a command frame").into()),
    }
}

#[allow(unused_variables)]
pub(super) async fn execute_10(
    host: &Host,
    frame: Command,
    arrived: tokio::time::Instant,
) -> Executed {
    let store = host.inner.store.clone();
    match frame {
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
        Command::GitRunAction {
            cwd,
            action,
            commit_message,
            feature_branch,
            branch_name,
            file_paths,
            pr_title,
            pr_body,
            pr_base_branch,
            pr_draft,
            thread_id,
            ..
        } => {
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
            let input = crate::forge::git_actions::StackedActionInput {
                cwd: cwd_path,
                action,
                commit_message,
                feature_branch: feature_branch == Some(true),
                branch_name,
                file_paths,
                pr_title,
                pr_body,
                pr_base_branch,
                pr_draft: pr_draft == Some(true),
            };
            match host.inner.forge.git_run_action(input, thread_id).await {
                Ok(result) => Ok(CommandValue {
                    git_action: Some(result),
                    ..Default::default()
                }),
                Err(err) => {
                    let mutated = err.mutated;
                    let wire = crate::forge::ws::map_git_action_error(err);
                    if mutated {
                        Err(wire.into())
                    } else {
                        Err(Refused::passing_error(wire))
                    }
                }
            }
        }
        Command::GitCreateBranch {
            cwd,
            branch,
            start_point,
            checkout,
            thread_id,
            ..
        } => {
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
                cwd: cwd_path,
                branch,
                start_point,
                checkout: checkout.unwrap_or(true),
            };
            match host.inner.forge.git_create_branch(input).await {
                Ok(result) => Ok(CommandValue {
                    git_create_branch: Some(result),
                    ..Default::default()
                }),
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
        Command::GitCheckoutBranch {
            cwd,
            branch,
            thread_id,
            ..
        } => {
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
                cwd: cwd_path,
                branch,
            };
            match host.inner.forge.git_checkout_branch(input).await {
                Ok(result) => Ok(CommandValue {
                    git_checkout_branch: Some(result),
                    ..Default::default()
                }),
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
        Command::GitDeleteBranch {
            cwd,
            branch,
            force,
            thread_id,
            ..
        } => {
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
            match host.inner.forge.git_delete_branch(input).await {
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

fn mcp_server_refusal(err: crate::mcp_servers::McpServerError) -> Refused {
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

fn global_skill_refusal(err: crate::skills::GlobalSkillError) -> Refused {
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
async fn project_frame(host: &Host, frame: &Command) -> Executed {
    use crate::projects::frames::{FrameAnswer, HostThreads, ProjectFrame};
    let projects = match &host.inner.projects {
        Ok(projects) => projects.clone(),
        Err(why) => return Err(command_error(Reason::NotAvailable, why.clone()).into()),
    };
    let decoded = match ProjectFrame::decode(&args_of(frame)) {
        Some(decoded) => decoded.map_err(|e| Refused::from(*e))?,
        None => return Err(command_error(Reason::InvalidRequest, "not a project frame").into()),
    };
    let threads = HostThreads::new(host.clone());
    let answer = tokio::task::spawn_blocking(move || decoded.run(&projects, &threads))
        .await
        .map_err(|e| command_error(Reason::Internal, e.to_string()))?
        .map_err(|e| Refused::from(*e))?;
    let mut value = CommandValue::default();
    match answer {
        FrameAnswer::Created(created) => value.project_created = Some(created),
        FrameAnswer::Project(project) => value.project = Some(project),
        FrameAnswer::Opened(opened) => value.project_opened = Some(opened),
    }
    Ok(value)
}
