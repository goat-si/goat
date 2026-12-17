//! `Conn`: one relay message link (send, receive, close codes, queue limit 1 to 16 MiB).
//!
//! Owner: lane P1-D (net). Ports: `pen/internal/relay/conn.go`.
//! Scaffolded by P1-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md`.
