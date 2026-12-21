//! The Pen relay server for the Rust Pen host (`goat2-pen-*`, Phase 0 blueprint
//! `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md`, "Phase 3"; P3-0 devlog
//! `docs/design/devlog/2026-12-18-pen-host-rust-migration-p3-0-scaffold.md`). It ports
//! `pen/internal/relayserver` (Go stays the oracle) and is served by `goat2-pen-rust relay serve`.
//!
//! One folder per Phase 3 lane, so the lanes work in disjoint files: `transport`, `budget` and `room` (P3-A),
//! `tunnel` (P3-B), `policy` and `accounting` (P3-C), `serve` and `extensions` (P3-D). Each lane declares its
//! own files in its folder's `mod.rs` and owns the settings section there. The load and soak harness (P3-E) lives in
//! `goat2-pen-cli`'s `tests/relay_load*`.
//!
//! The root modules are the contracts the lanes share. P3-0 wrote them; from P3-0 on they, this file and the manifest
//! belong to the P3-A integrator, and another lane changes them only through the coordinator:
//!
//! - [`contract`]: the relay contract's limits, sizes and close codes, and [`Limits`] (the timeouts).
//! - [`route`]: which handler a request path reaches on the public and on the admin listener.
//! - [`config::Config`]: every setting Go keeps on `relayserver.Server`, one section per lane.
//! - [`hooks`]: [`Role`], [`ReadKind`] and the [`Hooks`] observers (Go's `Hooks`, used by tests and P3-E).
//! - [`clock::Clock`]: the wall clock behind TTLs, leases, entitlement times and the meter (Go's `Server.Now`).
//! - [`service`]: [`RelayService`], what `serve` (P3-D) runs on its listeners and what the relay core (P3-A)
//!   implements, and [`MemoryPressure`], the cgroup check (P3-D) the core asks before each upgrade.
//! - [`error::Error`]: what starting and serving the relay fails with.
//!
//! Handles Go also keeps on `Server` (the entitlement verifier, the JWT verifier, the push service, the traffic log
//! writer, quota account mapping, the revocation-store-full callback) are not settings: the lane that owns each type
//! passes it to the core's constructor when P3-A wires the lanes together.
//!
//! Layer 3; never depends on a `goat2-host*` crate (D10) or on `quinn`.

pub mod accounting;
pub mod budget;
pub mod clock;
pub mod config;
pub mod contract;
pub mod error;
pub mod extensions;
pub mod hooks;
pub mod policy;
pub mod room;
pub mod route;
pub mod serve;
pub mod service;
pub mod transport;
pub mod tunnel;
pub mod webhook_ingress;

pub use clock::{Clock, SystemClock};
pub use config::Config;
pub use contract::Limits;
pub use error::Error;
pub use hooks::{Hooks, NoHooks, ReadKind, Role};
pub use route::Route;
pub use service::{Body, MemoryPressure, Peer, RelayService};
pub use transport::{CapAdmission, CapListener, CoreMeterState, CoreRelayFactory, Relay, Wiring};
