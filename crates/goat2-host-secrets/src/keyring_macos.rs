//! The vault's master keys in the macOS keychain.
//!
//! The Data Protection Keychain comes first, readable only while this device is unlocked and never
//! synchronized. It refuses a process without a signed keychain entitlement
//! (`errSecMissingEntitlement`); only then the user's login keychain is used, and the vault's state
//! records which one holds each key.

use goat2_contracts::KeychainTier;
use security_framework::access_control::{ProtectionMode, SecAccessControl};
use security_framework::passwords::{
    PasswordOptions, delete_generic_password_options, generic_password,
    set_generic_password_options,
};
use zeroize::Zeroizing;

use crate::keyring::{KEYRING_SERVICE, KeyStoreUnavailable, NoteKeychain, classify_macos_status};

const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;
const ERR_SEC_MISSING_ENTITLEMENT: i32 = -34018;
const BOTH: [KeychainTier; 2] = [KeychainTier::DataProtection, KeychainTier::LoginKeychain];

fn options(account: &str, tier: KeychainTier) -> PasswordOptions {
    let mut options = PasswordOptions::new_generic_password(KEYRING_SERVICE, account);
    if tier == KeychainTier::DataProtection {
        options.use_protected_keychain();
        options.set_access_synchronized(Some(false));
    }
    options
}

fn unavailable(step: &'static str, code: i32) -> KeyStoreUnavailable {
    let classification = classify_macos_status(code);
    tracing::warn!(
        step,
        code,
        classification = ?classification,
        "the macOS keychain refused a vault key operation"
    );
    KeyStoreUnavailable::new(classification)
}

pub(crate) fn load(
    account: &str,
    tier: Option<KeychainTier>,
) -> Result<Option<Zeroizing<Vec<u8>>>, KeyStoreUnavailable> {
    let tier = tier.ok_or_else(KeyStoreUnavailable::unavailable)?;
    load_from(account, tier).map_err(|code| unavailable("load", code))
}

pub(crate) fn store(
    account: &str,
    key: &[u8],
) -> Result<Option<KeychainTier>, KeyStoreUnavailable> {
    match store_in(account, key, KeychainTier::DataProtection) {
        Ok(()) => return Ok(Some(KeychainTier::DataProtection)),
        Err(ERR_SEC_MISSING_ENTITLEMENT) => {}
        Err(code) => return Err(unavailable("store", code)),
    }
    store_in(account, key, KeychainTier::LoginKeychain)
        .map(|()| Some(KeychainTier::LoginKeychain))
        .map_err(|code| unavailable("store", code))
}

fn store_in(account: &str, key: &[u8], tier: KeychainTier) -> Result<(), i32> {
    // An older item under this name (a rotation that never finished) goes first, so the new one
    // always gets the protection asked for here.
    match delete_generic_password_options(options(account, tier)) {
        Ok(()) => {}
        Err(e) if e.code() == ERR_SEC_ITEM_NOT_FOUND => {}
        Err(e) => return Err(e.code()),
    }
    let mut options = options(account, tier);
    if tier == KeychainTier::DataProtection {
        let protection = SecAccessControl::create_with_protection(
            Some(ProtectionMode::AccessibleWhenUnlockedThisDeviceOnly),
            0,
        )
        .map_err(|e| e.code())?;
        options.set_access_control(protection);
    }
    options.set_label("GOAT secret vault key");
    set_generic_password_options(key, options).map_err(|e| e.code())
}

pub(crate) fn delete(account: &str, tier: Option<KeychainTier>) -> Result<(), KeyStoreUnavailable> {
    let tier = tier.ok_or_else(KeyStoreUnavailable::unavailable)?;
    delete_from(account, tier).map_err(|code| unavailable("delete", code))
}

/// Whether nothing is stored under this name any more.
fn delete_from(account: &str, tier: KeychainTier) -> Result<(), i32> {
    match delete_generic_password_options(options(account, tier)) {
        Ok(()) => Ok(()),
        Err(e) if e.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(()),
        Err(e) => Err(e.code()),
    }
}

/// Both keychains are asked, also when the first refuses. A build without the entitlement cannot tell what the data
/// protection keychain holds, so that is an error too.
pub(crate) fn delete_everywhere(account: &str) -> Result<(), KeyStoreUnavailable> {
    BOTH.map(|tier| delete_from(account, tier))
        .into_iter()
        .collect::<Result<(), i32>>()
        .map_err(|code| unavailable("delete", code))
}

fn load_from(account: &str, tier: KeychainTier) -> Result<Option<Zeroizing<Vec<u8>>>, i32> {
    match generic_password(options(account, tier)) {
        Ok(bytes) => Ok(Some(Zeroizing::new(bytes))),
        Err(e) if e.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(None),
        Err(e) => Err(e.code()),
    }
}

pub(crate) fn load_note(
    name: &str,
    keychain: NoteKeychain,
) -> Result<Option<Zeroizing<Vec<u8>>>, KeyStoreUnavailable> {
    if let NoteKeychain::Of(tier) = keychain {
        return load(name, tier);
    }
    match load_from(name, KeychainTier::DataProtection) {
        Ok(None) | Err(ERR_SEC_MISSING_ENTITLEMENT) => {}
        found => return found.map_err(|code| unavailable("load", code)),
    }
    load_from(name, KeychainTier::LoginKeychain).map_err(|code| unavailable("load", code))
}

pub(crate) fn store_note(
    name: &str,
    bytes: &[u8],
    keychain: NoteKeychain,
) -> Result<(), KeyStoreUnavailable> {
    // Adds the item, or changes the value of the one that is there. It is never gone in between.
    let store_in = |tier| {
        let mut options = options(name, tier);
        options.set_label("GOAT secret vault state");
        set_generic_password_options(bytes, options).map_err(|e| e.code())
    };
    let stored = match keychain {
        NoteKeychain::Of(tier) => store_in(tier.ok_or_else(KeyStoreUnavailable::unavailable)?),
        NoteKeychain::Usable => match store_in(KeychainTier::DataProtection) {
            Err(ERR_SEC_MISSING_ENTITLEMENT) => store_in(KeychainTier::LoginKeychain),
            stored => stored,
        },
    };
    stored.map_err(|code| unavailable("store", code))
}

pub(crate) fn delete_note(name: &str, keychain: NoteKeychain) -> Result<(), KeyStoreUnavailable> {
    if let NoteKeychain::Of(tier) = keychain {
        return delete(name, tier);
    }
    // What a build without the entitlement cannot reach, it cannot have read either.
    match delete_from(name, KeychainTier::DataProtection) {
        Ok(()) | Err(ERR_SEC_MISSING_ENTITLEMENT) => {}
        Err(code) => return Err(unavailable("delete", code)),
    }
    delete_from(name, KeychainTier::LoginKeychain).map_err(|code| unavailable("delete", code))
}
