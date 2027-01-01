//! GOAT 2 host computer use, app discovery and approval log views.
//! The approval desk stays in goat2-host-core because it needs a running `Host`.
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

// Linked so its isolation runs before the tests.
#[cfg(test)]
use goat2_host_testkit as _;

mod cua;
pub mod gate_log;

pub use cua::*;

pub(crate) use goat2_host_api as api;
pub(crate) use goat2_host_assets::assets;
pub(crate) use goat2_host_kit::util;
pub(crate) use goat2_host_screen::{cursor, screen};
pub(crate) use goat2_host_store as store;
