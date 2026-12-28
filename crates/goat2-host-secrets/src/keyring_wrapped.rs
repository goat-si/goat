//! Vault keys for a host without a keyring: a random master key, sealed under a key the person
//! configured (a passphrase through Argon2id, or 32 bytes from the environment), in
//! `vault-key-<epoch>-<key id>.wrapped` beside the vault.
//!
//! ```text
//! "GOATKEY1" | method u8 | memory KiB u32 | passes u32 | lanes u32 | salt [16] | envelope
//! ```
//! Everything before the envelope is part of its additional data. Only the parameters below are
//! accepted, so a changed file cannot make the derivation weaker.

use std::path::PathBuf;

use argon2::{Algorithm, Argon2, Params, Version};
use goat2_contracts::{HostSecret, KeychainTier, VaultBackendKind};
use ring::rand::{SecureRandom, SystemRandom};
use zeroize::Zeroizing;

use crate::keyring::{KeySlot, KeyStore, KeyStoreUnavailable, VaultMasterKey};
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
        let Some(file) = read_value(&path(slot)).map_err(|_| KeyStoreUnavailable::unavailable())?
        else {
            return Ok(None);
        };
        let start = self.header_start();
        if file.len() < HEADER_LEN || !file.starts_with(&start) {
            return Err(KeyStoreUnavailable::unavailable());
        }
        let (header, sealed) = file.split_at(HEADER_LEN);
        if envelope::epoch_of(sealed) != Ok(slot.epoch) {
            return Err(KeyStoreUnavailable::unavailable());
        }
        let wrapping = self.wrapping_key(&header[start.len()..])?;
        let key = envelope::open(&wrapping, &binding(slot, &hex(header)), sealed)
            .map_err(|_| KeyStoreUnavailable::unavailable())?;
        VaultMasterKey::from_slice(key.expose())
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
        match std::fs::remove_file(path(slot)) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(KeyStoreUnavailable::unavailable()),
        }
    }
}
