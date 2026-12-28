//! The Pen node (daemon) for the Rust Pen host (`goat2-pen-*`, Phase 0 blueprint
//! `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md`, "Phase 2"; P2-0 devlog
//! `docs/design/devlog/2026-12-18-pen-host-rust-migration-p2-0-scaffold.md`).
//!
//! One folder per Phase 2 lane, so the lanes work in disjoint files: `runtime` and `control` (P2-A), `membership`
//! (P2-B), `links` (P2-C), `sessions` (P2-D), `services` (P2-E), `discovery` (P2-F), `account` (P2-G), `clients`
//! (P2-H) and `dashboard` (P2-I). Each lane declares its own files in its folder's `mod.rs`. This file, the manifest
//! and the CLI wiring in `goat2-pen-cli` belong to the P2-A integrator from P2-0 on.
//!
//! Until the default flips, the node writes only what Go reads (D7) and refuses a home whose security state it cannot
//! honour yet (D7a). Layer 3; never depends on a `goat2-host*` crate (D10) or on `quinn`.
//!
//! The contracts the lanes share (P2-A, `docs/design/devlog/2026-12-18-pen-host-rust-migration-p2-a-runtime-control.md`):
//!
//! - [`runtime::Core`], shared as `Arc<Core>`: keys, home, config, the published view, the relay and direct boards,
//!   the bus, the ports and the dial pool. Only `std::sync` locks, never held across an `.await`.
//! - [`runtime::Core::commit_mesh`]: the single mesh writer, with the D7a transition check before every commit and
//!   Go's save-failure rule (in memory and published, not acknowledged, retried).
//! - [`runtime::Core::admit`]: the admission gate every session, listener and stream registers with, so a revoke or
//!   the fail-closed state closes it synchronously, before the bus announces it.
//! - [`runtime::Event`] on [`runtime::Bus`]: view changes, revokes, link changes, fail-closed and shutdown.
//! - [`runtime::Lane`] / [`runtime::Install`]: a lane registers its control ops ([`control::OpHandler`] over an owned
//!   [`control::ControlConn`]), its ports, the features it serves and its tasks; the integrator adds
//!   `daemon.install(&lane)` to `goat2-pen-cli`'s `up` verb.
//! - [`wiring::NodeLanes`]: lanes P2-B to P2-F built around one accept queue with their ports connected (the outgoing
//!   sessions membership and services need, the desks sessions hand paths to, relay knowledge, `traffic.report`,
//!   the pushes on uplink-up and on a newly signed addrs record); `up` installs it.

pub mod account;
pub mod clients;
pub mod control;
pub mod dashboard;
pub mod discovery;
pub mod links;
pub mod membership;
pub mod runtime;
pub mod services;
pub mod sessions;
pub mod standby;
pub mod wiring;

pub use runtime::{
    Core, Daemon, DaemonError, Event, Install, Lane, Options, StopReason, channel_preflight,
    preflight,
};
