//! Pen 2 protocol for the Rust Pen host, daemon and relay (`goat2-pen-*`, Phase 0 blueprint
//! `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md`).
//!
//! [`pen`] holds the `identity`, `noise`, `wire`, `stream` and `login` modules shared with the phone, and the crate
//! root aliases the same five. Gate X-1 (decision D3) moved their files here from `goat2-mobile-transport`, which now
//! depends on this crate and re-exports them as `goat2_mobile_transport::pen::*`, so phone callers kept their paths.
//! `pathrace` stays phone code: `goat2-pen-net` ports Go's race plan until X-2.
//!
//! The other modules are host-only and owned by lanes P1-A (all except `strictjson` and `mesh`) and P1-B
//! (`strictjson`, `mesh`). Layer 0.

pub mod pen {
    //! The Pen protocol modules shared with the phone (`goat2_mobile_transport::pen` re-exports them).
    pub mod identity;
    pub mod login;
    pub mod noise;
    pub mod stream;
    pub mod wire;
}

pub use pen::{identity, login, noise, stream, wire};

pub mod challenge;
pub mod control;
pub mod machine_check;
pub mod mesh;
pub mod node_identity;
pub mod pq;
pub mod relay_roles;
pub mod renewal;
pub mod responder;
pub mod secret_seal;
pub mod strictjson;
pub mod tokens;
pub mod webhook;
