//! Sans-IO responder policy over `noise::ResponderHandshake`: kind dispatch (session, join, account), PSK by callback, explained refusals, PQ bookkeeping, deadlines as values.
//!
//! Owner: lane P1-A (proto). Ports: `pen/internal/session/session.go`, `rekey.go`, and the admission dispatch of `pen/internal/daemon/accept.go`.
//! Scaffolded by P1-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md`.
