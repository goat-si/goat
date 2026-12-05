//! Fan-out of coalesced cursor snapshots to the WebSocket subscribers of each thread (the
//! `agent_cursor` frame; owner 2026-11-29). Written new for GOAT 2.
//!
//! [`ScreenCursorPhases`] publishes every event here (its sink is [`CursorHub::publish`]); the
//! [`CursorRelay`] decides what goes out now and what waits for the next tick; one flusher task
//! sleeps until the relay's next deadline (no timer while nothing is held). A `subscribe_thread`
//! connection calls [`CursorHub::subscribe`] after `thread_caught_up`: it gets the latest snapshot
//! of each live target, then every later frame for that thread.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use goat2_contracts::{AgentCursorSnapshot, ThreadId};
use tokio::sync::{Notify, mpsc};

use super::phases::{CursorPhaseEvent, ScreenCursorPhases};
use super::relay::{CURSOR_FRAME_GAP, CursorFrame, CursorRelay};

struct HubState {
    relay: CursorRelay,
    subscribers: HashMap<ThreadId, Vec<mpsc::UnboundedSender<AgentCursorSnapshot>>>,
}

/// Listener attached by the desktop computer-use engine to drive the macOS helper's fd 3
/// native overlay directly from host cursor phase events (including `overlay_only` toggles).
pub type NativeOverlaySink = Arc<dyn Fn(&CursorPhaseEvent) + Send + Sync>;

/// Coalescing, per-thread fan-out of agent cursor snapshots.
pub struct CursorHub {
    state: Mutex<HubState>,
    native_overlay: Mutex<Option<NativeOverlaySink>>,
    wake: Notify,
}

impl CursorHub {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(HubState {
                relay: CursorRelay::new(CURSOR_FRAME_GAP),
                subscribers: HashMap::new(),
            }),
            native_overlay: Mutex::new(None),
            wake: Notify::new(),
        })
    }

    /// Attaches a native overlay listener that receives every cursor phase event (including
    /// `overlay_only` toggles from `screen.cursor.setEnabled`) in sequence order.
    pub fn set_native_overlay_sink(
        &self,
        sink: impl Fn(&CursorPhaseEvent) + Send + Sync + 'static,
    ) {
        *self
            .native_overlay
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::new(sink));
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HubState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The host's cursor phases with their events routed here (and to any attached native
    /// overlay listener).
    pub fn phases(self: &Arc<Self>) -> ScreenCursorPhases {
        let hub = self.clone();
        // Overlay-only toggles (screen.cursor.setEnabled) go only to the native overlay;
        // WebSocket surfaces keep showing every phase, as v1's live view did.
        ScreenCursorPhases::new(move |event: CursorPhaseEvent| {
            let native = hub
                .native_overlay
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
            if let Some(sink) = native {
                sink(&event);
            }
            if !event.overlay_only {
                hub.publish(event.thread_id, event.snapshot);
            }
        })
    }

    /// Take a snapshot for a thread now: sent at once, or held for the target's next tick.
    pub fn publish(&self, thread_id: ThreadId, snapshot: AgentCursorSnapshot) {
        let mut state = self.lock();
        let frames = state.relay.push(thread_id, snapshot, Instant::now());
        for frame in frames {
            fan_out(&mut state, frame);
        }
        let held = state.relay.next_deadline().is_some();
        drop(state);
        if held {
            self.wake.notify_one();
        }
    }

    /// Subscribe to a thread's cursor: the latest snapshot of each live target, then a receiver of
    /// every later frame. Dropping the receiver unsubscribes.
    pub fn subscribe(
        &self,
        thread_id: &ThreadId,
    ) -> (
        Vec<AgentCursorSnapshot>,
        mpsc::UnboundedReceiver<AgentCursorSnapshot>,
    ) {
        let (tx, rx) = mpsc::unbounded_channel();
        let mut state = self.lock();
        // Closed connections and replaced reset receivers would otherwise stay registered until a
        // frame went to their thread: prune every thread here (subscriptions are rare, frames not).
        state.subscribers.retain(|_, list| {
            list.retain(|tx| !tx.is_closed());
            !list.is_empty()
        });
        let current = state.relay.current(thread_id);
        state
            .subscribers
            .entry(thread_id.clone())
            .or_default()
            .push(tx);
        (current, rx)
    }

    /// Send every held snapshot that is due now; returns when the next one is due.
    fn flush(&self) -> Option<Instant> {
        let mut state = self.lock();
        for frame in state.relay.flush_due(Instant::now()) {
            fan_out(&mut state, frame);
        }
        state.relay.next_deadline()
    }

    /// The flusher: run once per host on the tokio runtime. Sleeps while nothing is held.
    pub async fn run(self: Arc<Self>) {
        loop {
            match self.flush() {
                Some(deadline) => {
                    tokio::select! {
                        _ = tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)) => {}
                        _ = self.wake.notified() => {}
                    }
                }
                None => self.wake.notified().await,
            }
        }
    }
}

fn fan_out(state: &mut HubState, frame: CursorFrame) {
    if let Some(list) = state.subscribers.get_mut(&frame.thread_id) {
        list.retain(|tx| tx.send(frame.snapshot.clone()).is_ok());
        if list.is_empty() {
            state.subscribers.remove(&frame.thread_id);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use goat2_contracts::{AgentCursorPhase, AgentCursorPoint};

    use super::*;
    use crate::cursor::{ScreenTargetKind, ScreenTargetRef};

    fn target(thread: &str) -> ScreenTargetRef {
        ScreenTargetRef {
            thread_id: ThreadId::new(thread),
            id: "tab".into(),
            kind: ScreenTargetKind::Tab,
            environment_id: "env".into(),
            run_id: "run".into(),
            turn_id: "turn".into(),
            generation: 1,
        }
    }

    #[tokio::test]
    async fn a_subscriber_gets_its_threads_frames_coalesced_and_a_late_one_gets_the_replay() {
        let hub = CursorHub::new();
        tokio::spawn(hub.clone().run());
        let phases = hub.phases();
        let (replay, mut rx) = hub.subscribe(&ThreadId::new("t1"));
        assert!(replay.is_empty());
        let (_, mut other) = hub.subscribe(&ThreadId::new("t2"));

        let r = target("t1");
        let _call = phases.track(&r, 1.into()); // thinking: first frame, sent now
        for i in 0..20 {
            phases.pointed(
                &r,
                AgentCursorPoint {
                    fx: i as f64 / 20.0,
                    fy: 0.5,
                },
                false,
            );
        }
        let first = rx.recv().await.unwrap();
        assert_eq!(first.phase, AgentCursorPhase::Thinking);
        // Drain until quiet: the moves arrive coalesced (one frame per tick, however the scheduler
        // spread the 20 calls) and the last frame carries the last point.
        let mut moves = Vec::new();
        while let Ok(Some(s)) = tokio::time::timeout(Duration::from_millis(150), rx.recv()).await {
            moves.push(s);
        }
        let moved = moves.last().cloned().expect("at least one move frame");
        assert_eq!(
            moved.point,
            Some(AgentCursorPoint {
                fx: 19.0 / 20.0,
                fy: 0.5
            })
        );
        assert!(
            moves.len() < 20,
            "coalesced: {} frames for 20 moves",
            moves.len()
        );
        assert!(other.try_recv().is_err(), "another thread gets nothing");

        let (late, _rx2) = hub.subscribe(&ThreadId::new("t1"));
        assert_eq!(late.len(), 1);
        assert_eq!(late[0].point, moved.point);
    }

    #[tokio::test]
    async fn ending_the_run_sends_a_final_hidden_and_leaves_nothing_to_replay() {
        let hub = CursorHub::new();
        tokio::spawn(hub.clone().run());
        let phases = hub.phases();
        let (_, mut rx) = hub.subscribe(&ThreadId::new("t1"));
        let r = target("t1");
        let call = phases.track(&r, 1.into());
        phases.pointed(&r, AgentCursorPoint { fx: 0.5, fy: 0.5 }, false);
        phases.finish_run("run");
        drop(call);
        let mut last = None;
        while let Ok(Some(s)) = tokio::time::timeout(Duration::from_millis(200), rx.recv()).await {
            last = Some(s);
        }
        assert_eq!(last.unwrap().phase, AgentCursorPhase::Hidden);
        let (replay, _) = hub.subscribe(&ThreadId::new("t1"));
        assert!(replay.is_empty(), "a reconnect draws no stale cursor");
    }
    #[tokio::test]
    async fn toggling_the_overlay_sends_the_surfaces_nothing_and_moves_still_arrive() {
        let hub = CursorHub::new();
        tokio::spawn(hub.clone().run());
        let phases = hub.phases();
        let (_, mut rx) = hub.subscribe(&ThreadId::new("t1"));
        let r = target("t1");
        let _call = phases.track(&r, 1.into());
        assert_eq!(rx.recv().await.unwrap().phase, AgentCursorPhase::Thinking);
        phases.set_enabled("run", false);
        assert!(
            tokio::time::timeout(Duration::from_millis(100), rx.recv())
                .await
                .is_err(),
            "no frame for a toggle"
        );
        phases.pointed(&r, AgentCursorPoint { fx: 0.3, fy: 0.5 }, false);
        let moved = tokio::time::timeout(Duration::from_millis(500), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(moved.point, Some(AgentCursorPoint { fx: 0.3, fy: 0.5 }));
    }

    #[test]
    fn subscribe_prunes_closed_subscribers_of_every_thread() {
        let hub = CursorHub::new();
        let quiet = ThreadId::from("quiet");
        let (_, gone) = hub.subscribe(&quiet);
        let (_, also_gone) = hub.subscribe(&quiet);
        drop(gone);
        drop(also_gone);
        let (_, _kept) = hub.subscribe(&ThreadId::from("other"));
        let state = hub.lock();
        assert!(
            !state.subscribers.contains_key(&quiet),
            "a quiet thread keeps no closed sender"
        );
        assert_eq!(state.subscribers.len(), 1);
    }

    #[tokio::test]
    async fn native_overlay_sink_receives_phase_points_and_overlay_only_toggles() {
        let hub = CursorHub::new();
        let seen: Arc<Mutex<Vec<CursorPhaseEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let seen_clone = seen.clone();
        hub.set_native_overlay_sink(move |event| {
            seen_clone.lock().unwrap().push(event.clone());
        });
        let phases = hub.phases();
        let r = target("t1");
        let _call = phases.track(&r, 1.into());
        phases.pointed(&r, AgentCursorPoint { fx: 0.4, fy: 0.6 }, true);
        phases.set_enabled("run", false);
        phases.set_enabled("run", true);

        let recorded = seen.lock().unwrap();
        assert_eq!(recorded.len(), 4);
        assert_eq!(recorded[0].snapshot.phase, AgentCursorPhase::Thinking);
        assert_eq!(recorded[1].snapshot.phase, AgentCursorPhase::Acting);
        assert_eq!(
            recorded[1].snapshot.point,
            Some(AgentCursorPoint { fx: 0.4, fy: 0.6 })
        );
        assert!(recorded[2].overlay_only);
        assert!(!recorded[2].overlay_enabled);
        assert!(recorded[3].overlay_only);
        assert!(recorded[3].overlay_enabled);
    }
}
