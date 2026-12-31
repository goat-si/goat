//! Moving secrets from plaintext files into the sealed vault, and from one master key to the next.
//!
//! Both can be cut off at any point and are finished by the next operation on the vault.
//!
//! Plaintext: for each file, seal it, open the result, write it durably, note it in
//! `vault-migration.journal`, then delete the plaintext. Until a record is in the journal its
//! plaintext is the source and is sealed again; after that a different plaintext is somebody
//! else's and is left alone and never read. The seal key of the MCP OAuth records keeps its value,
//! so those records stay readable.
//!
//! Keys: the new key is stored, then named active in the state with the old one beside it, then
//! each record is sealed again. An envelope names its key's epoch, so records under either key open
//! all the way through. The old key goes last.

use std::collections::HashSet;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use goat2_contracts::ManagedSecretEntry;

use crate::mcp_oauth_store::MCP_OAUTH_KEY_NAME;
use crate::store::{FileSecretStore, SecretStore as _, read_value};
use crate::vault::envelope::Format;
use crate::vault::records::{
    MigrationState, Plaintext, RecordRef, Unlocked, folder_names, remove_if_present,
};
use crate::vault::{VALUE_KEY_PREFIX, VaultError, normalized_binding_origin, read_index_entries};

const JOURNAL_FILE: &str = "vault-migration.journal";
const PLAINTEXT_SUFFIX: &str = ".bin";
/// Values whose metadata is gone (a crash between two writes of an old version) keep their bytes
/// under this name.
const ORPHAN_PREFIX: &str = "orphan-";

pub(crate) fn plaintext_path(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}{PLAINTEXT_SUFFIX}"))
}

/// The plaintext files the vault takes over: managed secrets and the MCP OAuth seal key.
pub(crate) fn plaintext_names(dir: &Path) -> Result<Vec<String>, VaultError> {
    let mut names: Vec<String> = folder_names(dir)?
        .iter()
        .filter_map(|file| file.strip_suffix(PLAINTEXT_SUFFIX))
        .filter(|name| *name == MCP_OAUTH_KEY_NAME || name.starts_with(VALUE_KEY_PREFIX))
        .map(str::to_owned)
        .collect();
    names.sort();
    Ok(names)
}

/// Deletes a plaintext file and every temporary copy of it.
pub(crate) fn remove_plaintext(dir: &Path, name: &str) -> Result<(), VaultError> {
    if name.starts_with(ORPHAN_PREFIX) {
        return Ok(());
    }
    FileSecretStore::open(dir)
        .and_then(|store| store.remove(name))
        .map_err(|_| VaultError::Storage)
}

pub(crate) fn managed_record(entry: &ManagedSecretEntry) -> RecordRef {
    let scope = serde_json::to_value(entry.scope)
        .ok()
        .and_then(|scope| scope.as_str().map(str::to_owned))
        .unwrap_or_default();
    RecordRef {
        name: format!("{VALUE_KEY_PREFIX}{}", entry.id),
        secret_id: entry.id.clone(),
        kind: format!("managed-secret:{scope}"),
        origin: normalized_binding_origin(entry.domain.as_deref()),
    }
}

pub(crate) fn oauth_key_record() -> RecordRef {
    RecordRef {
        name: MCP_OAUTH_KEY_NAME.into(),
        secret_id: MCP_OAUTH_KEY_NAME.into(),
        kind: MCP_OAUTH_KEY_NAME.into(),
        origin: String::new(),
    }
}

fn orphan_record(plaintext_name: &str) -> RecordRef {
    RecordRef {
        name: format!("{ORPHAN_PREFIX}{plaintext_name}"),
        secret_id: plaintext_name.into(),
        kind: "managed-secret:orphan".into(),
        origin: String::new(),
    }
}

/// The record a plaintext file becomes.
fn record_for_plaintext(name: &str, entries: &[ManagedSecretEntry]) -> RecordRef {
    if name == MCP_OAUTH_KEY_NAME {
        return oauth_key_record();
    }
    entries
        .iter()
        .map(managed_record)
        .find(|record| record.name == name)
        .unwrap_or_else(|| orphan_record(name))
}

/// The record a sealed file is; `None` for one nothing names.
pub(crate) fn record_for_sealed(name: &str, entries: &[ManagedSecretEntry]) -> Option<RecordRef> {
    if let Some(plaintext) = name.strip_prefix(ORPHAN_PREFIX) {
        return Some(orphan_record(plaintext));
    }
    Some(record_for_plaintext(name, entries)).filter(|record| record.name == name)
}

/// Record names whose sealed form is durable. Only complete lines count.
fn read_journal(dir: &Path) -> Result<HashSet<String>, VaultError> {
    let bytes = read_value(&dir.join(JOURNAL_FILE))
        .map_err(|_| VaultError::Storage)?
        .unwrap_or_default();
    let text = String::from_utf8_lossy(&bytes);
    let complete = text.rfind('\n').map_or("", |end| &text[..end]);
    Ok(complete.lines().map(str::to_owned).collect())
}

fn note_in_journal(dir: &Path, name: &str) -> Result<(), VaultError> {
    let path = dir.join(JOURNAL_FILE);
    // A torn last line gets its own line end first, so it can never join this name.
    let torn = read_value(&path)
        .map_err(|_| VaultError::Storage)?
        .is_some_and(|bytes| !bytes.is_empty() && !bytes.ends_with(b"\n"));
    let line = format!("{}{name}\n", if torn { "\n" } else { "" });
    let mut file = goat2_engine_api::private_fs::open_private_append(&path)
        .map_err(|_| VaultError::Storage)?;
    file.write_all(line.as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(|_| VaultError::Storage)
}

/// Seals every plaintext file and marks the migration complete.
pub(crate) fn seal_plaintext(vault: &mut Unlocked<'_>) -> Result<(), VaultError> {
    let dir = vault.core.dir().to_path_buf();
    let names = plaintext_names(&dir)?;
    let entries = read_index_entries(&dir)?;
    let journal = read_journal(&dir)?;
    for name in &names {
        let record = record_for_plaintext(name, &entries);
        seal_one(vault, &dir, name, &record, journal.contains(name))?;
    }
    vault.state.migration = MigrationState::Complete;
    vault.write_state()?;
    crash_point("migration-complete")?;
    remove_if_present(&dir.join(JOURNAL_FILE))?;
    vault.commit_generation()?;
    tracing::info!(records = names.len(), "plaintext secrets were sealed");
    Ok(())
}

fn seal_one(
    vault: &Unlocked<'_>,
    dir: &Path,
    name: &str,
    record: &RecordRef,
    journaled: bool,
) -> Result<(), VaultError> {
    let Some(plain) = read_value(&plaintext_path(dir, name)).map_err(|_| VaultError::Storage)?
    else {
        return Ok(());
    };
    let plain = Plaintext::new(plain);
    // A sealed copy that cannot be read now is an error, not a different value: try again later.
    let sealed = vault.sealed_bytes(&record.name)?;
    let same = sealed.as_ref().is_some_and(|sealed| {
        vault
            .open_sealed_bytes(Format::Value, record, sealed)
            .is_ok_and(|value| value.expose() == &*plain)
    });
    if !same {
        if journaled && sealed.is_some() {
            tracing::warn!(
                record = record.name,
                "a plaintext secret changed after it was sealed; it is not used"
            );
            return Ok(());
        }
        vault.seal_record(Format::Value, record, &plain)?;
    }
    crash_point("record-sealed")?;
    note_in_journal(dir, name)?;
    crash_point("record-journaled")?;
    remove_plaintext(dir, name)?;
    crash_point("plaintext-removed")
}

/// Refuses a rotation while `names` holds a managed value the index does not list: the index may
/// have been lost and made again, and then the value is still somebody's.
pub(crate) fn refuse_unlisted_values(dir: &Path, names: &[String]) -> Result<(), VaultError> {
    let entries = read_index_entries(dir)?;
    let unlisted = names
        .iter()
        .filter(|name| name.starts_with(VALUE_KEY_PREFIX))
        .filter(|name| record_for_sealed(name, &entries).is_none())
        .count();
    if unlisted > 0 {
        tracing::warn!(
            unlisted,
            "sealed secrets are missing from the metadata index; the master key is not rotated"
        );
        return Err(VaultError::UnlistedValues);
    }
    Ok(())
}

pub(crate) fn start_rotation(vault: &mut Unlocked<'_>) -> Result<(), VaultError> {
    if vault.state.retiring.is_some() {
        // A record that does not open still needs the previous key.
        return Err(VaultError::Storage);
    }
    vault.activate_next_key()
}

/// Seals what is still under the retiring key again, then deletes that key. A record that does not
/// open or that the index does not list keeps it: the damage may be to the metadata, and then the
/// record can still be saved.
pub(crate) fn finish_rotation(vault: &mut Unlocked<'_>) -> Result<(), VaultError> {
    let entries = read_index_entries(vault.core.dir())?;
    let active = vault.state.active.epoch;
    let mut kept = 0usize;
    for name in vault.record_names()? {
        if vault.record_epoch(&name)? == Some(active) {
            continue;
        }
        let Some(record) = record_for_sealed(&name, &entries) else {
            // A newer version's record, or a managed value the index does not list. The index may
            // have been lost and made again, so the value stays, with its key.
            kept += 1;
            continue;
        };
        // An item stays an item. Its content is not read, so one from a newer GOAT moves too.
        let format = vault
            .sealed_bytes(&name)?
            .and_then(|sealed| Format::of(&sealed).ok())
            .unwrap_or(Format::Value);
        match vault.open_sealed_record(format, &record) {
            Ok(Some(value)) => vault.seal_record(format, &record, value.expose())?,
            Ok(None) => {}
            Err(_) => kept += 1,
        }
        crash_point("record-resealed")?;
    }
    if kept > 0 {
        tracing::warn!(
            kept,
            "sealed secrets do not open or are not in the metadata index; the previous key is kept"
        );
        return Ok(());
    }
    vault.drop_retiring_key()
}

/// Tests stop the vault here as a crash would; otherwise nothing.
#[cfg(not(test))]
pub(crate) fn crash_point(_name: &'static str) -> Result<(), VaultError> {
    Ok(())
}

#[cfg(test)]
pub(crate) use tests::{crash_point, stop_at};

#[cfg(test)]
#[path = "migration_tests.rs"]
mod tests;
