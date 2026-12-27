use super::*;

const LIMITS: HoldLimits = HoldLimits {
    answer_ms: 120_000,
    streaming_ms: 30_000,
    hold_ms: 1_800_000,
    urgent_ms: 300_000,
};

fn thread() -> ThreadId {
    ThreadId::new("bot")
}

fn result(input: &str, at: i64, status: ChildResultStatus) -> HeldResult {
    HeldResult {
        input_id: InputId::new(input),
        thread_id: thread(),
        worker_id: ThreadId::new(format!("worker-{input}")),
        worker_run: None,
        title: input.into(),
        status,
        silent: false,
        reported_at_ms: at,
        reader: None,
        wake: None,
        line_due: false,
    }
}

fn read(book: &mut HeldResults, input: &str, run: &str) {
    assert!(book.bound(&RunId::new(run), &[InputId::new(input)], 1));
}

fn ids(names: &[&str]) -> Vec<InputId> {
    names.iter().map(|n| InputId::new(*n)).collect()
}

fn working() -> ThreadNow {
    ThreadNow {
        work_left: true,
        ..Default::default()
    }
}

/// The reported sequence: two silent wakes while more work runs, then a third report.
#[test]
fn completed_results_wait_for_the_work_that_is_left_and_get_one_wake() {
    let mut book = HeldResults::default();
    book.hold(result("one", 0, ChildResultStatus::Completed));
    read(&mut book, "one", "run-1");
    book.hold(result("two", 36_000, ChildResultStatus::Completed));
    read(&mut book, "two", "run-2");
    // Both are past the two minutes that used to write the lines.
    assert_eq!(
        book.next(&thread(), 200_000, LIMITS, &working()),
        Next::Wait
    );
    assert_eq!(
        book.next(&thread(), 200_000, LIMITS, &ThreadNow::default()),
        Next::Wake(ids(&["one", "two"]))
    );
    book.wake(&ids(&["one", "two"]), "held-results:k", 200_000);
    assert_eq!(
        book.next(&thread(), 201_000, LIMITS, &ThreadNow::default()),
        Next::Wait,
        "one wake only"
    );
    assert_eq!(
        book.next(&thread(), 320_000, LIMITS, &ThreadNow::default()),
        Next::Lines(ids(&["one", "two"]))
    );
}

#[test]
fn an_answer_about_its_own_work_settles_what_the_bot_had_read() {
    let mut book = HeldResults::default();
    book.hold(result("one", 0, ChildResultStatus::Completed));
    read(&mut book, "one", "run-1");
    book.hold(result("three", 50, ChildResultStatus::Completed));
    read(&mut book, "three", "run-3");
    book.hold(result("unread", 60, ChildResultStatus::Completed));
    assert!(book.answered(&thread(), &RunId::new("run-3"), true));
    assert_eq!(book.held.len(), 1);
    assert_eq!(book.held[0].input_id, InputId::new("unread"));
}

#[test]
fn an_answer_to_the_person_leaves_held_results_held() {
    let mut book = HeldResults::default();
    book.hold(result("one", 0, ChildResultStatus::Completed));
    read(&mut book, "one", "run-1");
    assert!(!book.answered(&thread(), &RunId::new("persons-run"), false));
    assert_eq!(book.held.len(), 1);
}

#[test]
fn a_failure_never_waits_behind_other_work() {
    for status in [ChildResultStatus::Failed, ChildResultStatus::Interrupted] {
        let mut book = HeldResults::default();
        book.hold(result("ok", 0, ChildResultStatus::Completed));
        read(&mut book, "ok", "run-1");
        book.hold(result("bad", 10_000, status));
        read(&mut book, "bad", "run-2");
        assert_eq!(
            book.next(&thread(), 129_000, LIMITS, &working()),
            Next::Wait
        );
        assert_eq!(
            book.next(&thread(), 130_000, LIMITS, &working()),
            Next::Wake(ids(&["ok", "bad"]))
        );
        // A bot that stays busy does not hide it either.
        let busy = ThreadNow {
            active_run: Some(RunId::new("long")),
            ..working()
        };
        assert_eq!(book.next(&thread(), 200_000, LIMITS, &busy), Next::Wait);
        assert!(matches!(
            book.next(&thread(), 310_000, LIMITS, &busy),
            Next::Wake(_)
        ));
    }
}

#[test]
fn work_that_never_ends_holds_a_result_for_a_bounded_time() {
    let mut book = HeldResults::default();
    book.hold(result("one", 0, ChildResultStatus::Completed));
    read(&mut book, "one", "run-1");
    assert_eq!(
        book.next(&thread(), 1_799_999, LIMITS, &working()),
        Next::Wait
    );
    assert_eq!(
        book.next(&thread(), 1_800_000, LIMITS, &working()),
        Next::Wake(ids(&["one"]))
    );
}

#[test]
fn a_bot_that_cannot_run_gets_the_line_without_a_wake() {
    let mut book = HeldResults::default();
    book.hold(result("one", 0, ChildResultStatus::Completed));
    let stuck = ThreadNow {
        queued: true,
        stuck: true,
        ..Default::default()
    };
    assert_eq!(book.next(&thread(), 119_000, LIMITS, &stuck), Next::Wait);
    assert_eq!(
        book.next(&thread(), 120_000, LIMITS, &stuck),
        Next::Lines(ids(&["one"]))
    );
}

#[test]
fn a_woken_bot_that_is_still_working_gets_more_time() {
    let mut book = HeldResults::default();
    book.hold(result("one", 0, ChildResultStatus::Completed));
    read(&mut book, "one", "run-1");
    book.wake(&ids(&["one"]), "held-results:k", 120_000);
    assert!(book.woken("held-results:k", &InputId::new("wake")));
    read(&mut book, "wake", "run-w");
    let mut now = ThreadNow {
        active_run: Some(RunId::new("run-w")),
        ..Default::default()
    };
    assert_eq!(book.next(&thread(), 300_000, LIMITS, &now), Next::Wait);
    now.streaming = true;
    assert_eq!(book.next(&thread(), 430_000, LIMITS, &now), Next::Wait);
    assert_eq!(
        book.next(&thread(), 450_000, LIMITS, &now),
        Next::Lines(ids(&["one"]))
    );
    assert!(book.answered(&thread(), &RunId::new("run-w"), false));
    assert_eq!(
        book.next(&thread(), 450_000, LIMITS, &ThreadNow::default()),
        Next::Done
    );
}

#[test]
fn an_input_the_run_did_not_take_is_unread_again() {
    let mut book = HeldResults::default();
    book.hold(result("one", 0, ChildResultStatus::Completed));
    read(&mut book, "one", "run-1");
    assert!(book.unbound(&RunId::new("run-1"), &ids(&["one"])));
    assert!(book.held[0].reader.is_none());
}

#[test]
fn held_results_survive_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(HELD_RESULTS_FILE);
    let mut book = HeldResults::default();
    book.hold(result("one", 7, ChildResultStatus::Failed));
    read(&mut book, "one", "run-1");
    book.wake(&ids(&["one"]), "held-results:k", 9);
    book.save(&path).unwrap();
    assert_eq!(HeldResults::load(&path).unwrap(), book);
}

#[test]
fn the_wake_names_every_result_and_never_quotes_a_report() {
    let results = [
        result("하나", 0, ChildResultStatus::Completed),
        result("둘", 0, ChildResultStatus::Failed),
    ];
    let text = wake_text(&results, true, &[]);
    assert!(text.contains("- 하나 (completed, worker-하나)"), "{text}");
    assert!(text.contains("- 둘 (failed, worker-둘)"), "{text}");
    assert!(text.contains("Other work is still running"), "{text}");
}

#[test]
fn an_answer_about_other_work_never_settles_a_failure() {
    for own_work in [true, false] {
        let mut book = HeldResults::default();
        book.hold(result("alpha", 0, ChildResultStatus::Failed));
        read(&mut book, "alpha", "run-1");
        book.hold(result("beta", 10, ChildResultStatus::Completed));
        read(&mut book, "beta", "run-2");
        assert!(book.answered(&thread(), &RunId::new("run-2"), own_work));
        assert_eq!(book.held.len(), 1);
        assert_eq!(book.held[0].input_id, InputId::new("alpha"));
    }
}

/// A wake asks only for what is still owed: one of its results was told before it was read.
#[test]
fn a_wake_that_names_a_told_result_is_replaced() {
    let mut book = HeldResults::default();
    book.hold(result("alpha", 0, ChildResultStatus::Failed));
    read(&mut book, "alpha", "run-1");
    book.hold(result("beta", 0, ChildResultStatus::Completed));
    read(&mut book, "beta", "run-2");
    book.wake(&ids(&["alpha", "beta"]), "held-results:k", 100);
    assert!(
        book.owns_wake(&thread(), &InputId::new("wake")),
        "it is on its way"
    );
    assert!(book.woken("held-results:k", &InputId::new("wake")));
    assert!(!book.owns_wake(&thread(), &InputId::new("other")));
    assert!(book.settle(&ids(&["beta"])));
    assert!(!book.owns_wake(&thread(), &InputId::new("wake")));
    assert!(!book.owns_wake_key("held-results:k"));
    assert_eq!(
        book.next(&thread(), 130_000, LIMITS, &ThreadNow::default()),
        Next::Wake(ids(&["alpha"]))
    );
}

#[test]
fn a_result_whose_line_is_due_owns_no_wake() {
    let mut book = HeldResults::default();
    book.hold(result("alpha", 0, ChildResultStatus::Failed));
    book.wake(&ids(&["alpha"]), "held-results:k", 100);
    book.woken("held-results:k", &InputId::new("wake"));
    assert!(book.owns_wake(&thread(), &InputId::new("wake")));
    book.give_up(|_| true);
    assert!(!book.owns_wake(&thread(), &InputId::new("wake")));
}

/// Only a wake that still waits in the queue counts from the restart: one a run had read, or one
/// that is gone, keeps its time.
#[test]
fn a_queued_wake_counts_from_the_restart() {
    let mut book = HeldResults::default();
    for input in ["queued", "read", "gone"] {
        book.hold(result(input, 0, ChildResultStatus::Failed));
        book.wake(&ids(&[input]), input, 1_000);
        assert!(book.woken(input, &InputId::new(format!("wake-{input}"))));
    }
    read(&mut book, "wake-read", "run-1");
    let queue = ids(&["wake-queued", "wake-read"]);
    assert!(book.wakes_wait_from(&queue, 600_000));
    let sent: Vec<i64> = (book.held.iter())
        .map(|h| h.wake.as_ref().unwrap().sent_at_ms)
        .collect();
    assert_eq!(sent, vec![600_000, 1_000, 1_000]);
    assert_eq!(
        book.next(&thread(), 601_000, LIMITS, &ThreadNow::default()),
        Next::Lines(ids(&["read", "gone"]))
    );
}
