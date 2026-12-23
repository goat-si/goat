//! One change at a time to a driver's account settings, applied on the machine that owns the accounts.
//! This machine's own commands and another machine's edits end in [patch_provider_accounts].

use goat2_contracts::account_settings::MAX_ACCOUNT_NAME_CHARS;
use goat2_contracts::settings::provider_order;
use goat2_contracts::{HostSettings, ProviderAccountEdit, ProviderAccounts};

use super::providers::provider_refusal;
use super::*;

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

/// Boxed: the synchronous steps below return it by value.
type Refusal = Box<CommandError>;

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
    let edited = apply(host, &driver, edit).map_err(|refusal| *refusal);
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

fn refusal(reason: Reason, message: impl Into<String>) -> Refusal {
    Box::new(command_error(reason, message))
}

/// The account id names, when it belongs to driver.
fn account_of(host: &Host, driver: &str, id: &str) -> Result<ProviderInstance, Refusal> {
    let account = host.inner.providers.instance(id).ok_or_else(|| {
        refusal(
            Reason::ProviderNotFound,
            format!("No provider instance named '{id}'."),
        )
    })?;
    if account.driver != driver {
        return Err(refusal(
            Reason::InvalidRequest,
            format!("{id} is an account of {}, not of {driver}", account.driver),
        ));
    }
    Ok(account)
}

fn cannot_be_default(reason: &str, message: String) -> Refusal {
    Box::new(CommandError {
        code: goat2_contracts::AgentSurfaceErrorCode::FailedPrecondition,
        reason: reason.to_owned(),
        message,
        retryable: false,
        details: None,
    })
}

fn apply(
    host: &Host,
    driver: &str,
    edit: ProviderAccountEdit,
) -> Result<ProviderAccounts, Refusal> {
    let mut display_name = None;
    let settings = match edit {
        ProviderAccountEdit::SetDefault { instance_id } => {
            let id = instance_id.as_str();
            if !account_of(host, driver, id)?.enabled {
                return Err(cannot_be_default(
                    "account_disabled",
                    format!("{id} is turned off. Turn it on before making it the default."),
                ));
            }
            change(host, |s| {
                if s.paused_accounts
                    .get(driver)
                    .is_some_and(|paused| paused.iter().any(|p| p == id))
                {
                    return Err(cannot_be_default(
                        "account_paused",
                        format!("{id} is paused. Resume it before making it the default."),
                    ));
                }
                // The driver's first account is the default when nothing is stored.
                if id == driver {
                    s.driver_default_accounts.remove(driver);
                } else {
                    s.driver_default_accounts
                        .insert(driver.to_owned(), id.to_owned());
                }
                Ok(())
            })?
        }
        ProviderAccountEdit::SetPaused {
            instance_id,
            paused,
        } => {
            let id = instance_id.as_str();
            account_of(host, driver, id)?;
            change(host, |s| {
                let mut ids = s.paused_accounts.remove(driver).unwrap_or_default();
                ids.retain(|p| p != id);
                if paused {
                    ids.push(id.to_owned());
                    ids = checked_list(ids)?;
                }
                if !ids.is_empty() {
                    s.paused_accounts.insert(driver.to_owned(), ids);
                }
                Ok(())
            })?
        }
        ProviderAccountEdit::SetOrder { instance_ids } => {
            for id in &instance_ids {
                account_of(host, driver, id.as_str())?;
            }
            let ids = checked_list(instance_ids.iter().map(|id| id.as_str().into()).collect())?;
            change(host, |s| {
                if ids.is_empty() {
                    s.provider_account_order.remove(driver);
                } else {
                    s.provider_account_order.insert(driver.to_owned(), ids);
                }
                Ok(())
            })?
        }
        ProviderAccountEdit::SetDisplayName {
            instance_id,
            display_name: name,
        } => {
            account_of(host, driver, instance_id.as_str())?;
            let name = name.trim();
            if name.chars().count() > MAX_ACCOUNT_NAME_CHARS || name.chars().any(char::is_control) {
                return Err(refusal(
                    Reason::InvalidRequest,
                    format!(
                        "displayName must be one line of at most {MAX_ACCOUNT_NAME_CHARS} characters"
                    ),
                ));
            }
            display_name = (!name.is_empty()).then(|| name.to_owned());
            host.inner
                .providers
                .set_display_name(host, driver, instance_id.as_str(), display_name.clone())
                .map_err(|why| Box::new(provider_refusal(why)))?;
            host.inner.settings.get()
        }
    };
    Ok(accounts_in(host, driver, &settings, display_name))
}

fn checked_list(ids: Vec<String>) -> Result<Vec<String>, Refusal> {
    provider_order::clean(ids).map_err(|_| {
        refusal(
            Reason::InvalidRequest,
            "an account list names each account once and at most 128 accounts",
        )
    })
}

/// One write of the settings file. change sees the settings as they are under the settings lock, so what a
/// sign-out or another edit stored meanwhile stays; a refusal from it stores nothing.
fn change(
    host: &Host,
    change: impl FnOnce(&mut HostSettings) -> Result<(), Refusal>,
) -> Result<HostSettings, Refusal> {
    let mut refused = None;
    let saved = host
        .inner
        .settings
        .update(|s| {
            let mut next = s.clone();
            match change(&mut next) {
                Ok(()) => *s = next,
                Err(error) => refused = Some(error),
            }
        })
        .map_err(|why| refusal(Reason::NotAllowed, why))?;
    if let Some(error) = refused {
        return Err(error);
    }
    // The providers list shows paused accounts.
    host.inner.providers.publish(host);
    Ok(saved)
}

fn accounts_in(
    host: &Host,
    driver: &str,
    settings: &HostSettings,
    display_name: Option<String>,
) -> ProviderAccounts {
    let ids = |lists: &std::collections::BTreeMap<String, Vec<String>>| {
        lists
            .get(driver)
            .into_iter()
            .flatten()
            .map(|id| ProviderInstanceId::new(id.as_str()))
            .collect()
    };
    let default_instance_id = settings
        .driver_default_accounts
        .get(driver)
        .cloned()
        .or_else(|| host.inner.providers.instance(driver).map(|i| i.instance_id))
        .map(ProviderInstanceId::new);
    ProviderAccounts {
        driver: driver.to_owned(),
        default_instance_id,
        order: ids(&settings.provider_account_order),
        paused: ids(&settings.paused_accounts),
        display_name,
    }
}
