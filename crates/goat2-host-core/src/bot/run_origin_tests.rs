//! [RunOrigins] answers as the two checks did when each read the whole log ([base]), for every run
//! of a log, however the log grew, was compacted, was damaged or was replaced.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use goat2_contracts::{
    Actor, CreationSource, DeliveredAs, DeliveryOutcome, InputAccepted, InputDelivered, InputId,
    InputKind, InputSource, InputSteering, LogEvent, LogLine, RunId, RunOutcome, ThreadId,
};
use goat2_host_ports::core::run_origin::RunOrigins;
use goat2_thread_store::StoreOptions;

use crate::gate_log::fixture::{finished, input, started};
use crate::store::{LaneAStore, ThreadStore};
use crate::test_store::{Counting, created, filler};

/// The two checks as they were before they shared a view, copied unchanged.
mod base {
    use std::collections::HashMap;

    use goat2_contracts::{InputAccepted, InputId, InputSource, LogEvent, LogLine, RunId};
    use goat2_host_ports::core::cross_thread::is_person_authored_input;

    pub fn started_by_person(lines: &[LogLine], run_id: &RunId) -> bool {
        let ids = lines.iter().find_map(|line| match &line.event {
            LogEvent::RunStarted(start) if start.run_id == *run_id => Some(&start.input_ids),
            _ => None,
        });
        ids.is_some_and(|ids| {
            !ids.is_empty()
                && ids.iter().all(|id| {
                    lines.iter().any(|line| match &line.event {
                        LogEvent::InputAccepted(input) => {
                            id == &input.input_id
                                && matches!(input.from, InputSource::User)
                                && !matches!(
                                    input.created_by,
                                    Some(
                                        goat2_contracts::Actor::Agent
                                            | goat2_contracts::Actor::System
                                    )
                                )
                                && !matches!(
                                    input.creation_source,
                                    Some(
                                        goat2_contracts::CreationSource::Mcp
                                            | goat2_contracts::CreationSource::Server
                                    )
                                )
                        }
                        _ => false,
                    })
                })
        })
    }

    pub fn driven_by_person(lines: &[LogLine], run_id: &RunId) -> bool {
        let mut accepted: HashMap<&InputId, &InputAccepted> = HashMap::new();
        let mut started_ids: Option<&[InputId]> = None;
        let mut started_count: usize = 0;

        for line in lines {
            match &line.event {
                LogEvent::InputAccepted(input) => {
                    accepted.insert(&input.input_id, input);
                }
                LogEvent::RunStarted(start) if start.run_id == *run_id => {
                    started_count += 1;
                    started_ids = Some(start.input_ids.as_slice());
                }
                _ => {}
            }
        }

        if started_count != 1 {
            return false;
        }
        let Some(ids) = started_ids else {
            return false;
        };
        if ids.is_empty() {
            return false;
        }
        let is_person = |id: &InputId| {
            accepted
                .get(id)
                .is_some_and(|input| is_person_authored_input(input))
        };
        if !ids.iter().all(is_person) {
            return false;
        }
        for line in lines {
            match &line.event {
                LogEvent::InputSteering(steer)
                    if steer.run_id == *run_id && !is_person(&steer.input_id) =>
                {
                    return false;
                }
                LogEvent::InputDelivered(delivered)
                    if delivered.run_id == *run_id && !is_person(&delivered.input_id) =>
                {
                    return false;
                }
                _ => {}
            }
        }
        true
    }
}

fn open(dir: &Path, compact_bytes: u64) -> Counting {
    let options = StoreOptions {
        fsync: false,
        compact_bytes,
        ..Default::default()
    };
    Counting::over(LaneAStore::open_with_options(dir, options).unwrap().0)
}

fn thread() -> ThreadId {
    ThreadId::new("thr_origin")
}

/// (thread.send's answer, the cross-thread check's answer); an unreadable log refuses.
fn viewed(origins: &RunOrigins, store: &dyn ThreadStore, run: &RunId) -> (bool, bool) {
    (
        origins
            .started_by_person(store, &thread(), run)
            .unwrap_or(false),
        origins
            .driven_by_person(store, &thread(), run)
            .unwrap_or(false),
    )
}

fn whole(store: &dyn ThreadStore, run: &RunId) -> (bool, bool) {
    let lines = store.read_after(&thread(), 0).ok();
    let ask = |check: fn(&[LogLine], &RunId) -> bool| {
        lines.as_ref().is_some_and(|lines| check(lines, run))
    };
    (ask(base::started_by_person), ask(base::driven_by_person))
}

fn person(id: &str) -> LogEvent {
    input(id, true)
}

fn with(id: &str, change: impl FnOnce(&mut InputAccepted)) -> LogEvent {
    let LogEvent::InputAccepted(mut accepted) = input(id, true) else {
        unreachable!()
    };
    change(&mut accepted);
    LogEvent::InputAccepted(accepted)
}

fn agent(id: &str) -> LogEvent {
    with(id, |i| {
        i.from = InputSource::System;
        i.created_by = Some(Actor::Agent);
        i.creation_source = Some(CreationSource::Mcp);
    })
}

fn steering(id: &str, run: &str) -> LogEvent {
    LogEvent::InputSteering(InputSteering {
        input_id: InputId::new(id),
        run_id: RunId::new(run),
    })
}

fn delivered(id: &str, run: &str, delivered_as: DeliveredAs) -> LogEvent {
    LogEvent::InputDelivered(InputDelivered {
        input_id: InputId::new(id),
        run_id: RunId::new(run),
        delivered_as,
        outcome: DeliveryOutcome::Accepted,
    })
}

fn done(run: &str) -> LogEvent {
    finished(run, RunOutcome::Completed)
}

/// `input` starts `run` and is delivered to it.
fn turn(input: LogEvent, run: &str) -> Vec<LogEvent> {
    let LogEvent::InputAccepted(accepted) = &input else {
        unreachable!()
    };
    let id = accepted.input_id.clone();
    let start = started(run, &[id.as_str()]);
    vec![input, start, delivered(id.as_str(), run, DeliveredAs::Turn)]
}

/// `count` finished runs of a person: enough after an event make a compaction drop it.
fn many_runs(from: usize, count: usize) -> Vec<LogEvent> {
    (from..from + count)
        .flat_map(|n| {
            let run = format!("bulk_{n}");
            let mut events = turn(person(&format!("bulk_in_{n}")), &run);
            events.push(done(&run));
            events
        })
        .collect()
}

/// A log in appends, the run asked about, and both answers.
type Case = (&'static str, Vec<Vec<LogEvent>>, &'static str, (bool, bool));

fn cases() -> Vec<Case> {
    let run = |inputs: Vec<LogEvent>, ids: &[&str]| {
        let mut events = inputs;
        events.push(started("r", ids));
        events
    };
    vec![
        (
            "a person's run",
            vec![run(vec![person("a")], &["a"])],
            "r",
            (true, true),
        ),
        (
            "an agent's run",
            vec![run(vec![agent("a")], &["a"])],
            "r",
            (false, false),
        ),
        ("no input", vec![run(vec![], &[])], "r", (false, false)),
        (
            "an input never accepted",
            vec![run(vec![], &["a"])],
            "r",
            (false, false),
        ),
        (
            "an absent run",
            vec![run(vec![person("a")], &["a"])],
            "other",
            (false, false),
        ),
        (
            "a person's and an agent's input",
            vec![run(vec![person("a"), agent("b")], &["a", "b"])],
            "r",
            (false, false),
        ),
        (
            "a sender thread",
            vec![run(
                vec![with("a", |i| i.sender_thread_id = Some(ThreadId::new("s")))],
                &["a"],
            )],
            "r",
            (true, false),
        ),
        (
            "an input kind",
            vec![run(
                vec![with("a", |i| {
                    i.kind = Some(InputKind::MergeBack);
                    i.request_hash = Some("a".repeat(64));
                    i.source = Some(
                        serde_json::from_value(serde_json::json!({
                            "threadId": "side", "epoch": "e", "seq": 1, "runId": null
                        }))
                        .unwrap(),
                    );
                })],
                &["a"],
            )],
            "r",
            (true, false),
        ),
        (
            "a provider's input",
            vec![run(
                vec![with("a", |i| {
                    i.creation_source = Some(CreationSource::Provider);
                })],
                &["a"],
            )],
            "r",
            (true, false),
        ),
        (
            "started twice, first by a person",
            vec![
                run(vec![person("a")], &["a"]),
                vec![done("r"), agent("b"), started("r", &["b"])],
            ],
            "r",
            (true, false),
        ),
        (
            "started twice, first by an agent",
            vec![
                run(vec![agent("a")], &["a"]),
                vec![done("r"), person("b"), started("r", &["b"])],
            ],
            "r",
            (false, false),
        ),
        (
            "started again long after its first start",
            vec![
                run(vec![agent("a")], &["a"]),
                vec![done("r")],
                many_runs(0, 400),
                vec![person("b"), started("r", &["b"])],
            ],
            "r",
            (false, false),
        ),
        (
            "an input accepted twice, last by an agent",
            vec![turn(person("a"), "r"), vec![agent("a")]],
            "r",
            (true, false),
        ),
        (
            "an input accepted twice, last by a person",
            vec![turn(agent("a"), "r"), vec![person("a")]],
            "r",
            (true, true),
        ),
        (
            "an input accepted again long after its first run",
            vec![
                turn(person("a"), "old"),
                vec![done("old")],
                many_runs(0, 400),
                run(vec![agent("a")], &["a"]),
            ],
            "r",
            (true, false),
        ),
        (
            "an agent's steer accepted before the start",
            vec![
                run(vec![agent("s"), person("a")], &["a"]),
                vec![steering("s", "r")],
            ],
            "r",
            (true, false),
        ),
        (
            "an agent's delivered input",
            vec![
                run(vec![person("a")], &["a"]),
                vec![agent("s"), delivered("s", "r", DeliveredAs::Steer)],
            ],
            "r",
            (true, false),
        ),
        (
            "a person's steer",
            vec![
                run(vec![person("a")], &["a"]),
                vec![
                    person("s"),
                    steering("s", "r"),
                    delivered("s", "r", DeliveredAs::Steer),
                ],
            ],
            "r",
            (true, true),
        ),
        (
            "a finished run long ago",
            vec![
                run(vec![person("a")], &["a"]),
                vec![done("r")],
                many_runs(0, 400),
                many_runs(400, 400),
            ],
            "r",
            (true, true),
        ),
    ]
}

#[test]
fn every_verdict_equals_the_whole_log_verdict() {
    for (name, appends, run, expected) in cases() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path(), 64 * 1024);
        store.create(&thread(), created()).unwrap();
        let run = RunId::new(run);
        let warm = RunOrigins::default();
        for events in appends {
            store.append(&thread(), events).unwrap();
            assert_eq!(viewed(&warm, &store, &run), whole(&store, &run), "{name}");
        }
        assert_eq!(viewed(&warm, &store, &run), expected, "{name}");
        let cold = RunOrigins::default();
        assert_eq!(viewed(&cold, &store, &run), expected, "{name}, cold");
    }
}

/// Histories with every kind of repeat, from a fixed seed: the view answers for every run seen so
/// far as the whole log does, while it compacts and the store seals segments.
#[test]
fn a_growing_log_keeps_every_verdict() {
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = |below: u64| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state % below
    };
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path(), 32 * 1024);
    store.create(&thread(), created()).unwrap();
    let origins = RunOrigins::default();
    let mut allowed = [0, 0];
    for round in 0..24 {
        let mut events = Vec::new();
        for n in round * 12..(round + 1) * 12 {
            // Now and then an older run or input comes back.
            let old = |n: u64, r: u64| if r == 0 && n > 0 { n / 2 } else { n };
            let run = format!("r{}", old(n, next(9)));
            let (first, steer) = (format!("i{}", old(n, next(9))), format!("s{n}"));
            let accept = |id: &str, r: u64| if r == 0 { agent(id) } else { person(id) };
            events.extend(turn(accept(&first, next(4)), &run));
            if next(3) == 0 {
                events.extend([
                    accept(&steer, next(3)),
                    steering(&steer, &run),
                    delivered(&steer, &run, DeliveredAs::Steer),
                ]);
            }
            events.push(done(&run));
        }
        store.append(&thread(), events).unwrap();
        let lines = store.read_after(&thread(), 0).unwrap();
        let last = (round + 1) * 12;
        for n in (0..last).step_by(31).chain(last - 3..last + 1) {
            let run = RunId::new(format!("r{n}"));
            let expected = (
                base::started_by_person(&lines, &run),
                base::driven_by_person(&lines, &run),
            );
            assert_eq!(viewed(&origins, &store, &run), expected, "{run} of {last}");
            allowed[0] += usize::from(expected.0);
            allowed[1] += usize::from(expected.1);
        }
    }
    assert!(allowed[1] > 40 && allowed[0] > allowed[1], "{allowed:?}");
    assert!(!segments(dir.path()).is_empty());
}

fn segments(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir.join("threads").join(thread().as_str()))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|e| e == "zst"))
        .collect();
    found.sort();
    found
}

/// A live person's run after `lines` lines of other history.
fn long_log(store: &Counting, lines: usize) -> RunId {
    store.create(&thread(), created()).unwrap();
    for (n, chunk) in filler(lines).chunks(500).enumerate() {
        store.append(&thread(), chunk.to_vec()).unwrap();
        store.append(&thread(), many_runs(n, 1)).unwrap();
    }
    store
        .append(&thread(), vec![person("a"), started("r", &["a"])])
        .unwrap();
    RunId::new("r")
}

#[test]
fn a_damaged_segment_refuses_until_the_log_was_read_intact() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path(), 64 * 1024);
    let run = long_log(&store, 3_000);
    let warm = RunOrigins::default();
    assert_eq!(viewed(&warm, &store, &run), (true, true));
    let segment = segments(dir.path()).remove(0);
    let intact = std::fs::read(&segment).unwrap();
    std::fs::write(&segment, b"not a segment").unwrap();
    assert_eq!(whole(&store, &run), (false, false));
    let cold = RunOrigins::default();
    assert_eq!(viewed(&cold, &store, &run), (false, false));
    // The rule of every log view: what was read intact stands, and new lines are always read.
    assert_eq!(viewed(&warm, &store, &run), (true, true));
    store
        .append(&thread(), vec![agent("s"), steering("s", "r")])
        .unwrap();
    assert_eq!(viewed(&warm, &store, &run), (true, false));
    std::fs::write(&segment, intact).unwrap();
    assert_eq!(viewed(&cold, &store, &run), whole(&store, &run));
}

/// Overwrites the start of the hot file's line `back` lines before its last, in place.
fn damage_hot_line(dir: &Path, back: usize) {
    use std::io::{Seek, SeekFrom, Write};
    let path = dir
        .join("threads")
        .join(thread().as_str())
        .join("goat.jsonl");
    let raw = std::fs::read(&path).unwrap();
    let starts: Vec<usize> = std::iter::once(0)
        .chain((1..raw.len()).filter(|at| raw[at - 1] == b'\n'))
        .collect();
    let mut file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    let start = starts[starts.len() - 1 - back];
    file.seek(SeekFrom::Start(start as u64)).unwrap();
    file.write_all(b"####").unwrap();
}

/// The same rule in the hot file: a warm view reads its last line and what follows, so damage before
/// that line does not refuse, and damage to that line does.
#[test]
fn a_damaged_hot_line_refuses_a_cold_view_and_the_last_line_every_view() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path(), u64::MAX);
    let run = long_log(&store, 100);
    let warm = RunOrigins::default();
    assert_eq!(viewed(&warm, &store, &run), (true, true));
    damage_hot_line(dir.path(), 3);
    assert_eq!(whole(&store, &run), (false, false));
    assert_eq!(viewed(&RunOrigins::default(), &store, &run), (false, false));
    assert_eq!(viewed(&warm, &store, &run), (true, true));
    damage_hot_line(dir.path(), 0);
    assert_eq!(viewed(&warm, &store, &run), (false, false));
}

/// The events of an old run were dropped, so a question about it reads the log whole. When that log
/// is damaged at that moment the answer is an error, which the callers refuse on.
#[test]
fn a_question_the_view_cannot_answer_refuses_on_a_damaged_log() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path(), 64 * 1024);
    store.create(&thread(), created()).unwrap();
    let old = RunId::new("old");
    let mut events = turn(person("a"), "old");
    events.push(done("old"));
    store.append(&thread(), events).unwrap();
    store.append(&thread(), many_runs(0, 400)).unwrap();
    store.append(&thread(), turn(person("b"), "live")).unwrap();
    let live = RunId::new("live");
    let origins = RunOrigins::default();
    assert_eq!(viewed(&origins, &store, &live), (true, true));
    store.take_read();
    assert_eq!(viewed(&origins, &store, &old), (true, true));
    assert!(
        store.take_read() > 2 * 1_600,
        "each check read the log whole"
    );
    std::fs::write(segments(dir.path()).remove(0), b"not a segment").unwrap();
    assert_eq!(viewed(&origins, &store, &live), (true, true));
    assert_eq!(whole(&store, &old), (false, false));
    assert!(origins.started_by_person(&store, &thread(), &old).is_err());
    assert!(origins.driven_by_person(&store, &thread(), &old).is_err());
}

/// Two callers at once on a view nobody read yet: one reads the log, both get the answer.
#[test]
fn two_callers_at_once_share_one_whole_read() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path(), 64 * 1024);
    let run = long_log(&store, 3_000);
    let lines = usize::try_from(store.last_seq(&thread()).unwrap()).unwrap();
    let origins = RunOrigins::default();
    store.take_read();
    let together = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(|| {
                together.wait();
                for _ in 0..20 {
                    assert_eq!(viewed(&origins, &store, &run), (true, true));
                }
            });
        }
    });
    // The first check reads every line, each of the other 79 only the last.
    assert_eq!(store.take_read(), lines + 79);
}

/// Two threads whose views are past their bound (thousands of inputs no run started), each with a live
/// person's run.
fn two_large_logs(store: &Counting) -> [ThreadId; 2] {
    ["thr_first", "thr_second"].map(|id| {
        let id = ThreadId::new(id);
        store.create(&id, created()).unwrap();
        let waiting = (0..LARGE).map(|n| person(&format!("w{n}")));
        store.append(&id, waiting.collect()).unwrap();
        store
            .append(&id, vec![person("a"), started("r", &["a"])])
            .unwrap();
        id
    })
}

const LARGE: usize = 2 * crate::gate_log::MAX_HELD;

/// Lines one check of `id` reads.
fn read_by_a_check(origins: &RunOrigins, store: &Counting, id: &ThreadId) -> usize {
    store.take_read();
    let run = RunId::new("r");
    assert!(origins.driven_by_person(store, id, &run).unwrap());
    store.take_read()
}

/// A view past its bound stays until another such view needs the place: the check that follows a
/// read-ahead does not read the log again.
#[test]
fn the_newest_view_past_its_bound_is_kept_and_only_that_one() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path(), u64::MAX);
    let origins = RunOrigins::default();
    let [first, second] = two_large_logs(&store);
    let read = |id: &ThreadId| read_by_a_check(&origins, &store, id);
    assert!(read(&first) > LARGE);
    assert_eq!(read(&first), 1, "the view was kept");
    assert!(read(&second) > LARGE);
    assert_eq!(read(&second), 1);
    assert!(read(&first) > LARGE, "only the newest is kept");
}

/// A check may run under the capability fence, so it never waits for a read of another thread's log,
/// not even to empty that thread's view. The other reader's view is the newest once it ends.
#[test]
fn a_check_ends_while_another_large_view_is_being_read() {
    use std::sync::mpsc::channel;
    let wait = Duration::from_secs(10);
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path(), u64::MAX);
    let origins = RunOrigins::default();
    let [first, second] = two_large_logs(&store);
    let read = |id: &ThreadId| read_by_a_check(&origins, &store, id);
    assert!(read(&first) > LARGE);

    let (reading_tx, reading) = channel();
    let (end_read, end_read_rx) = channel::<()>();
    *store.after_read.lock().unwrap() = Some(Box::new(move |_| {
        reading_tx.send(()).unwrap();
        let _ = end_read_rx.recv_timeout(6 * wait);
    }));
    let run = RunId::new("r");
    let check = |id: &ThreadId| origins.driven_by_person(&store, id, &run).unwrap();
    let (done_tx, done) = channel();
    let ended = std::thread::scope(|scope| {
        scope.spawn(|| assert!(check(&first)));
        reading.recv_timeout(wait).unwrap();
        scope.spawn(|| done_tx.send(check(&second)).unwrap());
        let ended = done.recv_timeout(wait);
        end_read.send(()).unwrap();
        ended
    });
    assert_eq!(ended, Ok(true), "the check waited for the other read");
    assert_eq!(read(&first), 1, "the last to end is the newest");
    assert!(read(&second) > LARGE, "the view it passed was emptied");
}

#[test]
fn a_thread_made_again_starts_from_its_own_log() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path(), u64::MAX);
    let origins = RunOrigins::default();
    let run = RunId::new("r");
    store.create(&thread(), created()).unwrap();
    let by = |input: LogEvent| vec![input, started("r", &["a"])];
    store.append(&thread(), by(person("a"))).unwrap();
    assert_eq!(viewed(&origins, &store, &run), (true, true));
    store.delete(&thread()).unwrap();
    assert_eq!(viewed(&origins, &store, &run), (false, false));
    store.create(&thread(), created()).unwrap();
    assert_eq!(viewed(&origins, &store, &run), (false, false));
    store.append(&thread(), by(agent("a"))).unwrap();
    assert_eq!(viewed(&origins, &store, &run), (false, false));
}

#[test]
fn the_second_check_of_a_log_reads_only_its_last_and_new_lines() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path(), 64 * 1024);
    let run = long_log(&store, 3_000);
    let origins = RunOrigins::default();
    store.take_read();
    assert_eq!(viewed(&origins, &store, &run), (true, true));
    let first = store.take_read();
    assert!(first > 3_000, "the first check reads the log");
    assert_eq!(viewed(&origins, &store, &run), (true, true));
    assert_eq!(store.take_read(), 2, "one line for each check");
    store.append(&thread(), filler(3)).unwrap();
    assert_eq!(viewed(&origins, &store, &run), (true, true));
    assert_eq!(store.take_read(), 5);
}

/// The whole log by paging back, as every read of it went before.
fn paged(store: &dyn ThreadStore) -> Vec<LogLine> {
    let mut before = store.last_seq(&thread()).unwrap() + 1;
    let mut pages = Vec::new();
    loop {
        let (lines, more, first) = store.read_page_cursor(&thread(), before, 512).unwrap();
        pages.push(lines);
        match first {
            Some(first) if more => before = first,
            _ => return pages.into_iter().rev().flatten().collect(),
        }
    }
}

/// Prints what one check costs before and after (run with --nocapture).
#[test]
fn measure_the_run_facts_of_a_long_log() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path(), 4 * 1024 * 1024);
    let run = long_log(&store, 30_000);
    let timed = |check: &dyn Fn() -> bool| {
        let start = Instant::now();
        assert!(check());
        start.elapsed()
    };
    let median = |check: &dyn Fn() -> bool| {
        let mut times: Vec<Duration> = (0..5).map(|_| timed(check)).collect();
        times.sort();
        times[2]
    };
    let before = median(&|| base::started_by_person(&paged(&store), &run));
    let one_pass =
        median(&|| base::started_by_person(&store.read_after(&thread(), 0).unwrap(), &run));
    let origins = RunOrigins::default();
    let ask = || origins.started_by_person(&store, &thread(), &run).unwrap();
    let (first, later) = (timed(&ask), median(&ask));
    println!(
        "run facts of {} lines in {} segments: paged {before:?}, one pass {one_pass:?}, first view {first:?}, later {later:?}",
        store.last_seq(&thread()).unwrap(),
        segments(dir.path()).len()
    );
    assert!(later < before);
}
