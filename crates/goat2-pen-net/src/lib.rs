//! Relay client, stream splice, traffic counters and path race for the Rust Pen host (`goat2-pen-*`, Phase 0 blueprint
//! `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md`).
//!
//! Lane P1-D owns every module. Layer 2; never depends on a `goat2-host*` crate (D10).
//!
//! Every timer runs on an injected [`clock::Clock`] ([`clock::SystemClock`] in production, [`clock::ManualClock`] in
//! tests), and every timer and limit is listed in [`limits::TABLE`] with the Go `path:line` that defines it. Go's
//! `context.Context` cancellation is [`clock::Cancel`]; dropping a future cancels it as well. Links are
//! [`conn::Link`] / [`conn::Conn`] trait objects, so the node (P2) runs Noise sessions over any of them: an uplink's
//! sessions ([`uplink`]), client sockets and the dial race ([`socket`]), v2 tunnel sessions ([`tunnels`]), direct
//! listener sessions ([`direct`]) and in-memory pipes ([`conn::pipe`]).

pub mod clock;
pub mod conn;
pub mod direct;
pub mod limits;
pub mod liveness;
pub mod pathrace;
pub mod proxy;
pub mod socket;
pub mod splice;
pub mod tls;
pub mod traffic;
pub mod tunnels;
pub mod uplink;
pub mod ws;
