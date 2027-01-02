//! The vault's master keys in the desktop's Secret Service (GNOME Keyring, KWallet).
//!
//! A locked collection counts as unavailable: the vault never raises an unlock prompt itself.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use goat2_contracts::KeychainTier;
use secret_service::EncryptionType;
use secret_service::blocking::{Collection, SecretService};
use zeroize::Zeroizing;

use crate::keyring::{KEYRING_SERVICE, KeyStoreUnavailable, classify_linux_secret_service_error};

/// Cooldown after a D-Bus Secret Service `connect` failure (e.g. headless Linux with no keyring
/// daemon) so callers do not hammer D-Bus Diffie-Hellman setup and flood `host.jsonl`.
const CONNECT_UNAVAILABLE_COOLDOWN: Duration = Duration::from_secs(30);

struct ConnectCooldown(Mutex<Option<Instant>>);

impl ConnectCooldown {
    const fn new() -> Self {
        Self(Mutex::new(None))
    }

    fn is_cooling_down(&self, now: Instant) -> bool {
        let guard = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        guard.is_some_and(|until| now < until)
    }

    fn record_failure(&self, now: Instant) {
        let mut guard = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        *guard = Some(now + CONNECT_UNAVAILABLE_COOLDOWN);
    }

    fn record_success(&self) {
        let mut guard = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        *guard = None;
    }
}

static CONNECT_COOLDOWN: ConnectCooldown = ConnectCooldown::new();

fn unavailable(step: &'static str, locked: bool, prompt_required: bool) -> KeyStoreUnavailable {
    let classification = classify_linux_secret_service_error(locked, prompt_required);
    tracing::warn!(
        step,
        classification = ?classification,
        "the Secret Service refused a vault key operation"
    );
    KeyStoreUnavailable::new(classification)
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
    let now = Instant::now();
    if CONNECT_COOLDOWN.is_cooling_down(now) {
        return Err(KeyStoreUnavailable::unavailable());
    }
    let service = SecretService::connect(EncryptionType::Dh).map_err(|e| {
        let (locked, prompt) = classify_ss_err(&e);
        if !locked && !prompt {
            CONNECT_COOLDOWN.record_failure(now);
        }
        unavailable("connect", locked, prompt)
    })?;
    CONNECT_COOLDOWN.record_success();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connect_cooldown_suppresses_repeated_unavailable_probes_until_expiry() {
        let cooldown = ConnectCooldown::new();
        let start = Instant::now();
        assert!(!cooldown.is_cooling_down(start));
        cooldown.record_failure(start);
        assert!(cooldown.is_cooling_down(start + Duration::from_secs(1)));
        assert!(
            cooldown
                .is_cooling_down(start + CONNECT_UNAVAILABLE_COOLDOWN - Duration::from_millis(1))
        );
        assert!(!cooldown.is_cooling_down(start + CONNECT_UNAVAILABLE_COOLDOWN));
        cooldown.record_failure(start);
        cooldown.record_success();
        assert!(!cooldown.is_cooling_down(start));
    }
}
