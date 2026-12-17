//! The Pen node's data home for the Rust Pen host (`goat2-pen-*`, Phase 0 blueprint
//! `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md`; lane P1-B devlog
//! `docs/design/devlog/2026-12-18-pen-host-rust-p1-b-store-mesh.md`).
//!
//! Lane P1-B owns every module. Until the default flips, Rust writes only what Go reads (D7): Go's exact JSON shape,
//! Go's locks both ways, and the account and deletion state check of D7a before any lock, write or socket. Layer 2.

pub mod account_state;
pub mod atomic;
pub mod config;
pub mod dirs;
pub mod error;
pub mod forgets;
pub mod identity;
pub mod lock;
pub mod mesh_file;
pub mod offers;
pub mod pending;
pub mod pq_marker;
#[cfg(windows)]
mod private_windows;
pub mod versions;

pub use dirs::{ChannelTag, Home};
pub use error::{Result, StoreError};
