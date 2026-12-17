//! The phone's Pen services beyond the machine socket (design Phase 2, lane L2-A): the pure Rust core that replaces the
//! Go `goat-pen` bridge for pairing, account sign-in and admission, the account room and push.
//!
//! - [pairing]: the service invite pairing handle (`ServicePair`: ordered HTTP/1.1 over the framed pairing stream,
//!   8 MiB answers, 202 then a long poll), the pairing exchange and the probe that recovers a lost 200.
//! - [login]: device login start, poll and slow down, the Apple exchange, and the account phone admission entry point.
//! - [room]: the room key fetched over a framed listed stream (memory only) and the account room's encrypted presence.
//! - [push]: push device registration and the silent badge sync payload.
//!
//! No secret (room key, entitlement, push token, assertion, device code) is ever written to a log, an error text or a
//! `Debug` output. The buffers this crate owns that hold one (request bodies, bridge JSON, parsed wire strings, the
//! room's keys) are zeroized when dropped; transient copies inside serde_json, hyper and the TLS stack are not.

pub mod login;
pub mod pairing;
pub mod push;
pub mod room;
