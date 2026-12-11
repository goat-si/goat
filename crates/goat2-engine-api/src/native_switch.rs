//! Default-on switches for the native Rust drivers that replaced the `apps/engine-helper` engines
//! (Node Exit EH-1): `GOAT2_SLACK_NATIVE`, `GOAT2_CURSOR_NATIVE`, `GOAT2_MUSE_NATIVE`, `GOAT2_OPENCODE_NATIVE`.
//!
//! Unset, empty or any other value selects the native driver. `0`, `false`, `no` or `off` (any case,
//! surrounding whitespace ignored) is the escape hatch back to the engine helper for one soak cycle;
//! it goes away with the helper (EH-2). [explicit] tells an explicit `1`/`true`/`yes`/`on` apart from
//! the default, for a switch whose default the host picks itself (Cursor stays on an available
//! helper unless `GOAT2_CURSOR_NATIVE=1`).

use std::ffi::OsStr;

/// The explicit choice a switch's value makes: `Some(true)` for `1`, `true`, `yes` or `on`,
/// `Some(false)` for `0`, `false`, `no` or `off` (any case, trimmed), None for anything else
/// (unset, empty, not UTF-8, another word): the default.
pub fn explicit(value: Option<&OsStr>) -> Option<bool> {
    match value?.to_str()?.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// Whether a switch's value selects the native driver: true unless it is an explicit off.
pub fn native_selected(value: Option<&OsStr>) -> bool {
    explicit(value) != Some(false)
}

/// [native_selected] for switch `name` in this process's environment.
pub fn native_selected_from_env(name: &str) -> bool {
    native_selected(std::env::var_os(name).as_deref())
}

#[cfg(test)]
mod tests {
    use super::{explicit, native_selected};
    use std::ffi::OsStr;

    #[test]
    fn only_an_explicit_off_leaves_the_native_driver() {
        assert!(native_selected(None));
        for on in ["", " ", "1", "true", "yes", "on", "native", "2"] {
            assert!(native_selected(Some(OsStr::new(on))), "{on:?}");
        }
        for off in ["0", " 0 ", "false", "FALSE", "no", "No", "off", " OFF\n"] {
            assert!(!native_selected(Some(OsStr::new(off))), "{off:?}");
            assert_eq!(explicit(Some(OsStr::new(off))), Some(false), "{off:?}");
        }
        for on in ["1", " true ", "YES", "On"] {
            assert_eq!(explicit(Some(OsStr::new(on))), Some(true), "{on:?}");
        }
        for default in ["", " ", "native", "2"] {
            assert_eq!(explicit(Some(OsStr::new(default))), None, "{default:?}");
        }
        assert_eq!(explicit(None), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_value_that_is_not_utf8_keeps_the_default() {
        use std::os::unix::ffi::OsStrExt;
        assert!(native_selected(Some(OsStr::from_bytes(b"\xff"))));
    }
}
