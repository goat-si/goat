//! A visible `user.notified` line always reaches card subscribers. Channel outbounds (Slack, Discord,
//! Telegram) read a bot thread's replies on its card changes; a run's answer sets the card's
//! excerpt first, so the `user.notified` that repeats the same text a moment after `run.finished`
//! changed nothing on the card and was never announced: its reply sat unposted.

mod common;

use common::*;
use goat2_thread_store::{CardUpdate, Store, StoreOptions, contract::*};

#[test]
fn user_notified_repeating_the_answer_still_publishes_a_card() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let id = tid("thr_slack_race");
    store
        .create_thread(Some(id.clone()), created("Slack DM", "/repo"))
        .unwrap();
    store.append(&id, full_run("r1", "i1", "hi")).unwrap();
    let before = store.card(&id).unwrap().unwrap();
    assert_eq!(
        before.latest_answer_excerpt.as_str(),
        "answer to hi",
        "precondition: the run's answer already set the excerpt"
    );

    let (_, rx) = store.subscribe_cards(None);
    let appended = store.append(&id, vec![notified("answer to hi")]).unwrap();
    let seq = appended.lines.last().unwrap().seq;

    match rx.try_recv() {
        Ok(CardUpdate::Changed(card)) => {
            assert_eq!(card.id, id);
            assert_eq!(
                card.applied_seq, seq,
                "announced after the notification line"
            );
            assert!(card.card_seq > before.card_seq);
        }
        other => panic!("user.notified announced no card: {other:?}"),
    }
}

#[test]
fn a_line_that_changes_nothing_on_the_card_still_stays_quiet() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let id = tid("thr_quiet");
    store
        .create_thread(Some(id.clone()), created("Quiet", "/repo"))
        .unwrap();
    store.append(&id, vec![renamed("Same")]).unwrap();
    let (_, rx) = store.subscribe_cards(None);
    store.append(&id, vec![renamed("Same")]).unwrap();
    assert!(rx.try_recv().is_err(), "an unchanged card is not announced");
}

fn bot() -> ThreadCreated {
    ThreadCreated {
        kind: ThreadKind::Bot,
        bot_id: Some(BotId::new("b")),
        ..created("Bot", "/repo")
    }
}

fn quiet_turn(text: &str) -> Vec<LogEvent> {
    let LogEvent::InputAccepted(mut wake) = input("i", "check") else {
        unreachable!()
    };
    wake.from = InputSource::System;
    vec![
        LogEvent::InputAccepted(wake),
        started("r", &["i"]),
        accepted("r"),
        delivered("i", "r", DeliveredAs::Turn, DeliveryOutcome::Accepted),
        answer("r", "silent", text),
        finished("r", RunOutcome::Completed),
    ]
}

#[test]
fn silent_bot_turn_preserves_preview_order_and_read_mark() {
    for text in [
        "NO_REPLY",
        " **NO_REPLY** ",
        "“HEARTBEAT_OK”",
        "`NO_REPORT`",
        "[SILENT] quiet",
        "   ",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = open(dir.path());
        let id = tid("t");
        store.create_thread(Some(id.clone()), bot()).unwrap();
        let before = store.append(&id, vec![notified("Visible")]).unwrap().card;
        store.rollups().note_read(&id, before.applied_seq);
        let activity = store.rollups().rows(10).rows[0].latest_activity_at.clone();
        let after = store
            .append_at(&id, quiet_turn(text), "2099-01-01T00:00:00Z")
            .unwrap()
            .card;
        assert_eq!(after.latest_answer_excerpt, "Visible", "{text:?}");
        assert_eq!(after.last_activity_at, before.last_activity_at);
        assert_eq!(
            store.rollups().rows(10).rows[0].latest_activity_at,
            activity
        );
        assert_eq!(
            store.rollups().unread_of(std::slice::from_ref(&id)),
            [false]
        );
        let (_, rx) = store.subscribe_cards(None);
        let notice = store.append(&id, vec![notified(text)]).unwrap();
        assert_eq!(notice.card.latest_answer_excerpt, "Visible");
        assert!(rx.try_recv().is_err(), "silent notice published");
        assert_eq!(
            store.rollups().read_state(&id).unwrap().news,
            before.applied_seq
        );
        assert_eq!(replay(dir.path(), "t").0.latest_answer_excerpt, "Visible");
        let shown = store
            .append(&id, vec![notified("NO_REPLY is a control")])
            .unwrap();
        assert_eq!(shown.card.latest_answer_excerpt, "NO_REPLY is a control");
        assert!(rx.try_recv().is_ok());
    }
}

#[test]
fn silent_only_bot_is_quiet_but_a_literal_in_a_user_thread_is_news() {
    for (created, expected, unread) in [
        (bot(), "", false),
        (created("User", "/repo"), "NO_REPLY", true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = open(dir.path());
        let id = tid("t");
        store.create_thread(Some(id.clone()), created).unwrap();
        let out = store.append(&id, quiet_turn("NO_REPLY")).unwrap();
        assert_eq!(out.card.latest_answer_excerpt, expected);
        assert_eq!(
            store.rollups().unread_of(std::slice::from_ref(&id)),
            [unread]
        );
        assert!(out.card.latest_run_completed_at.is_some());
        store
            .append(&id, vec![request("ask", None, RequestKind::Question)])
            .unwrap();
        assert_eq!(store.rollups().unread_of(&[id]), [true]);
    }
}

#[test]
fn stale_bot_preview_rebuilds_from_sealed_history_without_changing_the_log() {
    for read in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let id = tid("t");
        let (store, _) = Store::open(
            dir.path(),
            StoreOptions {
                compact_bytes: 1,
                ..Default::default()
            },
        )
        .unwrap();
        store.create_thread(Some(id.clone()), bot()).unwrap();
        let first = store.append(&id, vec![notified("Visible")]).unwrap();
        let visible = first.card.applied_seq;
        if read {
            store.rollups().note_read(&id, visible);
        }
        let mut events = vec![notified("NO_REPLY"); 260];
        events.extend(quiet_turn("`NO_REPLY`"));
        let out = store
            .append_at(&id, events, "2099-01-01T00:00:00Z")
            .unwrap();
        let silent = out
            .lines
            .iter()
            .find(|line| matches!(line.event, LogEvent::ItemCompleted(_)))
            .unwrap()
            .seq;
        store.wait_for_compactions();
        store.flush().unwrap();
        drop(store);
        let path = log_path(dir.path(), "t");
        let log = std::fs::read(&path).unwrap();
        assert!(
            !String::from_utf8_lossy(&log).contains("user.notified"),
            "must read a sealed segment"
        );
        let card_file = path.with_file_name("card.json");
        let mut doc: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&card_file).unwrap()).unwrap();
        doc["card"]["latestAnswerExcerpt"] = "NO_REPLY".into();
        doc["card"]["lastActivityAt"] = "2099-01-01T00:00:00Z".into();
        std::fs::write(&card_file, doc.to_string()).unwrap();
        let db = rusqlite::Connection::open(dir.path().join("cards.sqlite")).unwrap();
        assert_eq!(
            db.execute("UPDATE cards SET doc=?1 WHERE id='t'", [doc.to_string()])
                .unwrap(),
            1
        );
        assert_eq!(
            db.execute(
                "UPDATE thread_marks SET news_seq=?1 WHERE id='t'",
                [i64::try_from(silent).unwrap()]
            )
            .unwrap(),
            1
        );
        drop(db);
        let (store, _) = open(dir.path());
        let mut cursor = store.cards_after(None).cursor;
        cursor.card_seq = out.card.card_seq;
        let card = store.cards_after(None).cards.pop().unwrap();
        assert_eq!(card.latest_answer_excerpt, "Visible");
        assert_eq!(card.last_activity_at, first.card.last_activity_at);
        assert_eq!(
            store.cards_after(Some(&cursor)).cards,
            std::slice::from_ref(&card)
        );
        assert_eq!(card.applied_seq, out.card.applied_seq);
        let marks = store.rollups().read_state(&id).unwrap();
        assert_eq!(marks.news, visible);
        assert_eq!(marks.read, if read { visible } else { 0 });
        assert_eq!(
            store.rollups().unread_of(std::slice::from_ref(&id)),
            [!read]
        );
        assert_eq!(
            store.card(&id).unwrap().unwrap().latest_answer_excerpt,
            "Visible"
        );
        store.flush().unwrap();
        drop(store);
        let (again, report) = open(dir.path());
        assert_eq!(
            report.logs_opened, 0,
            "a healthy cache needs no history scan"
        );
        assert_eq!(
            again.cards_after(None).cards[0].latest_answer_excerpt,
            "Visible"
        );
        assert_eq!(std::fs::read(path).unwrap(), log);
    }
}

/// Edits the closed store's index the way an older build left it, and opens it again.
fn reopen_after(dir: &std::path::Path, store: Store, sql: &str) -> Store {
    store.flush().unwrap();
    drop(store);
    let db = rusqlite::Connection::open(dir.join("cards.sqlite")).unwrap();
    db.execute_batch(sql).unwrap();
    drop(db);
    open(dir).0
}

#[test]
fn a_bot_answer_behind_many_quiet_runs_is_found_without_stored_marks() {
    for read in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = open(dir.path());
        let id = tid("t");
        store.create_thread(Some(id.clone()), bot()).unwrap();
        let visible = store
            .append(&id, vec![notified("Visible")])
            .unwrap()
            .card
            .applied_seq;
        store.append(&id, vec![notified("NO_REPLY"); 260]).unwrap();
        if read {
            let doc = format!(r#"{{"lastReadSeq":{{"t":{visible}}}}}"#);
            std::fs::write(dir.path().join("ui-state.json"), doc).unwrap();
        }
        let store = reopen_after(
            dir.path(),
            store,
            "DROP TABLE thread_marks; DROP TABLE group_rollups;",
        );
        while store.rollups().resolve_unread(10).settled > 0 {}
        assert_eq!(store.rollups().unread_of(&[id]), [!read]);
    }
}

#[test]
fn marks_an_older_build_kept_for_a_bot_are_looked_through_again_once() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let (id, user) = (tid("t"), tid("user"));
    store.create_thread(Some(id.clone()), bot()).unwrap();
    store
        .create_thread(Some(user.clone()), created("User", "/repo"))
        .unwrap();
    store.append(&user, full_run("r", "i", "hi")).unwrap();
    let visible = store
        .append(&id, vec![notified("Visible")])
        .unwrap()
        .card
        .applied_seq;
    store.rollups().note_read(&id, visible);
    // A wake that ended without an answer: the older rule took its lines for news.
    let mut wake = quiet_turn("");
    wake.retain(|event| !matches!(event, LogEvent::ItemCompleted(_)));
    let head = store.append(&id, wake).unwrap().card.applied_seq;
    let store = reopen_after(
        dir.path(),
        store,
        &format!(
            "UPDATE thread_marks SET news_seq = {head} WHERE id = 't';
             DELETE FROM meta WHERE key = 'bot_news_rule';"
        ),
    );
    assert_eq!(
        store.rollups().rows(10).unread_pending,
        1,
        "only the bot's history is looked through"
    );
    while store.rollups().resolve_unread(10).settled > 0 {}
    let marks = store.rollups().read_state(&id).unwrap();
    assert_eq!((marks.read, marks.news), (visible, visible));
    assert_eq!(
        store.rollups().unread_of(&[id.clone(), user]),
        [false, true]
    );
    assert_eq!(
        store.card(&id).unwrap().unwrap().latest_answer_excerpt,
        "Visible"
    );
    store.flush().unwrap();
    drop(store);
    let (store, _) = open(dir.path());
    assert_eq!(store.rollups().rows(10).unread_pending, 0);
}
