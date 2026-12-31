//! Secret answers and managed secret commands.

use goat2_host_mesh::secret_intake::command::{secret_request_command_error, unavailable};
use goat2_host_mesh::secret_intake::plain::{PlainAnswer, store_on_record};
use goat2_host_secrets::vault_commands::VaultPlace;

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

/// Read off the async threads. None as well when it cannot be read.
pub(super) async fn vault_lock_status(host: &Host) -> Option<goat2_contracts::VaultLockStatus> {
    let dir = host.options().data_dir.join("secrets");
    let read = move || crate::secrets::ManagedSecretsVault::lock_status(&dir);
    tokio::task::spawn_blocking(read).await.ok()?
}

/// Where this host's Vault is, while the host still answers commands.
#[allow(clippy::result_large_err)] // reason: CommandError is the command router's wire error type
pub(super) fn vault_place(host: &Host) -> Result<VaultPlace, CommandError> {
    if host.is_shutting_down() {
        return Err(command_error(Reason::NotAvailable, "host is shutting down"));
    }
    Ok(VaultPlace {
        secrets_dir: host.options().data_dir.join("secrets"),
        clock: host.inner.secrets.secret_clock().clone(),
    })
}
