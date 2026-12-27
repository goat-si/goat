//! Codex account rate limits as the host's usage snapshot. The parsing and the merged state live in
//! goat2-usage; the engine reads account/rateLimits/read and hands its answers over.

pub(crate) use goat2_usage::codex::usage::unavailable_snapshot;
pub use goat2_usage::codex::usage::{
    AccountUsage, CreditsSnapshot, REVERIFY_MS, RateLimitSnapshot, RateLimitWindow, RateLimitsRead,
    ResetCredit, ResetCreditsSummary, SpendControlLimit, credits, merge, parse_token_usage,
    read_has_main_limit, reset_credits, snapshot_from_read, windows,
};
