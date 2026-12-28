//! Vault keys for a host without a keyring: a random master key, sealed under a key the person
//! configured (a passphrase through Argon2id, or 32 bytes from the environment), in
//! `vault-key-<epoch>-<key id>.wrapped` beside the vault.
//!
//! ```text
//! "GOATKEY1" | method u8 | memory KiB u32 | passes u32 | lanes u32 | salt [16] | envelope
//! ```
//! Everything before the envelope is part of its additional data. Only the parameters below are
//! accepted, so a changed file cannot make the derivation weaker.
//!
//! The entries a keyring would hold beside the key ([Note]) are files in `<data dir>/secret-files/`: outside the vault's
//! folder, so that an older copy of that folder does not bring them along, and closed to a sandboxed agent like the vault.

use std::path::{Path, PathBuf};

use argon2::{Algorithm, Argon2, Params, Version};
use goat2_contracts::{HostSecret, KeychainTier, VaultBackendKind};
use ring::rand::{SecureRandom, SystemRandom};
use zeroize::Zeroizing;

use crate::keyring::{KeySlot, KeyStore, KeyStoreUnavailable, Note, VaultMasterKey};
use crate::requests::TURN_FILES_FOLDER;
use crate::store::{read_value, write_verified};
use crate::vault::envelope::{self, Binding};

const MAGIC: &[u8; 8] = b"GOATKEY1";
const SALT_LEN: usize = 16;
const HEADER_LEN: usize = MAGIC.len() + 1 + 12 + SALT_LEN;
const METHOD_ENV_KEY: u8 = 0;
const METHOD_ARGON2ID: u8 = 1;
/// Argon2id v1.3: 64 MiB, three passes, one lane (RFC 9106's second recommendation has the same
/// memory and passes).
const ARGON2_MEMORY_KIB: u32 = 64 * 1024;
const ARGON2_PASSES: u32 = 3;
const ARGON2_LANES: u32 = 1;

enum Configured {
    Passphrase(HostSecret<String>),
    Key(HostSecret<[u8; 32]>),
}

pub(crate) struct WrappedKeyStore(Configured);

impl WrappedKeyStore {
    pub(crate) fn passphrase(passphrase: HostSecret<String>) -> Self {
        Self(Configured::Passphrase(passphrase))
    }

    pub(crate) fn env_key(key: HostSecret<[u8; 32]>) -> Self {
        Self(Configured::Key(key))
    }

    /// The method and parameters this store writes and accepts.
    fn header_start(&self) -> Vec<u8> {
        let (method, params) = match &self.0 {
            Configured::Passphrase(_) => (
                METHOD_ARGON2ID,
                [ARGON2_MEMORY_KIB, ARGON2_PASSES, ARGON2_LANES],
            ),
            Configured::Key(_) => (METHOD_ENV_KEY, [0; 3]),
        };
        let mut out = Vec::with_capacity(HEADER_LEN);
        out.extend_from_slice(MAGIC);
        out.push(method);
        for param in params {
            out.extend_from_slice(&param.to_be_bytes());
        }
        out
    }

    fn wrapping_key(&self, salt: &[u8]) -> Result<VaultMasterKey, KeyStoreUnavailable> {
        let mut key = Zeroizing::new([0u8; 32]);
        match &self.0 {
            Configured::Key(configured) => key.copy_from_slice(configured.expose()),
            Configured::Passphrase(passphrase) => {
                let params = Params::new(ARGON2_MEMORY_KIB, ARGON2_PASSES, ARGON2_LANES, Some(32))
                    .map_err(|_| KeyStoreUnavailable::unavailable())?;
                Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
                    .hash_password_into(passphrase.expose().as_bytes(), salt, key.as_mut())
                    .map_err(|_| KeyStoreUnavailable::unavailable())?;
            }
        }
        VaultMasterKey::from_bytes(&mut key).ok_or_else(KeyStoreUnavailable::unavailable)
    }

    /// The key file, when it is one this store could have written for this slot.
    fn read(&self, slot: KeySlot<'_>) -> Result<Option<Vec<u8>>, KeyStoreUnavailable> {
        let Some(file) = read_value(&path(slot)).map_err(|_| KeyStoreUnavailable::unavailable())?
        else {
            return Ok(None);
        };
        let whole = file.len() >= HEADER_LEN && file.starts_with(&self.header_start());
        if !whole || envelope::epoch_of(&file[HEADER_LEN..]) != Ok(slot.epoch) {
            return Err(KeyStoreUnavailable::unavailable());
        }
        Ok(Some(file))
    }

    /// The key in a file [Self::read] returned; None when it was sealed under something else.
    fn unwrap_key(
        &self,
        slot: KeySlot<'_>,
        file: &[u8],
    ) -> Result<Option<VaultMasterKey>, KeyStoreUnavailable> {
        let (header, sealed) = file.split_at(HEADER_LEN);
        let wrapping = self.wrapping_key(&header[HEADER_LEN - SALT_LEN..])?;
        let Ok(key) = envelope::open(&wrapping, &binding(slot, &hex(header)), sealed) else {
            return Ok(None);
        };
        VaultMasterKey::from_slice(key.expose())
            .map(Some)
            .ok_or_else(KeyStoreUnavailable::unavailable)
    }

    /// Whether this passphrase or key opens the file in this slot. Reads that one file and changes nothing.
    pub(crate) fn opens(&self, slot: KeySlot<'_>) -> Result<bool, KeyStoreUnavailable> {
        let file = self
            .read(slot)?
            .ok_or_else(KeyStoreUnavailable::unavailable)?;
        Ok(self.unwrap_key(slot, &file)?.is_some())
    }
}

/// In a folder that is not called `secrets` nothing beside it is known to be GOAT's, so the note stays inside.
fn note_path(note: Note<'_>) -> PathBuf {
    let data_dir = note
        .dir
        .file_name()
        .filter(|name| *name == "secrets")
        .and_then(|_| note.dir.parent());
    let folder = data_dir.map_or_else(
        || note.dir.to_path_buf(),
        |data_dir| data_dir.join(TURN_FILES_FOLDER),
    );
    // A thread's folder there never begins with a dot.
    folder.join(format!(".{}.note", note.name))
}

fn remove_file(path: &Path) -> Result<(), KeyStoreUnavailable> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(KeyStoreUnavailable::unavailable()),
    }
}

fn path(slot: KeySlot<'_>) -> PathBuf {
    slot.dir
        .join(format!("vault-key-{}-{}.wrapped", slot.epoch, slot.key_id))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn binding<'a>(slot: KeySlot<'a>, header: &'a str) -> Binding<'a> {
    Binding {
        vault_id: slot.vault_id,
        secret_id: "vault-master-key",
        kind: "vault-master-key",
        origin: header,
    }
}

impl KeyStore for WrappedKeyStore {
    fn kind(&self) -> VaultBackendKind {
        match &self.0 {
            Configured::Passphrase(_) => VaultBackendKind::PassphraseKdf,
            Configured::Key(_) => VaultBackendKind::EnvKey,
        }
    }

    fn load(
        &self,
        slot: KeySlot<'_>,
        _tier: Option<KeychainTier>,
    ) -> Result<Option<VaultMasterKey>, KeyStoreUnavailable> {
        let Some(file) = self.read(slot)? else {
            return Ok(None);
        };
        self.unwrap_key(slot, &file)?
            .map(Some)
            .ok_or_else(KeyStoreUnavailable::unavailable)
    }

    fn store(
        &self,
        slot: KeySlot<'_>,
        key: &VaultMasterKey,
    ) -> Result<Option<KeychainTier>, KeyStoreUnavailable> {
        let mut salt = [0u8; SALT_LEN];
        SystemRandom::new()
            .fill(&mut salt)
            .map_err(|_| KeyStoreUnavailable::unavailable())?;
        let mut file = self.header_start();
        file.extend_from_slice(&salt);
        let wrapping = self.wrapping_key(&salt)?;
        let sealed = envelope::seal(
            &wrapping,
            slot.epoch,
            &binding(slot, &hex(&file)),
            key.expose_master_key(),
        )
        .map_err(|_| KeyStoreUnavailable::unavailable())?;
        file.extend_from_slice(&sealed);
        write_verified(&path(slot), &file).map_err(|_| KeyStoreUnavailable::unavailable())?;
        Ok(None)
    }

    fn delete(
        &self,
        slot: KeySlot<'_>,
        _tier: Option<KeychainTier>,
    ) -> Result<(), KeyStoreUnavailable> {
        remove_file(&path(slot))
    }

    fn delete_everywhere(&self, slot: KeySlot<'_>) -> Result<(), KeyStoreUnavailable> {
        remove_file(&path(slot))
    }

    fn load_note(&self, note: Note<'_>) -> Result<Option<Zeroizing<Vec<u8>>>, KeyStoreUnavailable> {
        read_value(&note_path(note))
            .map(|bytes| bytes.map(Zeroizing::new))
            .map_err(|_| KeyStoreUnavailable::unavailable())
    }

    fn store_note(&self, note: Note<'_>, bytes: &[u8]) -> Result<(), KeyStoreUnavailable> {
        let path = note_path(note);
        path.parent()
            .map_or(Ok(()), goat2_engine_api::private_fs::create_private_dir_all)
            .and_then(|()| write_verified(&path, bytes))
            .map_err(|_| KeyStoreUnavailable::unavailable())
    }

    fn delete_note(&self, note: Note<'_>) -> Result<(), KeyStoreUnavailable> {
        remove_file(&note_path(note))
    }
}
