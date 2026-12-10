//! Direct Rust CDP backend for headless agent tabs (`DirectCdpTabPort`, Phase 2A).
//!
//! The headless browser fallback of a real host drives Chromium itself over the DevTools WebSocket
//! instead of spawning the Node `apps/browser-helper` daemon ([headless_backend]).
//! `GOAT2_HEADLESS_CDP_DIRECT=0` brings the Node helper back while the helper is retired
//! (docs/design/devlog/2026-12-11-browser-helper-retirement.md).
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
pub(crate) mod ops_fetch;
#[cfg(test)]
mod ops_fetch_tests;
pub(crate) mod ops_input;
pub(crate) mod ops_keys;
pub(crate) mod ops_live;
#[cfg(test)]
mod ops_live_tests;
pub(crate) mod ops_logs;
#[cfg(test)]
mod ops_logs_tests;
pub(crate) mod ops_nav;
#[cfg(test)]
mod ops_popup_tests;
pub(crate) mod ops_upload;
#[cfg(test)]
mod ops_upload_tests;
pub(crate) mod ops_wait;
pub(crate) mod outcome;
pub(crate) mod pierce;
pub(crate) mod png_mask;
pub(crate) mod popup;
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

/// Chooses the headless fallback's backend: `"0"` asks for the Node helper, `"1"` for the direct
/// backend, anything else (or unset) leaves the host's default ([headless_backend]).
pub const ENV_HEADLESS_CDP_DIRECT: &str = "GOAT2_HEADLESS_CDP_DIRECT";

/// The backend serving the headless browser fallback (no Electron desktop attached).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeadlessBackend {
    /// [DirectCdpTabPort]: Chromium driven from Rust, no Node child.
    DirectCdp,
    /// The Node `apps/browser-helper` daemon (the transition escape hatch).
    NodeHelper,
}

/// The headless backend a host runs, from `flag` (the [ENV_HEADLESS_CDP_DIRECT] variable).
///
/// Real hosts run the direct backend; `"0"` is the explicit fallback to the Node helper. Fake-engine
/// test hosts keep the Node helper path, which serves them only with an explicit
/// `GOAT2_BROWSER_HELPER_ENTRY`, so turning the default on gives no test host a browser it did
/// not ask for; `"1"` opts such a host into the direct backend.
pub fn headless_backend(flag: Option<&std::ffi::OsStr>, real_engine: bool) -> HeadlessBackend {
    match flag.and_then(std::ffi::OsStr::to_str) {
        Some("0") => HeadlessBackend::NodeHelper,
        Some("1") => HeadlessBackend::DirectCdp,
        _ if real_engine => HeadlessBackend::DirectCdp,
        _ => HeadlessBackend::NodeHelper,
    }
}
