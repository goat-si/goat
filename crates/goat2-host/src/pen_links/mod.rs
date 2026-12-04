//! Moved to goat2-host-mesh (PART_HOT Wave 2 W2-mesh); `crate::pen_links::...` and
//! `goat2_host::pen_links::...` keep resolving.
//!
//! The two-host integration tests build whole `Host`s and peer routers, so they stay in the facade.

pub use goat2_host_mesh::pen_links::*;

#[cfg(test)]
#[path = "../pen_links_integration_tests.rs"]
mod integration_tests;
