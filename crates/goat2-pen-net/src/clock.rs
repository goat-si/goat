//! The injected clock every timer of this crate runs on, so backoff and deadlines are tested without sleeping.
//!
//! Owner: lane P1-D (net). Ports: the timers of `pen/internal/relay` and `pen/internal/pathrace`.
//! Scaffolded by P1-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md`.
