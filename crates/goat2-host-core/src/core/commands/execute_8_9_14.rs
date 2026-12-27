//! Command parts 8, 9 and 14 of `execute_part`, with git text options.

use goat2_host_ports::core::google_ai_transfer::{input_connectors, saved_connectors};

use super::*;

#[allow(unused_variables)]
pub(super) async fn execute_8(
    host: &Host,
    frame: Command,
    arrived: tokio::time::Instant,
    restrict_workspace: bool,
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
            let assets = host.inner.files.assets().clone();
            if host.inner.store.card(&thread_id).is_none() {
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
                    asset_url: Some(Box::new(url)),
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
        command @ (Command::MarkRead { .. } | Command::MarkReadMany { .. }) => {
            use goat2_host_ports::bot::attention::{marked_value, reading};
            let (read, one) = reading(command);
            let missing = goat2_thread_store::off_async_workers(|| {
                crate::bot::commands::mark_read(host, read)
            });
            Ok(marked_value(one, missing)?)
        }
        Command::RetryThread {
            thread_id,
            skip_setup,
            expected_run_id,
            ..
        } => {
            ask(host, &thread_id, |reply| {
                Msg::RetryPreparation(skip_setup.unwrap_or(false), expected_run_id, reply)
            })
            .await?;
            Ok(thread_value(&thread_id))
        }
        Command::ClearSession {
            thread_id, reason, ..
        } => super::reset_bot_memory::clear_session(host, &thread_id, reason).await,
        Command::RewindBranch {
            client_request_id,
            thread_id,
            target_run_id,
            new_text,
            mut attachments,
            context_records,
            restore_checkpoint_turn,
            expected_plan_hash,
            machine,
            edited_input_id,
            ..
        } => {
            // Another machine's rewind is forwarded before this (routing.rs). One that still names a
            // machine here must never reach a local thread with the same id.
            if machine.is_some() {
                return Err(command_error(
                    Reason::NotAvailable,
                    "remote conversation rewind is unsupported",
                )
                .into());
            }
            goat2_host_ports::core::branch::check_rewind_restore_fields(
                restore_checkpoint_turn,
                expected_plan_hash.as_deref(),
            )
            .map_err(|msg| command_error(Reason::InvalidRequest, msg))?;
            let text_str = new_text.as_deref().unwrap_or("");
            let has_att = !attachments.is_empty();
            let has_send = !text_str.trim().is_empty() || has_att || !context_records.is_empty();
            let (mut bound, mut marked) = ((Vec::new(), 0), (Vec::new(), 0));
            if has_send {
                super::send::prevalidate_user_send(
                    host,
                    &thread_id,
                    text_str,
                    has_att,
                    &context_records,
                )
                .await?;
                if let Some(refused) = super::send::resolve_attachments_in_place(
                    host,
                    &thread_id,
                    &mut attachments,
                    &mut bound,
                    &mut marked,
                    &client_request_id,
                ) {
                    return Err(*refused);
                }
            }
            let reply = ask(host, &thread_id, |reply| Msg::RewindBranch {
                req: goat2_host_ports::core::branch::RewindBranchReq {
                    client_request_id: client_request_id.clone(),
                    target_run_id,
                    new_text,
                    attachments,
                    context_records,
                    restore_checkpoint_turn,
                    expected_plan_hash,
                    edited_input_id,
                    quoted_message: None,
                    authority: goat2_host_mesh::caller_authority::current(),
                },
                reply,
            })
            .await;
            let accepted_input = reply.as_ref().is_ok_and(|out| {
                out.branch_switched
                    .as_ref()
                    .is_some_and(|b| b.input_id.is_some())
            });
            let confirmed_no_write = reply
                .as_ref()
                .is_ok_and(|out| out.branch_switched.is_none())
                || reply.as_ref().err().is_some_and(|r| r.nothing_written());
            super::send::finish_upload_binding(
                host,
                &thread_id,
                &bound,
                &marked,
                &client_request_id,
                accepted_input,
                confirmed_no_write,
            );
            let out = reply?;
            Ok(CommandValue {
                thread_id: Some(thread_id),
                branch_switched: out.branch_switched.map(Box::new),
                checkpoint_restore: out.checkpoint_restore.map(Box::new),
                ..CommandValue::default()
            })
        }
        Command::SwitchBranch {
            thread_id,
            target_run_id,
            machine,
            ..
        } => {
            if machine.is_some() {
                return Err(command_error(
                    Reason::NotAvailable,
                    "remote branch switching is unsupported",
                )
                .into());
            }
            let switched = ask(host, &thread_id, |reply| Msg::SwitchBranch {
                target_run_id,
                authority: goat2_host_mesh::caller_authority::current(),
                reply,
            })
            .await?;
            Ok(CommandValue {
                thread_id: Some(thread_id),
                branch_switched: Some(Box::new(switched)),
                ..CommandValue::default()
            })
        }
        // Person-only: reachable from an authenticated UI/WS connection, or forwarded by another
        // machine for its person (ui_thread_control.worktree_scripts/1: ControlThreads and
        // ManageThreads checked in remote_dispatch peer_entry, closed rpc allowlist). No MCP op
        // builds this frame and a paired phone's scope policy does not admit it. The actor applies
        // the same run and digest fence either way.
        Command::ApproveWorktreeScript {
            thread_id,
            expected_run_id,
            expected_digest,
            ..
        } => {
            ask(host, &thread_id, |reply| {
                Msg::ApproveWorktreeScript(expected_run_id, expected_digest, reply)
            })
            .await?;
            Ok(thread_value(&thread_id))
        }
        Command::CloneProject {
            client_request_id,
            remote_url,
            destination_path,
            title,
            protocol,
            ..
        } => {
            let started = host
                .start_project_clone(crate::projects::StartProjectCloneRequest {
                    client_request_id,
                    remote_url,
                    destination_path,
                    title,
                    protocol,
                })
                .map_err(Refused::from)?;
            Ok(CommandValue {
                project_clone_started: Some(Box::new(started)),
                ..Default::default()
            })
        }
        Command::CancelProjectClone { clone_id, .. } => {
            let action = host.cancel_project_clone(&clone_id).await;
            Ok(CommandValue {
                project_clone_action: Some(action),
                ..Default::default()
            })
        }
        Command::ChangeThreadWorkspace {
            thread_id,
            workspace_strategy,
            expected_worktree_path,
            expected_branch,
            ..
        } => {
            change_thread_workspace(
                host,
                &thread_id,
                workspace_strategy,
                expected_worktree_path,
                expected_branch,
                restrict_workspace,
            )
            .await
        }
        frame @ Command::HandoffWorktree { .. } => {
            crate::core::commands::worktree_handoff::box_person_worktree_handoff(host, frame)
                .await
                .map_err(Refused::passing_error)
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
        Command::ClientSettingsUpdate { patch, .. } => {
            let value = WsHost::update_client_preferences(host, patch).map_err(Refused::from)?;
            Ok(CommandValue {
                onboarding_started_at: value.onboarding_started_at,
                onboarding_completed_at: value.onboarding_completed_at,
                default_model_selection: value.default_model_selection,
                main_bot_model_chosen_by_person: WsHost::main_bot_model_chosen_by_person(host),
                ..CommandValue::default()
            })
        }
        // docs/structure/71 I-2: absent fields stay; the change is saved before it is published to
        // subscribe_settings, which carries the new value (the answer has none).
        Command::UpdateSettings {
            goat_bot_alerts,
            new_worktrees_start_from_origin,
            text_generation_model_selection,
            source_control_writing_style,
            github_account_choices,
            github_account_choice_patch,
            pull_request_watch_policy,
            source_control_custom_instructions,
            follow_change_request_templates,
            thread_title_instructions,
            disabled_global_skills,
            agent_tool_listing,
            enable_agent_theme_writes,
            mcp_lazy_start_servers,
            mcp_eager_servers,
            disabled_built_in_skills,
            storage_cleanup,
            worktree_cleanup,
            snooze_presets,
            snooze_limited_threads,
            auto_resume_limited_threads,
            sidebar_auto_settle_on_merge,
            sidebar_auto_settle_keep_pull_requests,
            keep_awake_while_agents_work,
            keep_awake_display,
            artifact_storage_limit_gib,
            hub_standby_replication,
            hub_standby_machines,
            lan_connections,
            public_webhook_base_url,
            direct_mode,
            pen_impl,
            automatic_runtime_updates,
            automatic_server_updates,
            automatic_update_window,
            computer_use_enabled,
            cua_strict_input_guards,
            final_confirm,
            vault_fence_enabled,
            default_execution_machine,
            prompt_suggestions,
            enable_agent_browser_access,
            blocked_browser_hosts,
            browser_capture_redaction,
            show_agent_cursor,
            cursor_name_label,
            cursor_window_border,
            memory_enabled,
            memory_sync_enabled,
            memory_episodic_retention,
            memory_dream_enabled,
            enable_computer_screen_capture,
            memory_dream_require_l1_approval,
            memory_dream_model,
            memory_dream_authorized_providers,
            memory_semantic_enabled,
            automatic_git_fetch_interval,
            provider_order,
            set_model_favorites,
            remote_live_access,
            notifications,
            proactive_bot,
            allowed_model_providers,
            driver_default_accounts,
            provider_account_order,
            paused_accounts,
            automatic_account_switching,
            exclude_api_keys_from_auto_switch,
            codex_allow_extra_credits,
            running_session_switch_policy,
            claude_oauth_usage_checks,
            ..
        } => {
            let accounts_before = (driver_default_accounts.is_some()
                || paused_accounts.is_some()
                || codex_allow_extra_credits.is_some())
            .then(|| host.inner.settings.get());
            let cleanup_settings_changed = storage_cleanup.is_some() || worktree_cleanup.is_some();
            // goat-si/goat#6330: refuse a star past the cap before anything in the frame is saved.
            if let Some(changes) = set_model_favorites.as_deref() {
                let mut favorites = host.inner.settings.get().model_favorites;
                if let Err(why) = goat2_contracts::model_favorites::apply(&mut favorites, changes) {
                    return Err(command_error(Reason::InvalidRequest, why).into());
                }
            }
            let (github_account_choice_patch, github_account_choices) =
                goat2_host_ports::control::settings::validate_update_settings_extras(
                    github_account_choices,
                    github_account_choice_patch,
                    proactive_bot.as_deref(),
                    crate::forge::cli_credentials::normalize_host,
                )?;
            let mut next_memory_settings = None;
            let mut next_dream_model = None;
            let mut favorites_refusal = None;
            let mut prev_auto_settle_on_merge = false;
            // P0-01.8 (v1 #3973): turning memory off waits (bounded) for provider writes that
            // carry memory to finish and holds new ones until the change is stored and the
            // memory policy generation moved, so none gathered before it is written after it.
            // A write admitted before that does not finish in time refuses the change: going on
            // unfenced could let it deliver memory after memory was reported off.
            let memory_fence = if memory_enabled == Some(false) {
                match host.inner.secrets.memory().send_fence_pause().await {
                    Some(fence) => {
                        // Every frozen session block built so far is revoked durably before the
                        // setting is stored (never reused for a resumed session, also after a
                        // restart); when that cannot be recorded the change is refused.
                        if let Err(why) = host.inner.secrets.memory().revoke_frozen_memory() {
                            return Err(command_error(
                                Reason::NotAllowed,
                                format!("Memory was not turned off: {why}. Try again."),
                            )
                            .into());
                        }
                        Some(fence)
                    }
                    None => {
                        return Err(command_error(
                            Reason::NotAllowed,
                            "Memory was not turned off: a provider write that carries memory is still in progress. Try again.",
                        )
                        .into());
                    }
                }
            } else if memory_dream_require_l1_approval == Some(true)
                && !host.inner.secrets.memory().dream_require_l1_approval()
            {
                // An automatic L1 write holds the fence shared: it ends before approval is on.
                let Some(fence) = host.inner.secrets.memory().send_fence_pause().await else {
                    return Err(command_error(
                        Reason::NotAllowed,
                        "Approval was not turned on: a memory write is still in progress. Try again.",
                    )
                    .into());
                };
                Some(fence)
            } else {
                None
            };
            host.inner
                .settings
                .update(|s| {
                    prev_auto_settle_on_merge = s.sidebar_auto_settle_on_merge;
                    if let Some(mode) = goat_bot_alerts {
                        s.goat_bot_alerts = mode.into();
                    }
                    if let Some(on) = new_worktrees_start_from_origin {
                        s.new_worktrees_start_from_origin = on;
                    }
                    if let Some(selection) = text_generation_model_selection {
                        s.text_generation_model_selection = selection;
                    }
                    if let Some(url) = public_webhook_base_url {
                        s.public_webhook_base_url = Some(url).filter(|url| !url.is_empty());
                    }
                    if let Some(policy) = pull_request_watch_policy {
                        s.pull_request_watch_policy = policy;
                    }
                    if let Some(style) = source_control_writing_style {
                        s.source_control_writing_style = style;
                    }
                    if let Some(choices) = github_account_choices {
                        s.github_account_choices = choices;
                    }
                    if let Some((host, login)) = github_account_choice_patch {
                        if let Some(login) = login {
                            s.github_account_choices.insert(host, login);
                        } else {
                            s.github_account_choices.remove(&host);
                        }
                    }
                    if let Some(instructions) = source_control_custom_instructions {
                        s.source_control_custom_instructions = instructions;
                    }
                    if let Some(follow) = follow_change_request_templates {
                        s.follow_change_request_templates = follow;
                    }
                    if let Some(text) = thread_title_instructions {
                        s.thread_title_instructions = text;
                    }
                    // goat-si/goat#6330: a person's stars, from the local UI or a paired phone. The
                    // decoder refused a malformed change and the check above a full list; a list that
                    // filled up since is left unchanged and the command answers the refusal below.
                    favorites_refusal = set_model_favorites.as_deref().and_then(|changes| {
                        goat2_contracts::model_favorites::apply(&mut s.model_favorites, changes)
                            .err()
                    });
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
                    // C5-32 / C5-35 / S2-S3 / DF-411 / Track 6A-2: direct optional settings fields.
                    macro_rules! assign_opt {
                        ($($field:ident),+ $(,)?) => {
                            $(if let Some(v) = $field { s.$field = v; })+
                        };
                    }
                    if let Some(presets) = snooze_presets {
                        s.snooze_presets = presets.into_iter().map(Into::into).collect();
                    }
                    // docs/design/pen-lan-off.md: a person's setting; the Pen service applies it with direct.set. The
                    // v1.12 switch from an older UI clears the mode, so the two never disagree; a mode in the same
                    // frame wins and sets the switch with it (true only for lan).
                    if let Some(on) = lan_connections {
                        s.lan_connections = Some(on);
                        s.direct_mode = None;
                    }
                    if let Some(mode) = direct_mode {
                        s.set_direct_mode(mode);
                    }
                    // Remote live access (person-only, opt-out): the settings store moves the live
                    // access fence before it publishes, so a lowering revokes remote live work at once.
                    if let Some(patch) = remote_live_access {
                        s.remote_live_access = s.remote_live_access.apply(&patch);
                    }
                    assign_opt!(
                        disabled_global_skills,
                        agent_tool_listing,
                        mcp_lazy_start_servers,
                        mcp_eager_servers,
                        enable_agent_theme_writes,
                        disabled_built_in_skills,
                        // goat-si/goat#4257: a person's setting; this UI-socket frame is the only way
                        // to change it. The frame decoder already refused a malformed list.
                        provider_order,
                        snooze_limited_threads,
                        auto_resume_limited_threads,
                        sidebar_auto_settle_on_merge,
                        sidebar_auto_settle_keep_pull_requests,
                        keep_awake_while_agents_work,
                        keep_awake_display,
                        artifact_storage_limit_gib,
                        hub_standby_replication,
                        hub_standby_machines,
                        // Labs (Phase 4a-1): a person's setting, read by the host at its next start.
                        pen_impl,
                        automatic_runtime_updates,
                        automatic_server_updates,
                        automatic_update_window,
                        computer_use_enabled,
                        enable_computer_screen_capture,
                        cua_strict_input_guards,
                        final_confirm,
                        vault_fence_enabled,
                        default_execution_machine,
                        prompt_suggestions,
                        enable_agent_browser_access,
                        blocked_browser_hosts,
                        browser_capture_redaction,
                        show_agent_cursor,
                        cursor_name_label,
                        cursor_window_border,
                        memory_enabled,
                        memory_sync_enabled,
                        memory_episodic_retention,
                        memory_dream_enabled,
                        memory_dream_require_l1_approval,
                        memory_semantic_enabled,
                        automatic_git_fetch_interval,
                        automatic_account_switching,
                        exclude_api_keys_from_auto_switch,
                        codex_allow_extra_credits,
                        claude_oauth_usage_checks,
                    );
                    if let Some(next_dream_model_cfg) = memory_dream_model {
                        s.memory_dream_model = *next_dream_model_cfg;
                        next_dream_model = Some(s.memory_dream_model.clone());
                    }
                    if let Some(ref providers) = memory_dream_authorized_providers {
                        s.memory_dream_authorized_providers = providers.as_ref().clone();
                    }
                    if let Some(next_notifications) = notifications {
                        s.notifications = next_notifications.following(&s.notifications);
                    }
                    if let Some(next_proactive) = proactive_bot {
                        s.proactive_bot = (*next_proactive).following(&s.proactive_bot);
                    }
                    if let Some(next_allowed) = allowed_model_providers {
                        s.allowed_model_providers = *next_allowed;
                    }
                    if let Some(defaults) = driver_default_accounts {
                        s.driver_default_accounts = *defaults;
                    }
                    if let Some(order) = provider_account_order {
                        s.provider_account_order = *order;
                    }
                    if let Some(paused) = paused_accounts {
                        s.paused_accounts = *paused;
                    }
                    if let Some(policy) = running_session_switch_policy {
                        s.running_session_switch_policy = Some(policy);
                    }
                    next_memory_settings = Some((
                        s.memory_enabled,
                        s.memory_sync_enabled,
                        s.memory_episodic_retention,
                        s.memory_dream_enabled,
                        s.memory_dream_require_l1_approval,
                        s.memory_semantic_enabled,
                    ));
                })
                .map_err(|why| command_error(Reason::NotAllowed, why))?;
            if let Some(before) = accounts_before {
                host.inner.providers.accounts_changed(host, &before);
            }
            if cleanup_settings_changed
                && crate::worktree::cleanup_run::rules(&host.inner.settings.get()).is_none()
            {
                let storage = host.inner.forge.storage_cleanup();
                crate::worktree::cleanup_core::clear_preview_async(
                    &host.inner.opts.data_dir,
                    storage,
                )
                .await;
            }
            if !prev_auto_settle_on_merge && sidebar_auto_settle_on_merge == Some(true) {
                let sweep_host = host.clone();
                let task = tokio::spawn(async move {
                    let _ = crate::thread_actions::timers::sweep(
                        &sweep_host,
                        sweep_host.inner.opts.auto_settle_after,
                    )
                    .await;
                });
                host.track(&task);
            }
            if let Some((mem_on, sync_on, retention, dream_on, l1_approval, sem_on)) =
                next_memory_settings
            {
                host.inner.secrets.memory().update_settings_v2(
                    mem_on,
                    sync_on,
                    retention,
                    dream_on,
                    l1_approval,
                    sem_on,
                );
            }
            if let Some(dream_model) = next_dream_model {
                host.inner.secrets.memory().update_dream_model(dream_model);
            }
            if memory_dream_authorized_providers.is_some() {
                let authorized = host.inner.settings.get().memory_dream_authorized_providers;
                host.inner
                    .secrets
                    .memory()
                    .sync_dream_authorized_providers(&authorized);
            }
            if let (Some(gib), Some(store)) = (artifact_storage_limit_gib, host.artifact_store()) {
                store.set_byte_limit(goat2_contracts::artifact_limit_bytes(gib));
            }
            if let Some(ms) = automatic_git_fetch_interval {
                host.inner.forge.host().set_automatic_git_fetch_interval(ms);
            }
            // P0-01.8: the policy moved; outside the fence, each live session that carries the
            // withdrawn memory drops the engine's own copy of it (its actor's task, bounded). The
            // command answers now and never waits for an engine.
            drop(memory_fence);
            if memory_enabled == Some(false) {
                host.withdraw_live_memory(None);
            }
            // Off stops suggesting at once: every shown suggestion goes and no fallback starts.
            if prompt_suggestions == Some(false) {
                host.clear_prompt_suggestions();
            }
            if let Some(why) = favorites_refusal {
                return Err(command_error(Reason::InvalidRequest, why).into());
            }
            Ok(CommandValue::default())
        }
        Command::UpsertMcpServer { name, server, .. } => {
            let svc = host.inner.mcp.connectors().map(Arc::as_ref);
            if let Some(refusal) = host.connect_refusal(&input_connectors(svc, &name, &server)) {
                return Err(goat2_contracts::CommandError::from(refusal).into());
            }
            let mcp_servers = mcp_server_store(host)?;
            let inner = host.inner.clone();
            let config = tokio::task::spawn_blocking(move || {
                mcp_servers.upsert(&inner.settings, &name, server)
            })
            .await
            .map_err(|e| command_error(Reason::Internal, e.to_string()))?
            .map_err(mcp_server_refusal)?;
            Ok(CommandValue {
                mcp_server: Some(Box::new(config)),
                ..Default::default()
            })
        }
        Command::RemoveMcpServer { name, .. } => {
            let mcp_servers = mcp_server_store(host)?;
            let inner = host.inner.clone();
            // Removing a Google connector's server deletes no conversation, and that is said.
            if let Some(oauth) = host.inner.mcp.oauth() {
                oauth
                    .note_unpurged(&name)
                    .and_then(|()| oauth.forget_transfer_consent(&name))
                    .map_err(|e| command_error(Reason::Internal, e))?;
            } else {
                (host.forget_server_consent(&name))
                    .map_err(|e| command_error(Reason::Internal, e))?;
            }
            tokio::task::spawn_blocking(move || mcp_servers.remove(&inner.settings, &name))
                .await
                .map_err(|e| command_error(Reason::Internal, e.to_string()))?
                .map_err(mcp_server_refusal)?;
            Ok(CommandValue::default())
        }
        Command::PatchProviderAccounts {
            client_request_id,
            driver,
            edit,
            ..
        } => provider_accounts::box_local_edit(host, client_request_id, driver, edit).await,
        Command::ProviderConsumeResetCredit {
            client_request_id,
            instance_id,
            account_key,
            credit_id,
            ..
        } => {
            providers::box_consume_reset_credit(
                host,
                client_request_id,
                instance_id,
                account_key,
                credit_id,
            )
            .await
        }
        // On, off and dropped keys only (no command, argument, URL or secret text): read and written
        // under the MCP store's lock, deduped by request key like every command.
        Command::PatchMcpServer {
            name,
            enabled,
            remove_keys,
            ..
        } => {
            let mcp_servers = mcp_server_store(host)?;
            // Switching a server on is checked like saving it, for the connectors it stands for now.
            let on = enabled == Some(true);
            let (settings, svc) = (
                host.inner.settings.get(),
                host.inner.mcp.connectors().cloned(),
            );
            let checked = on.then(|| saved_connectors(&settings, svc.as_deref(), &name));
            if let Some(refusal) = checked.as_ref().and_then(|set| host.connect_refusal(set)) {
                return Err(goat2_contracts::CommandError::from(refusal).into());
            }
            let inner = host.inner.clone();
            tokio::task::spawn_blocking(move || {
                mcp_servers.upsert_derived(&inner.settings, &name, |existing| {
                    let existing = existing.ok_or_else(|| {
                        crate::mcp_servers::McpServerError::NotFound(name.clone())
                    })?;
                    let input = crate::mcp_servers::patch_input(existing, enabled, &remove_keys);
                    let now = input_connectors(svc.as_deref(), &name, &input);
                    if checked.is_some_and(|checked| !now.is_subset(&checked)) {
                        let why = "This server just changed. Try again.";
                        return Err(crate::mcp_servers::McpServerError::InvalidInput(why.into()));
                    }
                    Ok(input)
                })
            })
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
                    (!card.resolved_cwd().is_empty())
                        .then(|| std::path::PathBuf::from(card.resolved_cwd()))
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
                global_skills: Some(Box::new(inventory)),
                ..Default::default()
            })
        }
        _ => Err(command_error(Reason::InvalidRequest, "not a command frame").into()),
    }
}

/// The source-control text options of a git action: saved writing style, custom instructions and
/// template opt-in, whether the selected text writer is Claude (CLAUDE.md is then read), and for a
/// PR the thread's redacted context (GOAT 1 GitManager.ts:475-525).
pub(super) async fn git_text_options(
    host: &Host,
    thread_id: Option<&ThreadId>,
    action: goat2_contracts::GitStackedAction,
) -> crate::forge::git_actions::GitTextOptions {
    let settings = host.inner.settings.get();
    let claude_writer = host
        .inner
        .providers
        .factory_for_start(
            settings
                .text_generation_model_selection
                .instance_id
                .as_str(),
        )
        .is_ok_and(|(_, _, driver)| driver == "claudeAgent");
    let thread_context = match thread_id {
        Some(id)
            if matches!(
                action,
                goat2_contracts::GitStackedAction::CreatePr
                    | goat2_contracts::GitStackedAction::CommitPushPr
            ) =>
        {
            crate::git_text::thread_context(host, id).await
        }
        _ => None,
    };
    crate::forge::git_actions::GitTextOptions {
        style: settings.source_control_writing_style,
        custom_instructions: settings.source_control_custom_instructions,
        follow_templates: settings.follow_change_request_templates,
        thread_context,
        claude_writer,
        ..Default::default()
    }
}

/// Isolated partition for [Command::GitRunAction] so its deep git-action future chain does not
/// share [execute_10]'s debug stack frame on 2 MiB Linux test threads.
pub(super) async fn execute_14(host: &Host, frame: Command) -> Executed {
    match frame {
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
            pr_template_path,
            pr_target_parent,
            pr_draft,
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
            if !crate::forge::git_actions::progress::admission_allowed() {
                return Err(Refused::passing_error(command_error(
                    Reason::NotAllowed,
                    "peer authorization revoked before command admission",
                )));
            }
            let input = crate::forge::git_actions::StackedActionInput {
                cwd: cwd_path.clone(),
                action,
                commit_message,
                feature_branch: feature_branch == Some(true),
                branch_name,
                file_paths,
                pr_title,
                pr_body,
                pr_base_branch,
                pr_template_path,
                pr_target_parent: pr_target_parent == Some(true),
                validated_fork_target: None,
                pr_draft: pr_draft == Some(true),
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
            let options = git_text_options(host, thread_id.as_ref(), action).await;
            match Box::pin(host.inner.forge.host().git_run_action_guarded(
                input,
                thread_id.clone(),
                &options,
                repo_guard.as_ref(),
            ))
            .await
            {
                Ok(result) => {
                    if result.branch.status == goat2_contracts::GitBranchStepStatus::Created
                        && let Some(branch) = result.branch.name.as_deref()
                    {
                        record_git_branch(host, thread_id.as_ref(), record_cwd.as_ref(), branch)
                            .await
                            .map_err(store_error)?;
                    }
                    if result.pr.summary.is_some()
                        && let Some(ref tid) = thread_id
                    {
                        host.refresh_pr_card(tid);
                    }
                    Ok(CommandValue {
                        git_action: Some(Box::new(result)),
                        ..Default::default()
                    })
                }
                Err(err) => {
                    if let Some(branch) = err
                        .completed
                        .as_ref()
                        .and_then(|details| details.get("completed"))
                        .and_then(|completed| completed.get("branch"))
                        .and_then(|branch| {
                            serde_json::from_value::<goat2_contracts::GitBranchStep>(branch.clone())
                                .ok()
                        })
                        && branch.status == goat2_contracts::GitBranchStepStatus::Created
                        && let Some(name) = branch.name.as_deref()
                        && let Err(store_err) =
                            record_git_branch(host, thread_id.as_ref(), record_cwd.as_ref(), name)
                                .await
                    {
                        tracing::error!(target: "goat2_host_core::core::commands", error = %store_err, "failed to record branch after partial git action");
                    }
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
        _ => Err(command_error(Reason::InvalidRequest, "not a command frame").into()),
    }
}
