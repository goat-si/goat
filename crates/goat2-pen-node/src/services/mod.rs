//! Services: the `service.register` holder (queue 16, 4,096-byte lines) and its ops `service.clients`,
//! `service.clients.vouch`, `service.invite` and `service.invite.cancel`; PENSVC/1 delivery (nonce, HMAC,
//! identity line); `service.dial`, `service.dial.direct` and `service.dial.primary` (a separate pool of 512 slots
//! that releases the control slot, 1 MiB frames).
//!
//! Ports: `pen/internal/daemon/services.go`, `servicedial.go`, `holder.go`, `clientops.go`, `identityline.go`.
//!
//! Owner: lane P2-E (services).
//! Scaffolded by P2-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 2").
//! The lane adds its files in this folder and declares them here; `lib.rs` and `Cargo.toml` belong to the P2-A
//! integrator.
