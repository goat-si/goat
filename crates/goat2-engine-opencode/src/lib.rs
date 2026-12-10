//! Native OpenCode driver (both generations), replacing the `apps/engine-helper` OpenCode engines.
//!
//! One OpenCode server per GOAT thread: GOAT starts `opencode serve` on loopback with a fresh
//! password ([runtime::server]) or connects to a configured external server, then speaks the
//! server's authenticated HTTP API and listens on its SSE bus ([runtime::http], [runtime::sse]).
//! The installed (or external) server's version picks the generation: 1.x ([v1], the
//! `@opencode-ai/sdk@1.15.13` API ported from `apps/engine-helper/src/engines/opencode/`) or 2.x
//! ([v2], the `@opencode/client@2.0.28` `/api` surface ported from
//! `apps/engine-helper/src/engines/opencode2/`). [seam] holds the interfaces between the shared
//! core and the generations.
//!
//! The host registers this driver for `opencode` only when [NATIVE_SWITCH_ENV] is `1`
//! (`crates/goat2-host-engines/src/engine/sdk.rs`); otherwise the helper path stays in place.

pub(crate) mod common;
mod factory;
pub(crate) mod runtime;
pub(crate) mod seam;
pub(crate) mod select;
pub(crate) mod session;
pub(crate) mod sink;
pub(crate) mod v1;
pub(crate) mod v2;

pub use factory::OpencodeFactory;

/// The opt-in switch: `GOAT2_OPENCODE_NATIVE=1` runs OpenCode natively instead of through
/// `apps/engine-helper`. Any other value, or none, keeps the helper.
pub const NATIVE_SWITCH_ENV: &str = "GOAT2_OPENCODE_NATIVE";

/// Whether [NATIVE_SWITCH_ENV] turns the native driver on in this process.
pub fn native_switch_on() -> bool {
    native_switch_value(std::env::var_os(NATIVE_SWITCH_ENV).as_deref())
}

/// [native_switch_on] over an explicit value: only exactly `1` turns it on.
pub fn native_switch_value(value: Option<&std::ffi::OsStr>) -> bool {
    value.is_some_and(|value| value == "1")
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_native_driver_is_on_unless_explicitly_switched_off() {
        use std::ffi::OsStr;
        for on in ["1", "", "true", " 1", "yes", "on"] {
            assert!(super::native_switch_value(Some(OsStr::new(on))), "{on:?}");
        }
        for off in ["0", " 0 ", "false", "False", "no", "off", "OFF"] {
            assert!(
                !super::native_switch_value(Some(OsStr::new(off))),
                "{off:?}"
            );
        }
        assert!(super::native_switch_value(None));
    }
}
