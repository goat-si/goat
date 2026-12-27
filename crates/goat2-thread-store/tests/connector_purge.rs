//! A confirmed connector purge of one thread's folder (`Store::purge_connector_data`): nothing a
//! Google Workspace connector led to stays on disk, everything a person wrote does, and a purge cut
//! short at any file leaves a readable thread that a second purge finishes. Synthetic data only.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use common::*;
use goat2_thread_store::contract::*;
use goat2_thread_store::{
    ColdPolicy, ConnectorPurge, Faults, Store, StoreError, StoreOptions, testing,
};
use serde_json::json;

const CANARY: &str = "SYNTHETIC-CANARY-lunch-with-nobody";

fn open_small(dir: &Path) -> Store {
    let options = StoreOptions {
        compact_bytes: 6 * 1024,
        ..Default::default()
    };
    Store::open(dir, options).unwrap().0
}

/// One run: the person's message, a tool output, an answer. `secret` is what the tool and the
/// model say; the person's own text never holds it.
fn run(n: usize, tool: &str, secret: &str) -> Vec<LogEvent> {
    let (run, id) = (format!("r{n}"), format!("i{n}"));
    vec![
        input(&id, &format!("person message {n} {}", "x".repeat(700))),
        started(&run, &[&id]),
        accepted(&run),
        item(
            &run,
            &format!("tool{n}"),
            json!({"type": "command_execution", "input": format!("cat {secret}"),
                   "output": format!("{secret} {tool} output {n}\n").repeat(40)}),
        ),
        item(
            &run,
            &format!("compaction{n}"),
            json!({"type": "compaction", "driver": "codex", "summary": format!("so far: {secret}")}),
        ),
        item(
            &run,
            &format!("long{n}"),
            json!({"type": "reasoning", "streaming": false, "text": secret.repeat(3000)}),
        ),
        answer(&run, &format!("a{n}"), &format!("answer {n}: {secret}")),
        notified(&format!("notice {secret}")),
        finished(&run, RunOutcome::Completed),
    ]
}

/// Two clean runs, then six that hold the canary. Returns the first affected line.
fn fill(store: &Store) -> u64 {
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("kept title", "/w"))
        .unwrap();
    for n in 0..2 {
        store.append(&t, run(n, "clean", "harmless")).unwrap();
    }
    let start = store.card(&t).unwrap().unwrap().applied_seq + 1;
    for n in 2..8 {
        store.append(&t, run(n, "gmail", CANARY)).unwrap();
    }
    start
}

fn purge_of(store: &Store, start: Option<u64>) -> ConnectorPurge {
    let card = store.card(&tid("t")).unwrap().unwrap();
    ConnectorPurge {
        connector_id: "gmail".into(),
        start_seq: start,
        cutoff_seq: card.applied_seq,
        new_epoch: Epoch::new("11111111-2222-4333-8444-555555555555"),
        epochs: BTreeMap::new(),
        engine_sessions: BTreeSet::new(),
        inherited_title: false,
        asked: Default::default(),
    }
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            walk(&path, out);
        } else {
            out.push(path);
        }
    }
}

fn has(bytes: &[u8]) -> bool {
    bytes.windows(CANARY.len()).any(|w| w == CANARY.as_bytes())
}

/// Files that hold the canary: as they are, or in any zstd frame inside them.
/// The open store holds `store.lock` exclusively, so Windows refuses to read it (os error 33). It is
/// checked to be empty instead.
fn files_with_canary(dir: &Path) -> Vec<String> {
    let mut files = Vec::new();
    walk(dir, &mut files);
    let magic = [0x28, 0xb5, 0x2f, 0xfd];
    files
        .into_iter()
        .filter(|path| {
            if path.file_name().is_some_and(|name| name == "store.lock") {
                assert_eq!(std::fs::metadata(path).unwrap().len(), 0);
                return false;
            }
            let bytes = std::fs::read(path).unwrap();
            has(&bytes)
                || (0..bytes.len().saturating_sub(4))
                    .filter(|at| bytes[*at..*at + 4] == magic)
                    .any(|at| {
                        let mut out = Vec::new();
                        if let Ok(decoder) = zstd::stream::read::Decoder::new(&bytes[at..]) {
                            let _ = decoder.take(1 << 28).read_to_end(&mut out);
                        }
                        has(&out)
                    })
        })
        .map(|path| path.display().to_string())
        .collect()
}

fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = Vec::new();
    walk(&dir.join("threads"), &mut files);
    files
        .into_iter()
        .map(|path| (path.clone(), std::fs::read(path).unwrap()))
        .collect()
}

fn segment_count(dir: &Path) -> usize {
    std::fs::read_dir(dir.join("threads/t"))
        .unwrap()
        .filter(|e| {
            let name = e.as_ref().unwrap().file_name();
            name.to_str().unwrap().ends_with(".jsonl.zst")
        })
        .count()
}

fn person_messages(lines: &[LogLine]) -> Vec<String> {
    lines
        .iter()
        .filter_map(|line| match &line.event {
            LogEvent::InputAccepted(e) => Some(e.text.clone()),
            _ => None,
        })
        .collect()
}

fn check_purged(dir: &Path, store: &Store, before: &[LogLine], start: u64) {
    let t = tid("t");
    let lines = store.read_after(&t, 0).unwrap();
    assert_eq!(person_messages(&lines), person_messages(before));
    assert_eq!(
        lines.iter().map(|l| (l.seq, &l.at)).collect::<Vec<_>>(),
        before.iter().map(|l| (l.seq, &l.at)).collect::<Vec<_>>()
    );
    for (now, was) in lines.iter().zip(before).filter(|(l, _)| l.seq < start) {
        if !matches!(now.event, LogEvent::Checkpoint(_)) {
            assert_eq!(now, was);
        }
    }
    let marked = lines
        .iter()
        .filter(|line| match &line.event {
            LogEvent::ItemCompleted(done) => connector_disconnect_tombstone(&done.item).is_some(),
            _ => false,
        })
        .inspect(|line| assert!(line.seq >= start))
        .count();
    assert_eq!(marked, 6 * 4);
    let card = store.card(&t).unwrap().unwrap();
    assert_eq!(card.title, "kept title");
    assert_eq!(
        card.latest_answer_excerpt,
        CONNECTOR_DISCONNECT_TOMBSTONE_TEXT
    );
    assert_eq!(card.epoch.as_str(), "11111111-2222-4333-8444-555555555555");
    store.scrub_card_index().unwrap();
    assert_eq!(files_with_canary(dir), Vec::<String>::new());
}

#[test]
fn a_purge_removes_every_copy_and_keeps_what_the_person_wrote() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_small(dir.path());
    let t = tid("t");
    let start = fill(&store);
    // The older outputs move into the blob pack, so the pack is rewritten too.
    let cold = ColdPolicy {
        min_idle: Duration::ZERO,
        archived_min_idle: Duration::ZERO,
        seal_min_log_bytes: 1024,
    };
    assert!(store.compact_cold_thread(&t, &cold).unwrap().blobs_packed > 0);
    std::fs::write(dir.path().join("threads/t/goat.jsonl.torn-1"), CANARY).unwrap();
    assert!(segment_count(dir.path()) > 1);
    let before = store.read_after(&t, 0).unwrap();
    let purge = purge_of(&store, Some(start));

    let found = files_with_canary(dir.path());
    for part in [
        "goat.jsonl.torn-1",
        ".jsonl.zst",
        ".pack-v1.gpk",
        "card.json",
        "cards.sqlite",
    ] {
        assert!(found.iter().any(|f| f.contains(part)), "{part}: {found:?}");
    }

    let untouched = snapshot(dir.path());
    let (files, _) = store.prepare_connector_purge(&t, &purge).unwrap();
    assert_eq!(snapshot(dir.path()), untouched, "listing changes nothing");
    assert_eq!(files.len(), 6 * 2);

    let (_, readers) = store.subscribe_thread(&t, None).unwrap();
    let report = store.purge_connector_data(&t, &purge, &files).unwrap();
    assert_eq!(report.blobs_removed, 6 * 2);
    assert!(
        readers.recv().is_err(),
        "a reader of the old epoch must read the thread again"
    );
    check_purged(dir.path(), &store, &before, start);

    // The clean runs' outputs are still there, and the thread goes on after a restart.
    drop(store);
    let store = open_small(dir.path());
    check_purged(dir.path(), &store, &before, start);
    let kept = store
        .read_after(&t, 0)
        .unwrap()
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::ItemCompleted(done) => done.blob,
            _ => None,
        })
        .map(|blob| store.read_blob(&t, &blob).unwrap().len())
        .collect::<Vec<_>>();
    assert_eq!(kept.len(), 2);
    let out = store.append(&t, full_run("r9", "i9", "next")).unwrap();
    assert_eq!(out.card.latest_answer_excerpt, "answer to next");
}

#[test]
fn a_purge_cut_short_at_any_file_leaves_a_readable_thread_and_can_be_finished() {
    for stop_after in 1..=64 {
        let dir = tempfile::tempdir().unwrap();
        let store = open_small(dir.path());
        let t = tid("t");
        let start = fill(&store);
        let before = store.read_after(&t, 0).unwrap();
        let purge = purge_of(&store, Some(start));
        let (files, _) = store.prepare_connector_purge(&t, &purge).unwrap();
        testing::set_faults(
            &store,
            Faults {
                stop_purge_after_files: Some(stop_after),
                ..Default::default()
            },
        );
        if store.purge_connector_data(&t, &purge, &files).is_ok() {
            assert_eq!(stop_after as usize, segment_count(dir.path()) + 2);
            assert!(stop_after > 3, "the log must span several files");
            return;
        }
        testing::crash(store);

        let store = open_small(dir.path());
        let lines = store.read_after(&t, 0).unwrap();
        assert_eq!(person_messages(&lines), person_messages(&before));
        store.purge_connector_data(&t, &purge, &files).unwrap();
        check_purged(dir.path(), &store, &before, start);
        drop(store);
        let store = open_small(dir.path());
        check_purged(dir.path(), &store, &before, start);
    }
    panic!("the purge never finished");
}

#[test]
fn an_active_run_refuses_the_purge_and_nothing_changes() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_small(dir.path());
    let t = tid("t");
    let start = fill(&store);
    store
        .append(&t, vec![input("i9", "more"), started("r9", &["i9"])])
        .unwrap();
    let before = snapshot(dir.path());
    let purge = purge_of(&store, Some(start));
    assert!(matches!(
        store.purge_connector_data(&t, &purge, &[]),
        Err(StoreError::InvalidEvent(_))
    ));
    assert_eq!(snapshot(dir.path()), before);
}

#[test]
fn a_fork_of_a_purged_thread_is_relinked_and_keeps_its_own_history() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_small(dir.path());
    let (old, new) = (Epoch::new("old-epoch"), Epoch::new("new-epoch"));
    let mut fork = created("fork", "/w");
    fork.forked_from = Some(ForkedFrom {
        thread_id: tid("source"),
        epoch: Some(old.clone()),
        seq: 3,
        run_id: None,
    });
    let t = tid("t");
    store.create_thread(Some(t.clone()), fork).unwrap();
    store.append(&t, full_run("r1", "i1", "hello")).unwrap();
    let before = store.read_after(&t, 0).unwrap();
    let mut purge = purge_of(&store, None);
    purge.epochs.insert(tid("source"), (old, new.clone()));
    assert!(
        store
            .prepare_connector_purge(&t, &purge)
            .unwrap()
            .0
            .is_empty()
    );
    store.purge_connector_data(&t, &purge, &[]).unwrap();
    drop(store);

    let store = open_small(dir.path());
    let card = store.card(&t).unwrap().unwrap();
    assert_eq!(card.forked_from.unwrap().epoch, Some(new));
    assert_eq!(card.latest_answer_excerpt, "answer to hello");
    let lines = store.read_after(&t, 0).unwrap();
    for (now, was) in lines.iter().zip(&before).skip(1) {
        if !matches!(now.event, LogEvent::Checkpoint(_)) {
            assert_eq!(now, was);
        }
    }
}

/// Who wrote it decides: a message an agent sent under the source `user`, a child's report and an
/// automatic title go; a person's message, answer and title stay.
#[test]
fn only_what_a_person_wrote_survives_from_the_start_on() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_small(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("first title", "/w"))
        .unwrap();
    let agent_input = |id: &str, sender: Option<&str>| {
        let LogEvent::InputAccepted(mut event) = input(id, CANARY) else {
            unreachable!("input() builds input.accepted")
        };
        event.created_by = Some(Actor::Agent);
        event.sender_thread_id = sender.map(tid);
        LogEvent::InputAccepted(event)
    };
    let title = |text: &str, source: TitleSource| {
        LogEvent::ThreadChanged(Box::new(ThreadChanged {
            title: Some(text.into()),
            title_source: Some(Some(source)),
            ..Default::default()
        }))
    };
    let events = vec![
        input("person", "my own words"),
        agent_input("agent", Some("other")),
        started("r1", &["person", "agent"]),
        accepted("r1"),
        request("q1", Some("r1"), RequestKind::Question),
        LogEvent::RequestResolved(RequestResolved {
            request_id: RequestId::new("q1"),
            outcome: RequestOutcome::Answered,
            option_id: None,
            text: Some("my own answer".into()),
            answers: None,
        }),
        title(CANARY, TitleSource::Auto),
        finished("r1", RunOutcome::Completed),
    ];
    store.append(&t, events).unwrap();
    let purge = purge_of(&store, Some(2));
    store.purge_connector_data(&t, &purge, &[]).unwrap();
    store.scrub_card_index().unwrap();
    assert_eq!(files_with_canary(dir.path()), Vec::<String>::new());
    let text = log_text(dir.path(), "t");
    assert!(text.contains("my own words") && text.contains("my own answer"));
    assert_eq!(store.card(&t).unwrap().unwrap().title, "first title");

    store
        .append(&t, vec![title("my own title", TitleSource::Person)])
        .unwrap();
    let mut again = purge_of(&store, Some(2));
    again.new_epoch = Epoch::new("another-epoch");
    store.purge_connector_data(&t, &again, &[]).unwrap();
    assert_eq!(store.card(&t).unwrap().unwrap().title, "my own title");
}

/// A workflow repeats what its agents read, and a continuation names the workflow that woke it.
#[test]
fn a_purge_removes_workflows_and_what_triggered_a_continuation() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_small(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("first title", "/w"))
        .unwrap();
    let LogEvent::InputAccepted(mut wake) = input("wake", "The agent continued.") else {
        unreachable!("input() builds input.accepted")
    };
    wake.from = InputSource::System;
    let trigger = json!({"taskId": "wf", "workflowName": CANARY, "status": "completed"});
    wake.trigger = Some(serde_json::from_value(trigger).unwrap());
    let workflow = json!({"taskId": "wf", "workflowName": CANARY, "status": "failed",
        "phases": [{"index": 0, "title": CANARY}],
        "agents": [{"index": 0, "label": CANARY, "state": "failed", "error": CANARY}],
        "lastToolSummary": CANARY, "scriptPath": format!("/w/{CANARY}.js")});
    let subagent = json!({"type": "subagent", "subagentId": "wf", "origin": "provider_native",
        "driver": "claudeAgent", "providerInstanceId": "claudeAgent", "childThreadId": null,
        "prompt": CANARY, "result": CANARY, "workflow": workflow});
    let events = vec![
        input("person", "my own words"),
        started("r1", &["person"]),
        accepted("r1"),
        item("r1", "wf-item", subagent),
        finished("r1", RunOutcome::Completed),
        LogEvent::InputAccepted(wake),
    ];
    store.append(&t, events).unwrap();
    assert_ne!(files_with_canary(dir.path()), Vec::<String>::new());
    let purge = purge_of(&store, Some(2));
    store.purge_connector_data(&t, &purge, &[]).unwrap();
    store.scrub_card_index().unwrap();
    assert_eq!(files_with_canary(dir.path()), Vec::<String>::new());

    let (mut items, mut wakes) = (0, 0);
    for line in store.read_after(&t, 0).unwrap() {
        match line.event {
            LogEvent::ItemCompleted(done) => {
                assert!(matches!(
                    done.item.body,
                    TurnItemBody::Subagent { workflow: None, .. }
                ));
                items += 1;
            }
            LogEvent::InputAccepted(input) if input.from == InputSource::System => {
                assert_eq!(input.trigger, None);
                wakes += 1;
            }
            _ => {}
        }
    }
    assert_eq!(
        (items, wakes),
        (1, 1),
        "both lines stay, without their content"
    );
    assert!(log_text(dir.path(), "t").contains("my own words"));
}

/// Lines past the confirmed cutoff keep their content, and no line names a deleted engine session.
#[test]
fn the_cutoff_bounds_the_purge_and_deleted_sessions_are_never_resumed() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_small(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("b", "/w"))
        .unwrap();
    let run_in = |run: &str, id: &str, session: &str| {
        let mut events = full_run(run, id, run);
        for event in &mut events {
            if let LogEvent::RunStarted(started) = event {
                started.engine_ref = Some(EngineRef {
                    driver: EngineDriver::Codex,
                    id: session.into(),
                });
            }
        }
        events
    };
    store.append(&t, run_in("r1", "i1", "shared")).unwrap();
    let start = store.card(&t).unwrap().unwrap().applied_seq + 1;
    store.append(&t, run_in("r2", "i2", "shared")).unwrap();
    let mut purge = purge_of(&store, Some(start));
    purge.engine_sessions.insert("shared".into());
    store.append(&t, run_in("r3", "i3", "later")).unwrap();
    store.purge_connector_data(&t, &purge, &[]).unwrap();
    let text = serde_json::to_string(&store.read_after(&t, 0).unwrap()).unwrap();
    assert!(!text.contains("\"shared\""));
    assert!(text.contains("answer to r1") && text.contains("answer to r3"));
    assert!(!text.contains("answer to r2"));
    let card = store.card(&t).unwrap().unwrap();
    assert_eq!(card.engine_ref.unwrap().id, "later");
}

/// The person's words stay, but the quote above them repeats what the bot said from the purged data.
#[test]
fn a_quote_goes_from_a_persons_message_and_from_the_queue() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_small(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("t", "/w"))
        .unwrap();
    let quoted = |id: &str| {
        let LogEvent::InputAccepted(mut event) =
            input(id, &format!("KEEP my question {}", "x".repeat(4_000)))
        else {
            unreachable!("input() builds input.accepted")
        };
        let quote = json!({ "excerpt": CANARY, "selectedText": CANARY, "authorLabel": CANARY, "messageId": "m1" });
        event.quoted_message = Some(serde_json::from_value(quote).unwrap());
        LogEvent::InputAccepted(event)
    };
    store
        .append(
            &t,
            vec![
                quoted("i1"),
                started("r1", &["i1"]),
                quoted("i2"),
                finished("r1", RunOutcome::Completed),
            ],
        )
        .unwrap();
    let purge = purge_of(&store, Some(1));
    store.purge_connector_data(&t, &purge, &[]).unwrap();
    let log = std::fs::read_to_string(dir.path().join("threads/t/goat.jsonl")).unwrap();
    assert!(!log.contains(CANARY), "{log}");
    assert!(!log.contains(r#""messageId":"m1""#), "{log}");
    // The checkpoint is built again from the purged lines, with the waiting message in its queue.
    let checkpoint = log
        .lines()
        .find(|line| line.contains(r#""type":"checkpoint""#))
        .expect("the log was compacted");
    let checkpoint: serde_json::Value = serde_json::from_str(checkpoint).unwrap();
    let queued = &checkpoint["fold"]["queuedInputs"][0];
    assert!(
        queued["text"]
            .as_str()
            .unwrap()
            .starts_with("KEEP my question")
    );
    assert_eq!(
        queued["quotedMessage"],
        json!({ "excerpt": "Removed when disconnected" })
    );
}

/// Claude's question ids are the whole question, and GOAT's message of an answer given after a restart
/// repeats it.
#[test]
fn questions_go_with_their_ids_and_the_persons_own_answers_stay() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_small(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("t", "/w"))
        .unwrap();
    let event = |value: serde_json::Value| -> LogEvent { serde_json::from_value(value).unwrap() };
    let question = format!("Reply to {CANARY}?");
    let other = format!("When, {CANARY}?");
    let ask = |id: &str| {
        json!({"id": id, "header": CANARY, "question": id,
        "options": [{"label": format!("yes {CANARY}"), "description": CANARY}]})
    };
    let questions = json!([ask(&question), ask(&other)]);
    let made = format!(
        "Answer to the question interrupted by restart:\n\nQuestion: {question}\n- yes {CANARY}: \
         {CANARY}\n\nQuestion: {other}\n- yes {CANARY}: {CANARY}\n\nAnswers:\n- {question}: \
         yes {CANARY}\n- {other}: KEEP on friday\n- note: KEEP a note"
    );
    let LogEvent::InputAccepted(mut answer) = input("i2", &made) else {
        panic!()
    };
    answer.client_request_id = "answer:q".into();
    let first = store.append(&t, vec![input("i1", "KEEP hello"), started("r1", &["i1"])]);
    first.unwrap();
    store
        .append(
            &t,
            vec![
                event(json!({"type": "request.opened", "requestId": "q", "runId": "r1",
                    "kind": "question", "summary": CANARY, "restartQuestions": questions})),
                event(json!({"type": "request.resolved", "requestId": "q", "outcome": "answered",
                    "answers": {question.clone(): format!("yes {CANARY}"), other.clone(): "KEEP on friday"}})),
                LogEvent::InputAccepted(answer),
                event(json!({"type": "request.opened", "requestId": "d", "runId": "r1",
                    "kind": "decision", "summary": CANARY, "recommended": CANARY,
                    "options": [{"id": CANARY, "label": CANARY, "consequence": CANARY}]})),
                event(json!({"type": "request.resolved", "requestId": "d", "outcome": "decided",
                    "optionId": CANARY})),
                finished("r1", RunOutcome::Completed),
            ],
        )
        .unwrap();
    let purge = purge_of(&store, Some(1));
    store.purge_connector_data(&t, &purge, &[]).unwrap();
    let log = std::fs::read_to_string(dir.path().join("threads/t/goat.jsonl")).unwrap();
    assert!(!log.contains(CANARY), "{log}");
    // The answer's own line, the message made of it and the checkpoint's queue.
    assert_eq!(log.matches("KEEP on friday").count(), 3, "{log}");
    assert!(log.contains("KEEP a note") && log.contains("KEEP hello"));
    assert!(
        log.contains(r#""optionId":"option-1""#) && log.contains(r#""recommended":"option-1""#)
    );
    assert!(log.contains(r#""question-2":"KEEP on friday""#));
}

/// A deleted conversation is read from the copy of its folder, with the seqs and times it had.
#[test]
fn a_copied_log_reads_as_the_store_reads_it() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_small(dir.path());
    fill(&store);
    let folder = dir.path().join("threads/t");
    let copy = goat2_thread_store::read_copied_log(&folder).unwrap();
    let seqs: Vec<u64> = copy.iter().map(|line| line.seq).collect();
    assert_eq!(seqs, (1..=copy.len() as u64).collect::<Vec<_>>());
    assert_eq!(
        copy.last().unwrap().seq,
        store.card(&tid("t")).unwrap().unwrap().applied_seq
    );

    let log = folder.join("goat.jsonl");
    let mut cut = std::fs::read(&log).unwrap();
    cut.truncate(cut.len() - 5);
    std::fs::write(&log, cut).unwrap();
    let short = goat2_thread_store::read_copied_log(&folder).unwrap();
    assert_eq!(short, copy[..copy.len() - 1]);
}
