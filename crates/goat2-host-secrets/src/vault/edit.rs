//! Changes to what the Vault says about an entry. Its value stays.

use goat2_contracts::{ManagedSecretEntry, SecretMetadataPatch, VaultAuditAction};

use super::envelope::Format;
use super::items::{Identity, VaultItem, VaultPayload};
use super::{ManagedSecretsVault, VaultError, blocking, managed_record};
use super::{validate_description, validate_id, validate_name};

impl ManagedSecretsVault {
    /// Changes the name, description, kind, rule or other hosts of an entry. A raw value that gets a kind, a rule or hosts
    /// becomes a typed item, because only an item seals them. Only a person may ask for this: the rule decides what
    /// agents may do.
    pub fn update_metadata(
        &self,
        id: &str,
        patch: SecretMetadataPatch,
    ) -> Result<ManagedSecretEntry, VaultError> {
        let id = validate_id(id)?;
        let name = patch.name.as_deref().map(validate_name).transpose()?;
        let _dir_guard = self.dir_lock.lock().unwrap_or_else(|p| p.into_inner());
        blocking(|| {
            let held = self.core.hold()?;
            let mut index = self.read_index()?;
            let before = index.clone();
            let at = index.entries.iter().position(|entry| entry.id == id);
            let at = at.ok_or(VaultError::NotFound)?;
            let mut entry = index.entries[at].clone();
            if let Some(description) = &patch.description {
                entry.description = validate_description(Some(description))?;
            }
            let record = managed_record(&entry);
            // It may be a newer value of an older GOAT, and sealing the record again would delete it.
            self.core.refuse_plaintext_beside(&record)?;
            let mut unlocked = self.core.unlock_to_write(&held)?;
            let seals = patch.item_kind.is_some()
                || patch.agent_access.is_some()
                || patch.allowed_hosts.is_some();
            let item = if self.core.is_item(&record)? {
                let item = unlocked.open_item(&record)?;
                // Never a name that somebody put into the list.
                entry.name.clone_from(&item.name);
                Some(item)
            } else {
                let value = unlocked.open_sealed_record(Format::Value, &record)?;
                let value = value.ok_or(VaultError::NotFound)?;
                let value = std::str::from_utf8(value.expose()).map_err(|_| VaultError::Storage)?;
                seals.then(|| VaultItem {
                    name: entry.name.clone(),
                    domain: entry.domain.clone(),
                    access: None,
                    payload: VaultPayload::Secret(value.into()),
                })
            };
            if let Some(name) = name {
                entry.name = name;
            }
            let item = item
                .map(|mut item| {
                    item.name.clone_from(&entry.name);
                    if patch.allowed_hosts.as_ref().is_some_and(Vec::is_empty) {
                        item.set_allowed_hosts(Vec::new())?;
                    }
                    if let Some(kind) = patch.item_kind {
                        item = item.change_kind(&kind.into())?;
                    }
                    if let Some(hosts) = patch.allowed_hosts {
                        item.set_allowed_hosts(hosts)?;
                    }
                    if let Some(access) = patch.agent_access {
                        item.access = Some(access.into());
                    }
                    item.checked()
                })
                .transpose()?;
            let mut others = index.entries.clone();
            others.remove(at);
            let new = match &item {
                Some(item) => item.identity(),
                None => Identity::listed(&entry),
            };
            self.refuse_clash(&unlocked, &others, &new)?;
            if let Some(item) = &item {
                entry.vault = Some(item.summary());
            }
            index.entries[at] = entry.clone();
            match &item {
                Some(item) => {
                    unlocked.allow_items()?;
                    let was_item = self.core.is_item(&record)?;
                    let saved = unlocked.replace_record(
                        Format::Item,
                        &record,
                        item.to_plain()?.as_slice(),
                        || self.write_index(&index),
                        || self.put_index_back(&before),
                    );
                    // The first item of an entry stays after some errors.
                    if saved.is_err() && !was_item && self.core.is_item(&record)? {
                        self.record_change(VaultAuditAction::Changed, &entry.id);
                    }
                    saved?;
                }
                None => self.write_index(&index)?,
            }
            self.record_change(VaultAuditAction::Changed, &entry.id);
            Ok(entry)
        })
    }
}
