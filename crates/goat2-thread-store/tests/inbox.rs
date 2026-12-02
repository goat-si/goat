//! Step 3h-2 inbox fold rules: `openResends` beside `openAsks`, `usage_limit` outside both
//! counts, `expired` / `withdrawn` close a request like `cancel`, and a `secret` request must
//! say what it asks for (and only it may).

mod common;

use common::*;
use goat2_thread_store::contract::*;

fn secret_request(id: &str, kind: RequestKind, secret: Option<RequestSecret>) -> LogEvent {
    LogEvent::RequestOpened(RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        computer_use_app: None,
        opened_at: None,
        request_id: RequestId::new(id),
        run_id: None,
        item_id: None,
        kind,
        summary: "GitHub needs a one-time code".into(),
        options: None,
        recommended: None,
        context: None,
        item: None,
        origin: Some(RequestOrigin::Agent),
        expires_at: Some("2026-11-30T00:00:00.000Z".into()),
        secret,
        handoff: None,
        code_cell_approval: None,
    })
}

fn code() -> RequestSecret {
    RequestSecret {
        kind: SecretRequestKind::Code,
        label: "GitHub code".into(),
        reason: "Sign in to finish the push".into(),
        placeholder: Some("123456".into()),
        delivery: None,
        site_origin: Some("https://github.com".into()),
    }
}

/// A thread with an unknown run (store-opened `resend:r1`) and an agent question still open.
fn resend_and_question(store: &goat2_thread_store::Store, t: &ThreadId) -> ThreadCard {
    store
        .create_thread(Some(t.clone()), created("s", "/w"))
        .unwrap();
    store
        .append(
            t,
            vec![
                input("i1", "first"),
                started("r1", &["i1"]),
                finished("r1", RunOutcome::KnownUnknown),
                request("q1", None, RequestKind::Question),
            ],
        )
        .unwrap()
        .card
}

#[test]
fn open_resends_counts_resend_holds_beside_open_asks() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    {
        let (store, _) = open(dir.path());
        let card = resend_and_question(&store, &t);
        assert_eq!(card.open_asks, 1, "the question");
        assert_eq!(card.open_resends, Some(1), "resend:r1");
        assert_eq!(card.status, ThreadStatus::NeedsYou);
        // A usage limit is in neither count (bot needs-you strip only).
        let card = store
            .append(&t, vec![request("u1", None, RequestKind::UsageLimit)])
            .unwrap()
            .card;
        assert_eq!(card.open_asks, 1);
        assert_eq!(card.open_resends, Some(1));
    }
    // Restart (card.json / index) and a full replay agree.
    let (store, _) = open(dir.path());
    let card = store.card(&t).unwrap().unwrap();
    assert_eq!(card.open_asks, 1);
    assert_eq!(card.open_resends, Some(1));
    let (replayed, fold) = replay(dir.path(), "t");
    assert!(same_card(&replayed, &card));
    assert_eq!(&fold, &store.fold(&t).unwrap().unwrap());
    // Dropping the hold takes openResends back to absent, and it is not written.
    let card = store
        .append(&t, vec![resolved("resend:r1", RequestOutcome::Dropped)])
        .unwrap()
        .card;
    assert_eq!(card.open_resends, None);
    assert!(
        serde_json::to_value(&card)
            .unwrap()
            .get("openResends")
            .is_none()
    );
}

#[test]
fn expired_and_withdrawn_close_requests_and_never_requeue() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    let (store, _) = open(dir.path());
    resend_and_question(&store, &t);
    store
        .append(&t, vec![request("u1", None, RequestKind::UsageLimit)])
        .unwrap();
    let out = store
        .append(
            &t,
            vec![
                resolved("q1", RequestOutcome::Expired),
                resolved("u1", RequestOutcome::Withdrawn),
            ],
        )
        .unwrap();
    let open: Vec<_> = out
        .fold
        .open_requests
        .iter()
        .map(|r| r.request_id.as_str())
        .collect();
    assert_eq!(open, vec!["resend:r1"], "both closed; the hold stays");
    assert_eq!(out.card.open_asks, 0);
    assert!(out.fold.queued_inputs.is_empty(), "nothing requeued");
    assert_eq!(
        out.fold.held_inputs.len(),
        1,
        "the unknown run's input is still held"
    );
    // A hold closed as withdrawn drops its inputs like cancel; only resend requeues.
    let out = store
        .append(&t, vec![resolved("resend:r1", RequestOutcome::Withdrawn)])
        .unwrap();
    assert!(out.fold.held_inputs.is_empty());
    assert!(out.fold.queued_inputs.is_empty());
    assert_eq!(out.card.open_resends, None);
}

#[test]
fn a_secret_request_must_carry_what_it_asks_for_and_only_it_may() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    let (store, _) = open(dir.path());
    store
        .create_thread(Some(t.clone()), created("s", "/w"))
        .unwrap();
    assert!(
        store
            .append(&t, vec![secret_request("s0", RequestKind::Secret, None)])
            .is_err(),
        "kind secret without secret"
    );
    assert!(
        store
            .append(
                &t,
                vec![secret_request("q0", RequestKind::Question, Some(code()))]
            )
            .is_err(),
        "secret on another kind"
    );
    let out = store
        .append(
            &t,
            vec![secret_request("s1", RequestKind::Secret, Some(code()))],
        )
        .unwrap();
    assert_eq!(
        out.card.open_asks, 1,
        "a code request is counted (owner O-3)"
    );
    let opened = &out.fold.open_requests[0];
    assert_eq!(opened.secret, Some(code()));
    assert_eq!(opened.origin, Some(RequestOrigin::Agent));
    let (replayed, _) = replay(dir.path(), "t");
    assert!(same_card(&replayed, &out.card));
    // Saved closes it like an answer.
    let out = store
        .append(&t, vec![resolved("s1", RequestOutcome::Saved)])
        .unwrap();
    assert!(out.fold.open_requests.is_empty());
    assert_eq!(out.card.open_asks, 0);
}

#[test]
fn an_expiry_that_is_not_a_timestamp_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    let (store, _) = open(dir.path());
    store
        .create_thread(Some(t.clone()), created("s", "/w"))
        .unwrap();
    let mut opened = match request("q1", None, RequestKind::Question) {
        LogEvent::RequestOpened(o) => o,
        _ => unreachable!(),
    };
    for bad in ["tomorrow", "2026-04-31T12:00:00Z", "2026-02-29T00:00:00Z"] {
        opened.expires_at = Some(bad.into());
        assert!(
            store
                .append(&t, vec![LogEvent::RequestOpened(opened.clone())])
                .is_err(),
            "{bad}"
        );
    }
    opened.expires_at = Some("2026-11-30T09:00:00.000Z".into());
    let out = store
        .append(&t, vec![LogEvent::RequestOpened(opened)])
        .unwrap();
    assert_eq!(out.fold.open_requests.len(), 1);
}

/// A card cached before step 3h-2 has no `openResends` even when its fold holds an open resend
/// hold. Startup derives the count from the stored fold for both card APIs.
#[test]
fn a_card_cached_before_open_resends_is_corrected_at_start() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    let old_cursor = {
        let (store, _) = open(dir.path());
        resend_and_question(&store, &t);
        store.cards_after(None).cursor
    };
    // Make both caches look like an older build's: no openResends on the card.
    let strip = |text: &str| {
        let mut doc: serde_json::Value = serde_json::from_str(text).unwrap();
        doc["card"]
            .as_object_mut()
            .unwrap()
            .remove("openResends")
            .unwrap();
        doc.to_string()
    };
    let card_json = log_path(dir.path(), "t").with_file_name("card.json");
    let old = std::fs::read_to_string(&card_json).unwrap();
    std::fs::write(&card_json, strip(&old)).unwrap();
    {
        let db = rusqlite::Connection::open(dir.path().join("cards.sqlite")).unwrap();
        let doc: String = db
            .query_row("SELECT doc FROM cards WHERE id = ?1", ["t"], |row| {
                row.get(0)
            })
            .unwrap();
        db.execute(
            "UPDATE cards SET doc = ?1 WHERE id = ?2",
            (strip(&doc), "t"),
        )
        .unwrap();
    }
    let (store, _) = open(dir.path());
    let card = store.card(&t).unwrap().unwrap();
    assert_eq!(card.open_resends, Some(1));
    assert_eq!(card.open_asks, 1);
    let read = store.cards_after(None);
    assert_ne!(read.cursor.epoch, old_cursor.epoch);
    let card = read.cards.iter().find(|card| card.id == t).unwrap();
    assert_eq!(card.open_resends, Some(1));
    assert_eq!(card.open_asks, 1);
    assert_eq!(
        store.cards_after(Some(&old_cursor)).reset,
        Some(ResetReason::EpochChanged)
    );
}

#[test]
fn old_counts_are_corrected_during_recovery_and_index_rebuild() {
    for scenario in ["dirty", "active", "newer_file", "rebuild"] {
        let dir = tempfile::tempdir().unwrap();
        let t = tid("t");
        let old_cursor = {
            let (store, _) = open(dir.path());
            resend_and_question(&store, &t);
            store.cards_after(None).cursor
        };
        let card_path = log_path(dir.path(), "t").with_file_name("card.json");
        let mut file: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&card_path).unwrap()).unwrap();
        file["card"].as_object_mut().unwrap().remove("openResends");
        std::fs::write(&card_path, file.to_string()).unwrap();
        let db_path = dir.path().join("cards.sqlite");
        {
            let db = rusqlite::Connection::open(&db_path).unwrap();
            let mut row = file.clone();
            if scenario == "newer_file" {
                let seq = row["card"]["appliedSeq"].as_u64().unwrap();
                row["card"]["appliedSeq"] = (seq - 1).into();
                // The index card itself is current; only the newer file is stale.
                row["card"]["openResends"] = 1.into();
            }
            db.execute(
                "UPDATE cards SET doc = ?1 WHERE id = 't'",
                [row.to_string()],
            )
            .unwrap();
            if scenario == "dirty" || scenario == "newer_file" {
                db.execute("UPDATE cards SET dirty = 1 WHERE id = 't'", [])
                    .unwrap();
            }
            if scenario == "active" {
                db.execute("UPDATE cards SET active_run = 1 WHERE id = 't'", [])
                    .unwrap();
            }
        }
        if scenario == "rebuild" {
            std::fs::remove_file(&db_path).unwrap();
        }
        let (store, _) = open(dir.path());
        let card = store.card(&t).unwrap().unwrap();
        assert_eq!(card.open_resends, Some(1), "{scenario}");
        assert_eq!(card.open_asks, 1, "{scenario}");
        let read = store.cards_after(None);
        assert_ne!(read.cursor.epoch, old_cursor.epoch, "{scenario}");
        let listed = read.cards.iter().find(|c| c.id == t).unwrap();
        assert_eq!(listed.open_resends, Some(1), "{scenario}");
        assert_eq!(listed.open_asks, 1, "{scenario}");
    }
}

#[test]
fn cached_usage_limit_is_excluded_from_open_asks_at_start() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    let old_cursor = {
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(t.clone()), created("s", "/w"))
            .unwrap();
        store
            .append(
                &t,
                vec![
                    request("q1", None, RequestKind::Question),
                    request("u1", None, RequestKind::UsageLimit),
                ],
            )
            .unwrap();
        store.cards_after(None).cursor
    };
    let card_path = log_path(dir.path(), "t").with_file_name("card.json");
    let mut file: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&card_path).unwrap()).unwrap();
    file["card"]["openAsks"] = 2.into();
    std::fs::write(&card_path, file.to_string()).unwrap();
    let db = rusqlite::Connection::open(dir.path().join("cards.sqlite")).unwrap();
    let doc: String = db
        .query_row("SELECT doc FROM cards WHERE id = 't'", [], |row| row.get(0))
        .unwrap();
    let mut row: serde_json::Value = serde_json::from_str(&doc).unwrap();
    row["card"]["openAsks"] = 2.into();
    db.execute(
        "UPDATE cards SET doc = ?1 WHERE id = 't'",
        [row.to_string()],
    )
    .unwrap();
    drop(db);
    let (store, _) = open(dir.path());
    assert_eq!(store.card(&t).unwrap().unwrap().open_asks, 1);
    assert_ne!(store.cards_after(None).cursor.epoch, old_cursor.epoch);
    assert_eq!(
        store
            .cards_after(None)
            .cards
            .iter()
            .find(|card| card.id == t)
            .unwrap()
            .open_asks,
        1
    );
}

/// A reader's snapshot comes from the latest checkpoint; one written by a build older than
/// `openResends` lacks the count, and the snapshot derives it from the checkpoint's fold
/// (lane A review LOW).
#[test]
fn a_reader_snapshot_from_an_older_checkpoint_counts_resends() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    {
        let (store, _) = open(dir.path());
        resend_and_question(&store, &t);
    }
    // Blank the count in the checkpoint line, keeping its length (whitespace is valid JSON).
    let path = log_path(dir.path(), "t");
    let text = std::fs::read_to_string(&path).unwrap();
    let mut out = String::new();
    let mut blanked = false;
    for line in text.split_inclusive('\n') {
        if line.contains("\"type\":\"checkpoint\"") && line.contains(",\"openResends\":1") {
            out.push_str(&line.replacen(",\"openResends\":1", &" ".repeat(16), 1));
            blanked = true;
        } else {
            out.push_str(line);
        }
    }
    assert!(blanked, "the run's checkpoint carries openResends");
    assert_eq!(out.len(), text.len());
    std::fs::write(&path, out).unwrap();
    let (store, _) = open(dir.path());
    let read = store.read(&t, None).unwrap();
    let snapshot = read.snapshot.expect("a checkpoint snapshot");
    assert!(snapshot.from_checkpoint);
    assert_eq!(snapshot.card.open_resends, Some(1));
}

/// A compacted log starts with the checkpoint that followed run.finished. If that checkpoint was
/// written by a build older than `openResends` and no line follows it, recovery that replays the
/// folder (replay_folder, via apply_tail's full replay) must still derive the count from the
/// checkpoint's fold (review of 61604cc).
#[test]
fn a_compacted_log_from_an_older_checkpoint_counts_resends_on_replay() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    let old_cursor = {
        let store = goat2_thread_store::Store::open(
            dir.path(),
            goat2_thread_store::StoreOptions {
                compact_bytes: 4 * 1024,
                ..Default::default()
            },
        )
        .unwrap()
        .0;
        store
            .create_thread(Some(t.clone()), created("s", "/w"))
            .unwrap();
        store
            .append(
                &t,
                vec![
                    input("i1", &"x".repeat(9000)),
                    started("r1", &["i1"]),
                    finished("r1", RunOutcome::KnownUnknown),
                ],
            )
            .unwrap();
        store.cards_after(None).cursor
    };
    let path = log_path(dir.path(), "t");
    let text = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2, "header and the run's checkpoint: {text}");
    assert!(lines[1].contains("\"type\":\"checkpoint\""));
    assert!(lines[1].contains(",\"openResends\":1"));
    let blanked = text.replacen(",\"openResends\":1", &" ".repeat(16), 1);
    assert_eq!(blanked.len(), text.len());
    std::fs::write(&path, blanked).unwrap();
    // A dirty row whose cached card has another epoch: recovery replays the folder and installs
    // the replay result directly (apply_tail's full-replay branch), not through insert_slot.
    std::fs::remove_file(path.with_file_name("card.json")).unwrap();
    {
        let db = rusqlite::Connection::open(dir.path().join("cards.sqlite")).unwrap();
        let doc: String = db
            .query_row("SELECT doc FROM cards WHERE id = 't'", [], |row| row.get(0))
            .unwrap();
        let mut row: serde_json::Value = serde_json::from_str(&doc).unwrap();
        row["card"]["epoch"] = "e-an-older-log".into();
        db.execute(
            "UPDATE cards SET doc = ?1, dirty = 1 WHERE id = 't'",
            [row.to_string()],
        )
        .unwrap();
    }
    let (store, _) = open(dir.path());
    let card = store.card(&t).unwrap().unwrap();
    assert_eq!(card.open_resends, Some(1));
    let read = store.cards_after(None);
    assert_ne!(read.cursor.epoch, old_cursor.epoch);
    let listed = read.cards.iter().find(|c| c.id == t).unwrap();
    assert_eq!(listed.open_resends, Some(1));
}

#[test]
fn computer_use_revoke_audit_preserves_full_identity_in_one_append() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t-audit");
    let (store, _) = open(dir.path());
    store
        .create_thread(Some(t.clone()), created("audit", "/w"))
        .unwrap();
    let app = "a".repeat(256);
    let mut opened = match request("revoke-1", None, RequestKind::Approval) {
        LogEvent::RequestOpened(opened) => opened,
        _ => unreachable!(),
    };
    opened.summary = format!("Always allow revoked: {app}");
    opened.computer_use_app = Some(ComputerUseApp { app: app.clone() });
    store
        .append(
            &t,
            vec![
                LogEvent::RequestOpened(opened),
                resolved("revoke-1", RequestOutcome::Withdrawn),
            ],
        )
        .unwrap();
    let lines = store.read(&t, None).unwrap().lines;
    let audit = lines
        .iter()
        .find_map(|line| match &line.event {
            LogEvent::RequestOpened(opened) if opened.request_id == RequestId::new("revoke-1") => {
                Some(opened)
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(audit.computer_use_app.as_ref().unwrap().app, app);
    assert!(audit.summary.chars().count() < "Always allow revoked: ".chars().count() + 256);
    assert!(lines.iter().any(|line| matches!(&line.event, LogEvent::RequestResolved(r) if r.request_id == RequestId::new("revoke-1") && r.outcome == RequestOutcome::Withdrawn)));
}
