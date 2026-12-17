//! Stream splice with credit between a session's stream records and a local socket.
//!
//! Owner: lane P1-D (net). Ports: `pen/internal/stream/stream.go` (the record framing itself is `goat2_pen_proto::stream`).
//! Scaffolded by P1-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md`.
