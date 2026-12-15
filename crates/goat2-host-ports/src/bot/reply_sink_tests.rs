use super::*;

fn t(id: &str) -> ThreadId {
    ThreadId::new(id)
}

fn i(id: &str) -> InputId {
    InputId::new(id)
}

#[test]
fn internal_board_reaches_no_person_channel_or_memory() {
    for target in [
        DeliveryTarget::UserChat,
        DeliveryTarget::ExternalChannel,
        DeliveryTarget::PersonalMemory,
    ] {
        assert!(!ReplySink::InternalBoard.allows(target), "{target:?}");
        assert!(ReplySink::UserChat.allows(target), "{target:?}");
    }
    assert!(ReplySink::ExternalChannel.allows(DeliveryTarget::ExternalChannel));
    assert!(!ReplySink::ExternalChannel.allows(DeliveryTarget::PersonalMemory));
    assert_eq!(
        ExecutionOrigin::InternalBoard.reply_sink(),
        ReplySink::InternalBoard
    );
    assert_eq!(ExecutionOrigin::Person.reply_sink(), ReplySink::UserChat);
    assert_eq!(ExecutionOrigin::Routine.reply_sink(), ReplySink::UserChat);
}

#[test]
fn the_narrowest_sink_wins_in_any_order() {
    use ReplySink::*;
    for (a, b, want) in [
        (UserChat, InternalBoard, InternalBoard),
        (InternalBoard, UserChat, InternalBoard),
        (ExternalChannel, UserChat, ExternalChannel),
        (UserChat, ExternalChannel, ExternalChannel),
        (InternalBoard, ExternalChannel, InternalBoard),
        (UserChat, UserChat, UserChat),
    ] {
        assert_eq!(a.narrowest(b), want, "{a:?} {b:?}");
    }
}

#[test]
fn an_obligation_waits_for_its_work_and_is_delivered_exactly_once() {
    let mut book = ReplyObligations::default();
    let (bot, w1, w2) = (t("bot"), t("w1"), t("w2"));
    assert!(book.open(&bot, &i("in-1"), "ko", [w1.clone(), w2.clone()].into(), 10));
    assert!(
        !book.open(&bot, &i("in-1"), "ko", BTreeSet::new(), 11),
        "opened once"
    );
    assert!(!book.has_due(&bot));
    assert!(
        book.deliver(&bot).is_empty(),
        "nothing is due while work runs"
    );
    assert_eq!(book.work_finished(&w1), (true, vec![]));
    assert_eq!(
        book.work_finished(&w1),
        (false, vec![]),
        "a second report changes nothing"
    );
    assert_eq!(book.work_finished(&w2), (true, vec![bot.clone()]));
    assert!(book.waiting_workers().is_empty());
    let (input, n) = book.next_wake(&bot).unwrap();
    assert_eq!((input.as_str(), n), ("in-1", 1));
    assert_eq!(
        book.next_wake(&bot).unwrap().1,
        2,
        "each wake gets a new key"
    );
    assert!(book.woken(&bot, &i("wake-1")));
    assert!(book.is_wake(&bot, &i("wake-1")));
    assert!(!book.is_wake(&bot, &i("other")));
    assert_eq!(book.due_threads(), vec![bot.clone()]);
    let done = book.deliver(&bot);
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].lang, "ko");
    assert!(book.deliver(&bot).is_empty(), "delivered exactly once");
    assert!(
        !book.open(&bot, &i("in-1"), "ko", BTreeSet::new(), 12),
        "a settled one never reopens"
    );
}

#[test]
fn delivery_settles_only_its_own_thread() {
    let mut book = ReplyObligations::default();
    book.open(&t("a"), &i("1"), "en", BTreeSet::new(), 1);
    book.open(&t("b"), &i("2"), "en", BTreeSet::new(), 1);
    book.open(&t("a"), &i("3"), "en", [t("w")].into(), 1);
    assert_eq!(book.deliver(&t("a")).len(), 1);
    assert_eq!(book.owed(&t("a")).len(), 1, "the one still waiting stays");
    assert_eq!(book.owed(&t("b")).len(), 1);
    assert!(book.forget_thread(&t("b")));
    assert!(book.owed(&t("b")).is_empty());
}

#[test]
fn obligations_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(OBLIGATIONS_FILE);
    assert_eq!(
        ReplyObligations::load(&path).unwrap(),
        ReplyObligations::default()
    );
    let mut book = ReplyObligations::default();
    book.open(&t("a"), &i("1"), "en", [t("w")].into(), 7);
    book.open(&t("a"), &i("0"), "en", BTreeSet::new(), 6);
    book.deliver(&t("a"));
    book.save(&path).unwrap();
    let back = ReplyObligations::load(&path).unwrap();
    assert_eq!(back, book);
    assert_eq!(back.settled.len(), 1);
}

#[test]
fn bounds_hold() {
    let mut book = ReplyObligations::default();
    for n in 0..(OPEN_MAX + 5) {
        book.open(
            &t("a"),
            &i(&format!("o{n}")),
            "en",
            BTreeSet::new(),
            n as i64,
        );
    }
    assert_eq!(book.open.len(), OPEN_MAX);
    assert_eq!(book.deliver(&t("a")).len(), OPEN_MAX);
    for n in 0..(SETTLED_MAX + 5) {
        book.open(&t("b"), &i(&format!("s{n}")), "en", BTreeSet::new(), 0);
        book.deliver(&t("b"));
    }
    assert_eq!(book.settled.len(), SETTLED_MAX);
}
