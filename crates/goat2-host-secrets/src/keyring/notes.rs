//! The entries beside a vault's keys: its generation counter and the list of staged keys.

use super::*;

/// Which keychain a [Note] is in. Only macOS has more than one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NoteKeychain {
    /// The one that holds this key, as the vault's state records it.
    Of(Option<KeychainTier>),
    /// Whichever this build can use. For an entry that is older than the key it is about.
    Usable,
}

/// A small entry beside the keys that is no secret: the vault's generation counter, or the names of staged keys.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Note<'a> {
    /// The vault's folder.
    pub dir: &'a Path,
    pub name: &'a str,
    pub keychain: NoteKeychain,
}

/// A master key that no durable state names: about to be made, or no longer needed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StagedKey {
    pub vault_id: String,
    pub epoch: u64,
    pub key_id: String,
    /// Where the key is, once that is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keychain_tier: Option<KeychainTier>,
}

const COUNTER_MAGIC: &[u8; 8] = b"GOATGEN1";
/// A Windows credential holds 2560 bytes. More interrupted keys than this in a row do not happen.
const MAX_STAGED_KEYS: usize = 12;

impl VaultKeys {
    /// Deletes a staged key, from every keychain when nobody noted which one took it.
    pub(crate) fn delete_staged(
        &self,
        dir: &Path,
        key: &StagedKey,
    ) -> Result<(), KeyStoreUnavailable> {
        let slot = KeySlot {
            dir,
            vault_id: &key.vault_id,
            epoch: key.epoch,
            key_id: &key.key_id,
        };
        if key.keychain_tier.is_some() {
            return self.delete(slot, key.keychain_tier);
        }
        self.loaded().remove(slot.key_id);
        self.record_result(self.store.delete_everywhere(slot))
    }

    /// Reads the key again from its place, past the copy in memory. Proves that the place answers, so that an entry it does
    /// not have is really missing.
    pub(crate) fn prove_readable(
        &self,
        slot: KeySlot<'_>,
        tier: Option<KeychainTier>,
        key: &VaultMasterKey,
    ) -> Result<(), KeyStoreUnavailable> {
        let same = self
            .record_result(self.store.load(slot, tier))?
            .is_some_and(|found| found.same_as(key));
        if same {
            return Ok(());
        }
        self.record_result(Err(KeyStoreUnavailable::unavailable()))
    }

    /// The counter under this name; None when there is none. Anything but a counter is refused.
    pub(crate) fn load_counter(&self, note: Note<'_>) -> Result<Option<u64>, KeyStoreUnavailable> {
        let Some(bytes) = self.record_result(self.store.load_note(note))? else {
            return Ok(None);
        };
        let counter = bytes
            .strip_prefix(COUNTER_MAGIC)
            .and_then(|rest| <[u8; 8]>::try_from(rest).ok())
            .map(u64::from_be_bytes);
        if counter.is_none() {
            tracing::warn!("the secret vault's generation counter is damaged");
            return self.record_result(Err(KeyStoreUnavailable::unavailable()));
        }
        Ok(counter)
    }

    pub(crate) fn store_counter(
        &self,
        note: Note<'_>,
        generation: u64,
    ) -> Result<(), KeyStoreUnavailable> {
        let mut bytes = COUNTER_MAGIC.to_vec();
        bytes.extend_from_slice(&generation.to_be_bytes());
        self.record_result(self.store.store_note(note, &bytes))
    }

    pub(crate) fn delete_note(&self, note: Note<'_>) -> Result<(), KeyStoreUnavailable> {
        self.record_result(self.store.delete_note(note))
    }

    pub(crate) fn seen_generation(&self, counter: &str) -> Option<u64> {
        let seen = self.generations.lock().unwrap_or_else(|p| p.into_inner());
        seen.get(counter).copied()
    }

    pub(crate) fn saw_generation(&self, counter: &str, generation: u64) {
        let mut seen = self.generations.lock().unwrap_or_else(|p| p.into_inner());
        let highest = seen.entry(counter.to_owned()).or_default();
        *highest = generation.max(*highest);
    }

    /// The staged keys. An entry that does not read as a list names no key that could be deleted, so it counts as empty.
    pub(crate) fn staged(&self, note: Note<'_>) -> Result<Vec<StagedKey>, KeyStoreUnavailable> {
        let Some(bytes) = self.record_result(self.store.load_note(note))? else {
            return Ok(Vec::new());
        };
        let mut keys: Vec<StagedKey> = serde_json::from_slice(&bytes).unwrap_or_else(|_| {
            tracing::warn!("the list of unnamed secret vault keys is damaged");
            Vec::new()
        });
        // Under some backends these ids name a file.
        keys.retain(|key| is_plain_id(&key.key_id) && is_plain_id(&key.vault_id));
        Ok(keys)
    }

    pub(crate) fn write_staged(
        &self,
        note: Note<'_>,
        keys: &[StagedKey],
    ) -> Result<(), KeyStoreUnavailable> {
        if keys.is_empty() {
            return self.delete_note(note);
        }
        if keys.len() > MAX_STAGED_KEYS {
            tracing::warn!("too many unnamed secret vault keys; the oldest is no longer tracked");
        }
        let newest = &keys[keys.len().saturating_sub(MAX_STAGED_KEYS)..];
        let bytes = serde_json::to_vec(newest).map_err(|_| KeyStoreUnavailable::unavailable())?;
        self.record_result(self.store.store_note(note, &bytes))
    }

    /// Whether the entry was dealt with while this key was active. Another process may have changed the key since.
    pub(crate) fn staging_is_quiet(&self, name: &str, active_key: &str) -> bool {
        let quiet = self.quiet_staging.lock().unwrap_or_else(|p| p.into_inner());
        quiet.get(name).is_some_and(|key| key == active_key)
    }

    pub(crate) fn quiet_staging(&self, name: &str, active_key: &str) {
        let mut quiet = self.quiet_staging.lock().unwrap_or_else(|p| p.into_inner());
        quiet.insert(name.to_owned(), active_key.to_owned());
    }

    pub(crate) fn staging_changed(&self, name: &str) {
        let mut quiet = self.quiet_staging.lock().unwrap_or_else(|p| p.into_inner());
        quiet.remove(name);
    }
}

/// An id this vault makes: 32 lower-case hex digits.
pub(crate) fn is_plain_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}
