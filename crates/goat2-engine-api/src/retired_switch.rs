//! The engine helper's retired escape hatches (Node Exit EH-2), refused as forge Step 6B refuses
//! `GOAT2_FORGE_NATIVE=0` (`goat2-host-forge` `forge::native::selection`).
//!
//! `GOAT2_SLACK_NATIVE`, `GOAT2_CURSOR_NATIVE`, `GOAT2_MUSE_NATIVE` and `GOAT2_OPENCODE_NATIVE` once moved
//! Slack, Cursor, Muse or OpenCode back onto the Node process `apps/engine-helper`. EH-2 deleted that
//! process. Unset, blank, `1`, `on`, `true`, `yes` and `all` keep the native driver. `0`, `off`,
//! `false`, `no`, `helper` and `none` asked for the removed helper, and anything else is a value GOAT
//! does not read: both are refused loudly with a migration message instead of being ignored. The host
//! logs it at start, and that engine's probe and sessions (or Slack's transport) answer with it until
//! the variable is unset. The message names the variable, never its value.

use std::ffi::OsStr;

/// The Slack transport's retired switch.
pub const SLACK: &str = "GOAT2_SLACK_NATIVE";
/// Cursor's retired switch.
pub const CURSOR: &str = "GOAT2_CURSOR_NATIVE";
/// Muse's retired switch.
pub const MUSE: &str = "GOAT2_MUSE_NATIVE";
/// OpenCode's retired switch.
pub const OPENCODE: &str = "GOAT2_OPENCODE_NATIVE";
/// Every retired switch.
pub const RETIRED_NATIVE_SWITCHES: [&str; 4] = [SLACK, CURSOR, MUSE, OPENCODE];

const NATIVE: &str = "Slack, Cursor, Muse and OpenCode always run on their native drivers";
const MAX_VALUE_BYTES: usize = 64;

/// Whether switch `name`'s value keeps the native driver (Ok) or must be refused (Err, the
/// migration message).
pub fn check(name: &str, value: Option<&OsStr>) -> Result<(), String> {
    let Some(value) = value else {
        return Ok(());
    };
    let Some(value) = value
        .to_str()
        .filter(|value| value.len() <= MAX_VALUE_BYTES)
    else {
        return Err(format!(
            "{name} has a value GOAT does not read; unset it ({NATIVE})"
        ));
    };
    match value.trim().to_ascii_lowercase().as_str() {
        "" | "1" | "on" | "true" | "yes" | "all" => Ok(()),
        "0" | "off" | "false" | "no" | "helper" | "none" => Err(format!(
            "{name} asks for the Node engine helper, which was removed; unset it ({NATIVE})"
        )),
        _ => Err(format!(
            "{name} has a value GOAT does not read; unset it ({NATIVE})"
        )),
    }
}

/// [check] for switch `name` in this process's environment.
pub fn check_env(name: &str) -> Result<(), String> {
    check(name, std::env::var_os(name).as_deref())
}

/// The migration messages for every refused switch in this process's environment (for the host's
/// start log).
pub fn refusals_from_env() -> Vec<String> {
    RETIRED_NATIVE_SWITCHES
        .into_iter()
        .filter_map(|name| check_env(name).err())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{CURSOR, check};
    use std::ffi::OsStr;

    #[test]
    fn unset_and_on_values_keep_the_native_driver() {
        assert_eq!(check(CURSOR, None), Ok(()));
        for value in ["", "  ", "1", "on", "TRUE", " yes ", "all"] {
            assert_eq!(check(CURSOR, Some(OsStr::new(value))), Ok(()), "{value:?}");
        }
    }

    #[test]
    fn values_that_asked_for_the_helper_are_refused_with_a_migration_message() {
        for value in ["0", " OFF ", "false", "no", "helper", "None"] {
            let message = check(CURSOR, Some(OsStr::new(value))).unwrap_err();
            assert!(
                message.starts_with("GOAT2_CURSOR_NATIVE asks for the Node engine helper, which was removed; unset it"),
                "{value:?}: {message}"
            );
        }
    }

    #[test]
    fn other_values_are_refused_without_echoing_them() {
        for value in ["maybe", "7", "secret-looking-value", &"x".repeat(100)] {
            let message = check(CURSOR, Some(OsStr::new(value))).unwrap_err();
            assert!(
                message.contains("has a value GOAT does not read"),
                "{message}"
            );
            assert!(!message.contains(value), "{message}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_value_that_is_not_utf8_is_refused() {
        use std::os::unix::ffi::OsStrExt;
        assert!(check(CURSOR, Some(OsStr::from_bytes(b"\xff"))).is_err());
    }
}
