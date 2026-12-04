//! GOAT 2 host: computer use (`cua` minus its two facade glue files), moved out of goat2-host (PART_HOT
//! Wave 1c, `docs/structure/41_host_crates.md`). goat2-host re-exports it at `goat2_host::cua` and
//! keeps the glue there: `desk` (the host approval desk, which opens requests on the running `Host`)
//! and `desktop_apps` (the `@` picker listing, which mints icon URLs through the facade's assets).
//!
//! The module keeps its folder (`src/cua/`) so every moved file is a git rename.

mod cua;

pub use cua::*;

// Moved out of goat2-host: the old in-crate paths `crate::api::...`, `crate::cursor::...`,
// `crate::screen::...` and `crate::util::...` keep resolving.
pub(crate) use goat2_host_api as api;
pub(crate) use goat2_host_kit::util;
pub(crate) use goat2_host_screen::{cursor, screen};
