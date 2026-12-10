//! GOAT 2 host: computer use, moved out of goat2-host (PART_HOT Wave 1c,
//! `docs/structure/41_host_crates.md`). goat2-host-core re-exports it at `crate::cua` and keeps
//! the glue that needs the running `Host` there: `desk` (the host approval desk, which opens
//! requests on the running host). The desk's log readers (`desk_log`), the `@` picker listing
//! (`desktop_apps`) and the approval gates' log view (`gate_log`) moved here in PART_HOT W4 lane B1b.
//!
//! The module keeps its folder (`src/cua/`) so every moved file is a git rename.
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

mod cua;
pub mod gate_log;

pub use cua::*;

// Moved out of goat2-host: the old in-crate paths `crate::api::...`, `crate::cursor::...`,
// `crate::screen::...` and `crate::util::...` keep resolving.
pub(crate) use goat2_host_api as api;
pub(crate) use goat2_host_assets::assets;
pub(crate) use goat2_host_kit::util;
pub(crate) use goat2_host_screen::{cursor, screen};
pub(crate) use goat2_host_store as store;
