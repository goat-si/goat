//! Pen 2 protocol for the host, daemon and relay. [`pen`] is shared with the phone and
//! re-exported at the crate root and through `goat2_mobile_transport::pen`.
//! See `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md`.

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
