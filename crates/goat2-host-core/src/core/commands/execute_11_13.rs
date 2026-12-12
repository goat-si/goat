//! Command parts 11 to 13 of `execute_part`, with the schedule command helpers.

use super::*;
use goat2_host_ports::unshipped::Unshipped;

pub(super) fn schedule_command_error(
    error: crate::scheduled_tasks::ScheduleError,
) -> crate::api::CommandError {
    use crate::scheduled_tasks::ScheduleError;
    match error {
        ScheduleError::NotFound(msg) => command_error(Reason::ScheduledTaskNotFound, msg),
        ScheduleError::InvalidRequest(msg) => command_error(Reason::InvalidRequest, msg),
        ScheduleError::PermissionDenied(msg) => command_error(Reason::NotAllowed, msg),
        ScheduleError::Conflict(msg) => command_error(Reason::ScheduledTaskBusy, msg),
        ScheduleError::Internal(msg) => command_error(Reason::Internal, msg),
    }
}

pub(super) fn validate_ws_schedule(
    schedule: &goat2_contracts::ScheduledTaskSchedule,
) -> Result<(), String> {
    use goat2_contracts::ScheduledTaskSchedule;
    use goat2_host_ports::mcp::schedule::{MIN_INTERVAL_MS, validate_time_of_day};
    match schedule {
        ScheduledTaskSchedule::Interval { every_ms } => {
            if *every_ms < MIN_INTERVAL_MS {
                return Err(format!(
                    "schedule.everyMs must be at least {MIN_INTERVAL_MS} (1 minute)"
                ));
            }
            Ok(())
        }
        ScheduledTaskSchedule::FixedTime {
            time_of_day,
            weekdays,
        } => {
            validate_time_of_day(time_of_day)?;
            if let Some(days) = weekdays {
                if days.is_empty() || days.len() > 7 {
                    return Err("schedule.weekdays must contain between 1 and 7 days".into());
                }
                let mut seen = [false; 7];
                for &d in days {
                    if d > 6 {
                        return Err("schedule.weekdays entries must be integers in 0..=6".into());
                    }
                    if seen[d as usize] {
                        return Err("schedule.weekdays must not contain duplicate days".into());
                    }
                    seen[d as usize] = true;
                }
            }
            Ok(())
        }
        ScheduledTaskSchedule::Webhook { .. } => Ok(()),
    }
}

pub(super) async fn execute_12(host: &Host, frame: Command) -> Executed {
    use goat2_host_ports::mcp::schedule::{
        MAX_ID_UTF16, validate_nonblank_bounded, validate_prompt, validate_title,
    };
    let svc = host.inner.bot.scheduled_tasks();
    match frame {
        Command::ListScheduledTasks { project_id, .. } => {
            if let Some(pid) = project_id.as_deref()
                && let Err(msg) = validate_nonblank_bounded("projectId", pid, MAX_ID_UTF16)
            {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            let filter = project_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let tasks = svc
                .list_tasks(filter)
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
            ..
        } => {
            if fresh_session == Some(true) {
                return Err(command_error(
                    Reason::NotAvailable,
                    Unshipped::FreshSessionWsCreate.message(),
                )
                .into());
            }
            if let Err(msg) = validate_prompt(&prompt) {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            if let Some(t) = title.as_deref()
                && let Err(msg) = validate_title(t)
            {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            if let Some(pid) = project_id.as_deref()
                && let Err(msg) = validate_nonblank_bounded("projectId", pid, MAX_ID_UTF16)
            {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            if let Some(tid) = bound_thread_id.as_deref()
                && let Err(msg) = validate_nonblank_bounded("boundThreadId", tid, MAX_ID_UTF16)
            {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            if let Err(msg) = validate_ws_schedule(&schedule) {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            let stored_schedule: crate::scheduled_tasks::StoredSchedule = schedule.into();
            if stored_schedule.is_webhook() {
                return Err(command_error(
                    Reason::NotAvailable,
                    Unshipped::WebhookSchedule.message(),
                )
                .into());
            }
            let explicit_project_id = project_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let resolved_bound = bound_thread_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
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
            let (creator_model_selection, creator_runtime_mode, creator_cwd) = bound_card
                .map(|c| {
                    let cwd = c.resolved_cwd().to_owned();
                    (
                        Some(c.engine.model_selection),
                        Some(c.engine.runtime_mode),
                        Some(cwd),
                    )
                })
                .unwrap_or((None, None, None));
            let req = crate::scheduled_tasks::CreateTaskRequest {
                project_id: resolved_project_id,
                title: resolved_title,
                prompt,
                enabled: enabled.unwrap_or(true),
                bound_thread_id: resolved_bound,
                fresh_session: false,
                schedule: stored_schedule,
                notification_policy: notification_policy
                    .map(Into::into)
                    .unwrap_or(crate::scheduled_tasks::StoredNotificationPolicy::AllRuns),
                webhook_secret: None,
                webhook_signature_secret_ref: None,
                creator_model_selection,
                creator_runtime_mode,
                creator_cwd,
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
            ..
        } => {
            if let Err(msg) =
                validate_nonblank_bounded("scheduledTaskId", &scheduled_task_id, MAX_ID_UTF16)
            {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            if fresh_session == Some(true) {
                return Err(command_error(
                    Reason::NotAvailable,
                    Unshipped::FreshSessionWsUpdate.message(),
                )
                .into());
            }
            if let Some(p) = prompt.as_deref()
                && let Err(msg) = validate_prompt(p)
            {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            if let Some(t) = title.as_deref()
                && let Err(msg) = validate_title(t)
            {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            if let Some(sched) = schedule.as_ref()
                && let Err(msg) = validate_ws_schedule(sched)
            {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            let stored_schedule = schedule.map(crate::scheduled_tasks::StoredSchedule::from);
            if stored_schedule
                .as_ref()
                .is_some_and(crate::scheduled_tasks::StoredSchedule::is_webhook)
            {
                return Err(command_error(
                    Reason::NotAvailable,
                    Unshipped::WebhookSchedule.message(),
                )
                .into());
            }
            if let Some(tid) = bound_thread_id.as_ref().and_then(|o| o.as_deref()) {
                if let Err(msg) = validate_nonblank_bounded("boundThreadId", tid, MAX_ID_UTF16) {
                    return Err(command_error(Reason::InvalidRequest, msg).into());
                }
                let trimmed_tid = tid.trim();
                let Some(card) = host
                    .inner
                    .store
                    .card(&ThreadId::new(trimmed_tid.to_owned()))
                else {
                    return Err(command_error(
                        Reason::ThreadNotFound,
                        format!("bound thread '{trimmed_tid}' not found"),
                    )
                    .into());
                };
                if let Ok(Some(existing)) = svc.get_task(&scheduled_task_id) {
                    let bound_project = card
                        .project_id
                        .as_ref()
                        .map(|p| p.as_str())
                        .unwrap_or("default");
                    if existing.project_id != bound_project {
                        return Err(command_error(
                            Reason::InvalidRequest,
                            "boundThreadId belongs to a different project than the scheduled task",
                        )
                        .into());
                    }
                }
            }
            let req = crate::scheduled_tasks::UpdateTaskRequest {
                id: scheduled_task_id,
                caller_project_id: None,
                title,
                prompt,
                enabled,
                bound_thread_id,
                fresh_session,
                schedule: stored_schedule,
                notification_policy: notification_policy.map(Into::into),
                ..Default::default()
            };
            let view = svc
                .update_task(req)
                .map_err(|e| Refused::from(schedule_command_error(e)))?;
            Ok(CommandValue {
                scheduled_task: Some(Box::new(view.into())),
                ..CommandValue::default()
            })
        }
        Command::DeleteScheduledTask {
            scheduled_task_id, ..
        } => {
            if let Err(msg) =
                validate_nonblank_bounded("scheduledTaskId", &scheduled_task_id, MAX_ID_UTF16)
            {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            let wakes = svc
                .delete_task_with_wakes(&scheduled_task_id, None)
                .map_err(|e| Refused::from(schedule_command_error(e)))?;
            let Some(wakes) = wakes else {
                return Err(command_error(
                    Reason::ScheduledTaskNotFound,
                    format!("scheduled task '{scheduled_task_id}' not found"),
                )
                .into());
            };
            svc.purge_wakes(host, &scheduled_task_id, wakes).await;
            Ok(CommandValue {
                scheduled_task_deleted: Some(true),
                ..CommandValue::default()
            })
        }
        Command::RunScheduledTask {
            scheduled_task_id, ..
        } => {
            if let Err(msg) =
                validate_nonblank_bounded("scheduledTaskId", &scheduled_task_id, MAX_ID_UTF16)
            {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            let outcome = svc
                .run_now(host, &scheduled_task_id, None)
                .await
                .map_err(|e| Refused::from(schedule_command_error(e)))?;
            Ok(CommandValue {
                scheduled_task_run: Some(Box::new(outcome.into())),
                ..CommandValue::default()
            })
        }
        _ => Err(command_error(Reason::InvalidRequest, "unexpected scheduled task command").into()),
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
            let identity =
                crate::identity::read(&host.inner.opts.data_dir, host.identity_probes()).await;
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
            use crate::mcp::remote_dispatch::resolve_outside_client_model_selection as model;
            use goat2_host_store::goat1_import::{self as goat1, Goat1ImportError as E};
            use std::sync::PoisonError;
            let request = goat1::HostImport {
                from,
                dry_run,
                home: crate::dev_import::user_home_dir(),
                data_dir: host.inner.opts.data_dir.clone(),
                known_instances: host.inner.providers.instance_ids(),
                fallback_model: model(host, None),
            };
            let host = host.clone();
            let imported = tokio::task::spawn_blocking(move || {
                let one_import = &host.inner.dev_import_lock;
                let _g = one_import.lock().unwrap_or_else(PoisonError::into_inner);
                let mut projects = host.inner.forge.projects().as_ref().ok().map(|p| &**p);
                goat1::import_for_host(request, host.inner.store.as_ref(), &mut projects)
            })
            .await
            .map_err(|e| command_error(Reason::Internal, format!("goat1 import: {e}")))?;
            match imported {
                Ok(report) => Ok(CommandValue {
                    goat1_import: Some(Box::new(report)),
                    ..CommandValue::default()
                }),
                Err(E::Invalid(m)) => Err(Refused::passing(Reason::InvalidRequest, m)),
                Err(e) => Err(Refused::passing(Reason::NotAvailable, e.to_string())),
            }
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
