//! The engine helper's retired escape hatches (Node Exit EH-2).
//!
//! `GOAT2_SLACK_NATIVE`, `GOAT2_CURSOR_NATIVE`, `GOAT2_MUSE_NATIVE` and `GOAT2_OPENCODE_NATIVE` once moved
//! Slack, Cursor, Muse or OpenCode back onto the Node process `apps/engine-helper`. EH-2 deleted that
//! process, so every engine runs on its native Rust driver and the switches select nothing. A host
//! started with one of them set keeps running natively and logs [notice] once at start
//! (`goat2-host` `built_in_factories`), so a person who still exports `=0` learns why it had no
//! effect instead of the host refusing to start.

use std::ffi::OsString;

/// The switches that no longer select anything.
pub const RETIRED_NATIVE_SWITCHES: [&str; 4] = [
    "GOAT2_SLACK_NATIVE",
    "GOAT2_CURSOR_NATIVE",
    "GOAT2_MUSE_NATIVE",
    "GOAT2_OPENCODE_NATIVE",
];

/// The retired switches `var` reports as set to a non-blank value, in [RETIRED_NATIVE_SWITCHES] order.
/// Values are never returned: only names.
pub fn set_switches(var: impl Fn(&str) -> Option<OsString>) -> Vec<&'static str> {
    RETIRED_NATIVE_SWITCHES
        .into_iter()
        .filter(|name| var(name).is_some_and(|value| !value.to_string_lossy().trim().is_empty()))
        .collect()
}

/// The warning for the retired switches that are set, or None when none is.
pub fn notice(set: &[&str]) -> Option<String> {
    (!set.is_empty()).then(|| {
        format!(
            "{} no longer has an effect: the Node engine helper was removed, and Slack, Cursor, Muse and OpenCode always run on their native drivers; unset it",
            set.join(", ")
        )
    })
}

/// [notice] for this process's environment.
pub fn notice_from_env() -> Option<String> {
    notice(&set_switches(|name| std::env::var_os(name)))
}

#[cfg(test)]
mod tests {
    use super::{notice, set_switches};
    use std::ffi::OsString;

    #[test]
    fn only_set_switches_are_named_and_values_never_appear() {
        let env = |name: &str| match name {
            "GOAT2_CURSOR_NATIVE" => Some(OsString::from("0")),
            "GOAT2_MUSE_NATIVE" => Some(OsString::from("  ")),
            "GOAT2_SLACK_NATIVE" => Some(OsString::from("secret-looking-value")),
            _ => None,
        };
        let set = set_switches(env);
        assert_eq!(set, ["GOAT2_SLACK_NATIVE", "GOAT2_CURSOR_NATIVE"]);
        let message = notice(&set).unwrap();
        assert!(
            message.starts_with("GOAT2_SLACK_NATIVE, GOAT2_CURSOR_NATIVE no longer has an effect")
        );
        assert!(!message.contains("secret-looking-value"));
        assert_eq!(notice(&set_switches(|_| None)), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_value_that_is_not_utf8_still_counts_as_set() {
        use std::os::unix::ffi::OsStringExt;
        let set = set_switches(|name| {
            (name == "GOAT2_OPENCODE_NATIVE").then(|| OsString::from_vec(vec![0xff]))
        });
        assert_eq!(set, ["GOAT2_OPENCODE_NATIVE"]);
    }
}
