//! A steer the engine accepted and later cancelled comes back as a followup (owner decision
//! 2026-11-29; Fold.steeredInputs, lane C d95d3ec).

mod common;

use std::io::Write;

use common::*;
use goat2_thread_store::StoreError;
use goat2_thread_store::contract::*;

fn ids(queue: &[QueuedInput]) -> Vec<&str> {
    queue.iter().map(|q| q.input_id.as_str()).collect()
}

/// Thread t with run r1 running (input i1 delivered as its turn) and two queued inputs:
/// s1 (a steer) and q1 (a followup).
fn running_with_queue(dir: &std::path::Path) -> goat2_thread_store::Store {
    let (store, _) = open(dir);
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("steer", "/w"))
        .unwrap();
    store
        .append(
            &t,
            vec![
                input("i1", "first"),
                started("r1", &["i1"]),
                accepted("r1"),
                delivered("i1", "r1", DeliveredAs::Turn, DeliveryOutcome::Accepted),
                input_mode("s1", "steer this", InputMode::Steer),
                input_mode("q1", "after that", InputMode::Followup),
            ],
        )
        .unwrap();
    store
}

#[test]
fn an_accepted_steer_the_engine_cancels_goes_to_the_end_of_the_queue_as_a_followup() {
    let dir = tempfile::tempdir().unwrap();
    let store = running_with_queue(dir.path());
    let t = tid("t");
    let out = store
        .append(
            &t,
            vec![delivered(
                "s1",
                "r1",
                DeliveredAs::Steer,
                DeliveryOutcome::Accepted,
            )],
        )
        .unwrap();
    assert_eq!(ids(&out.fold.queued_inputs), vec!["q1"]);
    assert_eq!(ids(&out.fold.steered_inputs), vec!["s1"]);
    let out = store
        .append(
            &t,
            vec![delivered(
                "s1",
                "r1",
                DeliveredAs::Steer,
                DeliveryOutcome::Declined,
            )],
        )
        .unwrap();
    assert_eq!(ids(&out.fold.queued_inputs), vec!["q1", "s1"]);
    assert!(out.fold.steered_inputs.is_empty());
    let back = &out.fold.queued_inputs[1];
    assert_eq!(back.mode, InputMode::Followup);
    assert_eq!(back.text, "steer this");
    assert_eq!(back.source, InputSource::User);
    assert_eq!(out.card.status, ThreadStatus::Running);
    let out = store
        .append(&t, vec![finished("r1", RunOutcome::Completed)])
        .unwrap();
    assert_eq!(out.card.status, ThreadStatus::Queued);
    // The live fold, a full replay and a restart agree.
    let live = store.fold(&t).unwrap().unwrap();
    assert_eq!(replay(dir.path(), "t").1, live);
    drop(store);
    let (store, _) = open(dir.path());
    assert_eq!(store.fold(&t).unwrap().unwrap(), live);
}

#[test]
fn a_cancel_after_run_finished_still_requeues_until_the_next_run_starts() {
    let dir = tempfile::tempdir().unwrap();
    let store = running_with_queue(dir.path());
    let t = tid("t");
    store
        .append(
            &t,
            vec![
                delivered("s1", "r1", DeliveredAs::Steer, DeliveryOutcome::Accepted),
                finished("r1", RunOutcome::Completed),
            ],
        )
        .unwrap();
    // The checkpoint written with run.finished carries the accepted steer, and a restart keeps it.
    drop(store);
    let (store, _) = open(dir.path());
    assert_eq!(
        ids(&store.fold(&t).unwrap().unwrap().steered_inputs),
        vec!["s1"]
    );
    let out = store
        .append(
            &t,
            vec![delivered(
                "s1",
                "r1",
                DeliveredAs::Steer,
                DeliveryOutcome::Declined,
            )],
        )
        .unwrap();
    assert_eq!(ids(&out.fold.queued_inputs), vec!["q1", "s1"]);
    assert!(out.fold.steered_inputs.is_empty());
    assert_eq!(replay(dir.path(), "t").1, out.fold);
}

#[test]
fn the_next_run_start_settles_accepted_steers_and_a_late_cancel_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let store = running_with_queue(dir.path());
    let t = tid("t");
    let out = store
        .append(
            &t,
            vec![
                delivered("s1", "r1", DeliveredAs::Steer, DeliveryOutcome::Accepted),
                finished("r1", RunOutcome::Completed),
                started("r2", &["q1"]),
            ],
        )
        .unwrap();
    assert!(out.fold.steered_inputs.is_empty());
    let late = store.append(
        &t,
        vec![delivered(
            "s1",
            "r1",
            DeliveredAs::Steer,
            DeliveryOutcome::Declined,
        )],
    );
    assert!(matches!(late, Err(StoreError::InvalidEvent(_))), "{late:?}");
}

#[test]
fn a_declined_steer_that_is_still_queued_stays_where_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let store = running_with_queue(dir.path());
    let t = tid("t");
    let out = store
        .append(
            &t,
            vec![delivered(
                "s1",
                "r1",
                DeliveredAs::Steer,
                DeliveryOutcome::Declined,
            )],
        )
        .unwrap();
    assert_eq!(ids(&out.fold.queued_inputs), vec!["s1", "q1"]);
    assert_eq!(out.fold.queued_inputs[0].mode, InputMode::Steer);
    assert!(out.fold.steered_inputs.is_empty());
}

#[test]
fn a_stray_declined_steer_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let store = running_with_queue(dir.path());
    let out = store.append(
        &tid("t"),
        vec![delivered(
            "nope",
            "r1",
            DeliveredAs::Steer,
            DeliveryOutcome::Declined,
        )],
    );
    assert!(matches!(out, Err(StoreError::InvalidEvent(_))), "{out:?}");
}

fn steering(input: &str, run: &str) -> LogEvent {
    LogEvent::InputSteering(InputSteering {
        input_id: InputId::new(input),
        run_id: RunId::new(run),
    })
}

fn held(fold: &Fold, run: &str) -> Vec<String> {
    fold.held_inputs
        .iter()
        .filter(|h| h.run_id.as_str() == run)
        .flat_map(|h| h.inputs.iter().map(|q| q.input_id.to_string()))
        .collect()
}

#[test]
fn input_steering_moves_the_input_out_of_the_queue_while_the_run_keeps_running() {
    let dir = tempfile::tempdir().unwrap();
    let store = running_with_queue(dir.path());
    let out = store.append(&tid("t"), vec![steering("s1", "r1")]).unwrap();
    assert_eq!(ids(&out.fold.queued_inputs), vec!["q1"]);
    assert_eq!(ids(&out.fold.pending_steers), vec!["s1"]);
    assert!(out.fold.held_inputs.is_empty());
    assert_eq!(out.card.status, ThreadStatus::Running);
    assert_eq!(out.card.open_asks, 0);
}

#[test]
fn each_steer_outcome_settles_a_pending_steer() {
    let cases = [
        (DeliveryOutcome::Accepted, vec!["q1"], vec!["s1"], vec![]),
        (DeliveryOutcome::Declined, vec!["s1", "q1"], vec![], vec![]),
        (DeliveryOutcome::Refused, vec!["q1"], vec![], vec![]),
        (
            DeliveryOutcome::KnownUnknown,
            vec!["q1"],
            vec![],
            vec!["s1"],
        ),
    ];
    for (outcome, queued, steered, on_hold) in cases {
        let dir = tempfile::tempdir().unwrap();
        let store = running_with_queue(dir.path());
        let t = tid("t");
        store.append(&t, vec![steering("s1", "r1")]).unwrap();
        let out = store
            .append(
                &t,
                vec![delivered("s1", "r1", DeliveredAs::Steer, outcome.clone())],
            )
            .unwrap();
        assert!(out.fold.pending_steers.is_empty(), "{outcome:?}");
        assert_eq!(ids(&out.fold.queued_inputs), queued, "{outcome:?}");
        assert_eq!(ids(&out.fold.steered_inputs), steered, "{outcome:?}");
        assert_eq!(held(&out.fold, "r1"), on_hold, "{outcome:?}");
        if outcome == DeliveryOutcome::Declined {
            // Back at the front with its original mode, as if it had never left the queue.
            assert_eq!(out.fold.queued_inputs[0].mode, InputMode::Steer);
            assert_eq!(out.fold.queued_inputs[0].text, "steer this");
        }
        assert_eq!(replay(dir.path(), "t").1, out.fold, "{outcome:?}");
    }
}

#[test]
fn a_run_that_ends_with_a_pending_steer_holds_it_behind_its_resend_request() {
    let dir = tempfile::tempdir().unwrap();
    let store = running_with_queue(dir.path());
    let t = tid("t");
    let out = store
        .append(
            &t,
            vec![steering("s1", "r1"), finished("r1", RunOutcome::Completed)],
        )
        .unwrap();
    assert!(out.fold.pending_steers.is_empty());
    assert_eq!(ids(&out.fold.queued_inputs), vec!["q1"]);
    assert_eq!(held(&out.fold, "r1"), vec!["s1"]);
    assert_eq!(out.card.status, ThreadStatus::NeedsYou);
    assert_eq!(
        out.card.needs_you.as_ref().unwrap().kind,
        RequestKind::Resend
    );
    // Resend puts it back at the front of the queue, like any held input.
    let out = store
        .append(&t, vec![resolved("resend:r1", RequestOutcome::Resend)])
        .unwrap();
    assert_eq!(ids(&out.fold.queued_inputs), vec!["s1", "q1"]);
}

#[test]
fn a_host_that_dies_in_the_send_window_gets_a_resend_request_after_restart() {
    for flushed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let t = tid("t");
        {
            let store = running_with_queue(dir.path());
            store.append(&t, vec![steering("s1", "r1")]).unwrap();
            if flushed {
                // card.json and the index row now cache a fold with the pending steer.
                store.flush().unwrap();
                let cached =
                    std::fs::read_to_string(dir.path().join("threads/t/card.json")).unwrap();
                assert!(cached.contains("\"pendingSteers\""), "{cached}");
            }
            goat2_thread_store::testing::crash(store);
        }
        let (store, report) = open(dir.path());
        assert_eq!(report.settled.len(), 1, "flushed={flushed}");
        let fold = store.fold(&t).unwrap().unwrap();
        assert!(fold.pending_steers.is_empty(), "flushed={flushed}");
        assert_eq!(held(&fold, "r1"), vec!["s1"], "flushed={flushed}");
        assert_eq!(ids(&fold.queued_inputs), vec!["q1"], "flushed={flushed}");
        let card = store.card(&t).unwrap().unwrap();
        assert_eq!(card.status, ThreadStatus::NeedsYou);
        assert_eq!(card.needs_you.unwrap().kind, RequestKind::Resend);
        assert_eq!(replay(dir.path(), "t").1, fold, "flushed={flushed}");
        // A second clean start agrees with the first.
        drop(store);
        let (store, report) = open(dir.path());
        assert!(report.settled.is_empty());
        assert_eq!(store.fold(&t).unwrap().unwrap(), fold);
    }
}

#[test]
fn steering_and_settling_are_validated() {
    let dir = tempfile::tempdir().unwrap();
    let store = running_with_queue(dir.path());
    let t = tid("t");
    let refused = |events: Vec<LogEvent>| {
        let out = store.append(&t, events);
        assert!(matches!(out, Err(StoreError::InvalidEvent(_))), "{out:?}");
    };
    refused(vec![steering("nope", "r1")]);
    refused(vec![steering("s1", "other-run")]);
    store.append(&t, vec![steering("s1", "r1")]).unwrap();
    // Already pending: not queued any more.
    refused(vec![steering("s1", "r1")]);
    // Only a steer outcome settles a pending steer.
    refused(vec![delivered(
        "s1",
        "r1",
        DeliveredAs::Turn,
        DeliveryOutcome::Accepted,
    )]);
    // An outcome naming another run never settles the active run's pending steer, whatever it says.
    for outcome in [
        DeliveryOutcome::Declined,
        DeliveryOutcome::Accepted,
        DeliveryOutcome::Refused,
        DeliveryOutcome::KnownUnknown,
    ] {
        refused(vec![delivered(
            "s1",
            "r0",
            DeliveredAs::Steer,
            outcome.clone(),
        )]);
    }
    let fold = store.fold(&t).unwrap().unwrap();
    assert_eq!(ids(&fold.pending_steers), vec!["s1"]);
    assert_eq!(ids(&fold.queued_inputs), vec!["q1"]);
}

fn steer_read(input: &str, run: &str) -> LogEvent {
    LogEvent::InputSteerRead(InputSteerRead {
        input_id: InputId::new(input),
        run_id: RunId::new(run),
    })
}

#[test]
fn input_steer_read_removes_accepted_steer_and_is_validated() {
    let dir = tempfile::tempdir().unwrap();
    let store = running_with_queue(dir.path());
    let t = tid("t");
    // Refused before the steer is accepted.
    assert!(matches!(
        store.append(&t, vec![steer_read("s1", "r1")]),
        Err(StoreError::InvalidEvent(_))
    ));
    store
        .append(
            &t,
            vec![
                steering("s1", "r1"),
                delivered("s1", "r1", DeliveredAs::Steer, DeliveryOutcome::Accepted),
            ],
        )
        .unwrap();
    // Refused for a wrong run id.
    assert!(matches!(
        store.append(&t, vec![steer_read("s1", "other-run")]),
        Err(StoreError::InvalidEvent(_))
    ));
    let out = store.append(&t, vec![steer_read("s1", "r1")]).unwrap();
    assert!(out.fold.steered_inputs.is_empty());
    assert_eq!(replay(dir.path(), "t").1, out.fold);
    // Duplicate read or late cancel after read is refused.
    assert!(matches!(
        store.append(&t, vec![steer_read("s1", "r1")]),
        Err(StoreError::InvalidEvent(_))
    ));
    assert!(matches!(
        store.append(
            &t,
            vec![delivered(
                "s1",
                "r1",
                DeliveredAs::Steer,
                DeliveryOutcome::Declined
            )]
        ),
        Err(StoreError::InvalidEvent(_))
    ));
}

#[test]
fn pre_change_log_with_post_run_finished_decline_folds_identically_full_vs_compacted_checkpoint() {
    let build = |compact_bytes: u64| {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = goat2_thread_store::Store::open(
            dir.path(),
            goat2_thread_store::StoreOptions {
                compact_bytes,
                ..Default::default()
            },
        )
        .unwrap();
        let t = tid("t");
        store
            .create_thread(Some(t.clone()), created("steer", "/w"))
            .unwrap();
        store
            .append(
                &t,
                vec![
                    input("i1", "first"),
                    started("r1", &["i1"]),
                    accepted("r1"),
                    delivered("i1", "r1", DeliveredAs::Turn, DeliveryOutcome::Accepted),
                    input_mode("s1", "steer this", InputMode::Steer),
                    input_mode("q1", "after that", InputMode::Followup),
                    delivered("s1", "r1", DeliveredAs::Steer, DeliveryOutcome::Accepted),
                    finished("r1", RunOutcome::Completed),
                ],
            )
            .unwrap();
        let out = store
            .append(
                &t,
                vec![delivered(
                    "s1",
                    "r1",
                    DeliveredAs::Steer,
                    DeliveryOutcome::Declined,
                )],
            )
            .unwrap();
        let live_card = out.card.clone();
        let live_fold = out.fold.clone();
        drop(store);
        // Verify compaction actually compacted when compact_bytes == 1.
        let hot = std::fs::read_to_string(dir.path().join("threads/t/goat.jsonl")).unwrap();
        let first_event = hot.lines().nth(1).unwrap();
        if compact_bytes == 1 {
            assert!(
                first_event.contains("\"type\":\"checkpoint\""),
                "expected compacted checkpoint at start of hot log: {first_event}"
            );
        } else {
            assert!(
                first_event.contains("\"type\":\"thread.created\""),
                "expected full uncompacted log starting at thread.created: {first_event}"
            );
        }
        let (reopened, _) = goat2_thread_store::Store::open(
            dir.path(),
            goat2_thread_store::StoreOptions {
                compact_bytes,
                ..Default::default()
            },
        )
        .unwrap();
        let reopened_card = reopened.card(&t).unwrap().unwrap();
        let reopened_fold = reopened.fold(&t).unwrap().unwrap();
        assert_eq!(live_fold, reopened_fold);
        assert_eq!(live_card.status, reopened_card.status);
        drop(reopened);

        // Remove cached card.json and index so Store::open must refold strictly from goat.jsonl
        // (either full log from thread.created or compacted log starting at checkpoint).
        let _ = std::fs::remove_file(dir.path().join("threads/t/card.json"));
        for entry in std::fs::read_dir(dir.path()).unwrap() {
            let path = entry.unwrap().path();
            if path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("index.sqlite"))
            {
                let _ = std::fs::remove_file(path);
            }
        }
        let (refolded, _) = goat2_thread_store::Store::open(
            dir.path(),
            goat2_thread_store::StoreOptions {
                compact_bytes,
                ..Default::default()
            },
        )
        .unwrap();
        let refolded_card = refolded.card(&t).unwrap().unwrap();
        let refolded_fold = refolded.fold(&t).unwrap().unwrap();
        assert_eq!(live_fold, refolded_fold);
        assert_eq!(live_card.status, refolded_card.status);
        if compact_bytes > 1 {
            let (replayed_card, replayed_fold) = replay(dir.path(), "t");
            assert_eq!(live_fold, replayed_fold);
            assert_eq!(live_card.status, replayed_card.status);
        }
        (refolded_card, refolded_fold)
    };

    let (full_card, full_fold) = build(u64::MAX);
    let (compacted_card, compacted_fold) = build(1);
    assert_eq!(full_fold, compacted_fold);
    assert_eq!(full_card.status, compacted_card.status);
    assert_eq!(ids(&full_fold.queued_inputs), vec!["q1", "s1"]);
    assert!(full_fold.steered_inputs.is_empty());
}

fn user_message_echo(run: &str, item_id: &str, message_id: &str, text: &str) -> LogEvent {
    item(
        run,
        item_id,
        serde_json::json!({
            "type": "user_message",
            "createdBy": "user",
            "creationSource": "provider",
            "messageId": message_id,
            "inputIntent": "steer",
            "text": text,
            "attachments": [],
        }),
    )
}

#[test]
fn legacy_196_steer_log_recovers_echoes_and_groups_unconfirmed_into_one_hold() {
    // Realistic 196-steer legacy active run with ZERO input.steer_read events:
    // - 100 steers matched by exact UserMessage message_id == input_id
    // - 90 steers matched by post-accept exact non-empty text (different message_id)
    // - 6 genuinely unconfirmed steers (no UserMessage echo in the log)
    // Test BOTH resolution paths ("Resend unread" and "Drop all") AND full vs compacted replay.
    for resolution in [RequestOutcome::Resend, RequestOutcome::Dropped] {
        for compact_bytes in [u64::MAX, 1] {
            let dir = tempfile::tempdir().unwrap();
            let t = tid("legacy-196");
            {
                let (store, _) = goat2_thread_store::Store::open(
                    dir.path(),
                    goat2_thread_store::StoreOptions {
                        compact_bytes,
                        ..Default::default()
                    },
                )
                .unwrap();
                store
                    .create_thread(Some(t.clone()), created("legacy-196", "/w"))
                    .unwrap();
                let mut events = vec![
                    input("turn-0", "initial turn"),
                    started("r1", &["turn-0"]),
                    accepted("r1"),
                    delivered("turn-0", "r1", DeliveredAs::Turn, DeliveryOutcome::Accepted),
                ];
                for idx in 0..196 {
                    let sid = format!("steer-{idx:03}");
                    let text = format!("legacy steer message {idx:03}");
                    events.push(input_mode(&sid, &text, InputMode::Steer));
                    events.push(steering(&sid, "r1"));
                    events.push(delivered(
                        &sid,
                        "r1",
                        DeliveredAs::Steer,
                        DeliveryOutcome::Accepted,
                    ));
                    if idx < 100 {
                        events.push(user_message_echo(
                            "r1",
                            &format!("item-id-{idx:03}"),
                            &sid,
                            &text,
                        ));
                    } else if idx < 190 {
                        events.push(user_message_echo(
                            "r1",
                            &format!("item-txt-{idx:03}"),
                            &format!("msg-txt-{idx:03}"),
                            &text,
                        ));
                    }
                }
                store.append(&t, events).unwrap();
                goat2_thread_store::testing::crash(store);
            }

            let (store, report) = goat2_thread_store::Store::open(
                dir.path(),
                goat2_thread_store::StoreOptions {
                    compact_bytes,
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(report.settled.len(), 1);
            let fold = store.fold(&t).unwrap().unwrap();
            assert!(fold.steered_inputs.is_empty());
            assert!(fold.pending_steers.is_empty());
            // EXACTLY ONE grouped hold on the thread, NEVER 196 or 6 separate holds.
            assert_eq!(fold.held_inputs.len(), 1);
            let resends: Vec<&RequestOpened> = fold
                .open_requests
                .iter()
                .filter(|r| r.kind == RequestKind::Resend)
                .collect();
            assert_eq!(resends.len(), 1);
            assert_eq!(
                resends[0].summary,
                "6 earlier messages may not have been read. Resend unread or drop all?"
            );
            assert_eq!(
                held(&fold, "r1"),
                vec![
                    "steer-190",
                    "steer-191",
                    "steer-192",
                    "steer-193",
                    "steer-194",
                    "steer-195",
                ]
            );

            // Verify both "Resend unread" (Resend) and "Drop all" (Dropped) resolve cleanly.
            let out = store
                .append(&t, vec![resolved("resend:r1", resolution.clone())])
                .unwrap();
            assert!(out.fold.held_inputs.is_empty());
            assert!(out.fold.open_requests.is_empty());
            if resolution == RequestOutcome::Resend {
                assert_eq!(
                    ids(&out.fold.queued_inputs),
                    vec![
                        "steer-190",
                        "steer-191",
                        "steer-192",
                        "steer-193",
                        "steer-194",
                        "steer-195",
                    ]
                );
            } else {
                assert!(out.fold.queued_inputs.is_empty());
            }
            let settled_fold = out.fold.clone();
            drop(store);

            // Delete cache/index and reopen to verify full vs compacted checkpoint refold parity.
            let _ = std::fs::remove_file(dir.path().join("threads/legacy-196/card.json"));
            for entry in std::fs::read_dir(dir.path()).unwrap() {
                let path = entry.unwrap().path();
                if path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("index.sqlite"))
                {
                    let _ = std::fs::remove_file(path);
                }
            }
            let (reopened, _) = goat2_thread_store::Store::open(
                dir.path(),
                goat2_thread_store::StoreOptions {
                    compact_bytes,
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(reopened.fold(&t).unwrap().unwrap(), settled_fold);
        }
    }
}

#[test]
fn torn_trailing_input_steer_read_recovers_prefix_and_conservatively_holds_steer() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("torn-read");
    {
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(t.clone()), created("torn-read", "/w"))
            .unwrap();
        store
            .append(
                &t,
                vec![
                    input("i1", "first"),
                    started("r1", &["i1"]),
                    accepted("r1"),
                    delivered("i1", "r1", DeliveredAs::Turn, DeliveryOutcome::Accepted),
                    input_mode("s1", "steer msg", InputMode::Steer),
                    steering("s1", "r1"),
                    delivered("s1", "r1", DeliveredAs::Steer, DeliveryOutcome::Accepted),
                    steer_read("s1", "r1"),
                ],
            )
            .unwrap();
        goat2_thread_store::testing::crash(store);
    }

    // Simulate a crash tearing the trailing `input.steer_read` JSONL line mid-write.
    let log_path = dir.path().join("threads/torn-read/goat.jsonl");
    let full = std::fs::read(&log_path).unwrap();
    let last_nl = full[..full.len() - 1]
        .iter()
        .rposition(|&b| b == b'\n')
        .expect("previous line newline");
    let torn_len = last_nl + 1 + 12; // partial `input.steer_read` line
    assert!(torn_len < full.len());
    std::fs::write(&log_path, &full[..torn_len]).unwrap();

    // Remove card.json so recovery refolds strictly from the repaired log prefix.
    let _ = std::fs::remove_file(dir.path().join("threads/torn-read/card.json"));

    let (store, report) = open(dir.path());
    assert!(
        !report.repaired.is_empty(),
        "tail recovery should report truncating the torn trailing input.steer_read line"
    );
    assert_eq!(report.settled.len(), 1);
    let fold = store.fold(&t).unwrap().unwrap();
    assert!(fold.steered_inputs.is_empty());
    assert_eq!(
        held(&fold, "r1"),
        vec!["s1"],
        "torn input.steer_read must conservatively hold s1 rather than lose it"
    );
    assert_eq!(
        fold.open_requests
            .iter()
            .filter(|r| r.kind == RequestKind::Resend)
            .count(),
        1
    );
}

#[test]
fn downgrade_skipping_unknown_steer_read_conservatively_holds_steer_without_parse_error() {
    // Simulate an older host reading a log containing an unknown additive v1 steer-read event
    // type: `parse_log_line` returns `ParsedLine::Unknown`, store replay skips it without parse
    // error, and restart settlement conservatively holds the accepted steer rather than losing it.
    let dir = tempfile::tempdir().unwrap();
    let t = tid("downgrade-skip");
    {
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(t.clone()), created("downgrade-skip", "/w"))
            .unwrap();
        store
            .append(
                &t,
                vec![
                    input("i1", "first"),
                    started("r1", &["i1"]),
                    accepted("r1"),
                    delivered("i1", "r1", DeliveredAs::Turn, DeliveryOutcome::Accepted),
                    input_mode("s1", "steer msg", InputMode::Steer),
                    steering("s1", "r1"),
                    delivered("s1", "r1", DeliveredAs::Steer, DeliveryOutcome::Accepted),
                ],
            )
            .unwrap();
        goat2_thread_store::testing::crash(store);
    }

    let log_path = dir.path().join("threads/downgrade-skip/goat.jsonl");
    let existing = std::fs::read_to_string(&log_path).unwrap();
    let next_seq = existing.lines().count() as u64; // header is line 0, events are 1..=N-1 -> next seq is N
    let unknown_line = format!(
        "{{\"v\":1,\"seq\":{next_seq},\"at\":\"2026-11-28T10:00:00Z\",\"type\":\"input.future_steer_read\",\"inputId\":\"s1\",\"runId\":\"r1\"}}\n"
    );
    assert!(matches!(
        parse_log_line(unknown_line.trim()).unwrap(),
        ParsedLine::Unknown {
            v: 1,
            type_tag,
            ..
        } if type_tag == "input.future_steer_read"
    ));
    std::fs::OpenOptions::new()
        .append(true)
        .open(&log_path)
        .unwrap()
        .write_all(unknown_line.as_bytes())
        .unwrap();
    let _ = std::fs::remove_file(dir.path().join("threads/downgrade-skip/card.json"));

    let (store, report) = open(dir.path());
    assert_eq!(report.settled.len(), 1);
    let fold = store.fold(&t).unwrap().unwrap();
    assert_eq!(
        held(&fold, "r1"),
        vec!["s1"],
        "older reader skipping unknown additive steer_read event must conservatively hold s1"
    );
}
