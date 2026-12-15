use super::*;

fn t(id: &str) -> ThreadId {
    ThreadId::new(id)
}

fn i(id: &str) -> InputId {
    InputId::new(id)
}

fn r(id: &str) -> RunId {
    RunId::new(id)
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

/// One obligation: waits for its work, one wake, settled only by the run that carries it.
#[test]
fn an_obligation_waits_for_its_work_and_is_delivered_exactly_once() {
    let mut book = ReplyObligations::default();
    let (bot, w1, w2) = (t("bot"), t("w1"), t("w2"));
    assert!(book.open(&bot, &i("in-1"), "ko", [w1.clone(), w2.clone()].into(), 10));
    assert!(
        !book.open(&bot, &i("in-1"), "ko", BTreeSet::new(), 11),
        "opened once"
    );
    assert_eq!(book.next_wake(&bot), None, "not due while work runs");
    assert_eq!(book.work_finished(&w1), (true, vec![]));
    assert_eq!(
        book.work_finished(&w1),
        (false, vec![]),
        "a second report changes nothing"
    );
    assert_eq!(book.work_finished(&w2), (true, vec![bot.clone()]));
    assert_eq!(book.next_wake(&bot), Some((i("in-1"), 1)));
    assert_eq!(book.next_wake(&bot), None, "one wake at a time");
    assert!(book.woken(&bot, &i("wake-1")));
    assert_eq!(
        book.bound_run(&i("wake-1"), &r("run-w"), 40),
        Some(bot.clone())
    );
    assert!(
        book.deliver_run(&r("other")).is_empty(),
        "another run settles nothing"
    );
    let done = book.deliver_run(&r("run-w"));
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].wake_after_seq, Some(40));
    assert!(
        book.deliver_run(&r("run-w")).is_empty(),
        "delivered exactly once"
    );
    assert!(
        !book.open(&bot, &i("in-1"), "ko", BTreeSet::new(), 12),
        "a settled one never reopens"
    );
}

/// B becomes due while A's wake runs: A's run settles only A, and B gets its own wake after.
#[test]
fn an_obligation_due_during_a_wake_run_gets_its_own_wake() {
    let mut book = ReplyObligations::default();
    let (bot, w) = (t("bot"), t("w"));
    book.open(&bot, &i("a"), "en", BTreeSet::new(), 1);
    book.open(&bot, &i("b"), "en", [w.clone()].into(), 2);
    assert_eq!(book.next_wake(&bot), Some((i("a"), 1)));
    book.woken(&bot, &i("wake-a"));
    book.bound_run(&i("wake-a"), &r("run-a"), 5);
    assert_eq!(book.work_finished(&w), (true, vec![bot.clone()]));
    assert_eq!(book.next_wake(&bot), None, "A's wake is still under way");
    let done = book.deliver_run(&r("run-a"));
    assert_eq!(
        done.iter().map(|o| o.input_id.as_str()).collect::<Vec<_>>(),
        vec!["a"]
    );
    assert_eq!(book.owed(&bot).len(), 1, "B stays owed");
    assert_eq!(book.next_wake(&bot), Some((i("b"), 1)));
}

/// A wake run with no reply releases its obligations to wait for the work left, and wakes are
/// bounded: past MAX_WAKES the host answers with its fixed line.
#[test]
fn released_wakes_are_bounded() {
    let mut book = ReplyObligations::default();
    let bot = t("bot");
    book.open(&bot, &i("a"), "en", BTreeSet::new(), 1);
    for n in 1..=MAX_WAKES {
        assert_eq!(book.next_wake(&bot), Some((i("a"), n)));
        assert!(!book.exhausted(&bot), "under way");
        book.woken(&bot, &i(&format!("wake-{n}")));
        book.bound_run(&i(&format!("wake-{n}")), &r(&format!("run-{n}")), 0);
        assert_eq!(
            book.release_run(&r(&format!("run-{n}")), &BTreeSet::new()),
            vec![bot.clone()]
        );
    }
    assert!(book.exhausted(&bot));
    assert_eq!(book.settle_exhausted(&bot).len(), 1);
    assert!(book.owed(&bot).is_empty());
    // Released to wait for work still at work: not due.
    book.open(&bot, &i("b"), "en", BTreeSet::new(), 1);
    book.next_wake(&bot);
    book.woken(&bot, &i("wake-b"));
    book.bound_run(&i("wake-b"), &r("run-b"), 0);
    book.release_run(&r("run-b"), &[t("w")].into());
    assert!(!book.has_due(&bot));
    // A wake that never reached the thread is released for another try.
    let mut book = ReplyObligations::default();
    book.open(&bot, &i("c"), "en", BTreeSet::new(), 1);
    book.next_wake(&bot);
    assert!(book.release_unsent(&bot));
    assert_eq!(book.next_wake(&bot), Some((i("c"), 2)));
}

#[test]
fn settling_by_input_and_forgetting_a_thread() {
    let mut book = ReplyObligations::default();
    book.open(&t("a"), &i("1"), "en", BTreeSet::new(), 1);
    book.open(&t("b"), &i("2"), "en", BTreeSet::new(), 1);
    assert_eq!(book.settle_inputs(&[i("1")]), 1);
    assert!(book.settled.contains(&i("1")));
    assert!(book.forget_thread(&t("b")));
    assert!(book.open.is_empty());
}

#[test]
fn obligations_and_marks_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(OBLIGATIONS_FILE);
    assert_eq!(
        ReplyObligations::load(&path).unwrap(),
        ReplyObligations::default()
    );
    let mut book = ReplyObligations::default();
    book.open(&t("a"), &i("1"), "en", [t("w")].into(), 7);
    book.open(&t("a"), &i("0"), "en", BTreeSet::new(), 6);
    book.next_wake(&t("a"));
    book.save(&path).unwrap();
    assert_eq!(ReplyObligations::load(&path).unwrap(), book);
    let marks_path = dir.path().join(MARKS_FILE);
    let mut marks = InputMarks::default();
    marks.mark(&i("in"), ReplySink::InternalBoard, 0).unwrap();
    marks.save(&marks_path).unwrap();
    let mut back = InputMarks::load(&marks_path).unwrap();
    assert_eq!(
        back.take(&[i("other"), i("in")]),
        Some(ReplySink::InternalBoard)
    );
    assert_eq!(back.take(&[i("in")]), None, "a mark is taken once");
}

#[test]
fn marks_narrow_expire_and_refuse_past_the_bound() {
    let mut marks = InputMarks::default();
    marks.mark(&i("x"), ReplySink::ExternalChannel, 0).unwrap();
    marks.mark(&i("x"), ReplySink::InternalBoard, 0).unwrap();
    marks.mark(&i("x"), ReplySink::UserChat, 0).unwrap();
    assert_eq!(marks.take(&[i("x")]), Some(ReplySink::InternalBoard));
    for n in 0..MARKS_MAX {
        marks
            .mark(&i(&format!("m{n}")), ReplySink::InternalBoard, 0)
            .unwrap();
    }
    assert_eq!(
        marks.mark(&i("full"), ReplySink::InternalBoard, 1),
        Err(MarksFull)
    );
    // Old marks (inputs that never ran) make room.
    assert!(
        marks
            .mark(&i("later"), ReplySink::InternalBoard, MARK_TTL_MS + 1)
            .is_ok()
    );
    assert_eq!(marks.marks.len(), 1);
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
    for n in 0..(SETTLED_MAX + 5) {
        book.settle_inputs(&[i(&format!("s{n}"))]);
    }
    assert_eq!(book.settled.len(), SETTLED_MAX);
}
