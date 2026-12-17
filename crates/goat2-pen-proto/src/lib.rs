//! Pen 2 protocol for the Rust Pen host, daemon and relay (`goat2-pen-*`, Phase 0 blueprint
//! `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md`).
//!
//! Phase 1 facade (decision D3). [`pen`] re-exports the phone transport's `identity`, `noise`, `wire`, `stream`
//! and `login` modules from `goat2-mobile-transport` (built with `default-features = false`, so no QUIC stack), and the
//! crate root aliases the same five. Their signatures are the phone crate's public API, frozen for Phase 1. Code in this
//! crate reaches them only through `crate::pen::*` or `crate::*`, never `goat2_mobile_transport::`, so gate X-1 can
//! move the five files to `src/pen/` and flip the dependency without touching a caller. `pathrace` stays out of the
//! facade: `goat2-pen-net` ports Go's race plan until X-2.
//!
//! The other modules are host-only and owned by lanes P1-A (all except `strictjson` and `mesh`) and P1-B
//! (`strictjson`, `mesh`). Layer 1 in Phase 1, layer 0 after X-1.

pub mod pen {
    //! The Pen protocol modules shared with the phone. Gate X-1 moves their source here.
    pub use goat2_mobile_transport::pen::{identity, login, noise, stream, wire};
}

pub use pen::{identity, login, noise, stream, wire};

pub mod challenge;
pub mod control;
pub mod mesh;
pub mod node_identity;
pub mod pq;
pub mod renewal;
pub mod responder;
pub mod strictjson;
pub mod tokens;
