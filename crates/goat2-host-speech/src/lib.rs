//! Speech relay, model downloads and GPU fallback.

pub(crate) use goat2_host_kit::{auth, http_guard};

mod speech;
pub use speech::*;

// Linked so its isolation runs before the tests: the vault stays out of the system keyring.
#[cfg(test)]
use goat2_host_testkit as _;
