//! GOAT 2 host: skills (global skills inventory, built-in skills, skill frontmatter and plugin
//! roots), moved out of goat2-host (PART_HOT Wave 1a, `docs/structure/41_host_crates.md`).
//! goat2-host re-exports it at `goat2_host::skills`. The module keeps its old folder
//! (`src/skills/`) so every moved file is a pure git rename.

pub mod commands;
mod skills;

pub use skills::*;
