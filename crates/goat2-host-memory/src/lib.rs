//! GOAT 2 host: the memory pieces that need no thread host (access, bot_notes, extract, model_manager,
//! receipts, watcher) and `bot/notes`, moved out of goat2-host (PART_HOT Wave 1c,
//! `docs/structure/41_host_crates.md`). goat2-host re-exports them at `goat2_host::memory` and
//! `goat2_host::bot::notes`, and keeps the memory glue that needs the running host there (`service`,
//! `dream`, `mcp`, `commands`, `context`, `recall`, `links`, `peer`: they reach `ws::peer`,
//! `pen_links`, `control_plane`, `remote_links` or the memory service that holds them).
//!
//! The module keeps its folder (`src/memory/`) so every moved file is a git rename.

pub(crate) use goat2_host_api as api;
pub(crate) use goat2_host_kit::{http_guard, util};

mod memory;

pub use memory::*;

/// `bot/notes` (one markdown notes file per bot) and the notes writer lock it shares with
/// `memory::bot_notes`; goat2-host re-exports both at their old paths (`bot::notes`,
/// `bot::mcp::NOTES_LOCK`).
pub mod bot {
    pub mod notes;

    pub mod mcp {
        use std::sync::Mutex;

        /// One writer at a time per process for notes files. Writes run synchronously while it is held
        /// (no await in between), so a cancelled request can never leave a write going on after it
        /// released this lock or its run fence.
        pub static NOTES_LOCK: Mutex<()> = Mutex::new(());
    }
}
