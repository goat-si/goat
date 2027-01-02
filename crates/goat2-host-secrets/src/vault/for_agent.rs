//! Atomic agent-initiated Vault save (`secret.set`, `secret.create`, `secret.rotate`) and delete
//! (`secret.delete`) operations.
//!
//! Every operation holds one vault lock (`dir_lock` + `core.hold()`) across index lookup, sealed
//! policy/kind/site verification, run-fence re-check, and commit, so display-index metadata loss
//! cannot weaken `NeverShare` and concurrent replacements cannot slip between check and write.

use goat2_contracts::{
    ManagedSecretEntry, SecretPlaintext, SecretScope, SecretSourceKind, VaultAgentAccessPolicy,
    VaultAuditAction,
};

use super::envelope::Format;
use super::items::{Identity, is_listed_by_name, is_never_shared, is_read_by_name};
use super::{
    Content, MAX_MANAGED_SECRETS, ManagedSecretsVault, NewEntry, SealedEntry, VaultError, blocking,
    managed_record, new_secret_id, records, saved_site, validate_domain, validate_name,
    validate_plaintext,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentSaveMode {
    Set,
    Create,
    Rotate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentSaveOutcome {
    Created,
    Rotated,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentVaultError<E> {
    Vault(VaultError),
    NeverShared,
    OtherSite,
    PartlyDeleted,
    Aborted(E),
}

impl<E> From<VaultError> for AgentVaultError<E> {
    fn from(error: VaultError) -> Self {
        Self::Vault(error)
    }
}

/// Deterministic match for the entry an agent addresses by name (same order as `list()` + `find()`).
fn find_listed_by_name_pos(entries: &[ManagedSecretEntry], name: &str) -> Option<usize> {
    entries
        .iter()
        .enumerate()
        .filter(|(_, e)| e.name.eq_ignore_ascii_case(name) && is_listed_by_name(e))
        .min_by(|(_, a), (_, b)| a.id.cmp(&b.id))
        .map(|(idx, _)| idx)
}

impl ManagedSecretsVault {
    pub(super) fn hydrate_live_fingerprints(&self) {
        let _dir_guard = self.dir_lock.lock().unwrap_or_else(|p| p.into_inner());
        let index = match self.read_index() {
            Ok(index) => index,
            Err(err) => {
                tracing::warn!(
                    kind = err.kind(),
                    "failed to read vault index while hydrating live egress fingerprints"
                );
                return;
            }
        };
        let mut failed_entries = 0usize;
        for entry in &index.entries {
            let record = managed_record(entry);
            if self.core.is_item(&record).unwrap_or(false) {
                match self.read_item(entry) {
                    Ok(item) => {
                        let vals = item.fingerprint_values();
                        crate::outbound_egress_guard::sync_vault_entry_fingerprints(
                            &self.dir, &entry.id, &vals,
                        );
                    }
                    Err(_) => failed_entries += 1,
                }
            } else {
                match self.core.open_record(&record) {
                    Ok(Some(raw)) => {
                        if let Ok(text) = std::str::from_utf8(raw.expose()) {
                            crate::outbound_egress_guard::sync_vault_entry_fingerprints(
                                &self.dir,
                                &entry.id,
                                &[text.trim()],
                            );
                        }
                    }
                    Ok(None) => {}
                    Err(_) => failed_entries += 1,
                }
            }
        }
        if failed_entries > 0 {
            tracing::warn!(
                failed_entries,
                "some vault entries could not be decrypted while hydrating live egress fingerprints"
            );
        } else {
            crate::outbound_egress_guard::mark_vault_dir_hydrated(&self.dir);
        }
    }

    pub(super) fn add_held_checked<E>(
        &self,
        held: &records::Held<'_>,
        new_entry: NewEntry,
        before_commit: impl FnOnce() -> Result<(), E>,
    ) -> Result<ManagedSecretEntry, AgentVaultError<E>> {
        let NewEntry {
            name,
            scope,
            domain,
            description,
            content,
        } = new_entry;
        let entry = ManagedSecretEntry {
            id: new_secret_id(),
            name,
            scope,
            domain,
            project_title: None,
            description,
            source: SecretSourceKind::LocalVault,
            provider_hint: None,
            created_at: goat2_engine_api::rfc3339_ms((self.clock)()),
            rotated_at: None,
            last_used_at: None,
            allow_cross_machine_auto_transfer: false,
            vault: match &content {
                Content::Value(_) => None,
                Content::Item(item) => Some(item.summary()),
            },
        };
        let new = match &content {
            Content::Value(_) => Identity::listed(&entry),
            Content::Item(item) => item.identity(),
        };
        let mut index = self.read_index()?;
        if index
            .entries
            .iter()
            .any(|e| new.clashes(&Identity::listed(e)))
        {
            return Err(VaultError::AlreadyExists.into());
        }
        if index.entries.len() >= MAX_MANAGED_SECRETS {
            return Err(VaultError::CapacityReached.into());
        }

        let mut unlocked = self.core.unlock_to_write(held)?;
        self.refuse_clash(&unlocked, &index.entries, &new)?;
        let plain;
        let (format, bytes) = match &content {
            Content::Value(value) => (Format::Value, value.as_str().as_bytes()),
            Content::Item(item) => {
                plain = item.to_plain()?;
                unlocked.allow_items()?;
                (Format::Item, plain.as_slice())
            }
        };
        before_commit().map_err(AgentVaultError::Aborted)?;
        let before = index.clone();
        index.entries.push(entry.clone());
        unlocked.replace_record(
            format,
            &managed_record(&entry),
            bytes,
            || self.write_index(&index),
            || self.put_index_back(&before),
        )?;
        match &content {
            Content::Value(value) => crate::outbound_egress_guard::sync_vault_entry_fingerprints(
                &self.dir,
                &entry.id,
                &[value.as_str().trim()],
            ),
            Content::Item(item) => {
                let vals = item.fingerprint_values();
                crate::outbound_egress_guard::sync_vault_entry_fingerprints(
                    &self.dir, &entry.id, &vals,
                );
            }
        }
        self.record_change(VaultAuditAction::Created, &entry.id);
        Ok(entry)
    }

    /// Atomically creates or rotates an agent-writable secret under a single vault lock,
    /// enforcing the authoritative sealed `NeverShare` policy, kind, name, and site.
    pub fn save_for_agent<E>(
        &self,
        name: &str,
        site: Option<&str>,
        value: SecretPlaintext,
        mode: AgentSaveMode,
        before_commit: impl Fn() -> Result<(), E>,
    ) -> Result<(AgentSaveOutcome, ManagedSecretEntry), AgentVaultError<E>> {
        let name = validate_name(name)?;
        let site = validate_domain(site)?;
        validate_plaintext(&value)?;
        let wanted_site = saved_site(site.as_deref());

        let _dir_guard = self.dir_lock.lock().unwrap_or_else(|p| p.into_inner());
        blocking(|| {
            let held = self.core.hold()?;
            before_commit().map_err(AgentVaultError::Aborted)?;
            let mut index = self.read_index()?;
            let Some(pos) = find_listed_by_name_pos(&index.entries, &name) else {
                if mode == AgentSaveMode::Rotate {
                    return Err(VaultError::NotFound.into());
                }
                let created = self.add_held_checked(
                    &held,
                    NewEntry {
                        name,
                        scope: SecretScope::Global,
                        domain: site,
                        description: None,
                        content: Content::Value(value),
                    },
                    before_commit,
                )?;
                return Ok((AgentSaveOutcome::Created, created));
            };

            let before = index.clone();
            let entry = &mut index.entries[pos];
            let record = managed_record(entry);
            let unlocked = self.core.unlock_to_write(&held)?;
            let plain;
            let (format, bytes, fp_vals): (Format, &[u8], Vec<String>) =
                match self.open_entry_sealed(&unlocked, entry)? {
                    SealedEntry::Item(mut item) => {
                        if item.access == Some(VaultAgentAccessPolicy::NeverShare) {
                            return Err(AgentVaultError::NeverShared);
                        }
                        if !is_read_by_name(&item.kind())
                            || matches!(item.access, Some(VaultAgentAccessPolicy::Unknown(_)))
                        {
                            return Err(VaultError::Refused.into());
                        }
                        if !item.name.eq_ignore_ascii_case(&name) {
                            return Err(VaultError::Storage.into());
                        }
                        if mode == AgentSaveMode::Create {
                            return Err(VaultError::AlreadyExists.into());
                        }
                        let saved_for = saved_site(item.domain.as_deref());
                        if wanted_site.is_some() && wanted_site != saved_for {
                            return Err(AgentVaultError::OtherSite);
                        }
                        before_commit().map_err(AgentVaultError::Aborted)?;
                        item.replace_value(value)?;
                        entry.domain.clone_from(&item.domain);
                        entry.vault = Some(item.summary());
                        let vals = item
                            .fingerprint_values()
                            .into_iter()
                            .map(str::to_owned)
                            .collect();
                        plain = item.to_plain()?;
                        (Format::Item, plain.as_slice(), vals)
                    }
                    SealedEntry::RawValue => {
                        if is_never_shared(entry) {
                            return Err(AgentVaultError::NeverShared);
                        }
                        if mode == AgentSaveMode::Create {
                            return Err(VaultError::AlreadyExists.into());
                        }
                        let saved_for = saved_site(entry.domain.as_deref());
                        if wanted_site.is_some() && wanted_site != saved_for {
                            return Err(AgentVaultError::OtherSite);
                        }
                        before_commit().map_err(AgentVaultError::Aborted)?;
                        (
                            Format::Value,
                            value.as_str().as_bytes(),
                            vec![value.as_str().trim().to_owned()],
                        )
                    }
                };
            entry.rotated_at = Some(goat2_engine_api::rfc3339_ms((self.clock)()));
            let updated = entry.clone();
            unlocked.replace_record(
                format,
                &record,
                bytes,
                || self.write_index(&index),
                || self.put_index_back(&before),
            )?;
            let fp_refs: Vec<&str> = fp_vals.iter().map(String::as_str).collect();
            crate::outbound_egress_guard::sync_vault_entry_fingerprints(
                &self.dir,
                &updated.id,
                &fp_refs,
            );
            self.record_change(VaultAuditAction::Changed, &updated.id);
            Ok((AgentSaveOutcome::Rotated, updated))
        })
    }

    /// Atomically verifies the authoritative sealed policy/kind and deletes an agent-deletable
    /// secret under a single vault lock (no intermediate overwrite or second lock acquisition).
    pub fn delete_for_agent<E>(
        &self,
        name: &str,
        before_commit: impl Fn() -> Result<(), E>,
    ) -> Result<ManagedSecretEntry, AgentVaultError<E>> {
        let name = validate_name(name)?;

        let _dir_guard = self.dir_lock.lock().unwrap_or_else(|p| p.into_inner());
        blocking(|| {
            let held = self.core.hold()?;
            before_commit().map_err(AgentVaultError::Aborted)?;
            let mut index = self.read_index()?;
            let pos = find_listed_by_name_pos(&index.entries, &name).ok_or(VaultError::NotFound)?;
            let entry = &index.entries[pos];
            let record = managed_record(entry);
            let unlocked = self.core.unlock_to_write(&held)?;
            match self.open_entry_sealed(&unlocked, entry)? {
                SealedEntry::Item(item) => {
                    if item.access == Some(VaultAgentAccessPolicy::NeverShare) {
                        return Err(AgentVaultError::NeverShared);
                    }
                    if !is_read_by_name(&item.kind())
                        || matches!(item.access, Some(VaultAgentAccessPolicy::Unknown(_)))
                    {
                        return Err(VaultError::Refused.into());
                    }
                    if !item.name.eq_ignore_ascii_case(&name) {
                        return Err(VaultError::Storage.into());
                    }
                }
                SealedEntry::RawValue => {
                    if is_never_shared(entry) {
                        return Err(AgentVaultError::NeverShared);
                    }
                }
            }
            before_commit().map_err(AgentVaultError::Aborted)?;
            self.core.remove(&held, &record)?;
            let removed = index.entries.remove(pos);
            if self.write_index(&index).is_err() {
                return Err(AgentVaultError::PartlyDeleted);
            }
            if unlocked.commit_generation().is_err() {
                tracing::warn!(
                    "a secret was removed, but an older copy of the vault could still bring it back"
                );
            }
            crate::outbound_egress_guard::remove_vault_entry_fingerprint(&self.dir, &removed.id);
            self.record_change(VaultAuditAction::Deleted, &removed.id);
            Ok(removed)
        })
    }
}

#[cfg(test)]
#[path = "for_agent_tests.rs"]
mod tests;
