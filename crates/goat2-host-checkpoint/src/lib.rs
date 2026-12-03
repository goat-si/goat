//! GOAT 2 host: checkpoint (turn checkpoints and the Changes tab's diffs), moved out of goat2-host
//! (PART_HOT Wave 1a, `docs/structure/41_host_crates.md`). goat2-host re-exports it at
//! `goat2_host::checkpoint` and keeps the store/worktree glue (`serve_diff`, `serve_patch`) there.
//!
//! The module keeps its folder (`src/checkpoint/`) so every moved file is a git rename.

mod checkpoint;

pub use checkpoint::*;
