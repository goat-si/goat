//! Phones and browsers (Phase 2b): client admission, phone slots, account phone admission, account room keys,
//! owner lineage, the revocation cache and stream, and temporary web clients.
//!
//! Ports: `pen/internal/daemon/clients.go`, `phoneslots.go`, `phone_account_admit.go`, `account_room_key.go`,
//! `owner_lineage.go`, `revocation.go`, `temp_web.go`.
//!
//! Owner: lane P2-H (phone and browser, Phase 2b).
//! Scaffolded by P2-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 2").
//! The lane adds its files in this folder and declares them here; `lib.rs` and `Cargo.toml` belong to the P2-A
//! integrator.
