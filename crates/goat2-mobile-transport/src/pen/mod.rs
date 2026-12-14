//! Pen 2 mobile client protocol implementation in pure Rust (`Stage 4`).
//!
//! Verified identically against Go's `pen/` implementation via `pen/conformance-vectors/`:
//! - [identity]: Ed25519 + X25519 keypairs, RFC 7748 validation, nodeId, fingerprint, phone derivation.
//! - [noise]: `Noise_IK_25519_ChaChaPoly_BLAKE2s`, `Noise_IKpsk2`, ML-KEM-768 hybrid, `rekey:65536`, explained refusals.
//! - [wire]: Close codes, 5-byte mux frames, relay origins, cumulative ACKs, v2 tunnels, Pairing QR v1/v2.
//! - [stream]: Inner encrypted `DATA`/`FIN`/`CREDIT` byte-stream framing and 512 KiB flow control.
//! - [pathrace]: Candidate deduplication, staggered head starts, `RelayWinnerCache`, MagicDNS Quad100 validation.
//! - [login]: Ed25519 login proofs and strict-JSON assertion verification.
//! - [client]: Async WebSocket-over-Pen client with explicit `ring`-backed `rustls` and binary/Z1 hook.

pub mod client;
pub mod identity;
pub mod login;
pub mod noise;
pub mod pathrace;
pub mod stream;
pub mod wire;
