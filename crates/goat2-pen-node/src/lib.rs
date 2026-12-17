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
