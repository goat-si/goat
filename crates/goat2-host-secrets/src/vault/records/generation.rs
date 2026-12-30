//! Noticing an older copy of the vault folder, and master keys nothing names.
//!
//! Every committed change gives the vault the next generation. The folder names it in `vault-generation.sealed`, and a
//! counter outside the folder repeats it: an entry beside the master key, or a file for a headless backend. The folder's
//! files are durable before the counter advances, so the counter is never ahead of an intact folder:
//!
//! - The file is behind the counter, or gone while the counter is not 0: somebody put an older copy back. Refused.
//! - The file is ahead: a crash came between the two steps. The next change brings the counter along.
//! - A counter that cannot be read, or holds anything else, is refused. No counter counts as 0 only once the active key
//!   was read again from the same place, which shows that the place answers.
//!
//! A process asks for the counter on its first use of the vault and before every change. Its reads in between compare with
//! the highest generation it has seen, so a keychain that locks later does not take the vault away.
//!
//! Not noticed:
//! - one older record, or the state file from before the first item, put back while the rest of the folder stays
//! - an older copy opened at another path: the counter belongs to the folder, so that a copied or moved data folder goes on
//! - for a headless backend, an older copy of the whole data folder, because the counter lies there too
//! - changes by an older GOAT, and a removal while the key store does not answer: neither advances the generation
//! - a copy from before the vault was sealed: it has no state, so its plaintext is sealed into a new vault
//!
//! A key that is about to be made is named in an entry ending in `~staging` first. A crash before the state names the key
//! would otherwise leave it in the keyring for good. It leaves that list once a durable state names it and before anything
//! is sealed under it, so a key still on the list protects nothing. Listed keys are deleted after the next committed change.

use sha2::{Digest as _, Sha256};

use super::*;
use crate::keyring::{Note, NoteKeychain, StagedKey};

pub(crate) const GENERATION_FILE: &str = "vault-generation.sealed";

fn refused(why: &'static str) -> VaultError {
    tracing::warn!(why, "the secret vault is refused");
    VaultError::Unavailable
}

impl VaultState {
    fn generation_binding(&self) -> Binding<'_> {
        Binding {
            vault_id: &self.vault_id,
            secret_id: "vault-generation",
            kind: "vault-generation",
            origin: "",
        }
    }

    fn names_key(&self, key: &StagedKey) -> bool {
        key.vault_id == self.vault_id
            && std::iter::once(&self.active)
                .chain(&self.retiring)
                .any(|named| named.key_id == key.key_id)
    }
}

impl VaultCore {
    /// The same for every handle on this folder, and another for a copy of it.
    fn folder_id(&self) -> String {
        let folder = folder_key(&self.dir);
        let digest = Sha256::digest(folder.as_os_str().as_encoded_bytes());
        digest[..16].iter().map(|b| format!("{b:02x}")).collect()
    }

    fn staging_name(&self) -> String {
        format!("{}~staging", self.folder_id())
    }

    fn staging_note<'n>(&'n self, name: &'n str) -> Note<'n> {
        Note {
            dir: &self.dir,
            name,
            keychain: NoteKeychain::Usable,
        }
    }

    /// Lists a key before it is made, or before the state forgets it.
    pub(super) fn stage_key(&self, key: StagedKey) -> Result<(), VaultError> {
        if self.is_ephemeral() {
            return Ok(());
        }
        let name = self.staging_name();
        let note = self.staging_note(&name);
        let mut keys = self.keys.staged(note)?;
        keys.push(key);
        self.keys.write_staged(note, &keys)?;
        self.keys.staging_changed(&name);
        Ok(())
    }

    /// Counts a removal, which needs no key itself: without a usable key store the removal stands and is not counted.
    pub(crate) fn count_removal(&self, _held: &Held<'_>) {
        let counted = blocking(|| match self.unlock(false)? {
            // Checked first, so that a removal never makes an older copy pass for the current one.
            Some(unlocked) => {
                unlocked.begin_change()?;
                unlocked.commit_generation()
            }
            None => Ok(()),
        });
        if counted.is_err() {
            tracing::warn!(
                "a secret was removed, but an older copy of the vault could still bring it back"
            );
        }
    }
}

impl Unlocked<'_> {
    fn counter_name(&self) -> String {
        let (vault, folder) = (&self.state.vault_id, self.core.folder_id());
        format!("{vault}-{folder}-generation")
    }

    fn counter_beside<'n>(&'n self, name: &'n str, key: &EpochKey) -> Note<'n> {
        Note {
            dir: &self.core.dir,
            name,
            keychain: NoteKeychain::Of(key.keychain_tier),
        }
    }

    fn folder_generation(&self) -> Result<u64, VaultError> {
        let Some(sealed) = self.core.files.read(GENERATION_FILE)? else {
            return Ok(0);
        };
        let opened = envelope::epoch_of(&sealed)
            .ok()
            .and_then(|epoch| self.key(epoch).ok())
            .and_then(|key| envelope::open(key, &self.state.generation_binding(), &sealed).ok())
            .ok_or_else(|| refused("its generation file does not open"))?;
        <[u8; 8]>::try_from(opened.expose().as_slice())
            .map(u64::from_be_bytes)
            .map_err(|_| refused("its generation file is damaged"))
    }

    /// Refuses an older copy of the folder. Asks the key store only when this process has not seen this vault yet.
    pub(super) fn check_generation(&self) -> Result<(), VaultError> {
        if self.core.is_ephemeral() {
            return Ok(());
        }
        let name = self.counter_name();
        let folder = self.folder_generation()?;
        let expected = match self.core.keys.seen_generation(&name) {
            Some(seen) => seen,
            None => self.counted_generation(&name)?,
        };
        self.accept(&name, folder, expected)
    }

    /// Call before a change. Always asks the key store, so a locked keychain refuses the change while nothing has changed
    /// yet, and takes the active key off the staging list.
    pub(super) fn begin_change(&self) -> Result<(), VaultError> {
        if self.core.is_ephemeral() {
            return Ok(());
        }
        let name = self.counter_name();
        let folder = self.folder_generation()?;
        let seen = self.core.keys.seen_generation(&name).unwrap_or(0);
        let expected = self.counted_generation(&name)?.max(seen);
        self.accept(&name, folder, expected)?;
        self.unstage_named_keys()
    }

    fn accept(&self, name: &str, folder: u64, expected: u64) -> Result<(), VaultError> {
        if folder < expected {
            return Err(refused("its folder is an older copy"));
        }
        self.core.keys.saw_generation(name, folder);
        Ok(())
    }

    fn counted_generation(&self, name: &str) -> Result<u64, VaultError> {
        let (keys, active) = (&self.core.keys, &self.state.active);
        let mut counted = keys.load_counter(self.counter_beside(name, active))?;
        // A rotation can move the key to another keychain. Until it ends, the counter may still be beside the old key.
        if let Some(old) = &self.state.retiring
            && old.keychain_tier != active.keychain_tier
        {
            counted = counted.max(keys.load_counter(self.counter_beside(name, old))?);
        }
        if let Some(counted) = counted {
            return Ok(counted);
        }
        let slot = self
            .core
            .slot(&self.state.vault_id, active.epoch, &active.key_id);
        keys.prove_readable(slot, active.keychain_tier, &self.active)?;
        Ok(0)
    }

    /// Ends a change whose files are durable: the next generation in the folder, durable too, then in the counter. After an
    /// error the generation file stays as it is: a counter that was written late must not end up ahead of it.
    pub(crate) fn commit_generation(&self) -> Result<(), VaultError> {
        if self.core.is_ephemeral() {
            return Ok(());
        }
        let name = self.counter_name();
        let seen = self.core.keys.seen_generation(&name).unwrap_or(0);
        let next = self
            .folder_generation()?
            .max(seen)
            .checked_add(1)
            .ok_or(VaultError::Storage)?;
        let sealed = envelope::seal(
            &self.active,
            self.state.active.epoch,
            &self.state.generation_binding(),
            &next.to_be_bytes(),
        )
        .map_err(|_| VaultError::Storage)?;
        self.core.files.write(GENERATION_FILE, &sealed)?;
        migration::crash_point("generation-written")?;
        let counter = self.counter_beside(&name, &self.state.active);
        self.core.keys.store_counter(counter, next)?;
        self.core.keys.saw_generation(&name, next);
        migration::crash_point("generation-counted")?;
        let _ = self.delete_unnamed_keys();
        Ok(())
    }

    /// Takes every key the durable state names off the staging list. Call before sealing anything under such a key.
    pub(super) fn unstage_named_keys(&self) -> Result<(), VaultError> {
        let name = self.core.staging_name();
        if self.core.is_ephemeral() || self.staging_is_quiet(&name) {
            return Ok(());
        }
        let note = self.core.staging_note(&name);
        let listed = self.core.keys.staged(note)?;
        let mut unnamed = listed.clone();
        unnamed.retain(|key| !self.state.names_key(key));
        if unnamed.len() != listed.len() {
            self.core.keys.write_staged(note, &unnamed)?;
        }
        if unnamed.is_empty() {
            self.quiet_staging(&name);
        }
        Ok(())
    }

    /// Deletes the staged keys. Call only after a committed change. What cannot be deleted stays listed, for the first
    /// change of a later process. Says whether none is left.
    pub(super) fn delete_unnamed_keys(&self) -> bool {
        let name = self.core.staging_name();
        if self.core.is_ephemeral() || self.staging_is_quiet(&name) {
            return true;
        }
        let deleted = self.try_to_delete_unnamed_keys(&name).is_ok();
        if !deleted {
            tracing::warn!("unnamed secret vault keys could not be deleted yet");
        }
        self.quiet_staging(&name);
        deleted
    }

    fn staging_is_quiet(&self, name: &str) -> bool {
        let active = &self.state.active.key_id;
        self.core.keys.staging_is_quiet(name, active)
    }

    fn quiet_staging(&self, name: &str) {
        let active = &self.state.active.key_id;
        self.core.keys.quiet_staging(name, active);
    }

    fn try_to_delete_unnamed_keys(&self, name: &str) -> Result<(), VaultError> {
        // What counts is the state on disk, not this process's idea of it.
        let durable = self.core.read_state()?.ok_or(VaultError::Unavailable)?;
        let note = self.core.staging_note(name);
        let listed = self.core.keys.staged(note)?;
        let mut left = listed.clone();
        left.retain(|key| {
            !durable.names_key(key) && self.core.keys.delete_staged(&self.core.dir, key).is_err()
        });
        if left.len() != listed.len() {
            self.core.keys.write_staged(note, &left)?;
        }
        if left.is_empty() {
            Ok(())
        } else {
            Err(VaultError::Unavailable)
        }
    }

    /// Drops the counter beside a key that is gone, when the active key is in another keychain.
    pub(super) fn drop_counter_beside(&self, old: &EpochKey) {
        if old.keychain_tier == self.state.active.keychain_tier {
            return;
        }
        let name = self.counter_name();
        let note = self.counter_beside(&name, old);
        if self.core.keys.delete_note(note).is_err() {
            tracing::warn!("a secret vault counter that is no longer used could not be deleted");
        }
    }
}

#[cfg(test)]
#[path = "generation_tests.rs"]
mod tests;
