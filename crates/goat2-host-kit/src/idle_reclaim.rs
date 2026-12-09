//! Idle engine reclaim and idle actor eviction policy (Part 4 P4-D, PERF-P1-03).
//!
//! An idle thread keeps its engine process only while it pays for itself. A resumable engine (the
//! next start continues the same conversation from its `EngineRef`) is stopped after a short idle
//! time and resumed on the next turn; the one thread a person looks at (the warm slot, K = 1)
//! keeps it longer so a reply right after a turn starts at once. An engine is never stopped while
//! that would lose something: a non-resumable engine (its context lives only in the process) and
//! an engine with process-bound background work (background commands, async subagents, a held
//! wake turn, which die with the process however long they run) are kept.
//!
//! The host's actor applies the verdict; this module only decides, so the rules are tested here
//! without a host.

use std::time::Duration;

/// How long an idle, resumable engine is kept after its last run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IdleTtl {
    /// The warm slot: the most recently used thread someone watches.
    pub focused: Duration,
    /// Every other thread; never longer than `focused`.
    pub unfocused: Duration,
}

impl IdleTtl {
    /// `unfocused` is clamped to `focused`, so a host that sets one short idle time (tests) keeps
    /// it for every thread.
    pub fn new(focused: Duration, unfocused: Duration) -> Self {
        Self {
            focused,
            unfocused: unfocused.min(focused),
        }
    }
}

/// What the host knows about one idle engine when its idle timer fires.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct IdleEngine {
    /// A new process started from the thread's engine reference continues this conversation.
    pub resumable: bool,
    /// The engine reports process-bound background work still running.
    pub background_work: bool,
    /// The thread holds the warm slot ([warm_slot]).
    pub focused: bool,
}

/// What the actor does with an idle engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdleVerdict {
    /// Stop the process; the next turn resumes it.
    Reclaim,
    /// Look again after this long.
    CheckAgainIn(Duration),
    /// Never stop it for idleness (its context lives only in the process).
    Keep,
}

/// The verdict for an engine idle for `idle_for`. Background work ends inside the engine without
/// telling the host, so such an engine is looked at again after the short idle time.
pub fn idle_verdict(engine: IdleEngine, idle_for: Duration, ttl: IdleTtl) -> IdleVerdict {
    if !engine.resumable {
        return IdleVerdict::Keep;
    }
    if engine.background_work {
        return IdleVerdict::CheckAgainIn(ttl.unfocused);
    }
    let due = if engine.focused {
        ttl.focused
    } else {
        ttl.unfocused
    };
    match due.checked_sub(idle_for) {
        Some(left) if !left.is_zero() => IdleVerdict::CheckAgainIn(left),
        _ => IdleVerdict::Reclaim,
    }
}

/// K = 1 warm slot: of the threads someone watches (with their last use), the one used last.
pub fn warm_slot<'a, K: 'a>(watched: impl IntoIterator<Item = (&'a K, u64)>) -> Option<&'a K> {
    watched
        .into_iter()
        .max_by_key(|(_, last_use)| *last_use)
        .map(|(key, _)| key)
}

/// SB-04: a machine may set its own reclaim times (`GOAT2_ENGINE_IDLE_RECLAIM_FOCUSED_SECS`,
/// `GOAT2_ENGINE_IDLE_RECLAIM_UNFOCUSED_SECS`, read by the host's options). Shorter than this would
/// stop an engine between two quick messages.
pub const IDLE_TTL_OVERRIDE_MIN: Duration = Duration::from_secs(5);
/// Longer than this is the old fixed idle stop ([goat2_contracts::limits::ENGINE_IDLE_STOP_SECS]).
pub const IDLE_TTL_OVERRIDE_MAX: Duration =
    Duration::from_secs(goat2_contracts::limits::ENGINE_IDLE_STOP_SECS);

/// A reclaim time from a whole number of seconds, held within [IDLE_TTL_OVERRIDE_MIN] and
/// [IDLE_TTL_OVERRIDE_MAX]; no value or an unreadable one keeps `default`.
pub fn idle_ttl_override(raw: Option<&str>, default: Duration) -> Duration {
    match raw.map(str::trim).and_then(|text| text.parse::<u64>().ok()) {
        // Clamped as seconds first: a huge number must not overflow Duration.
        Some(secs) => Duration::from_secs(secs.clamp(
            IDLE_TTL_OVERRIDE_MIN.as_secs(),
            IDLE_TTL_OVERRIDE_MAX.as_secs(),
        )),
        None => default,
    }
}

/// The warm slot's reclaim time on this machine: `GOAT2_ENGINE_IDLE_RECLAIM_FOCUSED_SECS` or
/// [goat2_contracts::limits::ENGINE_IDLE_RECLAIM_FOCUSED_SECS] ([idle_ttl_override]).
pub fn focused_ttl_from_env() -> Duration {
    ttl_from_env(
        "GOAT2_ENGINE_IDLE_RECLAIM_FOCUSED_SECS",
        goat2_contracts::limits::ENGINE_IDLE_RECLAIM_FOCUSED_SECS,
    )
}

/// Every other thread's reclaim time on this machine: `GOAT2_ENGINE_IDLE_RECLAIM_UNFOCUSED_SECS`
/// or [goat2_contracts::limits::ENGINE_IDLE_RECLAIM_UNFOCUSED_SECS] ([idle_ttl_override]).
pub fn unfocused_ttl_from_env() -> Duration {
    ttl_from_env(
        "GOAT2_ENGINE_IDLE_RECLAIM_UNFOCUSED_SECS",
        goat2_contracts::limits::ENGINE_IDLE_RECLAIM_UNFOCUSED_SECS,
    )
}

/// How long an actor whose idle engine was stopped stays in host memory
/// ([goat2_contracts::limits::ACTOR_IDLE_RETENTION_SECS]).
pub const ACTOR_IDLE_RETENTION: Duration =
    Duration::from_secs(goat2_contracts::limits::ACTOR_IDLE_RETENTION_SECS);

fn ttl_from_env(key: &str, default_secs: u64) -> Duration {
    idle_ttl_override(
        std::env::var(key).ok().as_deref(),
        Duration::from_secs(default_secs),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const TTL: IdleTtl = IdleTtl {
        focused: Duration::from_secs(120),
        unfocused: Duration::from_secs(30),
    };

    fn engine(resumable: bool, background_work: bool, focused: bool) -> IdleEngine {
        IdleEngine {
            resumable,
            background_work,
            focused,
        }
    }

    #[test]
    fn an_unfocused_resumable_engine_is_reclaimed_after_the_short_ttl() {
        let idle = engine(true, false, false);
        assert_eq!(
            idle_verdict(idle, Duration::from_secs(10), TTL),
            IdleVerdict::CheckAgainIn(Duration::from_secs(20))
        );
        assert_eq!(
            idle_verdict(idle, Duration::from_secs(30), TTL),
            IdleVerdict::Reclaim
        );
    }

    #[test]
    fn the_warm_slot_keeps_its_engine_for_the_focused_ttl() {
        let focused = engine(true, false, true);
        assert_eq!(
            idle_verdict(focused, Duration::from_secs(30), TTL),
            IdleVerdict::CheckAgainIn(Duration::from_secs(90))
        );
        assert_eq!(
            idle_verdict(focused, Duration::from_secs(120), TTL),
            IdleVerdict::Reclaim
        );
    }

    #[test]
    fn a_non_resumable_engine_is_never_reclaimed() {
        for (background_work, focused) in [(false, false), (true, false), (false, true)] {
            let idle = engine(false, background_work, focused);
            assert_eq!(
                idle_verdict(idle, Duration::from_secs(24 * 60 * 60), TTL),
                IdleVerdict::Keep
            );
        }
    }

    #[test]
    fn background_work_keeps_the_engine_however_long_it_runs() {
        let busy = engine(true, true, false);
        assert_eq!(
            idle_verdict(busy, Duration::from_secs(5 * 60 * 60), TTL),
            IdleVerdict::CheckAgainIn(TTL.unfocused)
        );
    }

    #[test]
    fn one_short_idle_time_applies_to_every_thread() {
        let ttl = IdleTtl::new(Duration::from_millis(150), Duration::from_secs(30));
        assert_eq!(ttl.unfocused, Duration::from_millis(150));
        assert_eq!(
            idle_verdict(engine(true, false, true), Duration::from_millis(150), ttl),
            IdleVerdict::Reclaim
        );
    }

    #[test]
    fn the_warm_slot_is_the_most_recently_used_watched_thread() {
        let (a, b, c) = ("a", "b", "c");
        assert_eq!(warm_slot([(&a, 3), (&b, 9), (&c, 5)]), Some(&b));
        assert_eq!(warm_slot::<&str>([]), None);
    }

    #[test]
    fn a_machine_override_sets_a_reclaim_time_within_its_bounds() {
        let default = Duration::from_secs(30);
        assert_eq!(idle_ttl_override(None, default), default);
        assert_eq!(
            idle_ttl_override(Some("90"), default),
            Duration::from_secs(90)
        );
        assert_eq!(
            idle_ttl_override(Some(" 45 "), default),
            Duration::from_secs(45)
        );
        // Too short would stop an engine between two quick messages; too long is the old idle stop.
        assert_eq!(idle_ttl_override(Some("0"), default), IDLE_TTL_OVERRIDE_MIN);
        assert_eq!(
            idle_ttl_override(Some("86400"), default),
            IDLE_TTL_OVERRIDE_MAX
        );
        assert_eq!(
            idle_ttl_override(Some("18446744073709551615"), default),
            IDLE_TTL_OVERRIDE_MAX,
            "a huge number is clamped, not an overflow"
        );
        assert_eq!(IDLE_TTL_OVERRIDE_MIN, Duration::from_secs(5));
        assert_eq!(
            IDLE_TTL_OVERRIDE_MAX,
            Duration::from_secs(goat2_contracts::limits::ENGINE_IDLE_STOP_SECS)
        );
        for unreadable in ["", "ten", "-5", "1.5", "60s"] {
            assert_eq!(idle_ttl_override(Some(unreadable), default), default);
        }
    }
}
