//! secret.set, secret.create, secret.rotate and secret.delete. A save needs no approval in any mode (owner decision
//! 2026-12-31), and no answer or error holds a value.

use super::skills_secrets::{check_vault_use, may_ask_for_vault_use, run_ended};
use super::*;
use crate::control::gate::{check_live_write, fence_and_authorize_write};
use crate::secrets::{CreateManagedSecretInput, ManagedSecretsVault, VaultError, system_clock};
use goat2_contracts::{ManagedSecretEntry, SecretScope, VaultAgentAccessPolicy};

enum Refusal {
    Vault(VaultError),
    NeverShared,
    OtherSite,
    PartlyDeleted,
}

impl From<VaultError> for Refusal {
    fn from(error: VaultError) -> Self {
        Self::Vault(error)
    }
}

impl From<Refusal> for SurfaceResult {
    fn from(refusal: Refusal) -> Self {
        use VaultError as E;
        let error = match refusal {
            Refusal::Vault(error) => error,
            Refusal::NeverShared => {
                return refusal::denied(
                    "secret_never_shared",
                    "The person never shares this secret with agents, so only they can change or delete it.",
                );
            }
            Refusal::PartlyDeleted => {
                return Self::err(
                    ErrorCode::Conflict,
                    "partly_deleted",
                    "The value is gone, but its name may still be listed. Delete it again only if nobody saved a new value.",
                    false,
                );
            }
            Refusal::OtherSite => {
                return Self::err(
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
        Self::err(code, reason, error.to_string(), retryable)
    }
}

async fn in_vault<T: Send + 'static>(
    host: &Host,
    change: impl FnOnce(&ManagedSecretsVault) -> Result<T, Refusal> + Send + 'static,
) -> Result<T, Refusal> {
    let dir = host.options().data_dir.join("secrets");
    let work = move || change(&ManagedSecretsVault::open(dir, system_clock())?);
    let done = tokio::task::spawn_blocking(work).await;
    done.unwrap_or(Err(VaultError::Storage.into()))
}

/// The entry an agent may change under this name.
fn find_for_agent(
    vault: &ManagedSecretsVault,
    name: &str,
) -> Result<Option<ManagedSecretEntry>, Refusal> {
    let found = vault.find_by_name(name)?;
    let access = (found.as_ref())
        .and_then(|entry| entry.vault.as_ref())
        .and_then(|v| v.agent_access.as_ref());
    if access == Some(&VaultAgentAccessPolicy::NeverShare) {
        return Err(Refusal::NeverShared);
    }
    Ok(found)
}

/// Keeps a value an agent sent out of the text this host stores until the agent's run ends.
fn hide_until_run_ends(host: &Host, caller: &Caller, value: &str) {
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
    hide_until_run_ends(host, caller, args.value.as_str().trim());
    // Released before the Vault works: a system key prompt can take a while, and Stop waits for this fence.
    let live = check_live_write(host, caller, path).await.map(drop);
    if let Err(refused) = live {
        return refused;
    }
    if let Err(refused) = check_vault_use(host, caller, may_ask_for_vault_use) {
        return refused;
    }
    let (may_create, may_rotate) = (path != "secret.rotate", path != "secret.create");
    let saved = in_vault(host, move |vault| {
        let site = args.site.as_deref().and_then(canonical_site);
        match find_for_agent(vault, &args.name)? {
            Some(_) if !may_rotate => Err(VaultError::AlreadyExists.into()),
            Some(entry) => {
                let saved_for = entry.domain.as_deref().and_then(canonical_site);
                if site.is_some() && site != saved_for {
                    return Err(Refusal::OtherSite);
                }
                Ok(("rotated", vault.rotate(&entry.id, args.value)?))
            }
            None if !may_create => Err(VaultError::NotFound.into()),
            None => {
                let created = vault.create(CreateManagedSecretInput {
                    name: args.name,
                    scope: SecretScope::Global,
                    domain: site,
                    description: None,
                    value: args.value,
                })?;
                Ok(("created", created))
            }
        }
    });
    match saved.await {
        Ok((status, entry)) => reply(host, status, &entry),
        Err(refusal) => refusal.into(),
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
    let gate = fence_and_authorize_write(host, caller, "secret.delete", None).await;
    if let Err(refused) = gate.map(drop) {
        return refused;
    }
    if let Err(refused) = check_vault_use(host, caller, may_ask_for_vault_use) {
        return refused;
    }
    let deleted = in_vault(host, move |vault| {
        let entry = find_for_agent(vault, &args.name)?.ok_or(VaultError::NotFound)?;
        // revoke checks no kind. rotate refuses a login, a card and a code generator by the sealed record.
        vault.rotate(&entry.id, "deleted".into())?;
        // A person may lock the Vault or remove the entry in between.
        match vault.revoke(&entry.id) {
            Ok(_) | Err(VaultError::NotFound) => Ok(entry),
            Err(_) => Err(Refusal::PartlyDeleted),
        }
    });
    match deleted.await {
        Ok(entry) => reply(host, "deleted", &entry),
        Err(refusal) => refusal.into(),
    }
}
