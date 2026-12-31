//! The ways of the commands about secrets and the Vault through this host.

use goat2_host_mesh::secret_intake::command::require_request_key;
use goat2_host_secrets::vault_commands;

use super::*;
use crate::api::SealedSender;

#[inline(never)]
pub(super) fn box_managed_secret_command<'a>(
    host: &'a Host,
    frame: Command,
    caller_run: Option<CallerRun>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'a>> {
    Box::pin(async move {
        let person = secrets::NotFromRun::check(caller_run.as_ref())?;
        if let Command::SecretProviders {
            machine: None,
            request,
            ..
        } = frame
        {
            let users = crate::projects::secret_providers::Users {
                projects: host.inner.forge.projects().as_deref().ok(),
                settings: &host.settings_store().get(),
                reader: &**host.secret_reader(),
            };
            let accounts = host.inner.secrets.provider_accounts();
            return crate::projects::secret_providers::answer(accounts, users, request).await;
        }
        managed_secret_command(host, person, frame).await
    })
}

#[inline(never)]
pub(super) fn box_remote_secret_answer<'a>(
    host: &'a Host,
    frame: Command,
    from_run: bool,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'a>> {
    Box::pin(remote_secret_answer(host, frame, from_run))
}

#[inline(never)]
pub(super) fn box_answer_secret_request<'a>(
    host: &'a Host,
    person: secrets::NotFromRun,
    thread_id: ThreadId,
    request_id: goat2_contracts::RequestId,
    answer: goat2_contracts::SecretRequestAnswer,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'a>> {
    Box::pin(answer_secret_request(
        host, person, thread_id, request_id, answer,
    ))
}

pub(super) fn is_managed_secret_command(frame: &Command) -> bool {
    matches!(
        frame,
        Command::ListSecrets { .. }
            | Command::CreateSecret { .. }
            | Command::RotateSecret { .. }
            | Command::RevokeSecret { .. }
            | Command::SecretProviders { .. }
    )
}

/// A person's answer to a secret request of a thread on another machine: it goes to that machine
/// only, over the direct peer link (`ui_thread_control.secret_answers/1`), and like a local answer
/// never into this host's dedupe cache, in-flight table, command lock or log (docs/structure/71
/// I-3). The owner runs it through its own secret path. A run never answers for another machine.
#[inline(never)]
pub(super) async fn remote_secret_answer(
    host: &Host,
    frame: Command,
    from_run: bool,
) -> CommandReply {
    if from_run {
        return Err(command_error(
            Reason::NotAllowed,
            "a run cannot answer a secret request of another machine",
        ));
    }
    if frame.client_request_id().is_none_or(str::is_empty) {
        return Err(command_error(
            Reason::InvalidRequest,
            "clientRequestId is empty",
        ));
    }
    Box::pin(remote_control_command(host, frame, false))
        .await
        .map_err(|refused| refused.error)
}

async fn managed_secret_command(
    host: &Host,
    _: secrets::NotFromRun,
    frame: Command,
) -> CommandReply {
    change_vault(host, frame).await
}

/// Any of these can lock or unlock the Vault or save its first secret, and every window shows which. A status that stayed
/// the same is not sent again.
async fn change_vault(host: &Host, frame: Command) -> CommandReply {
    let only_reads = matches!(
        frame,
        Command::ListSecrets { .. }
            | Command::ListVaultAudit { .. }
            | Command::CheckVaultLogin { .. }
    );
    let reply = vault_commands::vault_command(secrets::vault_place(host)?, frame).await;
    if !only_reads {
        host.notify_host_status();
    }
    reply
}

/// A Vault command that came over a connection of a person, never from an agent run.
pub(super) async fn vault_command(
    host: &Host,
    sender: SealedSender,
    frame: Command,
) -> CommandReply {
    require_request_key(&frame)?;
    let local = matches!(sender, SealedSender::LocalWindow);
    if !sender.may_pick_saved_item() || (frame.is_local_window_vault() && !local) {
        return Err(command_error(
            Reason::NotAllowed,
            "open GOAT on this computer to do this",
        ));
    }
    match frame {
        Command::RevealSecretField { .. }
        | Command::UnlockVault {
            passphrase: None, ..
        } => Err(vault_commands::confirmation_required()),
        Command::HoldComposerSecret { ref thread_id, .. } => {
            let requests = secrets::ready_for_answer(host, thread_id)?;
            vault_commands::hold_for_message(&requests, frame).await
        }
        Command::ScrubThreadSecret { .. } => Err(command_error(
            Reason::NotAvailable,
            "this host cannot do this yet",
        )),
        frame => change_vault(host, frame).await,
    }
}
