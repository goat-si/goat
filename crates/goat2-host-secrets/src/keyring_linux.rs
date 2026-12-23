//! The vault's master keys in the desktop's Secret Service (GNOME Keyring, KWallet).
//!
//! A locked collection counts as unavailable: the vault never raises an unlock prompt itself.

use std::collections::HashMap;

use goat2_contracts::KeychainTier;
use secret_service::EncryptionType;
use secret_service::blocking::{Collection, SecretService};
use zeroize::Zeroizing;

use crate::keyring::{KEYRING_SERVICE, KeyStoreUnavailable};

fn unavailable(step: &'static str) -> KeyStoreUnavailable {
    tracing::warn!(step, "the Secret Service refused a vault key operation");
    KeyStoreUnavailable
}

fn attributes(account: &str) -> HashMap<&str, &str> {
    HashMap::from([("service", KEYRING_SERVICE), ("account", account)])
}

fn with_collection<T>(
    act: impl FnOnce(&Collection<'_>) -> Result<T, KeyStoreUnavailable>,
) -> Result<T, KeyStoreUnavailable> {
    let service = SecretService::connect(EncryptionType::Dh).map_err(|_| unavailable("connect"))?;
    let collection = service
        .get_default_collection()
        .map_err(|_| unavailable("collection"))?;
    if collection.is_locked().map_err(|_| unavailable("locked"))? {
        return Err(unavailable("locked"));
    }
    act(&collection)
}

pub(crate) fn load(
    account: &str,
    _tier: Option<KeychainTier>,
) -> Result<Option<Zeroizing<Vec<u8>>>, KeyStoreUnavailable> {
    with_collection(|collection| {
        let items = collection
            .search_items(attributes(account))
            .map_err(|_| unavailable("load"))?;
        let Some(item) = items.first() else {
            return Ok(None);
        };
        item.get_secret()
            .map(|bytes| Some(Zeroizing::new(bytes)))
            .map_err(|_| unavailable("load"))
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
            .map_err(|_| unavailable("store"))
    })
}

pub(crate) fn delete(
    account: &str,
    _tier: Option<KeychainTier>,
) -> Result<(), KeyStoreUnavailable> {
    with_collection(|collection| {
        let items = collection
            .search_items(attributes(account))
            .map_err(|_| unavailable("delete"))?;
        for item in items {
            item.delete().map_err(|_| unavailable("delete"))?;
        }
        Ok(())
    })
}
