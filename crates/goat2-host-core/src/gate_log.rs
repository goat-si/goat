//! The gate log view moved to goat2-host-cua (PART_HOT W4 lane B1b): `crate::gate_log::...` keeps
//! resolving. The fixture that reads through lane A's counting store and the tests that open a
//! whole `Host` stay here.

pub use goat2_host_cua::gate_log::*;

/// Test fixtures shared by the gates' equivalence tests (grants, control, scheduled): the pure
/// histories and in-memory folds of `goat2_host_cua::gate_log::fixture`, plus a decision read
/// through a store.
#[cfg(test)]
pub mod fixture {
    pub(crate) use goat2_host_cua::gate_log::fixture::*;

    use goat2_contracts::LogEvent;

    use super::{LogViews, Selector};
    use crate::store::ThreadStore;
    use crate::test_store::{Counting, created};

    /// Appends `chunks` to a new thread [thread()] in a store, catching a [LogViews] of
    /// selector `S` up after each append, and returns `decide` through the views, `decide` on
    /// the whole log, and what the view holds after the decision ([LogViews::retained]).
    pub(crate) fn decide_through_store<S: Selector, R>(
        chunks: &[Vec<LogEvent>],
        decide: impl Fn(&[&LogEvent]) -> R,
    ) -> (R, R, (usize, usize)) {
        let dir = tempfile::tempdir().unwrap();
        let store = Counting::open(dir.path());
        let thread = thread();
        store.create(&thread, created()).unwrap();
        let views = LogViews::<S>::default();
        for chunk in chunks {
            store.append(&thread, chunk.clone()).unwrap();
            views.with_events(&store, &thread, |_| ()).unwrap();
        }
        let viewed = views.with_events(&store, &thread, &decide).unwrap();
        let whole = store.read_after(&thread, 0).unwrap();
        let whole: Vec<&LogEvent> = whole.iter().map(|l| &l.event).collect();
        (viewed, decide(&whole), views.retained(&thread))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use goat2_contracts::{
        InputId, InputSource, LogEvent, LogLine, RequestOutcome, RequestResolved, RunId, ThreadId,
    };

    use super::*;
    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::grants::{Grant, Standing};
    use crate::stall::StallRecorder;
    use crate::store::{LaneAStore, ThreadStore};
    use crate::test_store::{Counting, created, filler};

    /// P1-03.7 (c): a gated call (terminal.read polled by an agent) reads the lines written since
    /// the previous call, never the whole log again, and still sees a new decision and a thread
    /// created again under the same id.
    #[test]
    fn a_repeated_gate_check_reads_only_new_lines_and_sees_every_change() {
        let dir = tempfile::tempdir().unwrap();
        let counting = Arc::new(Counting::open(dir.path()));
        let store: Arc<dyn ThreadStore> = counting.clone();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            store.clone(),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        let thread = ThreadId::new("thr_gate_log".to_owned());
        let run = RunId::new("run_gate_log".to_owned());
        store.create(&thread, created()).unwrap();
        for chunk in filler(2_000).chunks(200) {
            store.append(&thread, chunk.to_vec()).unwrap();
        }

        let ask = || {
            host.grant_standing_or_ask(&thread, &run, Grant::TerminalRead, None)
                .unwrap()
        };
        let Standing::Pending(request) = ask() else {
            panic!("the first check opens a request");
        };
        for round in 0..3 {
            store.append(&thread, filler(2)).unwrap();
            counting.take_read();
            assert_eq!(ask(), Standing::Pending(request.clone()));
            let read = counting.take_read();
            assert!(
                read <= 8,
                "check {round} after the first read {read} log lines of a 2,000-line thread"
            );
        }

        store
            .append(
                &thread,
                vec![LogEvent::RequestResolved(RequestResolved {
                    request_id: request.clone(),
                    outcome: RequestOutcome::Accept,
                    option_id: None,
                    text: None,
                    answers: None,
                })],
            )
            .unwrap();
        assert_eq!(ask(), Standing::Allowed);

        store.delete(&thread).unwrap();
        store.create(&thread, created()).unwrap();
        assert!(
            matches!(ask(), Standing::Pending(_)),
            "a thread created again under the same id keeps no approval of the old one"
        );
    }
    /// Copies a folder tree (a staged snapshot of a thread folder).
    fn copy_tree(from: &std::path::Path, to: &std::path::Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let target = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_tree(&entry.path(), &target);
            } else {
                std::fs::copy(entry.path(), &target).unwrap();
            }
        }
    }

    /// Review r1 P1: a thread restored from a snapshot taken before an approval keeps its epoch
    /// and seqs; once its head passes the view's, the gate must still answer from the restored log.
    #[test]
    fn a_restored_snapshot_never_reuses_a_cached_approval() {
        let dir = tempfile::tempdir().unwrap();
        let store: Arc<dyn ThreadStore> = Arc::new(Counting::open(dir.path()));
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            store.clone(),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        let thread = ThreadId::new("thr_gate_restore".to_owned());
        let run = RunId::new("run_gate_restore".to_owned());
        store.create(&thread, created()).unwrap();
        store.append(&thread, filler(20)).unwrap();
        let ask = || {
            host.grant_standing_or_ask(&thread, &run, Grant::TerminalRead, None)
                .unwrap()
        };
        let Standing::Pending(request) = ask() else {
            panic!("the first check opens a request");
        };
        let threads = dir.path().join("threads");
        let staged = threads.join(".restore-staging-gate");
        copy_tree(&threads.join(thread.as_str()), &staged);

        store
            .append(
                &thread,
                vec![LogEvent::RequestResolved(RequestResolved {
                    request_id: request.clone(),
                    outcome: RequestOutcome::Accept,
                    option_id: None,
                    text: None,
                    answers: None,
                })],
            )
            .unwrap();
        assert_eq!(ask(), Standing::Allowed);

        store.delete(&thread).unwrap();
        store.restore_from_staged_dir(&thread, &staged).unwrap();
        store.append(&thread, filler(5)).unwrap();
        assert_eq!(
            ask(),
            Standing::Pending(request),
            "the restored log holds the open request and no approval"
        );
    }

    /// Review r1 P1: a warm view still reads the log, so a log that became unreadable fails the
    /// gate closed as the whole read did.
    #[test]
    fn an_unreadable_log_fails_the_gate_after_the_view_is_warm() {
        let dir = tempfile::tempdir().unwrap();
        let store: Arc<dyn ThreadStore> = Arc::new(Counting::open(dir.path()));
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            store.clone(),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        let thread = ThreadId::new("thr_gate_unreadable".to_owned());
        let run = RunId::new("run_gate_unreadable".to_owned());
        store.create(&thread, created()).unwrap();
        store.append(&thread, filler(20)).unwrap();
        let ask = || host.grant_standing_or_ask(&thread, &run, Grant::TerminalRead, None);
        assert!(matches!(ask(), Ok(Standing::Pending(_))));
        assert!(matches!(ask(), Ok(Standing::Pending(_))));

        let log = dir
            .path()
            .join("threads")
            .join(thread.as_str())
            .join("goat.jsonl");
        std::fs::rename(&log, log.with_extension("moved")).unwrap();
        assert!(
            ask().is_err(),
            "a gate never answers from a log it cannot read"
        );
    }
    fn open_host(dir: &std::path::Path, store: Arc<dyn ThreadStore>) -> Host {
        Host::open(
            HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into()),
            store,
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir).unwrap(),
        )
        .unwrap()
    }

    fn resolved(request: &goat2_contracts::RequestId, outcome: RequestOutcome) -> LogEvent {
        LogEvent::RequestResolved(RequestResolved {
            request_id: request.clone(),
            outcome,
            option_id: None,
            text: None,
            answers: None,
        })
    }

    /// Coordinator condition (dec_b88564e6e84b29f6acbd8b7dbf9e66c5): the thread deleted and
    /// restored from a snapshot without the approval between the view's read and its decision;
    /// the decision must come from the restored log.
    #[test]
    fn a_restore_between_the_read_and_the_decision_is_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let counting = Arc::new(Counting::open(dir.path()));
        let store: Arc<dyn ThreadStore> = counting.clone();
        let host = open_host(dir.path(), store.clone());
        let thread = ThreadId::new("thr_gate_race".to_owned());
        let run = RunId::new("run_gate_race".to_owned());
        store.create(&thread, created()).unwrap();
        store.append(&thread, filler(20)).unwrap();
        let ask = || {
            host.grant_standing_or_ask(&thread, &run, Grant::TerminalRead, None)
                .unwrap()
        };
        let Standing::Pending(request) = ask() else {
            panic!("the first check opens a request");
        };
        let threads = dir.path().join("threads");
        let staged = threads.join(".restore-staging-race");
        copy_tree(&threads.join(thread.as_str()), &staged);
        store
            .append(&thread, vec![resolved(&request, RequestOutcome::Accept)])
            .unwrap();
        assert_eq!(ask(), Standing::Allowed);

        let (id, staged_dir) = (thread.clone(), staged.clone());
        *counting.after_read.lock().unwrap() = Some(Box::new(move |inner: &LaneAStore| {
            inner.delete(&id).unwrap();
            inner.restore_from_staged_dir(&id, &staged_dir).unwrap();
        }));
        assert_eq!(
            ask(),
            Standing::Pending(request),
            "a decision read before a restore is never used"
        );
        assert!(
            counting.after_read.lock().unwrap().is_none(),
            "the restore ran"
        );
    }

    /// Coordinator condition: a restored log whose last line is byte for byte the view's last
    /// line but whose earlier lines differ (here: the approval is gone) is read from the start.
    #[test]
    fn a_restored_log_with_the_same_last_line_and_other_history_is_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let store: Arc<dyn ThreadStore> = Arc::new(Counting::open(dir.path()));
        let host = open_host(dir.path(), store.clone());
        let thread = ThreadId::new("thr_gate_same_tail".to_owned());
        let run = RunId::new("run_gate_same_tail".to_owned());
        store.create(&thread, created()).unwrap();
        store.append(&thread, filler(20)).unwrap();
        let ask = || {
            host.grant_standing_or_ask(&thread, &run, Grant::TerminalRead, None)
                .unwrap()
        };
        let Standing::Pending(request) = ask() else {
            panic!("the first check opens a request");
        };
        let approval = store
            .append(&thread, vec![resolved(&request, RequestOutcome::Accept)])
            .unwrap()
            .lines[0]
            .seq;
        store.append(&thread, filler(3)).unwrap();
        assert_eq!(ask(), Standing::Allowed);

        // The same folder with the approval line swapped for another line of the same seq and time.
        let threads = dir.path().join("threads");
        let staged = threads.join(".restore-staging-same-tail");
        copy_tree(&threads.join(thread.as_str()), &staged);
        let log_path = staged.join("goat.jsonl");
        let text = std::fs::read_to_string(&log_path).unwrap();
        let mut swapped = 0;
        let edited: Vec<String> = text
            .lines()
            .map(|raw| match serde_json::from_str::<LogLine>(raw) {
                Ok(mut line) if line.seq == approval => {
                    swapped += 1;
                    line.event = filler(1).remove(0);
                    serde_json::to_string(&line).unwrap()
                }
                _ => raw.to_owned(),
            })
            .collect();
        assert_eq!(swapped, 1);
        std::fs::write(&log_path, format!("{}\n", edited.join("\n"))).unwrap();

        store.delete(&thread).unwrap();
        store.restore_from_staged_dir(&thread, &staged).unwrap();
        assert_eq!(
            ask(),
            Standing::Pending(request),
            "the restored log holds no approval"
        );
    }

    /// Coordinator condition: a decline written after the view's last read counts at once.
    #[test]
    fn a_decline_after_the_views_last_read_is_honoured() {
        let dir = tempfile::tempdir().unwrap();
        let store: Arc<dyn ThreadStore> = Arc::new(Counting::open(dir.path()));
        let host = open_host(dir.path(), store.clone());
        let thread = ThreadId::new("thr_gate_decline".to_owned());
        let run = RunId::new("run_gate_decline".to_owned());
        store.create(&thread, created()).unwrap();
        store.append(&thread, filler(20)).unwrap();
        let ask = || {
            host.grant_standing_or_ask(&thread, &run, Grant::TerminalRead, None)
                .unwrap()
        };
        let Standing::Pending(request) = ask() else {
            panic!("the first check opens a request");
        };
        assert_eq!(ask(), Standing::Pending(request.clone()));
        store
            .append(&thread, vec![resolved(&request, RequestOutcome::Decline)])
            .unwrap();
        assert_eq!(ask(), Standing::Declined);
    }
    fn input(id: &str, from: &str) -> LogEvent {
        let from = if from == "user" {
            InputSource::User
        } else {
            InputSource::System
        };
        LogEvent::InputAccepted(
            serde_json::from_value(serde_json::json!({
                "inputId": id, "from": from, "mode": "followup", "text": "x", "clientRequestId": id,
            }))
            .unwrap(),
        )
    }

    fn started(run: &str, input: &str) -> LogEvent {
        LogEvent::RunStarted(goat2_contracts::RunStarted {
            run_id: RunId::new(run.to_owned()),
            input_ids: vec![InputId::new(input.to_owned())],
            generation: 1,
            engine_ref: None,
        })
    }

    fn finished(run: &str, outcome: goat2_contracts::RunOutcome) -> LogEvent {
        LogEvent::RunFinished(goat2_contracts::RunFinished {
            run_id: RunId::new(run.to_owned()),
            outcome,
            stopped_by: None,
            reason: None,
            token_usage: None,
            model_unavailable: None,
        })
    }

    fn grant_asked(
        thread: &ThreadId,
        run: &str,
        grant: Grant,
    ) -> (goat2_contracts::RequestId, LogEvent) {
        let id = crate::grants::request_id(thread, &RunId::new(run.to_owned()), grant);
        let opened = LogEvent::RequestOpened(goat2_contracts::RequestOpened {
            response_mode: None,
            restart_questions: None,
            resumed_after_restart: None,
            opened_at: None,
            computer_use_app: None,
            request_id: id.clone(),
            run_id: Some(RunId::new(run.to_owned())),
            item_id: None,
            kind: goat2_contracts::RequestKind::Approval,
            summary: "s".into(),
            context: None,
            options: None,
            recommended: None,
            item: None,
            origin: Some(goat2_contracts::RequestOrigin::Engine),
            expires_at: None,
            secret: None,
            handoff: None,
            code_cell_approval: None,
        });
        (id, opened)
    }

    /// One finished person run that asked for `grant` and got `outcome`.
    fn asked_run(
        thread: &ThreadId,
        n: usize,
        grant: Grant,
        outcome: RequestOutcome,
    ) -> Vec<LogEvent> {
        let (run, inp) = (format!("run_{n}"), format!("in_{n}"));
        let (id, opened) = grant_asked(thread, &run, grant);
        vec![
            input(&inp, "user"),
            started(&run, &inp),
            opened,
            resolved(&id, outcome),
            finished(&run, goat2_contracts::RunOutcome::Completed),
        ]
    }

    /// P1-03.7 (c) review P2: a thread with thousands of person runs, each asking for a grant,
    /// keeps a bounded gate view (it used to keep every input, run start and request).
    #[test]
    fn a_long_thread_keeps_the_gate_view_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let store: Arc<dyn ThreadStore> = Arc::new(Counting::open(dir.path()));
        let host = open_host(dir.path(), store.clone());
        let thread = ThreadId::new("thr_gate_bounded".to_owned());
        store.create(&thread, created()).unwrap();
        let catch_up = || {
            host.inner
                .gate_logs
                .with_events(store.as_ref(), &thread, |_| ())
                .unwrap()
        };
        for chunk in 0..12 {
            let mut events = Vec::new();
            for n in chunk * 250..(chunk + 1) * 250 {
                let outcome = if n % 2 == 0 {
                    RequestOutcome::Accept
                } else {
                    RequestOutcome::Decline
                };
                events.extend(asked_run(&thread, n, Grant::TerminalRead, outcome));
            }
            store.append(&thread, events).unwrap();
            catch_up();
        }
        let (held, room) = host.inner.gate_logs.retained(&thread);
        assert!(
            held <= 2 * COMPACT_AT && room <= 4 * COMPACT_AT,
            "the view holds {held} entries in room for {room} after 3,000 runs"
        );
    }

    /// The compacted view answers every terminal grant question for the live run as the whole
    /// log does, for every place the Always allow can come from (a completed, an interrupted or
    /// a resent person run, a bot run, none, every run) and every state of the live run; the
    /// interrupted run's input stays person input past hundreds of unstarted inputs (review P2).
    #[test]
    fn a_compacted_gate_view_decides_as_the_whole_log() {
        use fixture::{Always, Live};
        let thread = fixture::thread();
        for always in Always::ALL {
            for live in Live::ALL {
                for grant in [Grant::TerminalRead, Grant::TerminalOperate] {
                    let (chunks, run) = fixture::gate_history(
                        &|run| crate::grants::request_id(&thread, run, grant),
                        always,
                        live,
                        3,
                    );
                    let (viewed, whole, held) =
                        fixture::decide_both::<GateEvents, _>(&chunks, |events| {
                            [Grant::TerminalRead, Grant::TerminalOperate]
                                .map(|g| crate::grants::standing_in(events, &thread, &run, g))
                        });
                    assert_eq!(viewed, whole, "{always:?} {live:?} {grant:?}");
                    let lines: usize = chunks.iter().map(Vec::len).sum();
                    if always != Always::Every {
                        assert!(
                            held > 0 && held < lines / 4,
                            "{always:?} {live:?}: the view holds {held} of {lines} lines"
                        );
                    }
                }
            }
            let (chunks, run) = fixture::gate_history(
                &|run| crate::grants::request_id(&thread, run, Grant::TerminalRead),
                always,
                Live::Person,
                3,
            );
            let (_, whole, _) = fixture::decide_both::<GateEvents, _>(&chunks, |events| {
                crate::grants::standing_in(events, &thread, &run, Grant::TerminalRead)
            });
            let carried = matches!(
                always,
                Always::Person | Always::Interrupted | Always::Resent | Always::Every
            );
            assert_eq!(whole == Standing::Allowed, carried, "{always:?}");
        }
    }

    /// Review P2: a view never holds more than [MAX_HELD] entries between calls, even for a
    /// thread whose every run gave an Always allow (more witnesses than a view may keep): that
    /// thread is decided from whole reads, with the whole log's answer.
    #[test]
    fn a_view_past_its_bound_is_dropped_and_decides_from_the_whole_log() {
        let thread = fixture::thread();
        let (chunks, run) = fixture::gate_history(
            &|run| crate::grants::request_id(&thread, run, Grant::TerminalRead),
            fixture::Always::Every,
            fixture::Live::Person,
            6,
        );
        let (viewed, whole, (held, room)) =
            fixture::decide_through_store::<GateEvents, _>(&chunks, |events| {
                crate::grants::standing_in(events, &thread, &run, Grant::TerminalRead)
            });
        assert_eq!(viewed, whole);
        assert_eq!(whole, Standing::Allowed);
        assert!(
            held <= MAX_HELD && room <= 2 * MAX_HELD,
            "the view holds {held} entries in room for {room}"
        );
    }
}
