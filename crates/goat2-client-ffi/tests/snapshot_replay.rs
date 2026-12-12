//! `snapshot_window` plus the changes drained after it rebuild the engine's state, at every point of a stream that
//! covers coalesced and split text, the command-output tail cut, resyncs, completions, finishes, a new epoch and
//! a source reset; and concurrent ingest from several threads with a listener-driven drainer converges too.

mod support;

use goat2_client_core::{COMMAND_OUTPUT_TAIL_UTF16, LogEvent, StreamScope, utf16_len};
use goat2_client_ffi::{
    ChangeListener, ChangeSignal, ClientCoreEngine, EngineConfig, IngestFrame, ListenerError,
    WindowEntry, WindowRequest,
};
use std::sync::{Arc, Mutex, mpsc};
use support::{
    Mirror, append, command_output, cursor, log, replace, replace_at, scope, within_deadline,
};

fn run_started(seq: u64, run_id: &str) -> IngestFrame {
    log(
        "t",
        LogEvent::RunStarted {
            seq,
            run_id: run_id.into(),
        },
    )
}

/// A scripted stream for thread "t"; each step is one ingest batch.
fn script() -> Vec<Vec<IngestFrame>> {
    let chunk = "0123456789".repeat(3_000);
    let chunk_units = utf16_len(&chunk);
    let korean = "안녕하세요 😀 ";
    let k = utf16_len(korean);
    vec![
        vec![cursor("t", "e1", 1), run_started(2, "r1")],
        vec![append("t", "a", 0, korean)],
        vec![append("t", "a", k, korean), append("t", "a", 2 * k, korean)],
        vec![command_output("t", "cmd", 0, &chunk)],
        vec![command_output("t", "cmd", chunk_units, &chunk)],
        // Past the 64 Ki tail: the cut moves the output's base.
        vec![command_output("t", "cmd", 2 * chunk_units, &chunk)],
        vec![append("t", "b", 0, "second item")],
        // A gap: resync, no state change.
        vec![append("t", "b", 99, "gap")],
        vec![replace("t", "b", "replaced whole")],
        vec![append("t", "b", utf16_len("replaced whole"), " and more")],
        vec![log(
            "t",
            LogEvent::ItemCompleted {
                seq: 3,
                run_id: "r1".into(),
                item_id: "a".into(),
                output_persisted: true,
            },
        )],
        vec![IngestFrame::FinishToolOutputs {
            source_thread: "t".into(),
            run_id: "r1".into(),
            item_id: Some("cmd".into()),
        }],
        // 66 more outputs, then finish them all: the core keeps 64 finished outputs and clears the oldest.
        (0..66)
            .map(|n| command_output("t", &format!("o{n}"), 0, &format!("output {n}\n")))
            .collect(),
        vec![IngestFrame::FinishToolOutputs {
            source_thread: "t".into(),
            run_id: "r1".into(),
            item_id: None,
        }],
        // Another gap after the prune: a resync queued before a later window.
        vec![append("t", "b", 999, "gap again")],
        vec![
            log(
                "t",
                LogEvent::RunFinished {
                    seq: 4,
                    run_id: "r1".into(),
                },
            ),
            run_started(5, "r2"),
            append("t", "c", 0, "run two"),
        ],
        vec![command_output("t", "cmd2", 0, "out\n")],
        // A replace frame for live text restarts it at stream offset 0 whatever its offset (threadSync parity); the
        // window carries that base (base_utf16) and the next append lands at base + length.
        vec![replace_at("t", "e", 5, "tail")],
        vec![append("t", "e", 4, " more"), append("t", "e", 9, " 😀")],
        // A new epoch drops everything held for the thread.
        vec![
            cursor("t", "e2", 1),
            run_started(2, "r3"),
            append("t", "d", 0, "after reset"),
        ],
        vec![append("t", "d", utf16_len("after reset"), " 끝")],
    ]
}

fn full_view(engine: &ClientCoreEngine, s: &StreamScope) -> Mirror {
    Mirror::from_window(engine, s, 8 * 1024 * 1024)
}

#[test]
fn a_window_plus_later_changes_rebuilds_the_engine_at_every_step() {
    let steps = script();
    for at in 0..=steps.len() {
        for page_bytes in [1, 300, 1 << 20] {
            let engine = ClientCoreEngine::new(EngineConfig::default()).unwrap();
            let s = scope("t");
            engine.open_scope(s.clone()).unwrap();
            // Before the window: frames, and drains by an earlier consumer, some partial.
            for (i, frames) in steps[..at].iter().enumerate() {
                engine.ingest_batch(s.clone(), frames.clone()).unwrap();
                if i % 3 == 0 {
                    engine.drain_changes(700).unwrap();
                }
            }
            // The window, with the next script step ingested between every two pages.
            let mut next_step = at;
            let mut mirror = Mirror::from_window_with(&engine, &s, page_bytes, || {
                if let Some(frames) = steps.get(next_step) {
                    engine.ingest_batch(s.clone(), frames.clone()).unwrap();
                    next_step += 1;
                }
            });
            mirror.drain_all(&engine, 500);
            assert_eq!(
                mirror.comparable(),
                full_view(&engine, &s).comparable(),
                "window at step {at} (pages of {page_bytes}), through step {next_step}"
            );
            // After the window: the new consumer applies every drained change.
            for (step, frames) in steps.iter().enumerate().skip(next_step) {
                engine.ingest_batch(s.clone(), frames.clone()).unwrap();
                mirror.drain_all(&engine, 500);
                assert_eq!(
                    mirror.comparable(),
                    full_view(&engine, &s).comparable(),
                    "window at step {at} (pages of {page_bytes}), after step {step}"
                );
            }
        }
    }
}

#[test]
fn a_window_reports_its_sources_and_pages_within_the_budget() {
    let engine = ClientCoreEngine::new(EngineConfig::default()).unwrap();
    let s = scope("t");
    engine.open_scope(s.clone()).unwrap();
    for frames in script().into_iter().take(10) {
        engine.ingest_batch(s.clone(), frames).unwrap();
    }
    let first = engine
        .snapshot_window(
            s.clone(),
            WindowRequest {
                source_thread: Some("t".into()),
                after: None,
                byte_budget: 200,
            },
        )
        .unwrap();
    assert_eq!(first.sources.len(), 1);
    assert_eq!(first.sources[0].newest_run_id.as_deref(), Some("r1"));
    let cost: u64 = first
        .entries
        .iter()
        .map(|entry| match entry {
            WindowEntry::Text { snapshot } => snapshot.text.len() as u64 + 64,
            WindowEntry::ToolOutput { snapshot } => snapshot.text.len() as u64 + 64,
        })
        .sum();
    assert!(
        cost <= 200 || first.entries.len() == 1,
        "a page fits the budget or holds one entry"
    );
    assert!(first.next.is_some());
    // The tool output is the cut tail, never more than the core keeps.
    let all = full_view(&engine, &s);
    let output = all
        .held
        .values()
        .find(|held| held.kind == goat2_client_core::StreamKind::CommandOutput)
        .expect("command output held");
    assert!(output.base > 0);
    assert_eq!(utf16_len(&output.text), COMMAND_OUTPUT_TAIL_UTF16);
    // A source the scope does not take: no entries.
    let other = engine
        .snapshot_window(
            s,
            WindowRequest {
                source_thread: Some("other".into()),
                after: None,
                byte_budget: 1 << 20,
            },
        )
        .unwrap();
    assert!(other.entries.is_empty());
    assert_eq!(other.next, None);
}

/// Forwards wakes to a drainer thread, as the native bridge does.
struct Forward(Mutex<mpsc::Sender<()>>);

impl ChangeListener for Forward {
    fn on_changes_available(&self, _signal: ChangeSignal) -> Result<(), ListenerError> {
        let _ = self.0.lock().unwrap().send(());
        Ok(())
    }
}

#[test]
fn concurrent_ingest_with_a_woken_drainer_converges() {
    within_deadline(|| {
        let engine = ClientCoreEngine::new(EngineConfig::default()).unwrap();
        let threads = ["t0", "t1", "t2", "t3"];
        for id in threads {
            engine.open_scope(scope(id)).unwrap();
        }
        let (wake, woken) = mpsc::channel();
        engine
            .subscribe(Arc::new(Forward(Mutex::new(wake))))
            .unwrap();

        let drainer = {
            let engine = engine.clone();
            std::thread::spawn(move || {
                let mut mirror = Mirror::default();
                while woken.recv().is_ok() {
                    mirror.drain_all(&engine, 256);
                }
                mirror
            })
        };
        let writers: Vec<_> = threads
            .iter()
            .map(|id| {
                let engine = engine.clone();
                let id = id.to_string();
                std::thread::spawn(move || {
                    let s = scope(&id);
                    let start = vec![
                        IngestFrame::Cursor {
                            source_thread: id.clone(),
                            cursor: goat2_client_core::ThreadCursor {
                                epoch: "e".into(),
                                seq: 1,
                            },
                        },
                        IngestFrame::Log {
                            source_thread: id.clone(),
                            event: LogEvent::RunStarted {
                                seq: 2,
                                run_id: "r".into(),
                            },
                        },
                    ];
                    engine.ingest_batch(s.clone(), start).unwrap();
                    for n in 0..300u64 {
                        let piece = format!("{id}:{n} ");
                        let item = format!("item{}", n % 3);
                        let frame = goat2_client_core::TextAppendInput {
                            source_thread: id.clone(),
                            item_id: item,
                            offset: held_end(&engine, &s, n),
                            text: piece.clone(),
                            replace: false,
                            stream_kind: None,
                        };
                        engine
                            .ingest_batch(s.clone(), vec![IngestFrame::TextAppend { frame }])
                            .unwrap();
                    }
                })
            })
            .collect();
        for writer in writers {
            writer.join().unwrap();
        }
        // Every writer is done; drop the listener (the only one, id 1) so the drainer ends after the last wake.
        assert!(engine.unsubscribe(1).unwrap());
        let mut mirror = drainer.join().unwrap();
        mirror.drain_all(&engine, 256);
        let mut expected = Mirror::default();
        for id in threads {
            expected.held.extend(full_view(&engine, &scope(id)).held);
        }
        assert_eq!(mirror.comparable(), expected.comparable());
        assert_eq!(engine.stats().unwrap().pending_changes, 0);
    });
}

/// The held end of the item the writer appends to next (each writer owns its scope, so no one else moves it).
fn held_end(engine: &ClientCoreEngine, s: &StreamScope, n: u64) -> u64 {
    let item = format!("item{}", n % 3);
    full_view(engine, s)
        .held
        .iter()
        .find(|(key, _)| key.1.item_id == item)
        .map_or(0, |(_, held)| held.base + utf16_len(&held.text))
}

#[test]
fn an_item_removed_between_pages_does_not_hide_the_next_one() {
    let engine = ClientCoreEngine::new(EngineConfig::default()).unwrap();
    let s = scope("t");
    engine.open_scope(s.clone()).unwrap();
    let mut frames = vec![cursor("t", "e1", 1), run_started(2, "r1")];
    frames.extend([
        append("t", "a", 0, "A"),
        append("t", "b", 0, "B"),
        append("t", "c", 0, "C"),
    ]);
    engine.ingest_batch(s.clone(), frames).unwrap();
    while engine.drain_changes(u64::MAX).unwrap().has_more {}

    let mut mirror = Mirror::default();
    let first = mirror.window_page(&engine, &s, None, 65);
    assert_eq!(first.entries.len(), 1);
    // Between pages: the first item completes (cleared) and the second grows.
    engine
        .ingest_batch(
            s.clone(),
            vec![
                log(
                    "t",
                    LogEvent::ItemCompleted {
                        seq: 3,
                        run_id: "r1".into(),
                        item_id: "a".into(),
                        output_persisted: true,
                    },
                ),
                append("t", "b", 1, "!"),
            ],
        )
        .unwrap();
    let mut next = first.next;
    while let Some(cursor) = next {
        next = mirror.window_page(&engine, &s, Some(cursor), 65).next;
    }
    mirror.drain_all(&engine, 500);
    assert_eq!(mirror.comparable(), full_view(&engine, &s).comparable());
    assert_eq!(full_view(&engine, &s).held.len(), 2, "b and c are held");
}

#[test]
fn a_window_carries_the_base_of_live_text() {
    let engine = ClientCoreEngine::new(EngineConfig::default()).unwrap();
    let s = scope("t");
    engine.open_scope(s.clone()).unwrap();
    let mut frames = vec![cursor("t", "e1", 1), run_started(2, "r1")];
    // Restarted by a replace frame: the core holds it from base 0 (threadSync parity), whatever the frame's offset.
    frames.push(replace_at("t", "e", 5, "tail"));
    engine.ingest_batch(s.clone(), frames).unwrap();
    while engine.drain_changes(u64::MAX).unwrap().has_more {}

    // The window is the consumer's only view of the item: the next append lands at base_utf16 + length.
    let mut mirror = Mirror::from_window(&engine, &s, 1 << 20);
    let held = mirror.held.values().next().expect("item e in the window");
    let end = held.base + goat2_client_core::utf16_len(&held.text);
    engine
        .ingest_batch(s.clone(), vec![append("t", "e", end, " more")])
        .unwrap();
    mirror.drain_all(&engine, 500);
    let view = full_view(&engine, &s);
    assert_eq!(mirror.comparable(), view.comparable());
    let held = view.held.values().next().expect("item e held");
    assert_eq!((held.base, held.text.as_str()), (0, "tail more"));
}
