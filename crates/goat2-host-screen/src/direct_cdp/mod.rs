//! Direct Rust CDP backend for headless agent tabs (`DirectCdpTabPort`, Phase 2A).
//!
//! Behind `GOAT2_HEADLESS_CDP_DIRECT=1` the headless browser fallback drives Chromium itself over
//! the DevTools WebSocket instead of spawning the Node `apps/browser-helper` daemon. The Node helper
//! stays the default until the direct backend reaches full parity.
//!
//! Security invariants (fail closed):
//! - Every navigation, subrequest and redirect hop passes [egress] (no private, metadata or
//!   loopback-by-DNS targets) through `Fetch.enable`, and every connection goes through the
//!   loopback SOCKS5 policy proxy in [socks], which resolves DNS once and connects only to the
//!   checked addresses.
//! - Observed text, attributes and values pass [redact]; screenshots are masked in Rust by
//!   [png_mask] before they leave the host, and refused when masking cannot be verified.

pub(crate) mod browser;
pub(crate) mod dynamic_secrets;
pub(crate) mod egress;
pub(crate) mod evaluate_guard;
pub(crate) mod events;
pub(crate) mod guard;
pub(crate) mod ops;
pub(crate) mod ops_emulate;
pub(crate) mod ops_evaluate;
pub(crate) mod ops_extra;
pub(crate) mod ops_input;
pub(crate) mod ops_keys;
pub(crate) mod ops_nav;
pub(crate) mod ops_wait;
pub(crate) mod outcome;
pub(crate) mod pierce;
pub(crate) mod png_mask;
pub(crate) mod port;
pub use port::{DirectCdpConfig, DirectCdpTabPort};
pub(crate) mod process;
pub(crate) mod redact;
#[cfg(test)]
mod review_r1_tests;
#[cfg(test)]
mod review_r2_tests;
#[cfg(test)]
mod review_r3_tests;
#[cfg(test)]
mod review_r5_tests;
#[cfg(test)]
mod review_r7_tests;
#[cfg(test)]
mod review_r9_tests;
pub(crate) mod scripts;
pub(crate) mod socks;
pub(crate) mod tab;
#[cfg(test)]
pub(crate) mod test_support;
pub(crate) mod transport;
#[cfg(test)]
mod wiring_tests;
pub(crate) mod witness;

/// Turns the direct CDP backend on for the headless fallback when set to `"1"`.
pub const ENV_HEADLESS_CDP_DIRECT: &str = "GOAT2_HEADLESS_CDP_DIRECT";

/// Whether `value` (the [ENV_HEADLESS_CDP_DIRECT] variable) turns the direct backend on.
pub fn direct_enabled(value: Option<&std::ffi::OsStr>) -> bool {
    value == Some(std::ffi::OsStr::new("1"))
}
