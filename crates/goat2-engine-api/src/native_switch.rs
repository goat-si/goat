//! Default-on switches for the native Rust drivers that replaced the `apps/engine-helper` engines
//! (Node Exit EH-1): `GOAT2_SLACK_NATIVE`, `GOAT2_CURSOR_NATIVE`, `GOAT2_MUSE_NATIVE`, `GOAT2_OPENCODE_NATIVE`.
//!
//! Unset, empty or any other value selects the native driver. `0`, `false`, `no` or `off` (any case,
//! surrounding whitespace ignored) is the escape hatch back to the engine helper for one soak cycle;
//! it goes away with the helper (EH-2).

use std::ffi::OsStr;

/// Whether a switch's value selects the native driver: true unless it is an explicit off.
pub fn native_selected(value: Option<&OsStr>) -> bool {
    let Some(value) = value.and_then(OsStr::to_str) else {
        return true;
    };
    !matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "0" | "false" | "no" | "off"
    )
}

/// [native_selected] for switch `name` in this process's environment.
pub fn native_selected_from_env(name: &str) -> bool {
    native_selected(std::env::var_os(name).as_deref())
}

#[cfg(test)]
mod tests {
    use super::native_selected;
    use std::ffi::OsStr;

    #[test]
    fn only_an_explicit_off_leaves_the_native_driver() {
        assert!(native_selected(None));
        for on in ["", " ", "1", "true", "yes", "on", "native", "2"] {
            assert!(native_selected(Some(OsStr::new(on))), "{on:?}");
        }
        for off in ["0", " 0 ", "false", "FALSE", "no", "No", "off", " OFF\n"] {
            assert!(!native_selected(Some(OsStr::new(off))), "{off:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_value_that_is_not_utf8_keeps_the_default() {
        use std::os::unix::ffi::OsStrExt;
        assert!(native_selected(Some(OsStr::from_bytes(b"\xff"))));
    }
}
