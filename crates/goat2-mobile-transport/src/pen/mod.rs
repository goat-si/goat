//! Pen 2 mobile client protocol implementation in pure Rust (`Stage 4`).
//!
//! Verified identically against Go's `pen/` implementation via `pen/conformance-vectors/`:
//! - [identity]: Ed25519 + X25519 keypairs, RFC 7748 validation, nodeId, fingerprint, phone derivation.
//! - [noise]: `Noise_IK_25519_ChaChaPoly_BLAKE2s`, `Noise_IKpsk2`, ML-KEM-768 hybrid, `rekey:65536`, explained refusals.
//! - [wire]: Close codes, 5-byte mux frames, relay origins, cumulative ACKs, v2 tunnels, Pairing QR v1/v2.
//! - [stream]: Inner encrypted `DATA`/`FIN`/`CREDIT` byte-stream framing and 512 KiB flow control.
//! - [pathrace]: Candidate deduplication, staggered head starts, `RelayWinnerCache`, MagicDNS Quad100 validation,
//!   the process network path generation ([pathrace::forget_paths]).
//! - [magicnames]: The process cache of MagicDNS names resolved through Quad100 (TTL, one lookup in flight).
//! - [login]: Ed25519 login proofs and strict-JSON assertion verification.
//! - [session]: The closed set of phone sessions (`Listed`, `ServicePair`, `Account`, `Addrs`) and their handshakes.
//! - [dial_policy]: Relay roles and what the process remembers between dials ([offline_memory], [standby_backoff]).
//! - [failback]: Live failback of a relay socket to the node's primary relay (injectable clock, coalesced).
//! - [account]: The account phone admission (one raw `phone-admit` record each way, SAS check).
//! - [client]: Async WebSocket-over-Pen client with platform-selected TLS and binary/Z1 hook.
//!
//! [identity], [noise], [wire], [stream] and [login] live in `goat2-pen-proto` since gate X-1
//! (`docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md`, D3) and are re-exported here unchanged.

pub mod account;
pub mod client;
pub mod dial_policy;
pub mod direct_hints;
pub mod failback;
pub mod magicnames;
pub mod offline_memory;
pub mod pathrace;
pub mod session;
pub mod standby_backoff;

pub use goat2_pen_proto::pen::{identity, login, noise, stream, wire};
pub use goat2_pen_proto::{machine_check, secret_seal};
