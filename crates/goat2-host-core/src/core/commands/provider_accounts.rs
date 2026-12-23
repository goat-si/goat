//! One change at a time to a driver's account settings, applied on the machine that owns the accounts.
//! This machine's own commands and another machine's edits end in [patch_provider_accounts].

use goat2_contracts::{ProviderAccountEdit, ProviderAccounts};

use super::providers::provider_refusal;
use super::*;
use crate::providers::account_edit::EditRefusal;

/// What an edit left behind, kept under its request key so a repeat gets the same answer.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
enum EditReceipt {
    Ok { accounts: ProviderAccounts },
    Err { error: CommandError },
}

/// This machine's own patch_provider_accounts. Boxed, so the settings commands' future stays small.
#[inline(never)]
pub(super) fn box_local_edit(
    host: &Host,
    client_request_id: String,
    driver: String,
    edit: ProviderAccountEdit,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Executed> + Send + '_>> {
    Box::pin(async move {
        match patch_provider_accounts(host, client_request_id, driver, edit).await {
            Ok(accounts) => Ok(answer(accounts)),
            Err(error) if nothing_done(&error) => Err(Refused::passing_error(error)),
            Err(error) => Err(error.into()),
        }
    })
}

fn answer(accounts: ProviderAccounts) -> CommandValue {
    CommandValue {
        provider_accounts: Some(Box::new(accounts)),
        ..CommandValue::default()
    }
}

/// The receipt store was not there: the edit did not start, and the same key may try again.
fn nothing_done(error: &CommandError) -> bool {
    error.reason == Reason::NotAvailable.as_str()
}

/// The arguments a request key stands for, the same as the command cache keeps for the frame.
fn edit_args(client_request_id: &str, driver: &str, edit: &ProviderAccountEdit) -> Value {
    args_of(&Command::PatchProviderAccounts {
        req_id: String::new(),
        client_request_id: client_request_id.to_owned(),
        driver: driver.to_owned(),
        edit: edit.clone(),
        machine: None,
    })
}

fn key_conflict() -> CommandError {
    command_error(
        Reason::IdempotencyConflict,
        "clientRequestId was already used with different arguments",
    )
}

/// An edit another machine sent. It takes the command lock and the command cache that this machine's own
/// commands go through before they reach [patch_provider_accounts].
pub async fn patch_provider_accounts_for_peer(
    host: &Host,
    client_request_id: String,
    driver: String,
    edit: ProviderAccountEdit,
) -> CommandReply {
    let _guard = host.inner.command_lock.lock("PatchProviderAccounts").await;
    let args = edit_args(&client_request_id, &driver, &edit);
    let cached = host
        .inner
        .dedupe
        .lock()
        .expect("dedupe")
        .get(&client_request_id);
    if let Some(entry) = cached {
        if entry.args.as_ref() != Some(&args) {
            return Err(key_conflict());
        }
        if !entry.rerun {
            return entry.reply;
        }
    }
    let reply = patch_provider_accounts(host, client_request_id.clone(), driver, edit)
        .await
        .map(answer);
    let rerun = reply.as_ref().is_err_and(nothing_done);
    host.inner.dedupe.lock().expect("dedupe").insert(
        client_request_id,
        DedupeEntry {
            args: Some(args),
            rebuilt: None,
            reply: reply.clone(),
            rerun,
        },
    );
    reply
}

/// Changes one entry of driver's account settings and answers with what they are then.
///
/// The caller holds the command lock: this host's commands run under it already, and
/// [patch_provider_accounts_for_peer] takes it. Taking it here would wait for itself.
///
/// The request key is reserved in the receipt store before anything changes, so a repeat, also after a restart,
/// gets the first answer. An attempt that ended in between answers unknown_outcome.
pub async fn patch_provider_accounts(
    host: &Host,
    client_request_id: String,
    driver: String,
    edit: ProviderAccountEdit,
) -> Result<ProviderAccounts, CommandError> {
    use crate::core::command_receipts::{RawFound, finalize_raw, reserve_raw};
    let args = edit_args(&client_request_id, &driver, &edit);
    let no_store = || command_error(Reason::NotAvailable, "command receipt store unavailable");
    let key_host = host.clone();
    let keys = tokio::task::spawn_blocking(move || key_host.keys())
        .await
        .map_err(|_| no_store())?;
    let pending = serde_json::json!({ "pending": true });
    match reserve_raw(&keys, &client_request_id, &args, &pending).await {
        Err(()) => return Err(no_store()),
        Ok(None) => {}
        Ok(Some(RawFound::Conflict)) => return Err(key_conflict()),
        Ok(Some(RawFound::Replay(saved))) => {
            return match serde_json::from_value(saved) {
                Ok(EditReceipt::Ok { accounts }) => Ok(accounts),
                Ok(EditReceipt::Err { error }) => Err(error),
                Err(_) => Err(command_error(
                    Reason::UnknownOutcome,
                    "a previous attempt with this clientRequestId did not finish recording its receipt",
                )),
            };
        }
    }
    let edited = host
        .inner
        .providers
        .edit_account(host, &driver, edit)
        .map_err(edit_refused);
    let receipt = match &edited {
        Ok(accounts) => EditReceipt::Ok {
            accounts: accounts.clone(),
        },
        Err(error) => EditReceipt::Err {
            error: error.clone(),
        },
    };
    let stored = match serde_json::to_value(&receipt) {
        Ok(receipt) => finalize_raw(&keys, &client_request_id, &args, &receipt).await,
        Err(_) => Err(()),
    };
    if stored.is_err() {
        return Err(command_error(
            Reason::UnknownOutcome,
            "command completed but its receipt could not be stored",
        ));
    }
    edited
}

fn edit_refused(refusal: EditRefusal) -> CommandError {
    match refusal {
        EditRefusal::Provider(why) => provider_refusal(why),
        EditRefusal::NotSaved(why) => command_error(Reason::NotAllowed, why),
        EditRefusal::NoDefault { reason, message } => CommandError {
            code: goat2_contracts::AgentSurfaceErrorCode::FailedPrecondition,
            reason: reason.to_owned(),
            message,
            retryable: false,
            details: None,
        },
    }
}
