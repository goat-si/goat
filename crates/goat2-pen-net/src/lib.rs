//! Relay client, stream splice, traffic counters and path race for the Rust Pen host (`goat2-pen-*`, Phase 0 blueprint
//! `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md`).
//!
//! Lane P1-D owns every module. Layer 2; never depends on a `goat2-host*` crate (D10).

pub mod clock;
pub mod conn;
pub mod direct;
pub mod limits;
pub mod pathrace;
pub mod socket;
pub mod splice;
pub mod traffic;
pub mod tunnels;
pub mod uplink;
