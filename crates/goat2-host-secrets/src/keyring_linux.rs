//! The vault's master keys in the desktop's Secret Service (GNOME Keyring, KWallet).
//!
//! A locked collection counts as unavailable: the vault never raises an unlock prompt itself.

use std::collections::HashMap;

use goat2_contracts::KeychainTier;
use secret_service::EncryptionType;
use secret_service::blocking::{Collection, SecretService};
use zeroize::Zeroizing;

use crate::keyring::{
    KEYRING_SERVICE, KeyStoreUnavailable, KeychainProbeFailure, classify_linux_secret_service_error,
};

fn unavailable(step: &'static str, locked: bool, prompt_required: bool) -> KeyStoreUnavailable {
    let classification = classify_linux_secret_service_error(locked, prompt_required);
    tracing::warn!(
        step,
        classification = ?classification,
        "the Secret Service refused a vault key operation"
    );
    KeyStoreUnavailable
}

fn classify_ss_err(err: &secret_service::Error) -> (bool, bool) {
    match err {
        secret_service::Error::Locked => (true, false),
        secret_service::Error::Prompt => (false, true),
        _ => (false, false),
    }
}

fn attributes(account: &str) -> HashMap<&str, &str> {
    HashMap::from([("service", KEYRING_SERVICE), ("account", account)])
}

fn with_collection<T>(
    act: impl FnOnce(&Collection<'_>) -> Result<T, KeyStoreUnavailable>,
) -> Result<T, KeyStoreUnavailable> {
    let service = SecretService::connect(EncryptionType::Dh).map_err(|e| {
        let (locked, prompt) = classify_ss_err(&e);
        unavailable("connect", locked, prompt)
    })?;
    let collection = service.get_default_collection().map_err(|e| {
        let (locked, prompt) = classify_ss_err(&e);
        unavailable("collection", locked, prompt)
    })?;
    if collection.is_locked().map_err(|e| {
        let (locked, prompt) = classify_ss_err(&e);
        unavailable("locked", locked, prompt)
    })? {
        return Err(unavailable("locked", true, false));
    }
    act(&collection)
}

#[allow(dead_code)] // reason: cross-OS probe surface distinguishing locked vs missing
pub(crate) fn probe_load(account: &str) -> Result<Zeroizing<Vec<u8>>, KeychainProbeFailure> {
    let service = SecretService::connect(EncryptionType::Dh).map_err(|e| {
        let (locked, prompt) = classify_ss_err(&e);
        classify_linux_secret_service_error(locked, prompt)
    })?;
    let collection = service.get_default_collection().map_err(|e| {
        let (locked, prompt) = classify_ss_err(&e);
        classify_linux_secret_service_error(locked, prompt)
    })?;
    if collection.is_locked().map_err(|e| {
        let (locked, prompt) = classify_ss_err(&e);
        classify_linux_secret_service_error(locked, prompt)
    })? {
        return Err(KeychainProbeFailure::KeychainLocked);
    }
    let items = collection.search_items(attributes(account)).map_err(|e| {
        let (locked, prompt) = classify_ss_err(&e);
        classify_linux_secret_service_error(locked, prompt)
    })?;
    let Some(item) = items.first() else {
        return Err(KeychainProbeFailure::CredentialMissing);
    };
    item.get_secret().map(Zeroizing::new).map_err(|e| {
        let (locked, prompt) = classify_ss_err(&e);
        classify_linux_secret_service_error(locked, prompt)
    })
}

pub(crate) fn load(
    account: &str,
    _tier: Option<KeychainTier>,
) -> Result<Option<Zeroizing<Vec<u8>>>, KeyStoreUnavailable> {
    with_collection(|collection| {
        let items = collection.search_items(attributes(account)).map_err(|e| {
            let (locked, prompt) = classify_ss_err(&e);
            unavailable("load", locked, prompt)
        })?;
        let Some(item) = items.first() else {
            return Ok(None);
        };
        item.get_secret()
            .map(|bytes| Some(Zeroizing::new(bytes)))
            .map_err(|e| {
                let (locked, prompt) = classify_ss_err(&e);
                unavailable("load", locked, prompt)
            })
    })
}

pub(crate) fn store(
    account: &str,
    key: &[u8],
) -> Result<Option<KeychainTier>, KeyStoreUnavailable> {
    with_collection(|collection| {
        collection
            .create_item(
                "GOAT secret vault key",
                attributes(account),
                key,
                true,
                "application/octet-stream",
            )
            .map(|_| None)
            .map_err(|e| {
                let (locked, prompt) = classify_ss_err(&e);
                unavailable("store", locked, prompt)
            })
    })
}

pub(crate) fn delete(
    account: &str,
    _tier: Option<KeychainTier>,
) -> Result<(), KeyStoreUnavailable> {
    with_collection(|collection| {
        let items = collection.search_items(attributes(account)).map_err(|e| {
            let (locked, prompt) = classify_ss_err(&e);
            unavailable("delete", locked, prompt)
        })?;
        for item in items {
            item.delete().map_err(|e| {
                let (locked, prompt) = classify_ss_err(&e);
                unavailable("delete", locked, prompt)
            })?;
        }
        Ok(())
    })
}
