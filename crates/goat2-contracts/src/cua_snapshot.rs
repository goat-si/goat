//! Wire tokens for a desktop observation delta against an earlier snapshot.
//!
//! `SNAPSHOT_NOT_FOUND` is the refusal code. `details.reason` is one of
//! [SNAPSHOT_MISS_EXPIRED], [SNAPSHOT_MISS_PRUNED], or [SNAPSHOT_MISS_UNKNOWN].

/// The caller named a snapshot the host will not diff against.
pub const SNAPSHOT_NOT_FOUND: &str = "SNAPSHOT_NOT_FOUND";

/// The baseline was stored and then aged out.
pub const SNAPSHOT_MISS_EXPIRED: &str = "expired";

/// The baseline was dropped to stay within the in-memory cap.
pub const SNAPSHOT_MISS_PRUNED: &str = "pruned";

/// The host has no record of this snapshot id.
pub const SNAPSHOT_MISS_UNKNOWN: &str = "unknown";

/// Default lifetime of an in-memory snapshot baseline, in seconds.
pub const SNAPSHOT_TTL_DEFAULT_SECS: u64 = 300;

/// Env var that overrides [SNAPSHOT_TTL_DEFAULT_SECS].
pub const SNAPSHOT_TTL_ENV: &str = "GOAT2_CUA_SNAPSHOT_TTL_SECS";
