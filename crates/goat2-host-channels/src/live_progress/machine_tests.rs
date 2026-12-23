use super::*;

/// Stop acts on a run being followed, not on a message on its way out.
#[test]
fn a_message_that_is_leaving_has_no_working_stop() {
    let mut bench = Bench::busy(CADENCE);
    assert!(bench.machine.working());
    bench.machine.supersede();
    assert!(!bench.machine.working() && !bench.machine.ending());
}

const CADENCE: Cadence = Cadence {
    typing: Duration::from_secs(4),
    typing_with_message: true,
    first_message: Duration::from_secs(1),
    edit: Duration::from_millis(1500),
};

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// A machine and its clock.
struct Bench {
    machine: Machine,
    start: Instant,
    now: Instant,
}

impl Bench {
    fn new(cadence: Cadence) -> Self {
        let now = Instant::now();
        let mut machine = Machine::new(cadence, "unconfirmed".into(), now);
        machine.set_text("Working…".into(), false, now);
        Self {
            machine,
            start: now,
            now,
        }
    }

    fn busy(cadence: Cadence) -> Self {
        let mut bench = Self::new(cadence);
        bench.machine.set_busy(true, bench.now);
        bench
    }

    /// Runs the clock up to `until` after the start and collects every action, each answered by `answer`.
    fn run(
        &mut self,
        until: Duration,
        mut answer: impl FnMut(&Action) -> Outcome<Option<LiveHandle>>,
    ) -> Vec<(u128, Action)> {
        let mut seen = Vec::new();
        for _ in 0..10_000 {
            match self.machine.next(self.now) {
                Step::Do(action) => {
                    let outcome = answer(&action);
                    seen.push(((self.now - self.start).as_millis(), action.clone()));
                    self.machine.done(&action, outcome, self.now);
                }
                Step::WaitUntil(at) if at <= self.start + until => {
                    assert!(
                        at > self.now,
                        "the machine waits for a time that has passed"
                    );
                    self.now = at;
                }
                Step::WaitUntil(_) => {
                    self.now = self.start + until;
                    return seen;
                }
                Step::Finished => return seen,
            }
        }
        panic!("the machine never waits");
    }

    fn show(&mut self, text: &str) {
        self.machine.set_text(text.into(), false, self.now);
    }

    fn finished(&mut self) -> bool {
        self.machine.next(self.now) == Step::Finished
    }

    /// Posted, idle and up to date.
    fn posted(cadence: Cadence) -> Self {
        let mut bench = Self::busy(cadence);
        bench.run(secs(1), ok);
        assert!(bench.machine.handle().is_some());
        bench
    }
}

fn ok(action: &Action) -> Outcome<Option<LiveHandle>> {
    Outcome::Done(matches!(action, Action::Post(_)).then(|| LiveHandle("7".into())))
}

fn writes(seen: Vec<(u128, Action)>) -> Vec<(u128, Action)> {
    seen.into_iter()
        .filter(|(_, action)| *action != Action::Typing)
        .collect()
}

fn typed(seen: &[(u128, Action)]) -> usize {
    seen.iter().filter(|(_, a)| *a == Action::Typing).count()
}

#[test]
fn typing_comes_at_once_and_the_message_after_a_second() {
    let mut bench = Bench::busy(CADENCE);
    let seen = bench.run(secs(9), ok);
    let expected = [
        (0, Action::Typing),
        (1000, Action::Post("Working…".into())),
        (4000, Action::Typing),
        (8000, Action::Typing),
    ];
    assert_eq!(seen, expected);
}

#[test]
fn a_shared_bot_stops_typing_once_the_message_shows() {
    let mut bench = Bench::busy(Cadence {
        typing_with_message: false,
        ..CADENCE
    });
    assert_eq!(typed(&bench.run(secs(60), ok)), 1);
}

#[test]
fn nothing_is_posted_before_a_run_and_everything_ends_when_none_comes() {
    let mut bench = Bench::new(CADENCE);
    assert!(writes(bench.run(secs(20), ok)).is_empty());
    assert!(bench.finished());
}

/// F1: a dead typing call, or its ten minute limit, must not take the Stop button away.
#[test]
fn typing_failures_and_limits_leave_the_message_alone() {
    for failure in [
        Outcome::AuthRejected,
        Outcome::Refused,
        Outcome::HopUnavailable,
    ] {
        let mut bench = Bench::busy(CADENCE);
        let seen = bench.run(secs(3600), |action| match action {
            Action::Typing => failure.clone(),
            other => ok(other),
        });
        assert_eq!(writes(seen).len(), 1, "{failure:?}");
        assert!(bench.machine.handle().is_some() && bench.machine.following());
    }
    let mut bench = Bench::busy(CADENCE);
    let seen = bench.run(secs(3600), ok);
    assert_eq!(typed(&seen), 150);
    assert!(bench.machine.handle().is_some() && bench.machine.following());
}

#[test]
fn edits_settle_keep_their_distance_and_skip_unchanged_text() {
    let mut bench = Bench::posted(CADENCE);
    bench.show("Reading files…");
    bench.run(Duration::from_millis(1200), ok);
    bench.show("Running tests…");
    let seen = writes(bench.run(secs(3), ok));
    assert_eq!(seen, [(2500, Action::Edit("Running tests…".into()))]);
    bench.show("Editing files…");
    bench.show("Running tests…");
    assert!(writes(bench.run(secs(30), ok)).is_empty());
}

#[test]
fn a_waiting_run_does_not_type() {
    let mut bench = Bench::posted(CADENCE);
    bench.machine.set_text("Waiting".into(), true, bench.now);
    let seen = bench.run(secs(60), ok);
    assert_eq!((typed(&seen), seen.len()), (0, 1));
}

/// F7: the run's finish line comes before its answer, and the answer before its delivery.
#[test]
fn the_message_stays_until_the_answer_is_delivered() {
    let mut bench = Bench::posted(CADENCE);
    bench.machine.set_busy(false, bench.now);
    assert!(bench.run(secs(2), ok).is_empty(), "no answer yet");
    bench.machine.answered(9);
    assert!(bench.run(secs(3), ok).is_empty(), "answer not queued yet");
    bench.machine.outbox_read(9);
    bench.machine.set_reply(ReplyState::Pending);
    assert!(
        bench.run(secs(60), ok).is_empty(),
        "answer not delivered yet"
    );
    bench.machine.set_reply(ReplyState::Delivered);
    let seen = bench.run(secs(61), ok);
    assert_eq!(seen, [(60_000, Action::Retire)]);
    assert!(bench.finished());
}

#[test]
fn a_run_without_an_answer_retires_after_the_grace_and_a_lost_answer_says_so() {
    let mut bench = Bench::posted(CADENCE);
    bench.machine.set_busy(false, bench.now);
    assert_eq!(bench.run(secs(60), ok), [(6000, Action::Retire)]);

    for (reply, at) in [
        (ReplyState::Unconfirmed, 1000),
        (ReplyState::Pending, 601_000),
    ] {
        let mut bench = Bench::posted(CADENCE);
        bench.machine.set_busy(false, bench.now);
        bench.machine.answered(9);
        bench.machine.outbox_read(9);
        bench.machine.set_reply(reply);
        let closed = Action::Close("unconfirmed".into());
        assert_eq!(bench.run(secs(3600), ok), [(at, closed)]);
    }
}

#[test]
fn a_follow_up_run_keeps_the_message_and_forgets_the_earlier_answer() {
    let mut bench = Bench::posted(CADENCE);
    bench.machine.set_busy(false, bench.now);
    bench.machine.answered(9);
    bench.machine.set_busy(true, bench.now);
    bench.machine.outbox_read(9);
    assert!(writes(bench.run(secs(30), ok)).is_empty());
    bench.machine.set_busy(false, bench.now);
    assert_eq!(bench.run(secs(120), ok), [(35_000, Action::Retire)]);
}

#[test]
fn a_run_over_before_it_was_seen_ends_without_a_message() {
    let mut bench = Bench::new(CADENCE);
    bench.machine.set_reply(ReplyState::Pending);
    bench.machine.set_busy(false, bench.now);
    assert!(bench.finished());
}

#[test]
fn stop_freezes_the_message_and_its_last_text_wins() {
    let mut bench = Bench::posted(CADENCE);
    bench.show("Reading files…");
    bench.machine.hold(bench.now);
    assert!(bench.run(secs(20), ok).is_empty());
    bench.machine.set_busy(false, bench.now);
    bench.machine.close("Stopped.".into());
    bench.machine.supersede();
    let stopped = Action::Close("Stopped.".into());
    assert_eq!(bench.run(secs(60), ok), [(20_000, stopped)]);

    let mut refused = Bench::posted(CADENCE);
    refused.show("Reading files…");
    refused.machine.hold(refused.now);
    refused.machine.release();
    assert_eq!(writes(refused.run(secs(10), ok)).len(), 1);

    let mut silent = Bench::posted(CADENCE);
    silent.show("Reading files…");
    silent.machine.hold(silent.now);
    assert_eq!(writes(silent.run(secs(40), ok))[0].0, 31_000);
}

#[test]
fn a_newer_message_takes_the_old_one_away() {
    let mut bench = Bench::posted(CADENCE);
    bench.machine.supersede();
    assert_eq!(bench.run(secs(60), ok), [(1000, Action::Retire)]);
}

#[test]
fn a_post_that_may_have_landed_is_never_repeated_and_one_never_sent_is() {
    for (failure, posts) in [
        (Outcome::Ambiguous, 1),
        (Outcome::Refused, 1),
        (Outcome::AuthRejected, 1),
        (Outcome::RetryAfter(secs(90)), 1),
        (Outcome::RetryAfter(secs(3)), 3),
        (Outcome::HopUnavailable, 12),
    ] {
        let mut bench = Bench::busy(CADENCE);
        let seen = writes(bench.run(secs(300), |action| match action {
            Action::Post(_) => failure.clone(),
            other => ok(other),
        }));
        assert_eq!(seen.len(), posts, "{failure:?}");
    }
}

#[test]
fn an_edit_waits_as_told_and_a_deleted_message_is_replaced_once() {
    let mut bench = Bench::posted(CADENCE);
    bench.show("Reading files…");
    let mut limited = true;
    let seen = writes(bench.run(secs(60), |action| match action {
        Action::Edit(_) if std::mem::take(&mut limited) => Outcome::RetryAfter(secs(20)),
        other => ok(other),
    }));
    let edit = Action::Edit("Reading files…".into());
    assert_eq!(seen, [(2500, edit.clone()), (22_500, edit)]);

    let mut bench = Bench::posted(CADENCE);
    let mut posts = 0;
    for round in 1..=3 {
        bench.show(&format!("Text {round}"));
        let until = secs(round * 20);
        for (_, action) in bench.run(until, |action| match action {
            Action::Edit(_) => Outcome::Gone,
            other => ok(other),
        }) {
            posts += usize::from(matches!(action, Action::Post(_)));
        }
    }
    assert_eq!(posts, 1);
}

#[test]
fn a_last_write_that_keeps_failing_is_given_up() {
    let mut bench = Bench::posted(CADENCE);
    bench.machine.supersede();
    let seen = bench.run(secs(600), |_| Outcome::HopUnavailable);
    assert_eq!(seen.len(), 5);
    assert!(bench.finished());
    assert!(
        bench.machine.handle().is_some(),
        "the next sweep deletes it"
    );
}
