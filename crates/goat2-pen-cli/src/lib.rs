//! The `goat2-pen-rust` / `goat2-dev-pen-rust` command line (`goat2-pen-*`, Phase 0 blueprint
//! `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md`).
//!
//! Lane P1-C wrote every module, the two binaries and the differential harness in `tests/` (D8), which runs Go
//! `goat2-pen` built from the same checkout as the oracle. From P2-0 on, the P2-A integrator owns this file, the
//! manifest and `verbs/mod.rs`, and each Phase 2 lane owns its verb files in `verbs/` (each file names its lane).
//! The binaries are `src/bin/goat2-pen-rust.rs` and
//! `src/bin/goat2-dev-pen-rust.rs`: Cargo names a `src/bin/<name>.rs` target `<name>`, so they need no manifest
//! entry, and each fixes one channel in its `main` (D2). Never `goat2-pen-rs`: that name is the phone library.
//! Layer 4; never depends on a `goat2-host*` crate (D10).

pub mod channel;
pub mod control_client;
mod isprint;
pub mod pq_flag;
pub mod usage;
pub mod verbs;
