//! The engine's FFI contract: parity with the plain core, bounds, wake-ups once per drain cycle, no lock held while
//! a listener runs (re-entrant calls and foreign drops), failing listeners, and the coalesced heartbeat.

mod support;

use goat2_client_core::{CHANGE_OVERHEAD_BYTES, ClientCore, LogEvent, utf16_len};
use goat2_client_ffi::{
    ActivityListener, ChangeListener, ChangeSignal, ClientCoreEngine, ClientCoreError,
    EngineConfig, IngestFrame, ListenerError, SystemClock, TransportActivity, WindowRequest,
};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use support::{
    ManualClock, Recorder, append, command_output, cursor, log, replace, scope, within_deadline,
};

fn engine_with(config: EngineConfig) -> (Arc<ClientCoreEngine>, ManualClock) {
    let clock = ManualClock::default();
    let engine = ClientCoreEngine::with_clock(config, Box::new(clock.clone())).unwrap();
    (Arc::new(engine), clock)
}

fn engine() -> (Arc<ClientCoreEngine>, ManualClock) {
    engine_with(EngineConfig::default())
}

fn run_start(source: &str) -> Vec<IngestFrame> {
    vec![
        cursor(source, "e1", 1),
        log(
            source,
            LogEvent::RunStarted {
                seq: 2,
                run_id: "r1".into(),
            },
        ),
    ]
}

#[test]
fn ingest_and_drain_match_the_plain_core() {
    let (engine, _) = engine();
    let s = scope("t");
    let mut core = ClientCore::new();
    core.open_scope(&s);
    engine.open_scope(s.clone()).unwrap();

    let steps: Vec<Vec<IngestFrame>> = vec![
        run_start("t"),
        vec![
            append("t", "a", 0, "안녕"),
            append("t", "a", 2, "하세요 😀"),
        ],
        vec![command_output("t", "cmd", 0, "line 1\n")],
        vec![append("t", "b", 5, "gap")],
        vec![replace("t", "a", "다시")],
        vec![IngestFrame::FinishToolOutputs {
            source_thread: "t".into(),
            run_id: "r1".into(),
            item_id: None,
        }],
        vec![append("elsewhere", "x", 0, "ignored")],
        vec![cursor("t", "e2", 1), append("t", "c", 0, "new epoch")],
    ];
    for (i, frames) in steps.into_iter().enumerate() {
        for frame in &frames {
            match frame.clone() {
                IngestFrame::Cursor {
                    source_thread,
                    cursor,
                } => {
                    core.observe_cursor(&s, &source_thread, cursor);
                }
                IngestFrame::Log {
                    source_thread,
                    event,
                } => {
                    core.apply_log_event(&s, &source_thread, &event);
                }
                IngestFrame::TextAppend { frame } => {
                    core.apply_text_append(&s, &frame);
                }
                IngestFrame::FinishToolOutputs {
                    source_thread,
                    run_id,
                    item_id,
                } => {
                    core.finish_tool_outputs(&s, &source_thread, &run_id, item_id.as_deref());
                }
                IngestFrame::ResetSource { source_thread } => {
                    core.reset_source(&s, &source_thread);
                }
            }
        }
        let report = engine.ingest_batch(s.clone(), frames).unwrap();
        assert_eq!(report.revision, core.revision());
        assert_eq!(report.pending_changes, core.pending_changes());
        if i % 2 == 1 {
            assert_eq!(engine.drain_changes(200).unwrap(), core.drain_changes(200));
        }
    }
    assert_eq!(
        engine.drain_changes(u64::MAX).unwrap(),
        core.drain_changes(EngineConfig::default().max_drain_bytes)
    );
    assert_eq!(engine.scopes().unwrap(), core.scopes());
}

#[test]
fn ingest_report_counts_what_each_frame_did() {
    let (engine, _) = engine();
    let s = scope("t");
    engine.open_scope(s.clone()).unwrap();
    let mut frames = run_start("t");
    frames.extend([
        append("t", "a", 0, "hi"),
        append("t", "a", 9, "gap"),
        append("other", "a", 0, "not this thread"),
        cursor("t", "e2", 1),
    ]);
    let report = engine.ingest_batch(s.clone(), frames).unwrap();
    assert_eq!(
        (
            report.frames,
            report.applied,
            report.ignored,
            report.resyncs,
            report.epoch_changes
        ),
        (6, 5, 1, 1, 1)
    );
    // A scope the engine does not hold takes nothing.
    let report = engine
        .ingest_batch(scope("closed"), vec![append("closed", "a", 0, "x")])
        .unwrap();
    assert_eq!((report.applied, report.ignored), (0, 1));
}

#[test]
fn inputs_are_bounded() {
    let config = EngineConfig {
        max_ingest_frames: 2,
        max_drain_bytes: 1024,
        max_listeners: 1,
        ..EngineConfig::default()
    };
    let (engine, _) = engine_with(config);
    let s = scope("t");
    engine.open_scope(s.clone()).unwrap();
    let revision = engine.stats().unwrap().revision;

    let too_many = vec![
        append("t", "a", 0, "1"),
        append("t", "a", 1, "2"),
        append("t", "a", 2, "3"),
    ];
    assert_eq!(
        engine.ingest_batch(s.clone(), too_many),
        Err(ClientCoreError::BatchTooLarge { frames: 3, max: 2 })
    );
    assert_eq!(
        engine.stats().unwrap().revision,
        revision,
        "a refused batch applies nothing"
    );
    assert_eq!(
        engine.take_transport_activity().unwrap(),
        None,
        "nor counts as activity"
    );

    // Four items of 600 bytes each: the drain ceiling lets one through per call even for u64::MAX.
    let text = "x".repeat(600);
    engine.ingest_batch(s.clone(), run_start("t")).unwrap();
    for item in ["a", "b", "c", "d"] {
        engine
            .ingest_batch(s.clone(), vec![append("t", item, 0, &text)])
            .unwrap();
    }
    engine.drain_changes(u64::MAX).unwrap();
    let batch = engine.drain_changes(u64::MAX).unwrap();
    assert_eq!(batch.changes.len(), 1);
    assert!(batch.has_more);
    // A zero budget still makes progress (the core always hands out the first change).
    assert!(!engine.drain_changes(0).unwrap().changes.is_empty());

    // One drainer; heartbeat listeners up to max_listeners.
    engine.subscribe(Arc::new(Recorder::default())).unwrap();
    assert_eq!(
        engine.subscribe(Arc::new(Recorder::default())),
        Err(ClientCoreError::ChangeListenerTaken)
    );
    engine
        .subscribe_activity(Arc::new(Recorder::default()))
        .unwrap();
    assert_eq!(
        engine.subscribe_activity(Arc::new(Recorder::default())),
        Err(ClientCoreError::TooManyListeners { max: 1 })
    );
}

#[test]
fn bad_configs_are_refused() {
    let bad = [
        EngineConfig {
            line_window: 0,
            ..EngineConfig::default()
        },
        EngineConfig {
            max_ingest_frames: 0,
            ..EngineConfig::default()
        },
        EngineConfig {
            max_drain_bytes: CHANGE_OVERHEAD_BYTES - 1,
            ..EngineConfig::default()
        },
        EngineConfig {
            max_snapshot_bytes: 9 * 1024 * 1024,
            ..EngineConfig::default()
        },
        EngineConfig {
            activity_interval_ms: 15_001,
            ..EngineConfig::default()
        },
        EngineConfig {
            max_listeners: 0,
            ..EngineConfig::default()
        },
    ];
    for config in bad {
        assert!(matches!(
            ClientCoreEngine::with_clock(config.clone(), Box::new(SystemClock::new())),
            Err(ClientCoreError::InvalidConfig { .. })
        ));
    }
    assert!(ClientCoreEngine::new(goat2_client_ffi::default_engine_config()).is_ok());
}

#[test]
fn listeners_wake_once_per_drain_cycle() {
    let (engine, _) = engine();
    let s = scope("t");
    let recorder = Arc::new(Recorder::default());
    let id = engine.subscribe(recorder.clone()).unwrap();
    assert!(
        recorder.wakes().is_empty(),
        "nothing pending, no wake on subscribe"
    );

    engine.open_scope(s.clone()).unwrap();
    engine.ingest_batch(s.clone(), run_start("t")).unwrap();
    engine
        .ingest_batch(s.clone(), vec![append("t", "a", 0, "one")])
        .unwrap();
    engine
        .ingest_batch(s.clone(), vec![append("t", "a", 3, "two")])
        .unwrap();
    assert_eq!(recorder.wakes().len(), 1, "one wake until a drain");
    assert_eq!(recorder.wakes()[0].pending_changes, 1);

    // A partial drain re-arms: the next change wakes again.
    engine
        .ingest_batch(s.clone(), vec![append("t", "b", 0, &"y".repeat(500))])
        .unwrap();
    assert!(engine.drain_changes(100).unwrap().has_more);
    engine
        .ingest_batch(s.clone(), vec![append("t", "c", 0, "z")])
        .unwrap();
    assert_eq!(recorder.wakes().len(), 2);
    while engine.drain_changes(u64::MAX).unwrap().has_more {}
    // A batch that queues nothing does not wake.
    engine
        .ingest_batch(s.clone(), vec![append("t", "c", 0, "z")])
        .unwrap();
    assert_eq!(recorder.wakes().len(), 2);

    // remove_scope queues ScopeRemoved and wakes; nobody drains it.
    engine.remove_scope(s).unwrap();
    assert_eq!(recorder.wakes().len(), 3);
    // A new change listener is woken at once when changes are pending, and unsubscribing the old one (whose wake
    // was never followed by a drain) re-armed, so the next change wakes the new one too.
    assert!(engine.unsubscribe(id).unwrap());
    let late = Arc::new(Recorder::default());
    engine.subscribe(late.clone()).unwrap();
    assert_eq!(late.wakes().len(), 1);
    engine.open_scope(scope("u")).unwrap();
    engine
        .ingest_batch(
            scope("u"),
            vec![cursor("u", "e", 1), append("u", "a", 0, "x")],
        )
        .unwrap();
    assert_eq!(late.wakes().len(), 2);
    assert_eq!(recorder.wakes().len(), 3);
}

/// A listener that, on every wake, calls back into the engine: mutations, drains, snapshots, (un)subscribes.
struct Reentrant {
    engine: OnceLock<Weak<ClientCoreEngine>>,
    own_id: OnceLock<u64>,
    calls: Mutex<u64>,
}

impl ChangeListener for Reentrant {
    fn on_changes_available(&self, _signal: ChangeSignal) -> Result<(), ListenerError> {
        let engine = self
            .engine
            .get()
            .and_then(Weak::upgrade)
            .expect("engine alive");
        let mut calls = self.calls.lock().unwrap();
        *calls += 1;
        let first = *calls == 1;
        drop(calls);
        let s = scope("t");
        engine.stats().unwrap();
        engine
            .snapshot_window(
                s.clone(),
                WindowRequest {
                    source_thread: None,
                    after: None,
                    byte_budget: 4096,
                },
            )
            .unwrap();
        if first {
            // A mutation from inside the wake: queues a change, which must not deadlock or recurse forever.
            engine
                .ingest_batch(
                    s.clone(),
                    vec![append("t", "inner", 0, "from the listener")],
                )
                .unwrap();
            let extra = engine
                .subscribe_activity(Arc::new(Recorder::default()))
                .unwrap();
            engine.unsubscribe(extra).unwrap();
        }
        while engine.drain_changes(64).unwrap().has_more {}
        if let Some(id) = self.own_id.get() {
            engine.unsubscribe(*id).unwrap();
        }
        Ok(())
    }
}

impl ActivityListener for Reentrant {
    fn on_transport_activity(&self, _activity: TransportActivity) -> Result<(), ListenerError> {
        let engine = self
            .engine
            .get()
            .and_then(Weak::upgrade)
            .expect("engine alive");
        engine.take_transport_activity().unwrap();
        engine.record_transport_activity(1, 1).unwrap();
        Ok(())
    }
}

#[test]
fn listeners_may_call_back_into_the_engine() {
    within_deadline(|| {
        let (engine, _) = engine();
        let s = scope("t");
        engine.open_scope(s.clone()).unwrap();
        let listener = Arc::new(Reentrant {
            engine: OnceLock::new(),
            own_id: OnceLock::new(),
            calls: Mutex::new(0),
        });
        listener.engine.set(Arc::downgrade(&engine)).unwrap();
        let id = engine.subscribe(listener.clone()).unwrap();
        engine.subscribe_activity(listener.clone()).unwrap();
        engine.ingest_batch(s.clone(), run_start("t")).unwrap();
        engine
            .ingest_batch(s.clone(), vec![append("t", "a", 0, "x")])
            .unwrap();
        assert!(*listener.calls.lock().unwrap() >= 1);
        // The listener unsubscribes itself from inside its own call.
        listener.own_id.set(id).unwrap();
        engine
            .ingest_batch(s.clone(), vec![append("t", "a", 1, "y")])
            .unwrap();
        assert!(!engine.stats().unwrap().change_listener);
        assert_eq!(
            engine.stats().unwrap().pending_changes,
            0,
            "the listener drained everything"
        );
    });
}

/// Calls into the engine when its last reference drops, as a Swift `deinit` or Kotlin cleaner may.
struct CallsOnDrop {
    engine: Weak<ClientCoreEngine>,
    dropped: Arc<Mutex<bool>>,
}

impl ActivityListener for CallsOnDrop {
    fn on_transport_activity(&self, _activity: TransportActivity) -> Result<(), ListenerError> {
        Ok(())
    }
}

impl Drop for CallsOnDrop {
    fn drop(&mut self) {
        if let Some(engine) = self.engine.upgrade() {
            engine.stats().unwrap();
            engine.unsubscribe(u64::MAX).unwrap();
        }
        *self.dropped.lock().unwrap() = true;
    }
}

/// Unsubscribes another heartbeat listener while the engine is calling heartbeat listeners.
struct Unsubscriber {
    engine: Weak<ClientCoreEngine>,
    target: OnceLock<u64>,
}

impl ActivityListener for Unsubscriber {
    fn on_transport_activity(&self, _activity: TransportActivity) -> Result<(), ListenerError> {
        if let (Some(engine), Some(id)) = (self.engine.upgrade(), self.target.get()) {
            engine.unsubscribe(*id).unwrap();
        }
        Ok(())
    }
}

#[test]
fn the_last_listener_reference_drops_outside_every_lock() {
    within_deadline(|| {
        let (engine, _) = engine();
        let s = scope("t");
        engine.open_scope(s.clone()).unwrap();

        // Dropped by unsubscribe.
        let dropped = Arc::new(Mutex::new(false));
        let id = engine
            .subscribe_activity(Arc::new(CallsOnDrop {
                engine: Arc::downgrade(&engine),
                dropped: dropped.clone(),
            }))
            .unwrap();
        engine.unsubscribe(id).unwrap();
        assert!(*dropped.lock().unwrap());

        // Dropped from the engine's own copy of the listener list, after a listener call removed it.
        let unsubscriber = Arc::new(Unsubscriber {
            engine: Arc::downgrade(&engine),
            target: OnceLock::new(),
        });
        engine.subscribe_activity(unsubscriber.clone()).unwrap();
        let dropped = Arc::new(Mutex::new(false));
        let victim = engine
            .subscribe_activity(Arc::new(CallsOnDrop {
                engine: Arc::downgrade(&engine),
                dropped: dropped.clone(),
            }))
            .unwrap();
        unsubscriber.target.set(victim).unwrap();
        engine.ingest_batch(s, run_start("t")).unwrap();
        assert!(*dropped.lock().unwrap());
        assert_eq!(engine.stats().unwrap().activity_listeners, 1);
    });
}

struct Failing;

impl ActivityListener for Failing {
    fn on_transport_activity(&self, _activity: TransportActivity) -> Result<(), ListenerError> {
        Err(ListenerError::Failed {
            reason: "thrown by the app".into(),
        })
    }
}

struct Panicking;

impl ChangeListener for Panicking {
    fn on_changes_available(&self, _signal: ChangeSignal) -> Result<(), ListenerError> {
        panic!("listener bug");
    }
}

impl ActivityListener for Panicking {
    fn on_transport_activity(&self, _activity: TransportActivity) -> Result<(), ListenerError> {
        panic!("listener bug");
    }
}

#[test]
fn a_failing_listener_is_counted_and_skipped() {
    let (engine, _) = engine();
    let s = scope("t");
    engine.open_scope(s.clone()).unwrap();
    engine.subscribe(Arc::new(Panicking)).unwrap();
    engine.subscribe_activity(Arc::new(Failing)).unwrap();
    engine.subscribe_activity(Arc::new(Panicking)).unwrap();
    let recorder = Arc::new(Recorder::default());
    engine.subscribe_activity(recorder.clone()).unwrap();

    let mut frames = run_start("t");
    frames.push(append("t", "a", 0, "wake"));
    engine.ingest_batch(s.clone(), frames).unwrap();
    // The wake panicked; both failing heartbeat listeners failed; the recorder still got the heartbeat.
    assert_eq!(recorder.beats().len(), 1);
    assert_eq!(engine.stats().unwrap().listener_failures, 3);
    // The engine keeps working (the panic happened outside every engine lock), and the failed wake re-armed.
    engine
        .ingest_batch(s, vec![append("t", "a", 4, "!")])
        .unwrap();
    assert_eq!(engine.stats().unwrap().listener_failures, 4);
    assert!(engine.drain_changes(u64::MAX).unwrap().changes.len() == 1);
}

#[test]
fn the_heartbeat_is_coalesced_on_the_leading_edge() {
    let (engine, clock) = engine();
    let s = scope("t");
    let recorder = Arc::new(Recorder::default());
    engine.subscribe_activity(recorder.clone()).unwrap();
    engine.open_scope(s.clone()).unwrap();

    // Frames count as activity even when the scope ignores them: the socket is alive.
    clock.set(10);
    engine
        .ingest_batch(scope("not-held"), vec![append("x", "a", 0, "abc")])
        .unwrap();
    assert_eq!(recorder.beats().len(), 1);
    assert_eq!(
        (
            recorder.beats()[0].sequence,
            recorder.beats()[0].frames,
            recorder.beats()[0].bytes
        ),
        (1, 1, 3)
    );

    // Within the interval: counted, not signalled.
    clock.set(500);
    engine.ingest_batch(s.clone(), run_start("t")).unwrap();
    engine.record_transport_activity(5, 100).unwrap();
    assert_eq!(recorder.beats().len(), 1);

    // After the interval the next frame signals everything counted since the last signal.
    clock.set(1010);
    engine
        .ingest_batch(s.clone(), vec![append("t", "a", 0, "hé")])
        .unwrap();
    let beats = recorder.beats();
    assert_eq!(beats.len(), 2);
    assert_eq!(
        (beats[1].sequence, beats[1].frames, beats[1].bytes),
        (2, 8, 103)
    );
    assert_eq!((beats[1].total_frames, beats[1].total_bytes), (9, 106));

    // The tail of a burst: polled, with no listener call.
    clock.set(1500);
    engine
        .apply_text_append(
            s.clone(),
            goat2_client_core::TextAppendInput {
                source_thread: "t".into(),
                item_id: "a".into(),
                offset: utf16_len("hé"),
                text: "!".into(),
                replace: false,
                stream_kind: None,
            },
        )
        .unwrap();
    assert_eq!(recorder.beats().len(), 2);
    let tail = engine
        .take_transport_activity()
        .unwrap()
        .expect("counted activity");
    assert_eq!((tail.sequence, tail.frames, tail.bytes), (3, 1, 1));
    assert_eq!(engine.take_transport_activity().unwrap(), None);
    assert_eq!(recorder.beats().len(), 2);

    // An empty batch is no activity.
    clock.set(5000);
    engine.ingest_batch(s, Vec::new()).unwrap();
    assert_eq!(recorder.beats().len(), 2);
}

/// Throws on its first wake (before draining), then records.
#[derive(Default)]
struct FailsOnce {
    calls: Mutex<u64>,
}

impl ChangeListener for FailsOnce {
    fn on_changes_available(&self, _signal: ChangeSignal) -> Result<(), ListenerError> {
        let mut calls = self.calls.lock().unwrap();
        *calls += 1;
        if *calls == 1 {
            return Err(ListenerError::Failed {
                reason: "thrown before draining".into(),
            });
        }
        Ok(())
    }
}

#[test]
fn a_wake_that_failed_is_sent_again_on_the_next_change() {
    let (engine, _) = engine();
    let s = scope("t");
    engine.open_scope(s.clone()).unwrap();
    let listener = Arc::new(FailsOnce::default());
    engine.subscribe(listener.clone()).unwrap();
    let mut frames = run_start("t");
    frames.push(append("t", "a", 0, "one"));
    engine.ingest_batch(s.clone(), frames).unwrap();
    assert_eq!(*listener.calls.lock().unwrap(), 1);
    // Nobody drained: without a re-arm this change would never wake anyone.
    engine
        .ingest_batch(s, vec![append("t", "a", 3, "two")])
        .unwrap();
    assert_eq!(*listener.calls.lock().unwrap(), 2);
}
