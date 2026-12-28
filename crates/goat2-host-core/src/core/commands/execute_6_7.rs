//! Command parts 6 and 7 of `execute_part`, with the stall stop hook.

use super::*;
use crate::bot::commands::roster::{self, Edit};

#[allow(unused_variables)]
pub(super) async fn execute_6(
    host: &Host,
    frame: Command,
    arrived: tokio::time::Instant,
) -> Executed {
    // Peer permissions may have changed while acquiring the bot lock and Hub writer.
    if let Command::BotChatTab {
        machine,
        expected_pool_owner,
        ..
    }
    | Command::ResetBotMemory {
        machine,
        expected_pool_owner,
        ..
    } = &frame
    {
        if machine.is_some() {
            return Err(command_error(Reason::InvalidRequest, "unrouted bot command").into());
        }
        if let Some(owner) = expected_pool_owner {
            let local = host
                .this_machine()
                .ok_or_else(|| command_error(Reason::NotAvailable, "Hub unavailable"))?;
            send_owner::check_forwarded_owner(host, &local.node_id, owner)?;
        }
        if !goat2_host_mesh::caller_authority::still_allowed() {
            return Err(command_error(Reason::NotAllowed, "Hub access ended").into());
        }
    }
    let store = host.inner.store.clone();
    match frame {
        Command::CreateBot {
            name,
            purpose,
            face,
            model_selection,
            approved_fallbacks,
            runtime_mode,
            final_confirm,
            ..
        } => {
            if name.trim().is_empty() {
                return Err(command_error(Reason::InvalidRequest, "a bot needs a name").into());
            }
            crate::bot::commands::check_bot_runtime_mode(runtime_mode.as_ref())
                .map_err(Refused::from)?;
            if model_selection.model.trim().is_empty() {
                return Err(command_error(Reason::InvalidRequest, "a bot needs a model").into());
            }
            let wanted = model_selection.instance_id.to_string();
            goat2_host_ports::control::settings::validate_provider_enabled_and_allowed_cmd(
                &host.inner.providers,
                &wanted,
            )?;
            if let Some(other) = host
                .inner
                .providers
                .model_elsewhere(&wanted, &model_selection.model)
            {
                let (to, theirs) = provider_names(host, &wanted, &other);
                return Err(command_error(
                    Reason::InvalidRequest,
                    format!(
                        "{} is a {theirs} model; pick a {to} model.",
                        model_selection.model
                    ),
                )
                .into());
            }
            let model_selection =
                crate::bot::model_policy::explicit_pick(host, &model_selection, false).map_err(
                    |u| Refused::passing_error(crate::bot::model_policy::command_refusal(&u)),
                )?;
            let approved_fallbacks = approved_fallbacks.unwrap_or_default();
            goat2_contracts::validate_approved_fallbacks(&model_selection, &approved_fallbacks)
                .map_err(|why| Refused::from(command_error(Reason::InvalidRequest, why)))?;
            roster::edit(host, Edit::Create, async {
                let profile = crate::bot::registry::create_member_bot_with_runtime_mode(
                    host,
                    name,
                    purpose,
                    face,
                    model_selection,
                    runtime_mode,
                )
                .map_err(store_error)?;
                // Saved after the bot exists: a crash between leaves it without backups (it never
                // switches model by itself), never with an unchecked list.
                let profile = if approved_fallbacks.is_empty() && final_confirm.is_none() {
                    profile
                } else {
                    crate::bot::registry::update_bot(host, &profile.bot_id, |b| {
                        if !approved_fallbacks.is_empty() {
                            b.approved_fallbacks = approved_fallbacks;
                        }
                        if let Some(on) = final_confirm {
                            b.final_confirm = on;
                        }
                    })
                    .map_err(store_error)?
                    .unwrap_or(profile)
                };
                // A bot created after the catalog was published gets its model resolved too.
                crate::bot::models::request(host);
                Ok(CommandValue {
                    bot_id: Some(profile.bot_id.clone()),
                    thread_id: Some(profile.session_thread_id.clone()),
                    ..Default::default()
                })
            })
            .await
        }
        Command::RefreshProviders {
            instance_id,
            cwd,
            refresh_models,
            ..
        } => {
            // Runs off the command lock (refresh_command). The refreshed list is published before the answer,
            // within REFRESH_ANSWER_WITHIN; a slower check shows as timed out and finishes later.
            // `refreshModels` reaches every probe this refresh starts (the named instance, or every
            // listed one), so a driver with a cached catalog reloads it.
            // A full refresh claims the initial probe once it holds the providers state (inside
            // refresh_for_command), so a refresh that answers without probing never claims it.
            let only = instance_id.map(|i| i.to_string());
            if let Some(cwd) = cwd {
                let id = only.as_deref().ok_or_else(|| {
                    provider_refusal_passing(crate::providers::ProviderRefusal::Invalid(
                        "A workspace refresh requires an instance id.".into(),
                    ))
                })?;
                host.inner
                    .providers
                    .refresh_workspace_for_command(
                        host,
                        id,
                        cwd,
                        arrived + host.inner.opts.refresh_answer_within,
                        arrived + host.inner.opts.refresh_busy_within,
                    )
                    .await
                    .map_err(provider_refusal_passing)?;
                return Ok(CommandValue::default());
            }
            let options = crate::engine::ProbeOptions::default()
                .with_refresh_models(refresh_models.unwrap_or(false));
            host.inner
                .providers
                .refresh_for_command(
                    host,
                    only.as_deref(),
                    options,
                    arrived + host.inner.opts.refresh_answer_within,
                    arrived + host.inner.opts.refresh_busy_within,
                )
                .await
                .map_err(provider_refusal_passing)?;
            Ok(CommandValue::default())
        }
        Command::SetProviderInstance {
            instance_id,
            driver,
            acp_agent_id,
            enabled,
            display_name,
            config,
            environment,
            create_only,
            ..
        } => {
            let id = instance_id.to_string();
            let provider_notice = host
                .inner
                .providers
                .set_instance_with_auth_barrier(
                    host,
                    crate::providers::ProviderInstance {
                        instance_id: id.clone(),
                        driver,
                        acp_agent_id,
                        enabled,
                        display_name,
                        ..Default::default()
                    },
                    &config,
                    &environment,
                    create_only,
                )
                .await
                .map_err(provider_refusal)?;
            if enabled {
                let probing = host.clone();
                let task = tokio::spawn(async move {
                    let _ = probing.inner.providers.refresh(&probing, Some(&id)).await;
                });
                host.track(&task);
            }
            Ok(CommandValue {
                provider_notice,
                ..CommandValue::default()
            })
        }
        Command::DeleteProviderInstance { instance_id, .. } => {
            host.inner
                .providers
                .delete_instance(host, instance_id.as_str())
                .map_err(provider_refusal)?;
            Ok(CommandValue::default())
        }
        Command::UpdateBot {
            bot_id,
            default_work_machine_id,
            name,
            purpose,
            face,
            default_model_selection,
            instructions,
            exclude_shared_memory,
            capabilities,
            tools,
            connectors,
            approved_fallbacks,
            runtime_mode,
            final_confirm,
            fast_routing,
            cache_policy,
            ..
        } => crate::bot::commands::update_bot_with_memory_isolation(
            host,
            &bot_id,
            crate::bot::commands::BotChange {
                default_work_machine_id,
                name,
                purpose,
                face,
                default_model_selection,
                instructions,
                capabilities,
                tools,
                connectors,
                approved_fallbacks,
                runtime_mode,
                final_confirm,
                fast_routing,
                cache_policy,
            },
            exclude_shared_memory,
        )
        .await
        .map_err(Refused::from),
        Command::ArchiveBot { bot_id, .. } => crate::bot::commands::archive_bot(host, &bot_id)
            .await
            .map_err(Refused::from),
        Command::RestoreBot { bot_id, .. } => crate::bot::commands::restore_bot(host, &bot_id)
            .await
            .map_err(Refused::from),
        Command::BotChatTab { bot_id, action, .. } => {
            crate::bot::chat_tabs::bot_chat_tab(host, &bot_id, action)
                .await
                .map_err(Refused::from)
        }
        Command::DeleteBot { bot_id, .. } => crate::bot::commands::delete_bot(host, &bot_id)
            .await
            .map_err(Refused::from),
        Command::ResetBotMemory { bot_id, .. } => {
            super::reset_bot_memory::reset_bot_memory(host, &bot_id)
                .await
                .map_err(Refused::from)
        }
        Command::ListBotProposals { .. } => crate::bot::proposals::list(host)
            .await
            .map_err(Refused::from),
        Command::ResolveBotProposal {
            proposal_id,
            accept,
            ..
        } => {
            let effect = crate::bot::proposals::resolve(host, &proposal_id, accept);
            if accept {
                roster::edit(host, Edit::Create, effect)
                    .await
                    .map_err(Refused::from)
            } else {
                effect.await.map_err(Refused::from)
            }
        }
        Command::ListBotNotes { bot_id, .. } => crate::bot::commands::list_bot_notes(host, &bot_id)
            .await
            .map_err(Refused::from),
        Command::ListBotWork { bot_id, .. } => {
            if host.roster_bot(&bot_id).is_none() {
                return Err(Refused::from(command_error(
                    Reason::BotNotFound,
                    "bot not found",
                )));
            }
            let rows = if crate::bot::watchdog::serves_rows(host) {
                crate::bot::watchdog::work_rows(host, &bot_id)
            } else {
                Vec::new()
            };
            Ok(CommandValue {
                bot_id: Some(bot_id.clone()),
                bot_work: Some(rows),
                ..Default::default()
            })
        }
        Command::WorkStallStop {
            thread_id,
            run_id,
            last_activity_at,
            ..
        } => {
            if !crate::bot::watchdog::serves_rows(host) {
                return Err(Refused::from(command_error(
                    Reason::NotAvailable,
                    "the bot work watchdog is not enabled",
                )));
            }
            if crate::bot::watchdog::stall_can_stop(host, &thread_id, &run_id, &last_activity_at) {
                #[cfg(any(test, feature = "test-support"))]
                pause_stall_stop(&thread_id).await;
                let stopped = ask(host, &thread_id, |reply| Msg::StopStalled {
                    run_id,
                    last_activity_at,
                    reply,
                })
                .await?;
                if stopped.is_some() {
                    return Ok(CommandValue {
                        thread_id: Some(thread_id),
                        ..Default::default()
                    });
                }
            }
            Err(Refused::from(command_error(
                Reason::ThreadNotFound,
                "no tracked work of this thread is on that run",
            )))
        }
        Command::WorkStallWait {
            thread_id,
            run_id,
            last_activity_at,
            ..
        } => {
            if crate::bot::watchdog::stall_wait(host, &thread_id, &run_id, &last_activity_at) {
                Ok(CommandValue {
                    thread_id: Some(thread_id),
                    ..Default::default()
                })
            } else {
                Err(Refused::from(command_error(
                    Reason::ThreadNotFound,
                    "no tracked work of this thread is on that run",
                )))
            }
        }
        Command::WriteBotNotes {
            bot_id,
            text,
            expected_revision,
            ..
        } => crate::bot::commands::write_bot_notes(host, &bot_id, text, expected_revision)
            .await
            .map_err(Refused::from),
        _ => Err(command_error(Reason::InvalidRequest, "not a command frame").into()),
    }
}

#[cfg(any(test, feature = "test-support"))]
pub type StallStopHook = (
    goat2_contracts::ThreadId,
    tokio::sync::oneshot::Sender<()>,
    tokio::sync::oneshot::Receiver<()>,
);

#[cfg(any(test, feature = "test-support"))]
pub static STALL_STOP_HOOK: std::sync::Mutex<Option<StallStopHook>> = std::sync::Mutex::new(None);

#[cfg(any(test, feature = "test-support"))]
pub async fn pause_stall_stop(thread: &goat2_contracts::ThreadId) {
    let hook = {
        let mut slot = STALL_STOP_HOOK.lock().unwrap();
        if slot.as_ref().is_some_and(|(id, _, _)| id == thread) {
            slot.take()
        } else {
            None
        }
    };
    if let Some((_, entered, resume)) = hook {
        let _ = entered.send(());
        let _ = resume.await;
    }
}

#[allow(unused_variables)]
pub(super) async fn execute_7(
    host: &Host,
    frame: Command,
    arrived: tokio::time::Instant,
) -> Executed {
    let store = host.inner.store.clone();
    match frame {
        // Part 2 commands whose host module has not landed yet (provider install, sign-in and
        // ACP registry: lane E slice 2).
        // Sign-in, install, update and removal run in the providers module; sign-out stays here
        // (it first stops the instance's sessions).
        setup @ (Command::ProviderAuthStart { .. }
        | Command::ProviderAuthCancel { .. }
        | Command::ProviderAuthRespond { .. }
        | Command::ProviderAuthComplete { .. }
        | Command::ProviderInstallStart { .. }
        | Command::ProviderInstallCancel { .. }
        | Command::ProviderInstallRemove { .. }
        | Command::UpdateProvider { .. }) => {
            use crate::providers::SetupRefusal as R;
            match host.inner.providers.run_setup_command(host, setup).await {
                Some(Ok(value)) => Ok(value),
                Some(Err(R::Passing(refusal))) => Err(provider_refusal_passing(refusal)),
                Some(Err(R::Plain(refusal))) => Err(provider_refusal(refusal).into()),
                None => Err(command_error(Reason::InvalidRequest, "not a provider step").into()),
            }
        }
        Command::UninstallAcpRegistryManagedBinary { agent_id, .. } => Ok(CommandValue {
            registry_uninstall: Some(
                acp_registry(host)?
                    .uninstall_managed_binary(agent_id)
                    .await
                    .map_err(registry_refusal)?,
            ),
            ..Default::default()
        }),
        Command::ProviderAuthLogout { instance_id, .. } => {
            if host
                .inner
                .providers
                .can_logout_instance(instance_id.as_str())
            {
                host.stop_sessions_for_instance(instance_id.as_str()).await;
            }
            let state = host
                .inner
                .providers
                .auth_logout(host, instance_id.as_str())
                .await
                .map_err(provider_refusal_passing)?;
            Ok(CommandValue {
                auth_state: Some(Box::new(state)),
                ..Default::default()
            })
        }
        Command::SearchAcpRegistry { query, limit, .. } => {
            let found = acp_registry(host)?
                .search(query, limit)
                .await
                .map_err(registry_refusal)?;
            Ok(CommandValue {
                registry_search: Some(found),
                ..Default::default()
            })
        }
        Command::PrepareAcpRegistryAgent { agent_id, .. } => {
            let prepared = acp_registry(host)?
                .prepare(agent_id)
                .await
                .map_err(registry_refusal)?;
            Ok(CommandValue {
                registry_prepare: Some(Box::new(prepared)),
                ..Default::default()
            })
        }
        Command::AcceptAcpRegistryUrlAuth {
            instance_id,
            elicitation_id,
            ..
        } => Ok(CommandValue {
            accepted: Some(accept_url_auth(host, &instance_id, &elicitation_id).await),
            ..Default::default()
        }),
        Command::ListAcpRegistrySessions {
            instance_id,
            project_id,
            cursor,
            ..
        } => Ok(CommandValue {
            acp_sessions: Some(Box::new(
                list_acp_sessions(host, &instance_id, &project_id, cursor.as_deref()).await?,
            )),
            ..Default::default()
        }),
        _ => Err(command_error(Reason::InvalidRequest, "not a command frame").into()),
    }
}
