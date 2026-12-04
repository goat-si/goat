//! GOAT 2 host: forge (pull request reads, forge credentials, the forge-helper child process and
//! Git actions), moved out of goat2-host (PART_HOT Wave 1c, `docs/structure/41_host_crates.md`).
//! goat2-host re-exports it at `goat2_host::forge` and keeps the WebSocket glue (`forge/ws.rs`,
//! which needs `WsHost`, worktree wiring and the files module) there.
//!
//! The module keeps its folder (`src/forge/`) so every moved file is a git rename.

mod forge;

pub use forge::*;

// The old in-crate paths `crate::secrets::...` and `crate::worktree::...` keep resolving in the moved
// files (`crate::forge::...` resolves to the module above).
use goat2_host_secrets as secrets;
use goat2_host_worktree as worktree;
