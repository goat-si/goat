//! GOAT 2 host: memory and `bot/notes`, moved out of goat2-host (PART_HOT Wave 1c: access, bot_notes,
//! extract, model_manager, receipts, watcher; Wave 2 W2-memA: service, dream, mcp, commands, context,
//! recall, links, peer; `docs/structure/41_host_crates.md`). goat2-host re-exports them at
//! `goat2_host::memory` and `goat2_host::bot::notes`, and keeps only the dream leader oracle there
//! (`HostDreamLeaderOracle`: it reads the host's control plane and Pen links).
//!
//! The module keeps its folder (`src/memory/`) so every moved file is a git rename.

pub(crate) use goat2_host_api as api;
pub(crate) use goat2_host_kit::{http_guard, util};

/// Path aliases for the moved glue: `crate::ws::peer` and `crate::remote_links` name what the facade
/// re-exports from goat2-host-peer at those paths (W2-boot).
pub(crate) mod ws {
    pub(crate) mod peer {
        pub(crate) use goat2_host_peer::access::PeerAccess;
        pub(crate) use goat2_host_peer::hello::this_hello;
        pub(crate) use goat2_host_peer::peer::*;
    }
}

pub(crate) mod remote_links {
    pub(crate) use goat2_host_peer::hello::{HelloCheck, read_hello};
}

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
