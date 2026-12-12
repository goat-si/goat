//! Fixed, actionable error classification for headless and remote provider sign-in failures.
//!
//! Raw CLI stderr/terminal output may contain paths, usernames, or echoed tokens, so this module
//! never returns raw excerpts; it maps recognized OS keychain, Linux keyring, and missing-browser
//! error signatures to fixed guidance messages.

/// Category of a headless/remote sign-in environment failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeadlessAuthKind {
    MacOsKeychainLocked,
    LinuxKeyringUnavailable,
    NoBrowserAvailable,
}

/// Fixed actionable guidance produced by [classify_headless_auth_error].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeadlessAuthGuidance {
    pub kind: HeadlessAuthKind,
    pub message: &'static str,
}

const MACOS_KEYCHAIN_MESSAGE: &str = "macOS Keychain is locked on this headless machine. Unlock the login keychain (`security unlock-keychain ~/Library/Keychains/login.keychain-db`), or sign in with an API key or setup token instead.";
const LINUX_KEYRING_MESSAGE: &str = "No unlocked Linux keyring (D-Bus Secret Service) is available on this headless machine. Use an API key, setup token, or device code, or configure file-based credential storage for this CLI.";
const NO_BROWSER_MESSAGE: &str = "No browser is available on this machine. Open the sign-in link on your device and paste the final localhost callback URL (or code) into GOAT, or use a device code / API key.";

const MACOS_KEYCHAIN_MARKERS: &[&str] = &[
    "errsecinteractionnotallowed",
    "user interaction is not allowed",
    "seckeychainitemcopycontent",
    "seckeychainaddgenericpassword",
    "security: seckeychain",
    "keychain is locked",
    "the specified item could not be found in the keychain",
    "cannot interact with keychain",
];

const LINUX_KEYRING_MARKERS: &[&str] = &[
    "org.freedesktop.secrets",
    "no such interface 'org.freedesktop.secret",
    "gnome-keyring",
    "cannot autolaunch d-bus",
    "unable to autolaunch a dbus-daemon",
    "dbus_session_bus_address",
    "secret service unavailable",
    "failed to unlock the collection",
    "no secret service",
    "keyring is locked",
    "keyring unavailable",
    "keyctl",
];

const NO_BROWSER_MARKERS: &[&str] = &[
    "xdg-open: not found",
    "xdg-open failed",
    "failed to open browser",
    "unable to open browser",
    "could not open browser",
    "no browser is available",
    "display is not set",
    "cannot open display",
    "no display name",
];

/// Classify raw CLI stderr or terminal output into a fixed actionable guidance message.
/// Never echoes raw input.
pub fn classify_headless_auth_error(output: &str) -> Option<HeadlessAuthGuidance> {
    if output.trim().is_empty() {
        return None;
    }
    let lower = output.to_ascii_lowercase();
    if MACOS_KEYCHAIN_MARKERS.iter().any(|m| lower.contains(m)) {
        return Some(HeadlessAuthGuidance {
            kind: HeadlessAuthKind::MacOsKeychainLocked,
            message: MACOS_KEYCHAIN_MESSAGE,
        });
    }
    if LINUX_KEYRING_MARKERS.iter().any(|m| lower.contains(m))
        || (lower.contains("keyring")
            && (lower.contains("locked")
                || lower.contains("unavailable")
                || lower.contains("d-bus")
                || lower.contains("dbus")))
    {
        return Some(HeadlessAuthGuidance {
            kind: HeadlessAuthKind::LinuxKeyringUnavailable,
            message: LINUX_KEYRING_MESSAGE,
        });
    }
    if NO_BROWSER_MARKERS.iter().any(|m| lower.contains(m)) {
        return Some(HeadlessAuthGuidance {
            kind: HeadlessAuthKind::NoBrowserAvailable,
            message: NO_BROWSER_MESSAGE,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_macos_keychain_lock_without_echoing_raw_stderr() {
        let raw = "Error: SecKeychainItemCopyContent failed (errSecInteractionNotAllowed) for /Users/secret/token=sk-1234567890";
        let guidance = classify_headless_auth_error(raw).expect("classified");
        assert_eq!(guidance.kind, HeadlessAuthKind::MacOsKeychainLocked);
        assert!(guidance.message.contains("security unlock-keychain"));
        assert!(!guidance.message.contains("sk-1234567890"));
        assert!(!guidance.message.contains("/Users/secret"));
    }

    #[test]
    fn classifies_linux_dbus_keyring_failure_without_echoing_raw_stderr() {
        let raw = "failed to store token: org.freedesktop.secrets: Cannot autolaunch D-Bus without X11 $DISPLAY secret-val";
        let guidance = classify_headless_auth_error(raw).expect("classified");
        assert_eq!(guidance.kind, HeadlessAuthKind::LinuxKeyringUnavailable);
        assert!(guidance.message.contains("D-Bus Secret Service"));
        assert!(!guidance.message.contains("secret-val"));
    }

    #[test]
    fn classifies_missing_browser_failure() {
        let raw = "Error: Failed to open browser (DISPLAY is not set)";
        let guidance = classify_headless_auth_error(raw).expect("classified");
        assert_eq!(guidance.kind, HeadlessAuthKind::NoBrowserAvailable);
        assert!(guidance.message.contains("localhost callback URL"));
    }

    #[test]
    fn ignores_unrelated_errors() {
        assert_eq!(classify_headless_auth_error("exit code 1"), None);
        assert_eq!(classify_headless_auth_error("   "), None);
    }
}
