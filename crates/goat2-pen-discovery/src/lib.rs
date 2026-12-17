//! LAN and tailnet discovery for the Rust Pen host (`goat2-pen-*`, Phase 0 blueprint
//! `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md`).
//!
//! Lane P1-E owns every module. No OS resolver changes: MagicDNS only talks to Quad100. Layer 2.

pub mod directaddrs;
pub mod magicdns;
pub mod mdns;
