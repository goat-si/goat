//! GOAT 2 host: assets, files and html_render, moved out of goat2-host together because the three
//! modules call each other (PART_HOT Wave 1c, `docs/structure/41_host_crates.md`). goat2-host
//! re-exports each module at its old path (`crate::assets::...`, `crate::files::...`,
//! `crate::html_render::...`) and keeps `files/ws.rs`, the WebSocket glue that needs `WsHost` and the
//! connection types, in the facade.
//!
//! Each module keeps its folder (`src/<module>/`) so every moved file is a git rename.

// Linked so its isolation runs before the tests.
#[cfg(test)]
use goat2_host_testkit as _;

pub mod app_bundle;
pub mod appearance;
pub mod artifact_ai;
pub mod artifact_render;
pub mod artifact_snapshot;
pub mod assets;
pub mod files;
pub mod html_render;

// Moved out of goat2-host: the old in-crate paths `crate::api::...`, `crate::store::...` and
// `crate::util::...` keep resolving.
pub(crate) use goat2_host_api as api;
pub(crate) use goat2_host_kit::util;
pub(crate) use goat2_host_store as store;
