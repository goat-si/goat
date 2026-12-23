//! `card.needsYou.requestId`: another machine's Inbox can address the open request a card names.
//! Read as JSON, the shape other machines and clients get.

mod common;

use common::*;
use goat2_thread_store::contract::*;
use serde_json::Value;

/// A full-access escalation's id (`escalation_` and a SHA-256 digest).
fn escalation_id() -> String {
    format!("escalation_{}", "a".repeat(64))
}

/// As the host opens one: its summary never repeats the id.
fn escalation(id: &str) -> LogEvent {
    let mut event = request(id, None, RequestKind::Approval);
    if let LogEvent::RequestOpened(opened) = &mut event {
        opened.summary = "Allow this message to cross a capability boundary?".into();
    }
    event
}

fn thread(store: &goat2_thread_store::Store, id: &str) -> ThreadId {
    let t = tid(id);
    store
        .create_thread(Some(t.clone()), created("s", "/w"))
        .unwrap();
    t
}

fn needs_you(card: &ThreadCard) -> Value {
    serde_json::to_value(card).unwrap()["needsYou"].clone()
}

#[test]
fn an_open_request_puts_its_id_on_the_card_and_closing_it_names_the_next() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = thread(&store, "t");
    let card = store
        .append(
            &t,
            vec![
                request("q1", None, RequestKind::Question),
                request("a1", None, RequestKind::Approval),
            ],
        )
        .unwrap()
        .card;
    assert_eq!(needs_you(&card)["kind"], "approval");
    assert_eq!(needs_you(&card)["requestId"], "a1", "the newest request");
    let card = store
        .append(&t, vec![resolved("a1", RequestOutcome::Accept)])
        .unwrap()
        .card;
    assert_eq!(needs_you(&card)["kind"], "question");
    assert_eq!(needs_you(&card)["requestId"], "q1");
    let card = store
        .append(&t, vec![resolved("q1", RequestOutcome::Cancel)])
        .unwrap()
        .card;
    assert!(card.needs_you.is_none());
}

#[test]
fn a_resend_hold_names_the_request_that_answers_it() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = thread(&store, "t");
    let card = store
        .append(
            &t,
            vec![
                input("i1", "first"),
                started("r1", &["i1"]),
                finished("r1", RunOutcome::KnownUnknown),
            ],
        )
        .unwrap()
        .card;
    assert_eq!(needs_you(&card)["kind"], "resend");
    assert_eq!(needs_you(&card)["requestId"], "resend:r1");
}

/// Owner decision 2026-12-23: a full-access escalation is approved only in the app of the machine
/// that asks, so its card never hands out the id another device would answer with.
#[test]
fn an_escalation_never_puts_its_id_on_the_card() {
    let dir = tempfile::tempdir().unwrap();
    let id = escalation_id();
    {
        let (store, _) = open(dir.path());
        let t = thread(&store, "t");
        let card = store
            .append(
                &t,
                vec![request("q1", None, RequestKind::Question), escalation(&id)],
            )
            .unwrap()
            .card;
        assert_eq!(needs_you(&card)["kind"], "approval");
        assert!(needs_you(&card).get("requestId").is_none());
        assert!(!serde_json::to_string(&card).unwrap().contains(&id));
    }
    // Nor when the card is loaded again, nor the older question's id under the escalation's text.
    let (store, _) = open(dir.path());
    let card = store.card(&tid("t")).unwrap().unwrap();
    assert_eq!(needs_you(&card)["kind"], "approval");
    assert!(needs_you(&card).get("requestId").is_none());
}

/// A request already waiting when the host updates: the card its older build saved has no id, and
/// loading it fills the id in without any change to the thread.
#[test]
fn a_card_saved_by_an_older_build_gets_the_id_when_loaded() {
    for scenario in ["clean", "dirty", "rebuild"] {
        let dir = tempfile::tempdir().unwrap();
        let old_cursor = {
            let (store, _) = open(dir.path());
            let t = thread(&store, "t");
            store
                .append(&t, vec![request("q1", None, RequestKind::Question)])
                .unwrap();
            store.cards_after(None).cursor
        };
        let strip = |text: &str| {
            let mut doc: Value = serde_json::from_str(text).unwrap();
            doc["card"]["needsYou"]
                .as_object_mut()
                .unwrap()
                .remove("requestId");
            doc.to_string()
        };
        let card_json = log_path(dir.path(), "t").with_file_name("card.json");
        if card_json.exists() {
            let saved = std::fs::read_to_string(&card_json).unwrap();
            std::fs::write(&card_json, strip(&saved)).unwrap();
        }
        let db_path = dir.path().join("cards.sqlite");
        {
            let db = rusqlite::Connection::open(&db_path).unwrap();
            let doc: String = db
                .query_row("SELECT doc FROM cards WHERE id = 't'", [], |row| row.get(0))
                .unwrap();
            db.execute(
                "UPDATE cards SET doc = ?1, dirty = ?2 WHERE id = 't'",
                (strip(&doc), i64::from(scenario == "dirty")),
            )
            .unwrap();
        }
        if scenario == "rebuild" {
            std::fs::remove_file(&db_path).unwrap();
        }
        let (store, _) = open(dir.path());
        let card = store.card(&tid("t")).unwrap().unwrap();
        assert_eq!(needs_you(&card)["requestId"], "q1", "{scenario}");
        // The list other machines read has it too, under a new epoch, so they read it again.
        let read = store.cards_after(None);
        assert_ne!(read.cursor.epoch, old_cursor.epoch, "{scenario}");
        let listed = read.cards.iter().find(|c| c.id == tid("t")).unwrap();
        assert_eq!(needs_you(listed)["requestId"], "q1", "{scenario}");
    }
}
