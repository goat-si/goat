//! The single writer of the mesh store and its view: invites (plain `invite` only; a request carrying
//! `subject`, `mintId` or `expiresAt`, even null, is refused until P2-G as `boundinvite.go:76-93` and
//! `control.go:282-289` detect it), hello and versions, push and sync, join by token and the joining-out guard,
//! revoke, leave, adopt, name and owner, with the D7a transition check before every commit; the `name`, `owner`,
//! `reconnect`, `relays`, `adopt`, `push`, `revoke`, `leave`, `join`, `invite` and `traffic.report` ops.
//!
//! Ports: `pen/internal/daemon/ops.go`, `push.go`, `presence.go`, `versions.go`, `outgoing.go`, and the
//! `shared.go` symbols P2-A delegates: the install and login commands and `CompromisedNextSteps`.
//!
//! Owner: lane P2-B (membership).
//! Scaffolded by P2-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 2").
//! The lane adds its files in this folder and declares them here; `lib.rs` and `Cargo.toml` belong to the P2-A
//! integrator.
