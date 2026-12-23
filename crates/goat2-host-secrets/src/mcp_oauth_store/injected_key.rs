//! A master key the desktop app may hand over at startup.

/// Reads an optional 64-hex-char (32-byte) OS keychain master key from
/// `GOAT2_KEYCHAIN_MASTER_KEY_HEX` once at host startup and scrubs the variable immediately.
/// Returns `Ok(None)` when unset, `Ok(Some(key))` when valid, or `Err(())` when present but
/// malformed so callers can lock fail-closed instead of silently falling back to a file key.
pub(super) fn take_keychain_master_key_from_env() -> Result<Option<[u8; 32]>, ()> {
    let Ok(raw) = std::env::var("GOAT2_KEYCHAIN_MASTER_KEY_HEX") else {
        return Ok(None);
    };
    // SAFETY: called during host bootstrap before spawning child processes; env_scrub also strips it.
    unsafe {
        std::env::remove_var("GOAT2_KEYCHAIN_MASTER_KEY_HEX");
    }
    let hex = raw.trim();
    if hex.len() != 64 {
        return Err(());
    }
    let mut out = [0u8; 32];
    for i in 0..32 {
        out[i] = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).map_err(|_| ())?;
    }
    Ok(Some(out))
}
