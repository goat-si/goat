//! Chrome MV3 Native Messaging bridge: OS-hardened local IPC, symmetric chunk framing,
//! mutual HMAC-SHA256 authentication, multi-profile broker, thin stdio shim, and 3-OS installer.
//!
//! Security boundaries (fail-closed):
//! - No TCP port unless a person turns on `ws_bridge`: Chrome launches `goat2-host --chrome-native-host` over stdio, and
//!   the shim connects to the running `goat2-host` over a `0700`/`0600` Unix domain socket with
//!   `peer_cred()` UID verification (macOS/Linux) or a user-SID SDDL Named Pipe with
//!   `PIPE_REJECT_REMOTE_CLIENTS` and `EqualSid` verification (Windows).
//! - Pre-auth control frames are capped at 16 KiB and scanned for duplicate JSON object keys
//!   before `serde_json` parsing.
//! - Outbound Host -> Extension frames stay <= 900,000 B (well under Chrome's 1 MiB Native
//!   Messaging hard limit) via symmetric 768 KiB UTF-8 chunking.
//! - Bridge secrets never appear in `Debug`, `Display`, CLI arguments, or logs.

pub mod auth;
pub mod broker;
pub mod event_bus;
pub mod extension_package;
pub mod framing;
pub mod installer;
pub mod ipc;
pub mod shim;
pub mod uninstall;
pub mod ws_bridge;

#[cfg(test)]
pub(crate) mod tests;

/// Stable Chrome Native Messaging host identifier.
pub const NATIVE_HOST_NAME: &str = "com.goat.browser_bridge";

/// Development-channel Chrome Native Messaging host identifier.
pub const NATIVE_HOST_NAME_DEV: &str = "com.goat.browser_bridge.dev";

/// Early-exit CLI flag passed to `goat2-host` by the Native Messaging manifest wrapper.
pub const NATIVE_HOST_FLAG: &str = "--chrome-native-host";

/// Wire protocol major version negotiated in `hello` / `auth.challenge` / `auth.ok`.
pub const PROTOCOL_VERSION: u32 = 1;

/// Maximum single outbound Host -> Extension Native Messaging frame size (Chrome hard cap is 1 MiB).
pub const MAX_HOST_FRAME_BYTES: usize = 900_000;

/// Payload size threshold above which symmetric UTF-8 chunking is applied (768 KiB).
pub const CHUNK_THRESHOLD_BYTES: usize = 786_432;

/// Maximum inbound Extension -> Host frame or reassembled payload size (8 MiB).
pub const MAX_CLIENT_FRAME_BYTES: usize = 8 * 1024 * 1024;

/// Maximum pre-auth control frame size (16 KiB).
pub const MAX_PRE_AUTH_FRAME_BYTES: usize = 16 * 1024;

/// Maximum chunks permitted in one chunked message stream.
pub const MAX_CHUNK_COUNT: usize = 12;

/// Maximum concurrent incomplete chunk streams per connection.
pub const MAX_CONCURRENT_CHUNK_STREAMS: usize = 8;

/// Expiration window for incomplete chunk streams (30 seconds).
pub const CHUNK_STREAM_TTL_MS: u64 = 30_000;

/// Challenge lifetime for mutual HMAC authentication (10 seconds).
pub const CHALLENGE_TTL_MS: u64 = 10_000;

/// Maximum tolerated client/host clock skew during authentication (30 seconds).
pub const MAX_CLOCK_SKEW_MS: u64 = 30_000;

/// Heartbeat ping interval (20 seconds). Chrome stops an extension worker after 30 idle seconds.
pub const HEARTBEAT_INTERVAL_MS: u64 = 20_000;

/// Heartbeat liveness timeout without pong (90 seconds).
pub const HEARTBEAT_TIMEOUT_MS: u64 = 90_000;

/// Wall-clock delta above which a sleep/wake jump is detected (60 seconds).
pub const SLEEP_WAKE_JUMP_THRESHOLD_MS: u64 = 60_000;

/// Grace window granted after a detected OS sleep/wake clock jump (15 seconds).
pub const SLEEP_WAKE_GRACE_MS: u64 = 15_000;
