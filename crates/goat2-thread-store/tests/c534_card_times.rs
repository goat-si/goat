//! C5-34: ThreadCard.createdAt (the thread.created line's `at`, set once) and
//! ThreadCard.latestUserMessageAt (the newest input.accepted from any source, or input.changed
//! replacing a queued input's text). Card-only, absent when the `at` is not a timestamp.

mod common;

use common::*;
use goat2_thread_store::contract::*;

fn raw_card(dir: &std::path::Path) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(dir.join("threads/t/card.json")).unwrap()).unwrap()
}

fn at(t: &Option<IsoDateTime>) -> Option<&str> {
    t.as_ref().map(|t| t.0.as_str())
}

fn change(id: &str, f: impl FnOnce(&mut InputChanged)) -> LogEvent {
    let mut c = InputChanged {
        input_id: InputId::new(id),
        text: None,
        mode: None,
        cancelled: None,
        position: None,
        starts_run: None,
    };
    f(&mut c);
    LogEvent::InputChanged(c)
}

fn from(id: &str, source: InputSource) -> LogEvent {
    let LogEvent::InputAccepted(mut a) = input(id, "x") else {
        unreachable!()
    };
    a.from = source;
    LogEvent::InputAccepted(a)
}

/// Appends one event a little after the previous line, so every line has its own `at`, and
/// returns that line's `at`.
fn step(store: &goat2_thread_store::Store, event: LogEvent) -> String {
    std::thread::sleep(std::time::Duration::from_millis(3));
    let out = store.append(&tid("t"), vec![event]).unwrap();
    out.lines[0].at.clone()
}

#[test]
fn created_at_is_the_thread_created_line_and_never_moves() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    store
        .create_thread(Some(tid("t")), created("t", "/w"))
        .unwrap();
    let first = log_text(dir.path(), "t");
    let created_line: serde_json::Value =
        serde_json::from_str(first.lines().nth(1).unwrap()).unwrap();
    let created_at = created_line["at"].as_str().unwrap().to_owned();
    let card = store.card(&tid("t")).unwrap().unwrap();
    assert_eq!(at(&card.created_at), Some(created_at.as_str()));
    step(&store, input("i1", "x"));
    step(&store, started("r1", &["i1"]));
    step(&store, finished("r1", RunOutcome::Completed));
    let card = store.card(&tid("t")).unwrap().unwrap();
    assert_eq!(at(&card.created_at), Some(created_at.as_str()));
    assert_eq!(
        raw_card(dir.path())["card"]["createdAt"],
        created_at.as_str()
    );
    drop(store);
    let (store, _) = open(dir.path());
    let card = store.card(&tid("t")).unwrap().unwrap();
    assert_eq!(at(&card.created_at), Some(created_at.as_str()));
    let (replayed, _) = replay(dir.path(), "t");
    assert!(same_card(&replayed, &card));
}

#[test]
fn latest_user_message_follows_new_inputs_and_queued_text_edits_only() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    store
        .create_thread(Some(tid("t")), created("t", "/w"))
        .unwrap();
    let latest = |store: &goat2_thread_store::Store| {
        at(&store
            .card(&tid("t"))
            .unwrap()
            .unwrap()
            .latest_user_message_at)
        .map(str::to_owned)
    };
    assert_eq!(latest(&store), None, "no input yet");
    let a1 = step(&store, input("i1", "x"));
    assert_eq!(latest(&store).as_deref(), Some(a1.as_str()));
    // Any source moves it.
    let a2 = step(&store, from("i2", InputSource::System));
    assert_eq!(latest(&store).as_deref(), Some(a2.as_str()));
    let a3 = step(
        &store,
        from(
            "i3",
            InputSource::Child {
                thread_id: tid("c"),
            },
        ),
    );
    assert_eq!(latest(&store).as_deref(), Some(a3.as_str()));
    // Replacing a queued input's text moves it.
    let a4 = step(&store, change("i1", |c| c.text = Some("edited".into())));
    assert_eq!(latest(&store).as_deref(), Some(a4.as_str()));
    // Reorder, mode change, cancel, run start, delivery and finish do not.
    for event in [
        change("i2", |c| c.position = Some(0)),
        change("i2", |c| c.mode = Some(InputMode::Steer)),
        change("i3", |c| c.cancelled = Some(true)),
        started("r1", &["i1"]),
        accepted("r1"),
        delivered("i1", "r1", DeliveredAs::Turn, DeliveryOutcome::Accepted),
        finished("r1", RunOutcome::Completed),
    ] {
        step(&store, event);
        assert_eq!(latest(&store).as_deref(), Some(a4.as_str()));
    }
    assert_eq!(
        raw_card(dir.path())["card"]["latestUserMessageAt"],
        a4.as_str()
    );
    let card = store.card(&tid("t")).unwrap().unwrap();
    let (replayed, _) = replay(dir.path(), "t");
    assert!(same_card(&replayed, &card));
    drop(store);
    let (store, _) = open(dir.path());
    assert_eq!(latest(&store).as_deref(), Some(a4.as_str()));
}

#[test]
fn a_line_whose_at_is_not_a_timestamp_leaves_the_field_absent() {
    let (mut card, mut fold) = goat2_thread_store::fold::initial(
        &tid("t"),
        &created("t", "/w"),
        &Epoch::new("e"),
        1,
        "not a time",
    );
    assert_eq!(card.created_at, None);
    goat2_thread_store::fold::apply(
        &mut card,
        &mut fold,
        &LogLine::new(2, "2026-12-01T01:00:00.000Z", input("i1", "x")),
    );
    assert_eq!(
        at(&card.latest_user_message_at),
        Some("2026-12-01T01:00:00.000Z")
    );
    // A malformed later line makes it unknown rather than keeping an older time as the newest.
    goat2_thread_store::fold::apply(
        &mut card,
        &mut fold,
        &LogLine::new(3, "2026-02-30T01:00:00.000Z", input("i2", "y")),
    );
    assert_eq!(card.latest_user_message_at, None);
    let (card, _) = goat2_thread_store::fold::initial(
        &tid("t"),
        &created("t", "/w"),
        &Epoch::new("e"),
        1,
        "2026-12-01T10:00:00.5+09:00",
    );
    assert_eq!(at(&card.created_at), Some("2026-12-01T10:00:00.5+09:00"));
}
