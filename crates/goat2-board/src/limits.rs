//! Board limits: hop, cooldown, rate and broadcast bounds, plus the wire limits from the contracts.

pub use goat2_contracts::{
    BOARD_ATTACHMENTS_MAX, BOARD_ATTACHMENTS_MAX_TOTAL_BYTES, BOARD_BROADCAST_MAX_MEMBERS,
    BOARD_CLIENT_REQUEST_ID_MAX_BYTES, BOARD_ID_PREFIX, BOARD_PLAN_MAX_OUTCOMES,
    BOARD_READ_MAX_LIMIT, BOARD_TEXT_MAX_BYTES, BOARD_WAIT_MAX_TIMEOUT_MS,
};
pub const MAX_AUTO_HOPS: u32 = 4;
pub const PAIR_COOLDOWN_MS: u64 = 30_000;
pub const RATE_WINDOW_MS: u64 = 300_000;
pub const RATE_MAX_EVENTS: usize = 20;
pub const RATE_PENALTY_MS: u64 = 600_000;
pub const BROADCAST_COOLDOWN_MS: u64 = 60_000;
pub const IDEMPOTENCY_WINDOW_MS: u64 = 86_400_000;
