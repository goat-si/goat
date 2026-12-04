//! Moved to goat2-host-service (PART_HOT Wave 2, W2-service); `crate::service::...` keeps resolving.
//! The fleet updater test that drives a whole host stays here (`host_tests.rs`).

pub use goat2_host_service::service::*;

#[cfg(test)]
mod host_tests;
