//! Pen 2 test peers. They replace the Go helper programs of `pen/` that the Rust tests ran (Phase 4c,
//! docs/design/devlog/2026-12-26-pen-go-retirement-4c-part2-tests.md). A dev-dependency only.
//!
//! - [`login_service`]: the fake login service (Go `pen/internal/logintest`).
//! - [`responder`]: the reference phone responder (Go `pen/internal/phoneoracle` `Responder`, `pen/internal/interoptest`).
//! - [`pairing`]: the pairing code a phone computes for itself.
//! - [`pen_binary`]: the `goat2-pen-rust` of this checkout, for the crates cargo gives no `CARGO_BIN_EXE_` to.
//! - [`raw_initiator`]: a phone that sends a non-canonical payload line.
//!
//! What Go answered is not computed here: it is recorded in each crate's `tests/go_recorded/`.

pub mod login_service;
pub mod pairing;
pub mod pen_binary;
pub mod raw_initiator;
pub mod responder;

pub use login_service::{LoginOptions, LoginService};
pub use pen_binary::pen_binary;
pub use raw_initiator::{RawInitiator, RawSession};
pub use responder::Responder;
