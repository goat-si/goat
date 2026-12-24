//! A person using the desktop yields only the window the agent is driving.
//!
//! An uncovered keyboard or pointer event does not pause the host. Agent input to that window
//! is refused, nothing sent, until the person has been idle and the agent has observed the
//! window again. Input to other windows, and every read, keeps going.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::screen::app_port::AppError;
#[cfg(test)]
use crate::screen::collab::SurfaceCollabState;
use crate::screen::collab::{CollabBoard, CollabGate, HumanInputKind};

use super::super::input_log::InputKind;
use super::super::leases::HumanInput;
use super::{CuaAppEngine, not_sent, now_ms};

/// Yield key used when the agent's target window is not known: every input call yields.
const ALL_WINDOWS: &str = "*";

fn window_key(window_id: u64) -> String {
    format!("w:{window_id}")
}

/// Pointer settles quickly; a key, or an event whose kind we cannot tell, settles slowly.
pub(super) fn human_kind(kind: Option<InputKind>) -> HumanInputKind {
    match kind {
        Some(InputKind::Pointer) => HumanInputKind::Tap,
        Some(InputKind::Keyboard) | None => HumanInputKind::Typing,
    }
}

fn stronger(left: CollabGate, right: CollabGate) -> CollabGate {
    match (left, right) {
        (
            CollabGate::Yield {
                retry_after_ms: left_ms,
            },
            CollabGate::Yield {
                retry_after_ms: right_ms,
            },
        ) => CollabGate::Yield {
            retry_after_ms: left_ms.max(right_ms),
        },
        (CollabGate::Yield { .. }, _) => left,
        (_, CollabGate::Yield { .. }) => right,
        (CollabGate::NeedsObserve, _) | (_, CollabGate::NeedsObserve) => CollabGate::NeedsObserve,
        (CollabGate::Continue, CollabGate::Continue) => CollabGate::Continue,
    }
}

#[derive(Default)]
struct AgentWindows {
    /// Open agent input calls, newest last. `None` when that call has no window.
    open: Vec<(String, Option<u64>)>,
    /// Window of the most recent agent input that named one.
    recent: Option<u64>,
}

/// Per-engine yield clocks. Time is the wall clock unless a test pins it.
pub(super) struct WindowYield {
    board: Mutex<CollabBoard<String>>,
    windows: Mutex<AgentWindows>,
    now_override: Mutex<Option<u64>>,
    /// Inputs by a person, whichever window they were counted against.
    person_inputs: AtomicU64,
}

impl Default for WindowYield {
    fn default() -> Self {
        Self {
            board: Mutex::new(CollabBoard::default()),
            windows: Mutex::new(AgentWindows::default()),
            now_override: Mutex::new(None),
            person_inputs: AtomicU64::new(0),
        }
    }
}

impl WindowYield {
    fn lock_board(&self) -> std::sync::MutexGuard<'_, CollabBoard<String>> {
        self.board.lock().unwrap_or_else(|err| err.into_inner())
    }

    fn lock_windows(&self) -> std::sync::MutexGuard<'_, AgentWindows> {
        self.windows.lock().unwrap_or_else(|err| err.into_inner())
    }

    pub(super) fn now(&self) -> u64 {
        if let Some(now) = *self
            .now_override
            .lock()
            .unwrap_or_else(|err| err.into_inner())
        {
            return now;
        }
        u64::try_from(now_ms()).unwrap_or(0)
    }

    #[cfg(test)]
    pub(super) fn set_now(&self, now_ms: u64) {
        *self
            .now_override
            .lock()
            .unwrap_or_else(|err| err.into_inner()) = Some(now_ms);
    }

    /// The agent started an input call. A window id of 0 is not a window.
    pub(super) fn note_open(&self, call: &str, window_id: Option<u64>) {
        let window_id = window_id.filter(|id| *id > 0);
        let mut windows = self.lock_windows();
        windows.open.retain(|(key, _)| key != call);
        windows.open.push((call.to_owned(), window_id));
        if let Some(id) = window_id {
            windows.recent = Some(id);
        }
    }

    pub(super) fn end_open(&self, call: &str) {
        self.lock_windows().open.retain(|(key, _)| key != call);
    }

    /// Open input's window, else the most recent one, else every window.
    fn yield_key(&self) -> String {
        let windows = self.lock_windows();
        if let Some(id) = windows.open.iter().rev().find_map(|(_, window)| *window) {
            return window_key(id);
        }
        windows
            .recent
            .map(window_key)
            .unwrap_or_else(|| ALL_WINDOWS.to_owned())
    }

    /// The person's input is counted against the window the agent last drove, which may not be the
    /// one they used. This count changes with any of it.
    pub(super) fn person_inputs(&self) -> u64 {
        self.person_inputs.load(Ordering::SeqCst)
    }

    pub(super) fn note_human(&self, kind: HumanInputKind) {
        self.person_inputs.fetch_add(1, Ordering::SeqCst);
        let key = self.yield_key();
        let now = self.now();
        self.lock_board().note_human_input(key, now, kind);
    }

    /// Gate one agent input. An unknown window still yields when the fail-safe key is set.
    pub(super) fn gate(&self, window_id: Option<u64>) -> CollabGate {
        let now = self.now();
        let board = self.lock_board();
        let all = ALL_WINDOWS.to_owned();
        let mut gate = board.gate(&all, now);
        if let Some(id) = window_id.filter(|id| *id > 0) {
            let key = window_key(id);
            gate = stronger(gate, board.gate(&key, now));
        }
        gate
    }

    /// Time left on the longest yield of any window (launching an app takes focus from all).
    pub(super) fn any_yield_ms(&self) -> Option<u64> {
        let now = self.now();
        self.lock_board().any_yield_ms(now)
    }

    /// A screenshot, window state or element listing finished. An observation taken while the
    /// person is still active does not count; the board decides.
    pub(super) fn mark_observed(&self, window_id: Option<u64>) {
        let now = self.now();
        let mut board = self.lock_board();
        if let Some(id) = window_id.filter(|id| *id > 0) {
            let key = window_key(id);
            board.mark_observed(&key, now);
        }
        let all = ALL_WINDOWS.to_owned();
        board.mark_observed(&all, now);
    }

    #[cfg(test)]
    pub(super) fn state(&self, window_id: Option<u64>) -> SurfaceCollabState {
        let now = self.now();
        let board = self.lock_board();
        let all = ALL_WINDOWS.to_owned();
        let mut state = board.state(&all, now);
        if let Some(id) = window_id.filter(|id| *id > 0) {
            let key = window_key(id);
            state = SurfaceCollabState::strongest([state, board.state(&key, now)]);
        }
        state
    }

    #[cfg(test)]
    pub(super) fn clear_clocks(&self) {
        self.lock_board().clear_all();
    }
}

impl CuaAppEngine {
    /// Refuses an agent input, nothing sent, while its window (or every window) is yielded.
    #[allow(clippy::result_large_err)] // reason: AppError is the crate-wide computer-use error type
    pub(super) fn refuse_window_yield(&self, window_id: Option<u64>) -> Result<(), AppError> {
        match self.window_yield.gate(window_id) {
            CollabGate::Continue => Ok(()),
            CollabGate::Yield { retry_after_ms } => Err(not_sent(
                "screen_paused",
                "A person is using this window.",
                "Wait, then observe the window and call again.",
            )
            .with_retry_after_ms(retry_after_ms)),
            CollabGate::NeedsObserve => Err(not_sent(
                "screen_paused",
                "A person used this window.",
                "Observe the window, then call again.",
            )),
        }
    }

    /// Refuses an app launch, nothing sent, while a person is using any window: launching moves
    /// focus away from whatever the person is typing into.
    #[allow(clippy::result_large_err)] // reason: AppError is the crate-wide computer-use error type
    pub(super) fn refuse_launch_during_yield(&self) -> Result<(), AppError> {
        match self.window_yield.any_yield_ms() {
            None => Ok(()),
            Some(retry_after_ms) => Err(not_sent(
                "screen_paused",
                "A person is using the desktop.",
                "Wait, then observe and launch the app again.",
            )
            .with_retry_after_ms(retry_after_ms)),
        }
    }

    /// Judges one observed event. An uncovered person event yields the driven window and hides
    /// the cursor overlay. It does not hard-pause the host.
    pub(super) fn ingest_person_input(&self, now: i64, at: i64, kind: Option<InputKind>) -> bool {
        let judged = self.pause().human_input(now, &[(at, kind)]);
        if judged != HumanInput::Paused {
            return false;
        }
        self.window_yield.note_human(human_kind(kind));
        self.live_control_state.revoke_remote();
        self.pause_all_cursors(super::CursorHideReason::HumanInput);
        self.overlay_bridge
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clear_active_for_suppression();
        super::hide_active_overlay_with_reason(&self.active_kill, "human_input");
        self.live_frames_signal.bump();
        true
    }

    pub(super) fn mark_window_observed(&self, window_id: Option<u64>) {
        self.window_yield.mark_observed(window_id);
    }

    #[cfg(all(test, unix))]
    pub(super) fn set_window_yield_now(&self, now_ms: u64) {
        self.window_yield.set_now(now_ms);
    }

    #[cfg(all(test, unix))]
    pub(super) fn clear_window_yields(&self) {
        self.window_yield.clear_clocks();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_target_yields_every_window_and_a_known_one_does_not() {
        let yield_board = WindowYield::default();
        yield_board.set_now(1_000);
        yield_board.note_human(HumanInputKind::Tap);
        assert!(matches!(
            yield_board.gate(Some(7)),
            CollabGate::Yield {
                retry_after_ms: 750
            }
        ));
        assert!(matches!(
            yield_board.gate(None),
            CollabGate::Yield {
                retry_after_ms: 750
            }
        ));
        assert_eq!(yield_board.state(Some(7)), SurfaceCollabState::Yield);
        yield_board.clear_clocks();
        yield_board.note_open("call", Some(7));
        yield_board.end_open("call");
        yield_board.set_now(2_000);
        yield_board.note_human(HumanInputKind::Tap);
        assert!(matches!(
            yield_board.gate(Some(7)),
            CollabGate::Yield { .. }
        ));
        assert_eq!(yield_board.gate(Some(8)), CollabGate::Continue);
        yield_board.set_now(2_750);
        assert_eq!(yield_board.gate(Some(7)), CollabGate::NeedsObserve);
        yield_board.mark_observed(Some(8));
        assert_eq!(yield_board.gate(Some(7)), CollabGate::NeedsObserve);
        yield_board.mark_observed(Some(7));
        assert_eq!(yield_board.gate(Some(7)), CollabGate::Continue);
    }
}
