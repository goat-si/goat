//! The timers of the bot guards (goat2-host-bot `bot::guards`), set through the host's options.

use std::time::Duration;

/// Guard timers; [Default] is v1's values, tests shrink them.
#[derive(Debug, Clone)]
pub struct GuardOptions {
    pub ack_after: Duration,
    pub fixed_after: Duration,
    pub check_every: Duration,
    /// How often expired agent asks are closed (`bot::expiry` of goat2-host-core).
    pub expiry_tick: Duration,
    /// The bot's own time to tell the person a worker's result, from the report or from the wake
    /// that asks for it.
    pub child_result_fallback_after: Duration,
    /// More of it while the bot's answer is being written.
    pub child_result_streaming_grace: Duration,
    /// The longest a completed result waits for other work of the bot. Longer than the watchdog's
    /// stall alert (20 minutes), so a worker that hangs is dealt with first, and short enough that
    /// the person hears the finished part of long work.
    pub child_result_hold_max: Duration,
    /// The longest a failed or stopped result waits for a busy bot, and the longest a woken bot
    /// may work on its answer.
    pub child_failure_hold_max: Duration,
}

impl Default for GuardOptions {
    fn default() -> Self {
        Self {
            ack_after: Duration::from_millis(20_000),
            fixed_after: Duration::from_millis(55_000),
            check_every: Duration::from_millis(5_000),
            expiry_tick: Duration::from_millis(5_000),
            child_result_fallback_after: Duration::from_secs(120),
            child_result_streaming_grace: Duration::from_secs(30),
            child_result_hold_max: Duration::from_secs(30 * 60),
            child_failure_hold_max: Duration::from_secs(5 * 60),
        }
    }
}
