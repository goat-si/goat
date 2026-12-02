use goat2_contracts::{BotRole, ProviderInstanceId};

use crate::api::{Command, CommandValue, Reason, command_error};
use crate::core::Host;
use crate::core::actor::{Msg, Resolution};

use super::attachments::store_error;
use super::dedupe::{Executed, Refused};
use super::thread_helpers::{ask, provider_names};

#[allow(unused_variables)]
pub(super) async fn execute_6(
    host: &Host,
    frame: Command,
    arrived: tokio::time::Instant,
) -> Executed {
    let store = host.inner.store.clone();
    match frame {
        Command::CreateBot {
            name,
            purpose,
            face,
            model_selection,
            ..
        } => {
            if name.trim().is_empty() {
                return Err(command_error(Reason::InvalidRequest, "a bot needs a name").into());
            }
            if model_selection.model.trim().is_empty() {
                return Err(command_error(Reason::InvalidRequest, "a bot needs a model").into());
            }
            let wanted = model_selection.instance_id.to_string();
            match host.inner.providers.instance(&wanted) {
                None => {
                    return Err(command_error(
                        Reason::InvalidRequest,
                        format!("No provider instance {wanted}."),
                    )
                    .into());
                }
                Some(instance) if !instance.enabled => {
                    return Err(command_error(
                        Reason::InvalidRequest,
                        format!("provider {wanted} is turned off in settings"),
                    )
                    .into());
                }
                Some(_) => {}
            }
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
                crate::bot::models::sanitize_selection_options(host, &model_selection, false);
            let profile = crate::bot::registry::create_bot(
                host,
                name,
                purpose,
                face,
                model_selection,
                BotRole::Member,
            )
            .map_err(store_error)?;
            // A bot created after the catalog was published gets its model resolved too.
            crate::bot::models::request(host);
            Ok(CommandValue {
                bot_id: Some(profile.bot_id.clone()),
                thread_id: Some(profile.session_thread_id.clone()),
                ..Default::default()
            })
        }
        Command::RefreshProviders {
            instance_id,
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
            ..
        } => {
            let id = instance_id.to_string();
            host.inner
                .providers
                .set_instance(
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
                )
                .map_err(provider_refusal)?;
            if enabled {
                let probing = host.clone();
                let task = tokio::spawn(async move {
                    let _ = probing.inner.providers.refresh(&probing, Some(&id)).await;
                });
                host.track(&task);
            }
            Ok(CommandValue::default())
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
            name,
            purpose,
            face,
            default_model_selection,
            instructions,
            ..
        } => crate::bot::commands::update_bot(
            host,
            &bot_id,
            crate::bot::commands::BotChange {
                name,
                purpose,
                face,
                default_model_selection,
                instructions,
            },
        )
        .await
        .map_err(Refused::from),
        Command::ArchiveBot { bot_id, .. } => crate::bot::commands::archive_bot(host, &bot_id)
            .await
            .map_err(Refused::from),
        Command::RestoreBot { bot_id, .. } => crate::bot::commands::restore_bot(host, &bot_id)
            .await
            .map_err(Refused::from),
        Command::DeleteBot { bot_id, .. } => crate::bot::commands::delete_bot(host, &bot_id)
            .await
            .map_err(Refused::from),
        Command::ListBotNotes { bot_id, .. } => crate::bot::commands::list_bot_notes(host, &bot_id)
            .await
            .map_err(Refused::from),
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
        Command::ProviderAuthStart {
            instance_id,
            method_id,
            ..
        } => {
            let state = host
                .inner
                .providers
                .auth_start(host, instance_id.as_str(), method_id)
                .await
                .map_err(provider_refusal_passing)?;
            Ok(CommandValue {
                auth_state: Some(state),
                ..Default::default()
            })
        }
        Command::ProviderAuthCancel {
            instance_id,
            flow_id,
            ..
        } => {
            let state = host
                .inner
                .providers
                .auth_cancel(host, instance_id.as_str(), &flow_id)
                .await
                .map_err(provider_refusal_passing)?;
            Ok(CommandValue {
                auth_state: Some(state),
                ..Default::default()
            })
        }
        Command::ProviderAuthLogout { instance_id, .. } => {
            let state = host
                .inner
                .providers
                .auth_logout(host, instance_id.as_str())
                .await
                .map_err(provider_refusal_passing)?;
            Ok(CommandValue {
                auth_state: Some(state),
                ..Default::default()
            })
        }
        Command::ProviderAuthRespond {
            instance_id,
            flow_id,
            interaction_id,
            response,
            ..
        } => {
            let state = host
                .inner
                .providers
                .auth_respond(
                    host,
                    instance_id.as_str(),
                    &flow_id,
                    &interaction_id,
                    response,
                )
                .await
                .map_err(provider_refusal_passing)?;
            Ok(CommandValue {
                auth_state: Some(state),
                ..Default::default()
            })
        }
        Command::ProviderInstallStart { instance_id, .. } => {
            let state = host
                .inner
                .providers
                .install_start(host, instance_id.as_str())
                .await
                .map_err(provider_refusal)?;
            Ok(CommandValue {
                install_state: Some(state),
                ..Default::default()
            })
        }
        Command::ProviderInstallCancel {
            instance_id,
            operation_id,
            ..
        } => {
            let state = host
                .inner
                .providers
                .install_cancel(host, instance_id.as_str(), &operation_id)
                .await
                .map_err(provider_refusal)?;
            Ok(CommandValue {
                install_state: Some(state),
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
                registry_prepare: Some(prepared),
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
        _ => Err(command_error(Reason::InvalidRequest, "not a command frame").into()),
    }
}
fn provider_refusal(refusal: crate::providers::ProviderRefusal) -> crate::api::CommandError {
    use crate::providers::ProviderRefusal as R;
    match refusal {
        R::NotFound(m) => command_error(Reason::ProviderNotFound, m),
        R::DriverUnavailable(m) => command_error(Reason::DriverUnavailable, m),
        R::NotAvailable(m) => command_error(Reason::NotAvailable, m),
        R::Invalid(m) => command_error(Reason::InvalidRequest, m),
        R::Internal(m) => command_error(Reason::Internal, m),
    }
}

/// [provider_refusal] for refresh_providers and the sign-in commands, whose `not_available` is
/// given before they did anything (provider settings being saved, a sign-in the driver does not
/// support; auth_logout's re-probe started before it is harmless to repeat): it is passing.
fn provider_refusal_passing(refusal: crate::providers::ProviderRefusal) -> Refused {
    match refusal {
        crate::providers::ProviderRefusal::NotAvailable(m) => {
            Refused::passing(Reason::NotAvailable, m)
        }
        other => provider_refusal(other).into(),
    }
}

// ---------------------------------------------------------------- ACP registry

/// The host's ACP registry; a host without one refuses as a module that has not landed (passing).
#[allow(clippy::result_large_err)]
fn acp_registry(host: &Host) -> Result<&crate::engine::acp::RegistrySource, Refused> {
    host.inner.acp_registry.get().ok_or_else(|| {
        Refused::passing(
            Reason::NotAvailable,
            "this command is not available in this host build yet",
        )
    })
}

/// v1 `AcpRegistryOperationError` (its message is the catalog's detail) as a command refusal.
/// The catalog's `registry_unavailable` (its index refresh, before any install) is passing; the
/// wire shape mismatch, which can follow an install, is replayed.
pub(super) fn registry_refusal(refusal: crate::engine::acp::RegistryRefusal) -> Refused {
    use crate::engine::acp::RegistryRefusal as R;
    use goat2_engine_acp::registry::contracts::AcpRegistryOperationErrorReason as Why;
    match refusal {
        R::Invalid(m) => command_error(Reason::InvalidRequest, m).into(),
        R::Failed(e) => match e.reason {
            Why::RegistryUnavailable => Refused::passing(Reason::NotAvailable, e.detail),
            Why::AgentNotFound => command_error(Reason::ProviderNotFound, e.detail).into(),
            _ => command_error(Reason::DriverUnavailable, e.detail).into(),
        },
        R::ShapeMismatch => command_error(
            Reason::NotAvailable,
            crate::engine::acp::REGISTRY_SHAPE_MISMATCH,
        )
        .into(),
    }
}

/// v1 `server.acceptAcpRegistryUrlAuth`: true when the person's consent reached the agent. A
/// registry probe's sign-in waits in the coordinator (v1 `acceptUrlAuthentication`); a session's
/// is the thread's open `signin` request, whose id the provider row shows as its elicitation id,
/// and is accepted as that request. Anything else (answered, expired, another instance) is false.
async fn accept_url_auth(
    host: &Host,
    instance_id: &ProviderInstanceId,
    elicitation_id: &str,
) -> bool {
    if host
        .inner
        .acp_registry
        .get()
        .is_some_and(|r| r.accept_url_auth(instance_id.as_str(), elicitation_id))
    {
        return true;
    }
    let link = host.signin_links().into_iter().find(|link| {
        link.request_id.as_str() == elicitation_id
            && host
                .inner
                .store
                .card(&link.thread_id)
                .is_some_and(|c| &c.engine.provider_instance_id == instance_id)
    });
    let Some(link) = link else {
        return false;
    };
    let resolution = Resolution {
        request_id: link.request_id,
        outcome: goat2_contracts::RequestOutcome::Accept,
        option_id: None,
        text: None,
        answers: None,
        answered_by: None,
    };
    ask(host, &link.thread_id, |tx| Msg::Resolve(resolution, tx))
        .await
        .is_ok()
}
