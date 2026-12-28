//! The vault's master keys in the Windows Credential Manager, which protects them with this user's
//! DPAPI key. They stay on this machine (no roaming).

use goat2_contracts::KeychainTier;
use windows_sys::Win32::Foundation::{ERROR_NOT_FOUND, GetLastError};
use windows_sys::Win32::Security::Credentials::{
    CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW,
    CredWriteW,
};
use zeroize::{Zeroize, Zeroizing};

use crate::keyring::{KEYRING_SERVICE, KeyStoreUnavailable, classify_windows_cred_error};

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn target(account: &str) -> Vec<u16> {
    wide(&format!("{KEYRING_SERVICE}/{account}"))
}

fn unavailable(step: &'static str, code: u32) -> KeyStoreUnavailable {
    let classification = classify_windows_cred_error(code);
    tracing::warn!(
        step,
        code,
        classification = ?classification,
        "the Credential Manager refused a vault key operation"
    );
    KeyStoreUnavailable::new(classification)
}

pub(crate) fn load(
    account: &str,
    _tier: Option<KeychainTier>,
) -> Result<Option<Zeroizing<Vec<u8>>>, KeyStoreUnavailable> {
    let target = target(account);
    let mut found: *mut CREDENTIALW = std::ptr::null_mut();
    // SAFETY: `target` is NUL-terminated and live; `found` receives a buffer this function frees
    // after copying the blob, whose length the same structure states.
    unsafe {
        if CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut found) == 0 {
            let code = GetLastError();
            return if code == ERROR_NOT_FOUND {
                Ok(None)
            } else {
                Err(unavailable("load", code))
            };
        }
        let credential = &*found;
        let bytes = if credential.CredentialBlob.is_null() {
            Vec::new()
        } else {
            let blob = std::slice::from_raw_parts_mut(
                credential.CredentialBlob,
                credential.CredentialBlobSize as usize,
            );
            let copy = blob.to_vec();
            blob.zeroize();
            copy
        };
        CredFree(found.cast());
        Ok(Some(Zeroizing::new(bytes)))
    }
}

pub(crate) fn store(
    account: &str,
    key: &[u8],
) -> Result<Option<KeychainTier>, KeyStoreUnavailable> {
    let mut target = target(account);
    let mut user = wide("goat2");
    let mut blob = Zeroizing::new(key.to_vec());
    let size = u32::try_from(blob.len()).map_err(|_| KeyStoreUnavailable::unavailable())?;
    let credential = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: target.as_mut_ptr(),
        CredentialBlobSize: size,
        CredentialBlob: blob.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        UserName: user.as_mut_ptr(),
        ..Default::default()
    };
    // SAFETY: every pointer in `credential` is live for the call, which copies what it needs.
    unsafe {
        if CredWriteW(&credential, 0) == 0 {
            return Err(unavailable("store", GetLastError()));
        }
    }
    Ok(None)
}

pub(crate) fn delete(
    account: &str,
    _tier: Option<KeychainTier>,
) -> Result<(), KeyStoreUnavailable> {
    let target = target(account);
    // SAFETY: `target` is NUL-terminated and live.
    unsafe {
        if CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) == 0 {
            let code = GetLastError();
            if code != ERROR_NOT_FOUND {
                return Err(unavailable("delete", code));
            }
        }
    }
    Ok(())
}
