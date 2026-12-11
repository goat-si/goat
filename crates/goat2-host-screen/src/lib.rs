//! GOAT 2 host: screen (screen and code cell processes, tab relay, headless browser, app port, cell
//! journal, upload guard, Windows sandbox) and the agent cursor, moved out of goat2-host (PART_HOT
//! Wave 1c, `docs/structure/41_host_crates.md`). goat2-host re-exports each module at its old path
//! (`goat2_host::screen::...`, `goat2_host::cursor::...`) and keeps the one headless browser test that
//! opens a whole `Host`.
//!
//! Both modules keep their folders (`src/screen/`, `src/cursor/`) so every moved file is a git rename.

pub mod chrome_bridge;
pub mod cursor;
pub mod direct_cdp;
pub mod screen;

// Moved out of goat2-host: the old in-crate paths `crate::api::...`, `crate::secrets::...` and
// `crate::util::...` keep resolving.
pub(crate) use goat2_host_api as api;
pub(crate) use goat2_host_kit::util;
pub use goat2_host_secrets as secrets;
