//! Relay links: uplink slots, reach, wake (5 s poll, a jump over 10 s), relay recovery (three failed checks over
//! 30 s) and in-band renewal, over `goat2-pen-net`'s `uplink` and `tunnels`.
//!
//! Ports: `pen/internal/daemon/reach.go`, `relayrecovery.go`, `uplink_renew.go`, `wake.go`, and the `shared.go`
//! relay list rules P2-A delegates (`ValidRelays`, `CleanRelays`, `DownloadRelayOf`, `setRelays`).
//!
//! Owner: lane P2-C (links).
//! Scaffolded by P2-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 2").
//! The lane adds its files in this folder and declares them here; `lib.rs` and `Cargo.toml` belong to the P2-A
//! integrator.
