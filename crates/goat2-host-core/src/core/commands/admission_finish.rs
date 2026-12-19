//! The end of a locked admission, after the command ran: its receipt, the dedupe cache, the
//! in-flight answer and a webhook secret rotation's one-time reply. It runs as its own boxed
//! future so its large temporaries (each CommandValue is several KB) never sit in the admission
//! frame, which stays on the stack below every command's own call chain while the command runs.

use super::*;
use crate::scheduled_tasks::pending_rotations::SecretOnce;

/// What [finish_admission] takes from [locked_admission] once the command has run.
pub(super) struct AdmissionFinish<'a> {
    pub(super) host: &'a Host,
    pub(super) key: &'a str,
    pub(super) args: Value,
    pub(super) finish: FinishInFlight<'a>,
    pub(super) secret_once: SecretOnce,
    pub(super) git_receipt: bool,
    pub(super) client_settings_receipt: bool,
    pub(super) pull_receipt: bool,
    pub(super) durable: bool,
    pub(super) pr_write: bool,
    pub(super) receipt_best_effort: bool,
    pub(super) pathless_cache: bool,
    pub(super) read_only: bool,
    pub(super) executed: Executed,
}

#[inline(never)]
pub(super) fn box_finish_admission<'a>(
    step: AdmissionFinish<'a>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'a>> {
    Box::pin(finish_admission(step))
}

#[allow(clippy::result_large_err)] // reason: CommandReply is the contract's reply type, as in locked_admission
async fn finish_admission(step: AdmissionFinish<'_>) -> CommandReply {
    let AdmissionFinish {
        host,
        key,
        args,
        mut finish,
        secret_once,
        git_receipt,
        client_settings_receipt,
        pull_receipt,
        durable,
        pr_write,
        receipt_best_effort,
        pathless_cache,
        read_only,
        executed,
    } = step;
    let (executed, live_rotation) = secret_once.split(executed);
    if let Err(refused) = &executed
        && secret_once.is_unrecorded_refusal(&refused.error)
    {
        let reply = Err(refused.error.clone());
        finish.answer(reply.clone());
        return reply;
    }
    let executed = if git_receipt || client_settings_receipt {
        let reply_ref = match &executed {
            Ok(v) => Ok(v),
            Err(r) => Err(&r.error),
        };
        let key_host = host.clone();
        let keys = tokio::task::spawn_blocking(move || key_host.keys()).await;
        let stored = match keys {
            Ok(keys) => {
                if client_settings_receipt {
                    crate::core::command_receipts::finish_client_settings(
                        &keys, key, &args, reply_ref,
                    )
                    .await
                } else if pull_receipt {
                    crate::core::command_receipts::finish_git_pull(&keys, key, &args, reply_ref)
                        .await
                } else {
                    crate::core::command_receipts::finish_checkout(&keys, key, &args, reply_ref)
                        .await
                }
            }
            Err(_) => Err(()),
        };
        if stored.is_err() {
            Err(command_error(Reason::UnknownOutcome, if client_settings_receipt {
        "Client settings may have changed; the outcome could not be recorded. Check settings before using a new request."
    } else {
        "The Git operation may have changed the repository; its outcome could not be recorded. Check the repository before using a new request."
    }).into())
        } else {
            executed.map_err(Refused::cached)
        }
    } else if durable && !passing_refusal(&executed) {
        let reply_ref = match &executed {
            Ok(v) => Ok(v),
            Err(r) => Err(&r.error),
        };
        let recorded = if pr_write {
            let key_host = host.clone();
            match tokio::task::spawn_blocking(move || key_host.keys()).await {
                Ok(keys) => {
                    crate::core::command_receipts::finish_pr_write(&keys, key, &args, reply_ref)
                        .await
                }
                Err(_) => Err(()),
            }
        } else {
            box_record_command_receipt(host, key, &args, reply_ref, receipt_best_effort).await
        };
        if recorded.is_err() {
            Err(command_error(
                Reason::UnknownOutcome,
                if pr_write {
                    crate::core::command_receipts::unknown_write_message(&args)
                } else {
                    "command completed but its receipt could not be stored"
                },
            )
            .into())
        } else {
            executed
        }
    } else {
        executed
    };
    let reply = remember(
        host,
        key.to_owned(),
        args,
        executed,
        pathless_cache,
        read_only,
    );
    finish.answer(reply.clone());
    secret_once
        .settle(&host.inner.opts.data_dir, reply, live_rotation)
        .await
}
