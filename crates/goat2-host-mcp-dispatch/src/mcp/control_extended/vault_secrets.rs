//! secret.set, secret.create, secret.rotate and secret.delete. A save needs no approval in any mode (owner decision
//! 2026-12-31), and no answer or error holds a value.

use super::skills_secrets::{
    check_vault_use, may_ask_for_vault_use, personal_vaults_denied, run_ended,
};
use super::*;
use crate::control::gate::{check_live_write, fence_and_authorize_write, verify_live_write_fenced};
use crate::secrets::{
    AgentSaveMode, AgentSaveOutcome, AgentVaultError, ManagedSecretsVault, VaultError, system_clock,
};
use goat2_contracts::ManagedSecretEntry;
use tokio::sync::{OwnedMutexGuard, OwnedRwLockReadGuard};

pub(super) fn to_surface_result(error: AgentVaultError<Box<SurfaceResult>>) -> SurfaceResult {
    use VaultError as E;
    let error = match error {
        AgentVaultError::Aborted(refused) => return *refused,
        AgentVaultError::Vault(error) => error,
        AgentVaultError::NeverShared => {
            return refusal::denied(
                "secret_never_shared",
                "The person never shares this secret with agents, so only they can change or delete it.",
            );
        }
        AgentVaultError::SiteBindingImmutable => {
            return refusal::denied(
                "site_binding_immutable",
                "Bound origins and URLs on saved vault logins cannot be added, removed, or modified by agents; update site bindings in the owner Vault UI.",
            );
        }
        AgentVaultError::NoPreviousPassword => {
            return SurfaceResult::err(
                ErrorCode::FailedPrecondition,
                "no_previous_password",
                "This login has no previous password stored for fill or rollback.",
                false,
            );
        }
        AgentVaultError::FieldNotFound => {
            return SurfaceResult::err(
                ErrorCode::NotFound,
                "field_not_found",
                "The requested custom secondary secret field was not found on this login.",
                false,
            );
        }
        AgentVaultError::AmbiguousItem => {
            return SurfaceResult::err(
                ErrorCode::Conflict,
                "ambiguous_vault_item",
                "Multiple vault items match that name; pass an explicit id.",
                false,
            );
        }
        AgentVaultError::NeedsApproval => {
            return refusal::denied(
                "vault_approval_required",
                "This vault item requires owner approval before filling; use handoff.create.",
            );
        }
        AgentVaultError::PasswordGen(err) => {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                err.code(),
                err.to_string(),
                false,
            );
        }
        AgentVaultError::PartlyDeleted => {
            return SurfaceResult::err(
                ErrorCode::Conflict,
                "partly_deleted",
                "The value is gone, but its name may still be listed. Delete it again only if nobody saved a new value.",
                false,
            );
        }
        AgentVaultError::OtherSite => {
            return SurfaceResult::err(
                ErrorCode::FailedPrecondition,
                "site_mismatch",
                "This name is saved without that site, and a saved site never changes. Leave site out or use another name.",
                false,
            );
        }
    };
    let (code, reason) = match error {
        E::InvalidName
        | E::InvalidDomain
        | E::InvalidDescription
        | E::EmptyValue
        | E::ValueTooLarge
        | E::InvalidId => (ErrorCode::InvalidRequest, error.kind()),
        E::AlreadyExists => (ErrorCode::Conflict, error.kind()),
        E::NotFound => (ErrorCode::NotFound, "secret_not_found"),
        E::CapacityReached => (ErrorCode::ResourceExhausted, "capacity_exceeded"),
        E::Refused => (ErrorCode::PermissionDenied, "vault_item_refused"),
        E::Unavailable => (ErrorCode::Unavailable, "vault_unavailable"),
        E::Locked => (ErrorCode::FailedPrecondition, "vault_locked"),
        E::TryLater => (ErrorCode::ResourceExhausted, "try_later"),
        E::Storage | E::UnlistedValues => (ErrorCode::Internal, "vault_storage_failed"),
    };
    let retryable = matches!(error, E::Unavailable | E::TryLater);
    SurfaceResult::err(code, reason, error.to_string(), retryable)
}

pub(super) fn still_allowed(
    host: &Host,
    caller: &Caller,
    path: &str,
    fenced: &OwnedMutexGuard<()>,
    _policy_fence: &OwnedRwLockReadGuard<()>,
) -> Result<(), Box<SurfaceResult>> {
    verify_live_write_fenced(host, caller, path, fenced).map_err(Box::new)?;
    if !crate::bot::capabilities::effective_thread_capabilities(host, &caller.thread_id)
        .personal_vaults
    {
        return Err(Box::new(personal_vaults_denied()));
    }
    Ok(())
}

/// Runs a Vault mutation on the blocking pool while keeping both the thread's run fence and the
/// capability policy read fence held until the mutation finishes (even if the outer async call is
/// dropped).
///
/// Lock order across `vault_secrets.rs` and `bot/commands/update.rs` (acyclic, deadlock-free):
/// 1. `host.fence_lock(thread)` (run fence; acquired first here and in `thread_send.rs`).
/// 2. `host.secrets_state().memory().send_fence` (read here via `send_fence_read()`; write in
///    `update.rs` via `send_fence_pause()`, which drops `policy_fence` before stopping bot work).
/// 3. `ManagedSecretsVault` (`dir_lock` + `core.hold()` inside `save_for_agent`/`delete_for_agent`;
///    fails fast with `VaultError::Locked` when locked without interactive prompts).
/// 4. Bot registry lock (read inside `effective_thread_capabilities`; write in `update.rs` under
///    `policy_fence`).
pub(super) async fn in_vault_fenced<T: Send + 'static>(
    host: &Host,
    fenced: OwnedMutexGuard<()>,
    policy_fence: OwnedRwLockReadGuard<()>,
    change: impl FnOnce(
        &ManagedSecretsVault,
        &OwnedMutexGuard<()>,
        &OwnedRwLockReadGuard<()>,
    ) -> Result<T, AgentVaultError<Box<SurfaceResult>>>
    + Send
    + 'static,
) -> Result<T, AgentVaultError<Box<SurfaceResult>>> {
    let dir = host.options().data_dir.join("secrets");
    let work = move || {
        let (fenced, policy_fence) = (fenced, policy_fence);
        let vault = ManagedSecretsVault::open(dir, system_clock())?;
        change(&vault, &fenced, &policy_fence)
    };
    let done = tokio::task::spawn_blocking(work).await;
    done.unwrap_or(Err(VaultError::Storage.into()))
}

/// Keeps a value an agent sent out of the text this host stores until the agent's run ends.
pub(super) fn hide_until_run_ends(host: &Host, caller: &Caller, value: &str) {
    let Some(hidden) = goat2_secret_redaction::register_live_secret_variants(value) else {
        return;
    };
    let mut events = host.subscribe_secret_events();
    let (host, caller) = (host.clone(), caller.clone());
    tokio::spawn(async move {
        run_ended(&host, &caller, &mut events).await;
        drop(hidden);
    });
}

fn reply(host: &Host, status: &str, entry: &ManagedSecretEntry) -> SurfaceResult {
    let mut out = json!({"name": entry.name, "status": status, "site": entry.domain});
    if status != "deleted" {
        out["updatedAt"] = json!(entry.rotated_at.as_ref().unwrap_or(&entry.created_at));
    }
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

pub(super) async fn handle_save(
    host: &Host,
    caller: &Caller,
    path: &str,
    args: Value,
) -> SurfaceResult {
    if let Err(refused) = check_vault_use(host, caller, may_ask_for_vault_use) {
        return refused;
    }
    let args = match decode_secret_save(path, &args) {
        Ok(args) => args,
        Err(message) => return invalid_params(message),
    };
    if let Some(ref val) = args.value {
        hide_until_run_ends(host, caller, val.as_str().trim());
    }
    if let Some(ref fields) = args.custom_fields {
        for field in fields {
            if let Some(ref val) = field.value {
                hide_until_run_ends(host, caller, val.as_str().trim());
            }
        }
    }
    let fenced = match check_live_write(host, caller, path).await {
        Ok(guard) => guard,
        Err(refused) => return refused,
    };
    let policy_fence = host.secrets_state().memory().send_fence_read().await;
    if let Err(refused) = check_vault_use(host, caller, may_ask_for_vault_use) {
        return refused;
    }
    let mode = match path {
        "secret.create" => AgentSaveMode::Create,
        "secret.rotate" => AgentSaveMode::Rotate,
        _ => AgentSaveMode::Set,
    };
    let (host_bg, caller_bg, path_bg) = (host.clone(), caller.clone(), path.to_owned());
    if args.kind.as_deref() == Some("login") {
        let Some(site) = args.site.as_deref().and_then(canonical_site) else {
            return invalid_params("login creation requires a valid https or localhost site");
        };
        let login_input = crate::secrets::AgentCreateLoginInput {
            name: args.name,
            site,
            username: args.username.unwrap_or_else(|| "".into()),
            password: args.value,
            generate: args.generate,
            custom_fields: args
                .custom_fields
                .unwrap_or_default()
                .into_iter()
                .map(|f| crate::secrets::AgentCustomFieldInput {
                    label: f.label,
                    value: f.value,
                    generate: f.generate,
                })
                .collect(),
        };
        let saved = in_vault_fenced(
            host,
            fenced,
            policy_fence,
            move |vault, fenced, policy_fence| {
                vault.create_login_for_agent(login_input, || {
                    still_allowed(&host_bg, &caller_bg, &path_bg, fenced, policy_fence)
                })
            },
        );
        return match saved.await {
            Ok(summary) => super::vault_agent_ops::mutation_reply(host, &summary),
            Err(refusal) => to_surface_result(refusal),
        };
    }

    if let Some(spec) = args.generate {
        let saved = in_vault_fenced(
            host,
            fenced,
            policy_fence,
            move |vault, fenced, policy_fence| {
                let site = args.site.as_deref().and_then(canonical_site);
                vault.save_generated_for_agent(&args.name, site.as_deref(), &spec, mode, || {
                    still_allowed(&host_bg, &caller_bg, &path_bg, fenced, policy_fence)
                })
            },
        );
        return match saved.await {
            Ok(summary) => super::vault_agent_ops::mutation_reply(host, &summary),
            Err(refusal) => to_surface_result(refusal),
        };
    }

    let Some(value) = args.value else {
        return invalid_params("pass exactly one of value or generate");
    };
    let saved = in_vault_fenced(
        host,
        fenced,
        policy_fence,
        move |vault, fenced, policy_fence| {
            let site = args.site.as_deref().and_then(canonical_site);
            vault.save_for_agent(&args.name, site.as_deref(), value, mode, || {
                still_allowed(&host_bg, &caller_bg, &path_bg, fenced, policy_fence)
            })
        },
    );
    match saved.await {
        Ok((AgentSaveOutcome::Created, entry)) => reply(host, "created", &entry),
        Ok((AgentSaveOutcome::Rotated, entry)) => reply(host, "rotated", &entry),
        Ok((_, entry)) => reply(host, "updated", &entry),
        Err(refusal) => to_surface_result(refusal),
    }
}

// discipline-allow: suppression-reason the refusal goes back to the MCP caller unchanged, as in precheck_write
#[allow(clippy::result_large_err)]
pub(super) fn precheck_delete(
    host: &Host,
    caller: &Caller,
    args: &Value,
) -> Result<(), SurfaceResult> {
    check_vault_use(host, caller, may_ask_for_vault_use)?;
    decode_secret_delete(args).map(drop).map_err(invalid_params)
}

pub(super) async fn handle_delete(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    if let Err(refused) = precheck_delete(host, caller, &args) {
        return refused;
    }
    let args = match decode_secret_delete(&args) {
        Ok(args) => args,
        Err(message) => return invalid_params(message),
    };
    let fenced = match fence_and_authorize_write(host, caller, "secret.delete", None).await {
        Ok(guard) => guard,
        Err(refused) => return refused,
    };
    let policy_fence = host.secrets_state().memory().send_fence_read().await;
    if let Err(refused) = check_vault_use(host, caller, may_ask_for_vault_use) {
        return refused;
    }
    let (host_bg, caller_bg) = (host.clone(), caller.clone());
    let deleted = in_vault_fenced(
        host,
        fenced,
        policy_fence,
        move |vault, fenced, policy_fence| {
            vault.delete_for_agent(&args.name, || {
                still_allowed(&host_bg, &caller_bg, "secret.delete", fenced, policy_fence)
            })
        },
    );
    match deleted.await {
        Ok(entry) => reply(host, "deleted", &entry),
        Err(refusal) => to_surface_result(refusal),
    }
}

#[cfg(test)]
#[path = "vault_secrets_tests.rs"]
mod tests;
