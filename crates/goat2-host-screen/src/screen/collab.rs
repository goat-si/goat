//! Co-driving between a person and the agent on one surface: a browser tab (`screen.tab()`), a
//! desktop window (`screen.app()`) or a phone (`screen.phone()`).
//!
//! A person who touches, clicks or types on a surface the agent is driving never ends the agent's
//! run. The surface yields: agent mutations are refused with nothing sent and a `retryAfterMs`
//! hint until the person has been idle for [HUMAN_TAP_SETTLE_MS] (clicks, taps) or
//! [HUMAN_TYPING_SETTLE_MS] (typing). The agent then has to take a fresh observation before its
//! next mutation, so stale references and the person's edits are never overwritten.
//!
//! [SurfaceCollabState] names the five states every surface reports. [HumanYieldClock] is the
//! pure timer for one surface; [CollabBoard] keys clocks by device, window or tab. Callers pass
//! a monotonic `now_ms`, so the logic is deterministic under test.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::Mutex;
use std::time::Instant;

use serde::Serialize;

/// Idle time after a person's click or tap before the agent may act again.
pub const HUMAN_TAP_SETTLE_MS: u64 = 750;
/// Idle time after a person's key press or text input before the agent may act again.
pub const HUMAN_TYPING_SETTLE_MS: u64 = 3_000;

/// The co-driving state of one surface, from the agent's point of view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SurfaceCollabState {
    /// The agent may act.
    Continue,
    /// A person is using the surface right now; the agent waits and resumes on its own after the
    /// settle time and a fresh observation.
    Yield,
    /// A person took over explicitly, a dirty-field conflict is open, or an authentication
    /// handoff is pending. The run stays alive until the person hands control back.
    SoftPause,
    /// The surface cannot be driven (control disabled, privacy curtain, locked device).
    Blocked,
    /// Emergency stop. Only an explicit resume lifts it.
    HardStop,
}

impl SurfaceCollabState {
    /// Rank used to combine several sources: a stronger state always wins.
    pub fn rank(self) -> u8 {
        match self {
            Self::Continue => 0,
            Self::Yield => 1,
            Self::SoftPause => 2,
            Self::Blocked => 3,
            Self::HardStop => 4,
        }
    }

    /// The strongest of `states`, or [SurfaceCollabState::Continue] when there are none.
    pub fn strongest(states: impl IntoIterator<Item = Self>) -> Self {
        states
            .into_iter()
            .max_by_key(|state| state.rank())
            .unwrap_or(Self::Continue)
    }

    /// Wire spelling, the same in Rust, the desktop app and the web client.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Continue => "CONTINUE",
            Self::Yield => "YIELD",
            Self::SoftPause => "SOFT_PAUSE",
            Self::Blocked => "BLOCKED",
            Self::HardStop => "HARD_STOP",
        }
    }

    /// Only [SurfaceCollabState::Continue] lets an agent mutation through.
    pub fn allows_agent_input(self) -> bool {
        self == Self::Continue
    }
}

/// What a person did on a surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HumanInputKind {
    /// A click, tap, scroll or hardware button.
    Tap,
    /// A key press, text or IME composition.
    Typing,
}

impl HumanInputKind {
    pub fn settle_ms(self) -> u64 {
        match self {
            Self::Tap => HUMAN_TAP_SETTLE_MS,
            Self::Typing => HUMAN_TYPING_SETTLE_MS,
        }
    }
}

/// The answer for one agent mutation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollabGate {
    /// Send it.
    Continue,
    /// A person is using the surface: refuse with nothing sent and ask to retry after this long.
    Yield { retry_after_ms: u64 },
    /// The person has finished, but the agent has not observed the surface since: refuse with
    /// nothing sent until a fresh observation.
    NeedsObserve,
}

/// The yield timer for one surface.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HumanYieldClock {
    last_input_ms: Option<u64>,
    typing: bool,
    needs_observe: bool,
}

impl HumanYieldClock {
    /// Records a person's input at `now_ms`. Returns true when it opened a new yield episode
    /// (the surface was not yielding before).
    pub fn note_human_input(&mut self, now_ms: u64, kind: HumanInputKind) -> bool {
        let opened = self.yield_remaining_ms(now_ms).is_none();
        if opened {
            self.typing = false;
        }
        self.last_input_ms = Some(self.last_input_ms.map_or(now_ms, |last| last.max(now_ms)));
        self.typing |= kind == HumanInputKind::Typing;
        self.needs_observe = true;
        opened
    }

    fn settle_ms(&self) -> u64 {
        if self.typing {
            HUMAN_TYPING_SETTLE_MS
        } else {
            HUMAN_TAP_SETTLE_MS
        }
    }

    /// Time left in the current yield, or `None` when the person has been idle long enough.
    pub fn yield_remaining_ms(&self, now_ms: u64) -> Option<u64> {
        let last = self.last_input_ms?;
        let until = last.saturating_add(self.settle_ms());
        (until > now_ms).then(|| until - now_ms)
    }

    pub fn gate(&self, now_ms: u64) -> CollabGate {
        match self.yield_remaining_ms(now_ms) {
            Some(retry_after_ms) => CollabGate::Yield { retry_after_ms },
            None if self.needs_observe => CollabGate::NeedsObserve,
            None => CollabGate::Continue,
        }
    }

    /// The agent observed the surface at `now_ms`. An observation taken while the person is still
    /// active does not count: the agent must look again after the settle time. Returns whether
    /// the observation cleared the fresh-observe requirement.
    pub fn mark_observed(&mut self, now_ms: u64) -> bool {
        if self.yield_remaining_ms(now_ms).is_some() {
            return false;
        }
        self.needs_observe = false;
        true
    }

    pub fn state(&self, now_ms: u64) -> SurfaceCollabState {
        if self.yield_remaining_ms(now_ms).is_some() {
            SurfaceCollabState::Yield
        } else {
            SurfaceCollabState::Continue
        }
    }

    /// True once the clock holds nothing worth keeping.
    fn is_idle(&self, now_ms: u64) -> bool {
        !self.needs_observe && self.yield_remaining_ms(now_ms).is_none()
    }
}

/// Yield clocks keyed by surface (device id, window id or tab id).
#[derive(Debug, Clone)]
pub struct CollabBoard<K: Eq + Hash + Clone> {
    clocks: HashMap<K, HumanYieldClock>,
}

impl<K: Eq + Hash + Clone> Default for CollabBoard<K> {
    fn default() -> Self {
        Self {
            clocks: HashMap::new(),
        }
    }
}

impl<K: Eq + Hash + Clone> CollabBoard<K> {
    /// See [HumanYieldClock::note_human_input].
    pub fn note_human_input(&mut self, key: K, now_ms: u64, kind: HumanInputKind) -> bool {
        self.clocks
            .entry(key)
            .or_default()
            .note_human_input(now_ms, kind)
    }

    pub fn gate(&self, key: &K, now_ms: u64) -> CollabGate {
        self.clocks
            .get(key)
            .map_or(CollabGate::Continue, |clock| clock.gate(now_ms))
    }

    /// See [HumanYieldClock::mark_observed]. Drops clocks that no longer hold anything.
    pub fn mark_observed(&mut self, key: &K, now_ms: u64) -> bool {
        let cleared = self
            .clocks
            .get_mut(key)
            .is_none_or(|clock| clock.mark_observed(now_ms));
        self.clocks.retain(|_, clock| !clock.is_idle(now_ms));
        cleared
    }

    pub fn state(&self, key: &K, now_ms: u64) -> SurfaceCollabState {
        self.clocks
            .get(key)
            .map_or(SurfaceCollabState::Continue, |clock| clock.state(now_ms))
    }

    /// The longest yield still running on any surface, for actions that reach every surface at
    /// once (launching an app takes focus from whatever window the person is using).
    pub fn any_yield_ms(&self, now_ms: u64) -> Option<u64> {
        self.clocks
            .values()
            .filter_map(|clock| clock.yield_remaining_ms(now_ms))
            .max()
    }

    /// Forgets one surface (it closed, or an emergency stop or explicit hand-back reset it).
    pub fn clear(&mut self, key: &K) {
        self.clocks.remove(key);
    }

    pub fn clear_all(&mut self) {
        self.clocks.clear();
    }
}

/// A [CollabBoard] keyed by surface id behind a lock, on a monotonic clock that starts when the
/// board is made. Engines share one between the path that hears a person's input and the path
/// that admits agent calls.
#[derive(Debug)]
pub struct LiveCollabBoard {
    origin: Instant,
    /// Added to the clock by tests so they step past a settle time without sleeping.
    skew_ms: std::sync::atomic::AtomicU64,
    board: Mutex<CollabBoard<String>>,
}

impl Default for LiveCollabBoard {
    fn default() -> Self {
        Self {
            origin: Instant::now(),
            skew_ms: std::sync::atomic::AtomicU64::new(0),
            board: Mutex::new(CollabBoard::default()),
        }
    }
}

impl LiveCollabBoard {
    fn now_ms(&self) -> u64 {
        u64::try_from(self.origin.elapsed().as_millis())
            .unwrap_or(u64::MAX)
            .saturating_add(self.skew_ms.load(std::sync::atomic::Ordering::Relaxed))
    }

    /// Moves this board's clock forward (tests only).
    #[cfg(test)]
    pub fn advance_for_test(&self, ms: u64) {
        self.skew_ms
            .fetch_add(ms, std::sync::atomic::Ordering::Relaxed);
    }

    fn with<T>(&self, f: impl FnOnce(&mut CollabBoard<String>, u64) -> T) -> T {
        let now = self.now_ms();
        f(
            &mut self.board.lock().unwrap_or_else(|p| p.into_inner()),
            now,
        )
    }

    pub fn note_human_input(&self, key: &str, kind: HumanInputKind) -> bool {
        self.with(|board, now| board.note_human_input(key.to_owned(), now, kind))
    }

    pub fn gate(&self, key: &str) -> CollabGate {
        self.with(|board, now| board.gate(&key.to_owned(), now))
    }

    pub fn mark_observed(&self, key: &str) -> bool {
        self.with(|board, now| board.mark_observed(&key.to_owned(), now))
    }

    pub fn state(&self, key: &str) -> SurfaceCollabState {
        self.with(|board, now| board.state(&key.to_owned(), now))
    }

    pub fn clear(&self, key: &str) {
        self.with(|board, _| board.clear(&key.to_owned()));
    }

    pub fn clear_all(&self) {
        self.with(|board, _| board.clear_all());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tap_yields_750ms_then_needs_fresh_observe_then_continues() {
        let mut clock = HumanYieldClock::default();
        assert_eq!(clock.gate(0), CollabGate::Continue);
        assert!(clock.note_human_input(1_000, HumanInputKind::Tap));
        assert_eq!(
            clock.gate(1_000),
            CollabGate::Yield {
                retry_after_ms: 750
            }
        );
        assert_eq!(clock.state(1_500), SurfaceCollabState::Yield);
        assert_eq!(clock.gate(1_750), CollabGate::NeedsObserve);
        assert_eq!(clock.state(1_750), SurfaceCollabState::Continue);
        assert!(clock.mark_observed(1_800));
        assert_eq!(clock.gate(1_800), CollabGate::Continue);
    }

    #[test]
    fn typing_extends_the_episode_to_3000ms_from_the_last_key() {
        let mut clock = HumanYieldClock::default();
        assert!(clock.note_human_input(0, HumanInputKind::Tap));
        assert!(!clock.note_human_input(500, HumanInputKind::Typing));
        assert!(!clock.note_human_input(2_000, HumanInputKind::Typing));
        assert_eq!(
            clock.gate(2_000),
            CollabGate::Yield {
                retry_after_ms: 3_000
            }
        );
        assert_eq!(clock.gate(4_999), CollabGate::Yield { retry_after_ms: 1 });
        assert_eq!(clock.gate(5_000), CollabGate::NeedsObserve);
    }

    #[test]
    fn an_observation_during_the_yield_does_not_count() {
        let mut clock = HumanYieldClock::default();
        clock.note_human_input(0, HumanInputKind::Tap);
        assert!(!clock.mark_observed(100));
        assert_eq!(clock.gate(800), CollabGate::NeedsObserve);
        assert!(clock.mark_observed(800));
        assert_eq!(clock.gate(800), CollabGate::Continue);
    }

    #[test]
    fn a_new_episode_after_settling_starts_as_a_tap_again() {
        let mut clock = HumanYieldClock::default();
        clock.note_human_input(0, HumanInputKind::Typing);
        assert!(clock.note_human_input(10_000, HumanInputKind::Tap));
        assert_eq!(
            clock.gate(10_000),
            CollabGate::Yield {
                retry_after_ms: 750
            }
        );
    }

    #[test]
    fn board_scopes_yield_to_one_surface_and_prunes_idle_clocks() {
        let mut board = CollabBoard::<String>::default();
        board.note_human_input("window-a".into(), 0, HumanInputKind::Typing);
        assert!(matches!(
            board.gate(&"window-a".into(), 10),
            CollabGate::Yield { .. }
        ));
        assert_eq!(board.gate(&"window-b".into(), 10), CollabGate::Continue);
        assert_eq!(board.any_yield_ms(10), Some(2_990));
        assert!(board.mark_observed(&"window-a".into(), 3_000));
        assert!(board.clocks.is_empty());
        board.note_human_input("window-a".into(), 4_000, HumanInputKind::Tap);
        board.clear(&"window-a".into());
        assert_eq!(board.gate(&"window-a".into(), 4_001), CollabGate::Continue);
    }

    #[test]
    fn strongest_state_wins() {
        use SurfaceCollabState::*;
        assert_eq!(SurfaceCollabState::strongest([]), Continue);
        assert_eq!(SurfaceCollabState::strongest([Yield, SoftPause]), SoftPause);
        assert_eq!(
            SurfaceCollabState::strongest([HardStop, Yield, Blocked]),
            HardStop
        );
        assert!(Continue.allows_agent_input());
        assert!(!Yield.allows_agent_input());
        assert_eq!(serde_json::to_value(SoftPause).unwrap(), "SOFT_PAUSE");
        assert_eq!(SoftPause.as_str(), "SOFT_PAUSE");
    }
}
