//! Command parts 11 to 13 of `execute_part`, with the schedule command helpers.

use super::*;
use crate::mcp::remote_dispatch::resolve_outside_client_model_selection as outside_model;
use goat2_host_ports::core::codex_import::{CodexImport, Step};
pub(super) use goat2_host_ports::scheduled_tasks::edit::{
    is_team_routine_prompt, prepare_ws_update_authority, resolve_ws_create_authority,
    rotate_ws_command, schedule_command_error, validate_ws_create_fields, validate_ws_task_id,
    validate_ws_update_fields, ws_project_filter,
};

pub(super) async fn execute_12(host: &Host, frame: Command) -> Executed {
    use goat2_host_ports::mcp::schedule::{MAX_ID_UTF16, validate_nonblank_bounded};
    let svc = host.inner.bot.scheduled_tasks();
    match crate::scheduled_tasks::ws_support::accept(frame).map_err(Refused::from)? {
        Command::ListScheduledTasks { project_id, .. } => {
            let filter = ws_project_filter(project_id.as_deref()).map_err(Refused::from)?;
            let tasks = svc
                .list_app_tasks(filter)
                .map_err(|e| Refused::from(schedule_command_error(e)))?;
            Ok(CommandValue {
                scheduled_tasks: Some(tasks.into_iter().map(Into::into).collect()),
                ..CommandValue::default()
            })
        }
        Command::CreateScheduledTask {
            project_id,
            title,
            prompt,
            schedule,
            notification_policy,
            enabled,
            bound_thread_id,
            fresh_session,
            gate_script,
            gate_timeout_ms,
            ..
        } => {
            let webhook_secret = crate::scheduled_tasks::ws_webhooks::secret(&schedule);
            let (stored_schedule, explicit_project_id, resolved_bound) = validate_ws_create_fields(
                &prompt,
                title.as_deref(),
                project_id.as_deref(),
                bound_thread_id.as_deref(),
                schedule,
            )
            .map_err(Refused::from)?;
            let bound_card = match resolved_bound.as_deref() {
                Some(tid) => match host.inner.store.card(&ThreadId::new(tid.to_owned())) {
                    Some(card) => Some(card),
                    None => {
                        return Err(command_error(
                            Reason::ThreadNotFound,
                            format!("bound thread '{tid}' not found"),
                        )
                        .into());
                    }
                },
                None => None,
            };
            let resolved_project_id = if let Some(card) = bound_card.as_ref() {
                let bound_project = card
                    .project_id
                    .as_ref()
                    .map(|p| p.as_str().to_owned())
                    .unwrap_or_else(|| "default".to_owned());
                if let Some(explicit) = explicit_project_id.as_deref()
                    && explicit != bound_project
                {
                    return Err(command_error(
                        Reason::InvalidRequest,
                        "boundThreadId belongs to a different project than projectId",
                    )
                    .into());
                }
                bound_project
            } else {
                explicit_project_id.unwrap_or_else(|| "default".to_owned())
            };
            let resolved_title = title
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| crate::scheduled_tasks::derive_schedule_title(&prompt));
            let (creator_model_selection, bound_mode, creator_cwd) = bound_card
                .map(|c| {
                    let cwd = c.resolved_cwd().to_owned();
                    (
                        Some(c.engine.model_selection),
                        Some(c.engine.runtime_mode),
                        Some(cwd),
                    )
                })
                .unwrap_or((None, None, None));
            let creator_runtime_mode = resolve_ws_create_authority(
                bound_mode,
                gate_script.is_some(),
                is_team_routine_prompt(&prompt),
            )
            .map_err(|e| Refused::from(schedule_command_error(e)))?;
            let req = crate::scheduled_tasks::CreateTaskRequest {
                creator_project_id: Some(resolved_project_id.clone()),
                project_id: resolved_project_id,
                title: resolved_title,
                prompt,
                enabled: enabled.unwrap_or(true),
                bound_thread_id: resolved_bound,
                fresh_session: fresh_session == Some(true),
                schedule: stored_schedule,
                notification_policy: notification_policy
                    .map(Into::into)
                    .unwrap_or(crate::scheduled_tasks::StoredNotificationPolicy::AllRuns),
                creator_model_selection,
                creator_runtime_mode,
                creator_cwd,
                gate_script,
                gate_timeout_ms: gate_timeout_ms.map(u64::from),
                webhook_secret,
                ..Default::default()
            };
            let view = svc
                .create_task(req)
                .map_err(|e| Refused::from(schedule_command_error(e)))?;
            Ok(CommandValue {
                scheduled_task: Some(Box::new(view.into())),
                ..CommandValue::default()
            })
        }
        Command::UpdateScheduledTask {
            scheduled_task_id,
            title,
            prompt,
            schedule,
            notification_policy,
            enabled,
            bound_thread_id,
            fresh_session,
            gate_script,
            gate_timeout_ms,
            ..
        } => {
            use crate::scheduled_tasks::ws_webhooks as wh;
            let webhook_secret = schedule.as_ref().and_then(wh::secret);
            let (preserve_webhook_filters, preserve_webhook_dedupe) =
                wh::preserve_flags(schedule.as_ref());
            let stored_schedule = validate_ws_update_fields(
                &scheduled_task_id,
                prompt.as_deref(),
                title.as_deref(),
                schedule,
            )
            .map_err(Refused::from)?;
            if let Some(tid) = bound_thread_id.as_ref().and_then(|o| o.as_deref()) {
                if let Err(msg) = validate_nonblank_bounded("boundThreadId", tid, MAX_ID_UTF16) {
                    return Err(command_error(Reason::InvalidRequest, msg).into());
                }
                let trimmed_tid = tid.trim();
                if host
                    .inner
                    .store
                    .card(&ThreadId::new(trimmed_tid.to_owned()))
                    .is_none()
                {
                    return Err(command_error(
                        Reason::ThreadNotFound,
                        format!("bound thread '{trimmed_tid}' not found"),
                    )
                    .into());
                }
            }
            // A person who turns an ended routine on again wants it to run: the end that passed goes.
            let tasks = host.scheduled_tasks();
            let ended = enabled == Some(true)
                && (tasks.get_task(&scheduled_task_id).ok().flatten())
                    .is_some_and(|task| task.expired_at(tasks.now_ms()));
            let req = crate::scheduled_tasks::UpdateTaskRequest {
                is_outside: prompt.is_some().then_some(false),
                id: scheduled_task_id,
                caller_project_id: None,
                title,
                prompt,
                enabled,
                expires_at_ms: ended.then_some(None),
                bound_thread_id,
                fresh_session,
                schedule: stored_schedule,
                notification_policy: notification_policy.map(Into::into),
                creator_runtime_mode: None,
                gate_script,
                gate_timeout_ms: gate_timeout_ms.map(|opt| opt.map(u64::from)),
                webhook_secret: webhook_secret.map(Some),
                preserve_webhook_filters,
                preserve_webhook_dedupe,
                ..Default::default()
            };
            let view = svc
                .update_task_checked(req, |existing, req| {
                    prepare_ws_update_authority(existing, req, |tid| {
                        host.inner
                            .store
                            .card(&ThreadId::new(tid.to_owned()))
                            .map(|c| {
                                let project = c
                                    .project_id
                                    .as_ref()
                                    .map(|p| p.as_str().to_owned())
                                    .unwrap_or_else(|| "default".to_owned());
                                (project, c.engine.runtime_mode)
                            })
                    })
                })
                .map_err(|e| Refused::from(schedule_command_error(e)))?;
            Ok(CommandValue {
                scheduled_task: Some(Box::new(view.into())),
                ..CommandValue::default()
            })
        }
        Command::DeleteScheduledTask {
            scheduled_task_id, ..
        } => {
            validate_ws_task_id(&scheduled_task_id).map_err(Refused::from)?;
            let wakes = svc
                .delete_task_with_wakes(&scheduled_task_id, None, |_| Ok(()))
                .map_err(|e| Refused::from(schedule_command_error(e)))?;
            let Some(wakes) = wakes else {
                return Err(command_error(
                    Reason::ScheduledTaskNotFound,
                    format!("scheduled task '{scheduled_task_id}' not found"),
                )
                .into());
            };
            host.purge_scheduled_task_wakes(&scheduled_task_id, wakes)
                .await;
            Ok(CommandValue {
                scheduled_task_deleted: Some(true),
                ..CommandValue::default()
            })
        }
        Command::RunScheduledTask {
            scheduled_task_id, ..
        } => {
            validate_ws_task_id(&scheduled_task_id).map_err(Refused::from)?;
            let outcome = host
                .run_scheduled_task_now(&scheduled_task_id, None)
                .await
                .map_err(|e| Refused::from(schedule_command_error(e)))?;
            Ok(CommandValue {
                scheduled_task_run: Some(Box::new(outcome.into())),
                ..CommandValue::default()
            })
        }
        frame @ Command::TestGateScript { .. } => {
            host.test_gate_script(frame).await.map_err(Refused::from)
        }
        frame @ (Command::ListWebhookDeliveries { .. }
        | Command::TestWebhookTask { .. }
        | Command::ReplayWebhookDelivery { .. }
        | Command::RotateWebhookToken { .. }
        | Command::PauseThreadAutomations { .. }
        | Command::ListAppEventCatalog { .. }
        | Command::TestAppEventTask { .. }
        | Command::ListAppEventAttempts { .. }) => {
            crate::scheduled_tasks::ws_webhooks::execute(svc, frame)
                .map_err(|e| Refused::from(schedule_command_error(e)))
        }
        Command::ListBotWaits { bot_id, .. } => {
            let snapshot = host
                .bot_runtime()
                .list_waits_for_ui(host, bot_id.as_ref())
                .map_err(Refused::from)?;
            Ok(CommandValue {
                bot_waits: Some(Box::new(snapshot)),
                ..CommandValue::default()
            })
        }
        Command::CancelBotWait { wait_id, .. } => {
            if let Err(msg) = validate_nonblank_bounded("waitId", &wait_id, MAX_ID_UTF16) {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            let result = host
                .bot_runtime()
                .cancel_wait_for_ui(host, &wait_id)
                .map_err(Refused::from)?;
            Ok(CommandValue {
                bot_wait_cancelled: Some(Box::new(result)),
                ..CommandValue::default()
            })
        }
        Command::ListTeamRoutines { .. } => {
            let result = host
                .list_team_routines()
                .map_err(|e| Refused::from(schedule_command_error(e)))?;
            Ok(CommandValue {
                team_routines: Some(Box::new(result)),
                ..CommandValue::default()
            })
        }
        other => rotate_ws_command(&host.inner.opts.data_dir, svc, &other).map_err(Refused::from),
    }
}

pub(super) async fn execute_13(host: &Host, frame: Command) -> Executed {
    match frame {
        Command::SshHostPrepare {
            host: ssh_host,
            archive,
            binary,
            sha256,
            base_url,
            version,
            data_dir,
            join_code,
            port,
            force_upgrade,
            ..
        } => {
            if let Err(msg) = crate::ssh::host_prepare::validate_ssh_host_alias(&ssh_host) {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            let req = crate::ssh::host_prepare::SshHostPrepareRequest {
                host: ssh_host,
                archive: archive.map(std::path::PathBuf::from),
                binary: binary.map(std::path::PathBuf::from),
                sha256,
                base_url,
                version,
                data_dir,
                join_code,
                port,
                force_upgrade: force_upgrade.unwrap_or(false),
            };
            let transport = host.ssh_transport();
            let result = crate::ssh::host_prepare::prepare_host(transport.as_ref(), &req).await;
            Ok(CommandValue {
                ssh_host_prepare: Some(Box::new(result)),
                ..CommandValue::default()
            })
        }
        Command::FleetUpdateCheck {
            include_runtimes,
            hosts,
            force,
            ..
        } => {
            let updater = host.fleet_updater();
            let mut result = updater
                .check_with_force(
                    include_runtimes.unwrap_or(true),
                    hosts,
                    force.unwrap_or(false),
                )
                .await;
            result.auto_update = crate::auto_update::fleet_states(host, &result);
            Ok(CommandValue {
                fleet_update_check: Some(Box::new(result)),
                ..CommandValue::default()
            })
        }
        Command::FleetUpdateApply {
            server_ids,
            runtime_ids,
            force,
            ..
        } => {
            let updater = host.fleet_updater();
            let result = updater
                .apply_with(server_ids, runtime_ids, force.unwrap_or(false))
                .await;
            Ok(CommandValue {
                fleet_update_apply: Some(Box::new(result)),
                ..CommandValue::default()
            })
        }
        Command::OpencodexSync { hosts, .. } => {
            let updater = host.fleet_updater();
            let result = updater.opencodex_sync(hosts).await;
            Ok(CommandValue {
                opencodex_sync: Some(Box::new(result)),
                ..CommandValue::default()
            })
        }
        Command::SshHostsList { .. } => {
            let connector = host.ssh_connector();
            let list = tokio::task::spawn_blocking(move || connector.list())
                .await
                .map_err(|e| command_error(Reason::Internal, format!("ssh hosts: {e}")))?;
            Ok(CommandValue {
                ssh_hosts: Some(Box::new(list)),
                ..CommandValue::default()
            })
        }
        Command::SshConnect {
            target,
            user,
            port,
            trust_token,
            ..
        } => {
            let connector = host.ssh_connector();
            let join = crate::ssh_connect::HostFleetJoin { host };
            let result = connector
                .connect(
                    &join,
                    &target,
                    user.as_deref(),
                    port,
                    trust_token.as_deref(),
                )
                .await;
            Ok(CommandValue {
                ssh_connect: Some(Box::new(result)),
                ..CommandValue::default()
            })
        }
        Command::SshForget { alias, .. } => {
            let connector = host.ssh_connector();
            let forgotten = tokio::task::spawn_blocking(move || connector.forget(&alias))
                .await
                .map_err(|e| command_error(Reason::Internal, format!("ssh forget: {e}")))?
                .map_err(|m| command_error(Reason::InvalidRequest, m))?;
            Ok(CommandValue {
                ssh_forget: Some(Box::new(forgotten)),
                ..CommandValue::default()
            })
        }
        Command::CodeJoinStart { address, name, .. } => {
            let v = host
                .code_join_state()
                .start_value(
                    &host.inner.opts.data_dir,
                    host.identity_probes(),
                    &address,
                    name,
                )
                .await?;
            Ok(v)
        }
        Command::CodeJoinFinish {
            join_id, confirm, ..
        } => {
            let result = host
                .code_join_state()
                .finish(&join_id, confirm)
                .await
                .map_err(crate::code_join::CodeJoinError::into_command_error)?;
            if result.outcome == goat2_contracts::CodeJoinOutcome::Joined {
                // The fleet changed under this host: the status feed shows the new machine count.
                host.inner.sched.touch();
            }
            Ok(CommandValue {
                code_join_result: Some(Box::new(result)),
                ..CommandValue::default()
            })
        }
        Command::LanLease {
            lease_id, release, ..
        } => {
            // docs/design/pen-lan-off.md rule 4 B: an open Add a machine dialog keeps connections on this network open
            // (never on Windows) and the code join rendezvous on the relays (option C, every platform).
            let lan = &host.inner.mesh.lan();
            if !goat2_host_kit::lan_switch::HOST_DRIVES_SWITCH {
                return Err(command_error(
                    Reason::NotAvailable,
                    "This machine does not open connections for Add a machine.",
                )
                .into());
            }
            let now = std::time::Instant::now();
            if release {
                lan.release(&lease_id);
            } else {
                lan.lease(&lease_id, now);
            }
            let setting = host.inner.settings.get().direct_mode_setting();
            Ok(CommandValue {
                lan_connections: Some(Box::new(lan.status(setting, now))),
                ..CommandValue::default()
            })
        }
        Command::CodeJoinAnswer { id, accept, .. } => Ok(host
            .code_join_state()
            .answer_value(&host.inner.opts.data_dir, &id, accept)
            .await?),
        Command::AccountJoinAnswer { id, accept, .. } => {
            let v = host
                .code_join_state()
                .account_join_answer_value(&host.inner.opts.data_dir, &id, accept)
                .await?;
            host.inner.sched.touch();
            Ok(v)
        }
        // machine_invite_create runs before this match (its token is never kept for a replay).
        Command::MachineInviteCreate { .. } => Err(Refused::passing(
            Reason::NotAvailable,
            "machine invites are not available on this host",
        )),
        Command::MachineJoinInvite { token, name, .. } => {
            let result = crate::machine_invite::join_invite(
                &host.inner.opts.data_dir,
                &token,
                name.as_deref(),
            )
            .await
            .map_err(|e| match e {
                crate::machine_invite::MachineInviteError::Unavailable(m) => {
                    Refused::passing(Reason::NotAvailable, m)
                }
                crate::machine_invite::MachineInviteError::Refused(m) => {
                    command_error(Reason::InvalidRequest, m).into()
                }
            })?;
            host.inner.sched.touch();
            Ok(CommandValue {
                machine_join: Some(Box::new(result)),
                ..CommandValue::default()
            })
        }
        Command::TailnetPeersList { .. } => {
            let self_device_id = WsHost::this_machine(host).map(|m| m.node_id);
            let fleet_members = match host.inner.mesh.pen_links() {
                Some(links) => {
                    let ssh_aliases = tokio::task::spawn_blocking(|| {
                        goat2_host_service::config::ssh_home_dir()
                            .map(|h| {
                                goat2_host_service::ssh::config_hosts::ssh_config_alias_hostnames(
                                    &h,
                                )
                            })
                            .unwrap_or_default()
                    })
                    .await
                    .unwrap_or_default();
                    links.tailnet_match_hints(self_device_id.as_deref(), &ssh_aliases)
                }
                None => Vec::new(),
            };
            let peers = crate::tailnet::list_with_fleet(
                &host.inner.opts.data_dir,
                host.identity_probes(),
                host.goat_probe(),
                self_device_id.as_deref(),
                &fleet_members,
            )
            .await;
            Ok(CommandValue {
                tailnet_peers: Some(Box::new(peers)),
                ..CommandValue::default()
            })
        }
        Command::IdentityRead { .. } => {
            let ticket = host.inner.mesh.machine_name().ticket();
            let identity =
                crate::identity::read(&host.inner.opts.data_dir, host.identity_probes()).await;
            host.note_machine_identity(ticket, crate::identity::chosen_machine_name(&identity));
            Ok(CommandValue {
                identity: Some(Box::new(identity)),
                ..CommandValue::default()
            })
        }
        Command::IdentitySet {
            owner_name,
            machine_name,
            ..
        } => {
            let identity = crate::identity::set(
                &host.inner.opts.data_dir,
                host.identity_probes(),
                owner_name,
                machine_name,
            )
            .await
            .map_err(|e| match e {
                crate::identity::IdentityError::Invalid(m) => {
                    command_error(Reason::InvalidRequest, m)
                }
                crate::identity::IdentityError::Unavailable(m) => {
                    command_error(Reason::NotAvailable, m)
                }
            })?;
            // Taken after the write: a read that started before it saw the old name and must not win.
            let ticket = host.inner.mesh.machine_name().ticket();
            host.note_machine_identity(ticket, crate::identity::chosen_machine_name(&identity));
            Ok(CommandValue {
                identity: Some(Box::new(identity)),
                ..CommandValue::default()
            })
        }
        Command::ImportFromDev { .. } => match host.import_from_dev().await {
            Ok(report) => Ok(CommandValue {
                dev_import: Some(report),
                ..CommandValue::default()
            }),
            Err(crate::dev_import::DevImportError::Unavailable(msg)) => {
                Err(Refused::passing(Reason::NotAvailable, msg))
            }
            Err(crate::dev_import::DevImportError::Internal(msg)) => {
                Err(Refused::passing(Reason::Internal, msg))
            }
        },
        Command::ImportGoat1Threads { from, dry_run, .. } => {
            let request = goat2_host_store::goat1_import::HostImport {
                from,
                dry_run,
                home: goat2_host_service::config::home_dir(),
                data_dir: host.inner.opts.data_dir.clone(),
                known_instances: host.inner.providers.instance_ids(),
                fallback_model: outside_model(host, None),
            };
            let host = host.clone();
            let job = move || {
                let inner = &host.inner;
                let (lock, projects) = (&inner.dev_import_lock, inner.forge.projects());
                goat2_host_ports::core::goat1_import::import(request, lock, &*inner.store, projects)
            };
            let joined = tokio::task::spawn_blocking(job).await;
            let imported = joined.map_err(|e| command_error(Reason::Internal, e.to_string()))?;
            imported.map_err(|(reason, message)| Refused::passing(reason, message))
        }
        Command::ListCodexThreads {
            archived, before, ..
        } => codex_import(host, Step::List { archived, before }).await,
        Command::ImportCodexThreads { thread_ids, .. } => {
            codex_import(host, Step::Import { thread_ids }).await
        }
        Command::DismissDevImportOffer { .. } => {
            let host_clone = host.clone();
            let result = tokio::task::spawn_blocking(move || host_clone.dismiss_dev_import_offer())
                .await
                .map_err(|e| command_error(Reason::Internal, format!("dev import dismiss: {e}")))?;
            match result {
                Ok(()) => Ok(CommandValue {
                    accepted: Some(true),
                    ..CommandValue::default()
                }),
                Err(crate::dev_import::DevImportError::Unavailable(msg)) => {
                    Err(Refused::passing(Reason::NotAvailable, msg))
                }
                Err(crate::dev_import::DevImportError::Internal(msg)) => {
                    Err(Refused::passing(Reason::Internal, msg))
                }
            }
        }
        Command::PoolPrimarySet { primary, .. } => {
            use crate::bot::pool_view::{PrimarySetError, set_primary};
            match set_primary(host, primary).await {
                Ok(result) => Ok(CommandValue {
                    pool_primary: Some(Box::new(result)),
                    ..CommandValue::default()
                }),
                Err(PrimarySetError::Unavailable(msg)) => {
                    Err(Refused::passing(Reason::NotAvailable, msg))
                }
                Err(PrimarySetError::Retry(msg)) => {
                    Err(Refused::passing(Reason::NotAvailable, msg))
                }
                Err(PrimarySetError::Refused(msg)) => {
                    Err(Refused::passing(Reason::InvalidRequest, msg))
                }
            }
        }
        _ => Err(command_error(Reason::InvalidRequest, "unexpected fleet updater command").into()),
    }
}

pub(super) async fn execute_11(host: &Host, frame: Command) -> Executed {
    let mem = host.inner.secrets.memory();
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
        Command::MemoryExternalSources { .. } => {
            crate::memory::commands::external_sources(mem).await
        }
        Command::MemoryExternalSourceAdd { path, label, .. } => {
            crate::memory::commands::external_source_add(mem, path, label).await
        }
        Command::MemoryExternalSourceRefresh { source_id, .. } => {
            crate::memory::commands::external_source_refresh(mem, source_id).await
        }
        Command::MemoryExternalSourceRemove { source_id, .. } => {
            crate::memory::commands::external_source_remove(mem, source_id).await
        }
        Command::MemoryDreamNow { dry_run, .. } => {
            crate::memory::commands::dream_now(mem, dry_run).await
        }
        Command::MemoryCancelDream { .. } => crate::memory::commands::cancel_dream(mem).await,
        Command::MemoryDreamPending { .. } => crate::memory::commands::dream_pending(mem).await,
        Command::MemoryDreamResolve {
            approve,
            expected_run_id,
            ..
        } => crate::memory::commands::resolve_dream(mem, approve, expected_run_id).await,
        Command::MemoryTurnReceipt {
            thread_id, turn_id, ..
        } => crate::memory::commands::turn_receipt(mem, thread_id, turn_id).await,
        Command::MemoryApprovePendingL1 { run_id, .. } => {
            // Keep the added approval futures off execute_11's debug stack: merge_test runs on
            // the standard 2 MiB test stack and holds the command dispatcher at deep call sites.
            Box::pin(crate::memory::commands::approve_pending_l1(mem, run_id)).await
        }
        Command::MemoryRejectPendingL1 { run_id, .. } => {
            Box::pin(crate::memory::commands::reject_pending_l1(mem, run_id)).await
        }
        Command::MemoryListHistoryRuns { limit, kind, .. } => {
            crate::memory::commands::list_history_runs(mem, limit, kind).await
        }
        Command::MemoryRevertRun { run_id, path, .. } => {
            crate::memory::commands::revert_run(mem, run_id, path).await
        }
        Command::MemorySemanticAction { action, .. } => {
            crate::memory::commands::semantic_action(mem, action).await
        }
        Command::MemoryRemoveFile {
            path,
            base_revision,
            ..
        } => crate::memory::commands::remove_file(mem, path, base_revision).await,
        Command::MemoryEffectivePrompt { bot_id, .. } => {
            // Preview exactly what that bot's sessions receive: its own isolation flag decides
            // whether the shared USER.md / MEMORY.md slots are included.
            let exclude_shared_memory = bot_id.as_deref().is_some_and(|id| {
                host.bot(&goat2_contracts::BotId::new(id))
                    .is_none_or(|bot| {
                        !crate::bot::capabilities::effective_bot_capabilities(&bot).personal_memory
                    })
            });
            crate::memory::commands::effective_prompt(mem, bot_id, exclude_shared_memory).await
        }
        _ => Err(command_error(
            Reason::InvalidRequest,
            "unexpected memory command",
        )),
    };
    res.map_err(Into::into)
}

/// One step of the Codex import (#7315), off the async runtime.
pub(super) async fn codex_import(host: &Host, step: Step) -> Executed {
    let request = CodexImport {
        data_dir: host.inner.opts.data_dir.clone(),
        default_cwd: host.inner.opts.default_cwd.clone(),
        fallback_model: outside_model(host, None),
        providers: host.inner.providers.clone(),
    };
    let host = host.clone();
    let job = move || {
        let inner = &host.inner;
        // A thread deleted for good leaves its id fenced for screen and code cells.
        let installed = |id: &ThreadId| {
            if let Err(error) = inner.screen.cell_journals().unfence_thread(id.as_str()) {
                tracing::warn!(thread = %id, %error, "an imported thread stays fenced for code cells");
            }
        };
        let (lock, projects) = (&inner.dev_import_lock, inner.forge.projects());
        request.run(step, lock, &*inner.store, projects, &installed)
    };
    let joined = tokio::task::spawn_blocking(job).await;
    let done = joined.map_err(|e| command_error(Reason::Internal, e.to_string()))?;
    done.map_err(|(reason, message)| Refused::passing(reason, message))
}

#[cfg(test)]
mod mcp_event_tests {
    use super::*;
    use crate::core::test_hosts::make_host;

    #[tokio::test]
    async fn ws_creates_mcp_event_routines_but_lists_only_kinds_app_clients_show() {
        let (host, _dir) = make_host().await;
        let create = |key: &str, schedule: goat2_contracts::ScheduledTaskSchedule| {
            Command::CreateScheduledTask {
                req_id: key.to_owned(),
                client_request_id: key.to_owned(),
                project_id: None,
                title: None,
                prompt: "Look at the change".into(),
                schedule,
                notification_policy: None,
                enabled: Some(false),
                bound_thread_id: None,
                fresh_session: None,
                gate_script: None,
                gate_timeout_ms: None,
                machine: None,
                expires_at: None,
            }
        };
        let event = host
            .command(create(
                "event",
                goat2_contracts::ScheduledTaskSchedule::McpEvent {
                    server: " github ".into(),
                    event_kind: goat2_contracts::ScheduledTaskMcpEventKind::ResourcesUpdated,
                    filter: None,
                },
            ))
            .await
            .unwrap()
            .scheduled_task
            .unwrap();
        assert_eq!(
            event.schedule,
            goat2_contracts::ScheduledTaskSchedule::McpEvent {
                server: "github".into(),
                event_kind: goat2_contracts::ScheduledTaskMcpEventKind::ResourcesUpdated,
                filter: None,
            }
        );
        assert_eq!(event.next_run_at, None);
        let bad = host
            .command(create(
                "bad",
                goat2_contracts::ScheduledTaskSchedule::McpEvent {
                    server: "a..b".into(),
                    event_kind: goat2_contracts::ScheduledTaskMcpEventKind::Notification,
                    filter: None,
                },
            ))
            .await
            .unwrap_err();
        assert_eq!(bad.reason, "invalid_request");
        let interval = host
            .command(create(
                "interval",
                goat2_contracts::ScheduledTaskSchedule::Interval { every_ms: 600_000 },
            ))
            .await
            .unwrap()
            .scheduled_task
            .unwrap();
        let listed = host
            .command(Command::ListScheduledTasks {
                req_id: "list".into(),
                client_request_id: "list".into(),
                project_id: None,
                machine: None,
            })
            .await
            .unwrap()
            .scheduled_tasks
            .unwrap();
        let ids: Vec<_> = listed
            .iter()
            .map(|t| t.scheduled_task_id.as_str())
            .collect();
        assert_eq!(ids, vec![interval.scheduled_task_id.as_str()]);
        // Agents still see it through the service (MCP schedule.list).
        assert!(
            host.scheduled_tasks()
                .list_tasks(None)
                .unwrap()
                .iter()
                .any(|t| t.scheduled_task_id == event.scheduled_task_id)
        );
        host.shutdown().await;
    }
}
