//! GOAT 2 mobile transport core (Part 9, slice P9-1).
//!
//! Pure transport logic shared by the host WebSocket handler, the mobile bridge and a later QUIC
//! listener:
//!
//! - [capability]: the fail-closed negotiation of `transport/quic-v1`, `codec/schema-binary-v1`,
//!   `flow/credit-window-v1` and the optional `codec/zstd-v1`. Binary frames are allowed only when
//!   both the codec and the credit window were negotiated.
//! - [frame]: the SchemaBinary v1 frame codec. The header is checked and the 8 MiB decoded cap is
//!   enforced before any zstd decoding starts, and the decoder never writes past the declared size.
//! - [flow]: the S2 (VT delta) credit window of 256 KiB with an acknowledgement every 4 frames, and the
//!   stream scheduler that always sends S0 (control) first and never holds it back.
//! - [fallback]: QUIC first with a deadline, then the existing WebSocket path, with an outbox that
//!   replays unacknowledged messages once and a receiver that drops the duplicates.
//! - [svc]: phone-side service cores ported from the Go mobile library: sleep ingress v2 (sealed
//!   P-256 envelopes, nodeId-checked sender pins, relay leases and ACK tickets) and the offline trust
//!   outbox v3 (envelopes, first-reply-wins queue, sealed snapshot), byte-compatible with Go.
//! - Optional `quic` feature: QUIC endpoints with TLS 1.3 only, a pinned host certificate, 0-RTT limited to idempotent
//!   frames, priority streams and `Endpoint::rebind` migration.

pub mod capability;
pub mod fallback;
pub mod flow;
pub mod frame;
pub mod liveness;
pub mod pen;
#[cfg(feature = "quic")]
pub mod quic;
pub mod svc;

pub use capability::{Capabilities, GrantError, OfferError};
pub use frame::{DecodeLimits, Frame, FrameError, FrameKind, StreamId};
