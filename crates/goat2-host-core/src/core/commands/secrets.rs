//! Secret answers and managed secret commands.

use goat2_host_mesh::secret_intake::command::{secret_request_command_error, unavailable};
use goat2_host_mesh::secret_intake::plain::{PlainAnswer, store_on_record};

use super::*;

/// Proof that no agent run sent the command. The handlers below take it, so that no way in can leave the check out.
pub(super) struct NotFromRun(());

impl NotFromRun {
    #[allow(clippy::result_large_err)] // reason: CommandError is the command router's wire error type
    pub(super) fn check(caller_run: Option<&CallerRun>) -> Result<Self, CommandError> {
        match caller_run {
            None => Ok(Self(())),
            Some(_) => Err(command_error(
                Reason::NotAllowed,
                "only a person can use this command",
            )),
        }
    }
}

/// Delivers a person's answer to a pending `RequestKind::Secret` through the host-owned
/// `SecretRequests` service (Blocker S6, docs/structure/71 I-3). Never caches in `DedupeCache`, never
/// logs the answer value, and never quotes the value in `CommandValue` or `CommandError`.
pub(super) async fn answer_secret_request(
    host: &Host,
    person: NotFromRun,
    thread_id: ThreadId,
    request_id: goat2_contracts::RequestId,
    answer: goat2_contracts::SecretRequestAnswer,
) -> CommandReply {
    // A removal must not take the answer for gone between its record and the stored value.
    let _in_flight = host.begin_secret_answer(&thread_id, &request_id);
    let record = PlainAnswer {
        thread_id: thread_id.clone(),
        request_id: request_id.clone(),
        scope: crate::core::secret_ledger::secret_scope(host, &thread_id)
            .map_err(|error| unavailable(&error.0)),
        stores_value: !matches!(answer, goat2_contracts::SecretRequestAnswer::Decline)
            && secret_intake::pending_request(host, &thread_id, &request_id).is_ok(),
    };
    let now_ms = host.secret_now_ms();
    let store = store_answer(host, person, thread_id, request_id, answer, false);
    store_on_record(host.secret_intake(), record, now_ms, store).await
}

/// The caller holds the answer as in progress. other_vault: another machine sent the value from its Vault, so it stays
/// in memory.
pub(super) async fn store_answer(
    host: &Host,
    _: NotFromRun,
    thread_id: ThreadId,
    request_id: goat2_contracts::RequestId,
    answer: goat2_contracts::SecretRequestAnswer,
    other_vault: bool,
) -> CommandReply {
    let secrets = ready_for_answer(host, &thread_id)?;
    let input = goat2_contracts::SecretRequestAnswerInput {
        thread_id,
        request_id,
        answer,
    };
    let stored = if other_vault {
        secrets.answer_from_other_vault(input).await
    } else {
        secrets.answer(input).await
    };
    stored
        .map(|()| CommandValue::default())
        .map_err(secret_request_command_error)
}

/// The secret service, when this host can take an answer for the thread now.
#[allow(clippy::result_large_err)] // reason: CommandError is the command router's wire error type
pub(super) fn ready_for_answer(
    host: &Host,
    thread_id: &ThreadId,
) -> Result<Arc<crate::secrets::SecretRequests>, CommandError> {
    if host.is_shutting_down() {
        return Err(command_error(Reason::NotAvailable, "host is shutting down"));
    }
    if host
        .inner
        .runtime
        .lock()
        .expect("runtime")
        .get(thread_id)
        .is_some_and(|rt| rt.fenced.is_some())
    {
        return Err(command_error(
            Reason::RestartRequired,
            "the thread log failed to write; restart the host before answering",
        ));
    }
    host.secret_requests().cloned().ok_or_else(|| {
        command_error(
            Reason::NotAvailable,
            "secret store is not available on this host",
        )
    })
}

pub(super) fn vault_command_error(err: crate::secrets::VaultError) -> CommandError {
    use crate::secrets::VaultError;
    use goat2_contracts::AgentSurfaceErrorCode;
    let (code, reason) = match err {
        VaultError::InvalidName => (AgentSurfaceErrorCode::InvalidRequest, "invalid_name"),
        VaultError::InvalidDomain
        | VaultError::InvalidDescription
        | VaultError::EmptyValue
        | VaultError::ValueTooLarge
        | VaultError::Refused
        | VaultError::InvalidId => (AgentSurfaceErrorCode::InvalidRequest, "invalid_request"),
        VaultError::AlreadyExists => (AgentSurfaceErrorCode::Conflict, "already_exists"),
        VaultError::NotFound => (AgentSurfaceErrorCode::NotFound, "secret_not_found"),
        VaultError::CapacityReached => (
            AgentSurfaceErrorCode::ResourceExhausted,
            "resource_exhausted",
        ),
        VaultError::Unavailable => (AgentSurfaceErrorCode::Unavailable, "not_available"),
        VaultError::Storage | VaultError::UnlistedValues => {
            (AgentSurfaceErrorCode::Internal, "internal")
        }
    };
    CommandError {
        code,
        reason: reason.to_owned(),
        message: err.to_string(),
        retryable: false,
        details: None,
    }
}

pub(super) async fn run_vault_op<T, F>(host: &Host, op: F) -> Result<T, CommandError>
where
    T: Send + 'static,
    F: FnOnce(crate::secrets::ManagedSecretsVault) -> Result<T, crate::secrets::VaultError>
        + Send
        + 'static,
{
    if host.is_shutting_down() {
        return Err(command_error(Reason::NotAvailable, "host is shutting down"));
    }
    let dir = host.options().data_dir.join("secrets");
    let clock = host.inner.secrets.secret_clock().clone();
    tokio::task::spawn_blocking(move || {
        let vault = crate::secrets::ManagedSecretsVault::open(dir, clock)?;
        op(vault)
    })
    .await
    .map_err(|_| command_error(Reason::Internal, "secrets vault task failed"))?
    .map_err(vault_command_error)
}

pub(super) async fn handle_managed_secret_command(
    host: &Host,
    _: NotFromRun,
    frame: Command,
) -> CommandReply {
    match frame {
        Command::ListSecrets {
            client_request_id, ..
        } => {
            if client_request_id.is_empty() {
                return Err(command_error(
                    Reason::InvalidRequest,
                    "clientRequestId is empty",
                ));
            }
            list_managed_secrets(host).await
        }
        Command::CreateSecret {
            client_request_id,
            name,
            scope,
            domain,
            description,
            value,
            ..
        } => {
            if client_request_id.is_empty() {
                return Err(command_error(
                    Reason::InvalidRequest,
                    "clientRequestId is empty",
                ));
            }
            create_managed_secret(
                host,
                crate::secrets::CreateManagedSecretInput {
                    name,
                    scope,
                    domain,
                    description,
                    value,
                },
            )
            .await
        }
        Command::RotateSecret {
            client_request_id,
            id,
            value,
            ..
        } => {
            if client_request_id.is_empty() {
                return Err(command_error(
                    Reason::InvalidRequest,
                    "clientRequestId is empty",
                ));
            }
            rotate_managed_secret(host, id, value).await
        }
        Command::RevokeSecret {
            client_request_id,
            id,
            ..
        } => {
            if client_request_id.is_empty() {
                return Err(command_error(
                    Reason::InvalidRequest,
                    "clientRequestId is empty",
                ));
            }
            revoke_managed_secret(host, id).await
        }
        _ => Err(command_error(
            Reason::InvalidRequest,
            "not a secret command",
        )),
    }
}

pub(super) async fn list_managed_secrets(host: &Host) -> CommandReply {
    let secrets = run_vault_op(host, |vault| vault.list()).await?;
    Ok(CommandValue {
        secrets: Some(Box::new(secrets)),
        ..CommandValue::default()
    })
}

pub(super) async fn create_managed_secret(
    host: &Host,
    input: crate::secrets::CreateManagedSecretInput,
) -> CommandReply {
    let entry = run_vault_op(host, move |vault| vault.create(input)).await?;
    Ok(CommandValue {
        secret: Some(Box::new(entry)),
        ..CommandValue::default()
    })
}

pub(super) async fn rotate_managed_secret(
    host: &Host,
    id: String,
    value: goat2_contracts::SecretPlaintext,
) -> CommandReply {
    let entry = run_vault_op(host, move |vault| vault.rotate(&id, value)).await?;
    Ok(CommandValue {
        secret: Some(Box::new(entry)),
        ..CommandValue::default()
    })
}

pub(super) async fn revoke_managed_secret(host: &Host, id: String) -> CommandReply {
    let revoked = run_vault_op(host, move |vault| vault.revoke(&id)).await?;
    Ok(CommandValue {
        revoked_secret_id: Some(Box::new(revoked)),
        ..CommandValue::default()
    })
}
