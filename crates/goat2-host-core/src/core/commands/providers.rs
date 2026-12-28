//! Provider instance patches, provider and registry refusals and URL sign-in.

use super::*;

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub(super) enum PatchProviderReceipt {
    Ok {
        enabled: bool,
        code_mode: goat2_contracts::ProviderCodeMode,
    },
    Err {
        error: CommandError,
    },
}

/// Atomically patches `enabled` and/or `code_mode` on an existing provider instance with
/// `command_lock` serialization, durable pending-first `command_receipts` reservation and
/// finalization (surviving target host restart, LRU eviction, and mid-mutation crashes), and
/// writer-locked read-modify-write so concurrent person renames, enables, or deletes are never
/// clobbered or undone.
pub async fn patch_existing_provider_instance_idempotent(
    host: &Host,
    client_request_id: String,
    instance_id: String,
    enabled: Option<bool>,
    code_mode: Option<goat2_contracts::ProviderCodeMode>,
) -> Result<(bool, goat2_contracts::ProviderCodeMode), CommandError> {
    if enabled.is_none() && code_mode.is_none() {
        return Err(command_error(
            Reason::InvalidRequest,
            "at least one of enabled or codeMode must be provided",
        ));
    }
    if host.inner.providers.instance(&instance_id).is_none() {
        let _ = host
            .providers_ready(crate::providers::FIRST_LIST_WAIT)
            .await;
    }
    let _guard = host
        .inner
        .command_lock
        .lock("patch_provider_instance")
        .await;
    let args = serde_json::json!({
        "type": "patch_provider_instance",
        "instanceId": instance_id,
        "enabled": enabled,
        "codeMode": code_mode,
    });
    let cached = {
        let mut dedupe = host.inner.dedupe.lock().expect("dedupe");
        dedupe.get(&client_request_id).map(|entry| {
            let outcome = dedupe.patch_provider_outcome(&client_request_id);
            (entry, outcome)
        })
    };
    if let Some((entry, outcome)) = cached {
        if entry.args.as_ref() != Some(&args) {
            return Err(command_error(
                Reason::IdempotencyConflict,
                "clientRequestId was already used with different arguments",
            ));
        }
        if !entry.rerun {
            return match entry.reply {
                Ok(_) => {
                    if let Some(saved) = outcome {
                        Ok(saved)
                    } else {
                        Err(command_error(
                            Reason::UnknownOutcome,
                            "the previous provider patch outcome could not be recovered",
                        ))
                    }
                }
                Err(err) => Err(err),
            };
        }
    }
    // Check and durably reserve the receipt BEFORE mutating provider state. Fails closed when the
    // receipt store is unavailable, on argument conflict, or if an earlier attempt crashed after
    // reservation without finalizing its receipt.
    let key_host = host.clone();
    let keys = tokio::task::spawn_blocking(move || key_host.keys())
        .await
        .map_err(|_| command_error(Reason::NotAvailable, "command receipt store unavailable"))?;
    let pending_marker = serde_json::json!({ "pending": true });
    let reserved = crate::core::command_receipts::reserve_raw(
        &keys,
        &client_request_id,
        &args,
        &pending_marker,
    )
    .await
    .map_err(|()| command_error(Reason::NotAvailable, "command receipt store unavailable"))?;
    if let Some(found) = reserved {
        return match found {
            crate::core::command_receipts::RawFound::Conflict => Err(command_error(
                Reason::IdempotencyConflict,
                "clientRequestId was already used with different arguments",
            )),
            crate::core::command_receipts::RawFound::Replay(raw) => {
                if raw.get("pending") == Some(&serde_json::Value::Bool(true)) {
                    return Err(command_error(
                        Reason::UnknownOutcome,
                        "a previous attempt with this clientRequestId did not finish recording its receipt",
                    ));
                }
                let parsed: PatchProviderReceipt = serde_json::from_value(raw).map_err(|_| {
                    command_error(
                        Reason::UnknownOutcome,
                        "the saved provider patch receipt could not be decoded",
                    )
                })?;
                let (reply, outcome) = match parsed {
                    PatchProviderReceipt::Ok { enabled, code_mode } => {
                        (Ok(CommandValue::default()), Ok((enabled, code_mode)))
                    }
                    PatchProviderReceipt::Err { error } => (Err(error.clone()), Err(error)),
                };
                {
                    let mut dedupe = host.inner.dedupe.lock().expect("dedupe");
                    dedupe.insert(
                        client_request_id.clone(),
                        DedupeEntry {
                            args: Some(args),
                            rebuilt: None,
                            reply,
                            rerun: false,
                        },
                    );
                    if let Ok(val) = outcome {
                        dedupe.insert_patch_provider_outcome(client_request_id, val);
                    }
                }
                outcome
            }
        };
    }

    let patch_res = host
        .inner
        .providers
        .patch_existing_instance(host, &instance_id, enabled, code_mode)
        .map_err(provider_refusal);
    let receipt_payload = match &patch_res {
        Ok((next_enabled, effective_code_mode)) => PatchProviderReceipt::Ok {
            enabled: *next_enabled,
            code_mode: *effective_code_mode,
        },
        Err(error) => PatchProviderReceipt::Err {
            error: error.clone(),
        },
    };
    let receipt_json = serde_json::to_value(&receipt_payload).map_err(|_| {
        command_error(
            Reason::UnknownOutcome,
            "command completed but its receipt could not be encoded",
        )
    })?;
    let finalized = crate::core::command_receipts::finalize_raw(
        &keys,
        &client_request_id,
        &args,
        &receipt_json,
    )
    .await
    .is_ok();
    let reply: CommandReply = if finalized {
        patch_res
            .as_ref()
            .map(|_| CommandValue::default())
            .map_err(Clone::clone)
    } else {
        Err(command_error(
            Reason::UnknownOutcome,
            "command completed but its receipt could not be stored",
        ))
    };
    {
        let mut dedupe = host.inner.dedupe.lock().expect("dedupe");
        dedupe.insert(
            client_request_id.clone(),
            DedupeEntry {
                args: Some(args),
                rebuilt: None,
                reply: reply.clone(),
                rerun: false,
            },
        );
        if finalized && let Ok(outcome) = patch_res {
            dedupe.insert_patch_provider_outcome(client_request_id, outcome);
        }
    }
    reply?;
    let (next_enabled, effective_code_mode) = patch_res?;
    // The change dropped what the last check found. Without a new check, readers of the list wait for one.
    if next_enabled {
        let probing = host.clone();
        let id = instance_id;
        let task = tokio::spawn(async move {
            let _ = probing.inner.providers.refresh(&probing, Some(&id)).await;
        });
        host.track(&task);
    }
    Ok((next_enabled, effective_code_mode))
}

/// provider_consume_reset_credit. Boxed, so the settings commands' future stays small. The request key names the
/// attempt for the provider too, so a repeat that runs again (a refusal before anything was sent, a restarted
/// host) never spends a second reset.
#[inline(never)]
pub(super) fn box_consume_reset_credit(
    host: &Host,
    client_request_id: String,
    instance_id: ProviderInstanceId,
    account_key: String,
    credit_id: Option<String>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Executed> + Send + '_>> {
    use goat2_contracts::ProviderResetCreditOutcome as Wire;
    use goat2_engine_api::ConsumeResetCreditOutcome as Outcome;
    Box::pin(async move {
        let outcome = host
            .inner
            .providers
            .consume_reset_credit(
                host,
                instance_id.as_str(),
                &account_key,
                credit_id,
                client_request_id,
            )
            .await
            .map_err(provider_refusal_passing)?;
        Ok(CommandValue {
            reset_credit_outcome: Some(match outcome {
                Outcome::Reset => Wire::Reset,
                Outcome::NothingToReset => Wire::NothingToReset,
                Outcome::NoCredit => Wire::NoCredit,
                Outcome::AlreadyRedeemed => Wire::AlreadyRedeemed,
            }),
            ..CommandValue::default()
        })
    })
}

pub(super) fn provider_refusal(
    refusal: crate::providers::ProviderRefusal,
) -> crate::api::CommandError {
    use crate::providers::ProviderRefusal as R;
    match refusal {
        R::NotFound(m) => command_error(Reason::ProviderNotFound, m),
        R::Exists(m) => command_error(Reason::InstanceExists, m),
        R::DriverUnavailable(m) => command_error(Reason::DriverUnavailable, m),
        R::NotAvailable(m) => command_error(Reason::NotAvailable, m),
        R::NotAllowed(m) => command_error(Reason::NotAllowed, m),
        R::Invalid(m) => command_error(Reason::InvalidRequest, m),
        R::Internal(m) => command_error(Reason::Internal, m),
    }
}

/// [provider_refusal] for refresh_providers and the sign-in commands, whose `not_available` is
/// given before they did anything (provider settings being saved, a sign-in the driver does not
/// support; auth_logout's re-probe started before it is harmless to repeat): it is passing.
pub(super) fn provider_refusal_passing(refusal: crate::providers::ProviderRefusal) -> Refused {
    match refusal {
        crate::providers::ProviderRefusal::NotAvailable(m) => {
            Refused::passing(Reason::NotAvailable, m)
        }
        other => provider_refusal(other).into(),
    }
}

// ---------------------------------------------------------------- ACP registry

/// The host's ACP registry; a host without one refuses as a module that has not landed (passing).
#[allow(clippy::result_large_err)] // reason: large error type kept as is, moved unchanged from core/commands.rs
pub(super) fn acp_registry(host: &Host) -> Result<&crate::engine::acp::RegistrySource, Refused> {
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
    use crate::engine::acp::{AcpRegistryOperationErrorReason as Why, RegistryRefusal as R};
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
pub(super) async fn accept_url_auth(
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

/// v1 `server.listAcpRegistrySessions` (probeManagement.ts:183-260): one page of the sessions the
/// agent of `acpRegistry` instance `instance_id` keeps for project `project_id`'s folder, through the
/// instance's own `SessionPageStore`. An agent without
/// `sessionCapabilities.list` is never asked: a passing `not_available`.
pub(super) async fn list_acp_sessions(
    host: &Host,
    instance_id: &ProviderInstanceId,
    project_id: &goat2_contracts::ProjectId,
    cursor: Option<&str>,
) -> Result<goat2_contracts::AcpRegistryListSessionsResult, Refused> {
    use crate::engine::acp::{ListSessionsError, SessionPageError};
    if cursor.is_some_and(|c| c.encode_utf16().count() > 2_048) {
        return Err(command_error(
            Reason::InvalidRequest,
            "cursor is longer than 2048 characters",
        )
        .into());
    }
    let registry = acp_registry(host)?;
    if host
        .inner
        .providers
        .instance(instance_id.as_str())
        .is_none()
    {
        let _ = host
            .providers_ready(crate::providers::FIRST_LIST_WAIT)
            .await;
    }
    let instance = host
        .inner
        .providers
        .instance(instance_id.as_str())
        .ok_or_else(|| {
            command_error(
                Reason::ProviderNotFound,
                format!("No provider instance {instance_id}."),
            )
        })?;
    if instance.driver != crate::providers::ACP_REGISTRY {
        return Err(command_error(
            Reason::InvalidRequest,
            "Only ACP Registry agents list their sessions.",
        )
        .into());
    }
    if !instance.enabled {
        return Err(Refused::passing(
            Reason::NotAvailable,
            format!("provider {instance_id} is turned off in settings"),
        ));
    }
    let root = {
        let projects = host.inner.forge.projects().as_ref().map_err(|_| {
            Refused::passing(
                Reason::NotAvailable,
                "projects are not available in this host",
            )
        })?;
        let project = projects.get(project_id, false).ok_or_else(|| {
            command_error(
                Reason::InvalidRequest,
                format!("Project {project_id} was not found."),
            )
        })?;
        std::path::PathBuf::from(project.workspace_root.as_str())
    };
    let engine = registry
        .factory_for_instance(
            &instance.instance_id,
            instance.acp_agent_id.as_deref(),
            &instance.config,
        )
        .ok_or_else(|| {
            command_error(
                Reason::InvalidRequest,
                "This ACP Registry instance names no agent.",
            )
        })?;
    let target = host
        .inner
        .providers
        .target_of(&instance)
        .map_err(|m| command_error(Reason::DriverUnavailable, m))?;
    let page = engine
        .list_sessions(&target, &root, cursor)
        .await
        .map_err(|error| match error {
            ListSessionsError::Unsupported => {
                Refused::passing(Reason::NotAvailable, error.to_string())
            }
            ListSessionsError::Page(SessionPageError::ContinuationExpired) => {
                command_error(Reason::InvalidRequest, error.to_string()).into()
            }
            ListSessionsError::Page(_)
            | ListSessionsError::Agent(_)
            | ListSessionsError::TimedOut => {
                command_error(Reason::DriverUnavailable, error.to_string()).into()
            }
        })?;
    // The engine crate's v1 shape as the wire's (same JSON).
    serde_json::to_value(&page)
        .and_then(serde_json::from_value)
        .map_err(|_| {
            command_error(
                Reason::NotAvailable,
                crate::engine::acp::REGISTRY_SHAPE_MISMATCH,
            )
            .into()
        })
}
