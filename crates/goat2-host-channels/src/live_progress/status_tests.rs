use super::*;

type Answer = Outcome<()>;

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

fn working(now: Instant) -> Status {
    let mut status = Status::new(now);
    status.set_text("Working…\n○ a step");
    status
}

#[test]
fn a_status_is_the_first_line_written_when_it_changes_and_again_in_time() {
    let now = Instant::now();
    let mut status = working(now);
    assert_eq!(status.due(), Some((now, "Working…".into())));
    status.wrote("Working…", &Answer::Done(()), now);
    assert_eq!(status.due().unwrap().0, now + REFRESH);
    status.set_text("Thinking…");
    assert_eq!(status.due(), Some((now + GAP, "Thinking…".into())));
    status.wrote("Thinking…", &Answer::Done(()), now + secs(2));
    status.message_written();
    assert_eq!(status.due().unwrap().0, now + secs(2) + GAP);
}

#[test]
fn the_message_waits_only_behind_a_working_status() {
    let now = Instant::now();
    let mut status = working(now);
    assert_eq!(status.message_after(secs(1)), MESSAGE_AFTER);
    status.set_planned(true);
    assert_eq!(status.message_after(secs(1)), secs(1));
    status.set_planned(false);
    status.wrote("Working…", &Answer::Refused, now);
    assert_eq!(status.message_after(secs(1)), secs(1));
    assert_eq!(status.due(), None);
    let mut status = working(now);
    for _ in 0..MAX_FAILURES {
        assert!(status.due().is_some());
        status.wrote("Working…", &Answer::RetryAfter(secs(3)), now);
    }
    assert_eq!(status.due(), None);
}

#[test]
fn clearing_is_tried_three_times_and_a_follow_up_starts_over() {
    let now = Instant::now();
    let mut status = working(now);
    status.wrote("Working…", &Answer::HopUnavailable, now);
    assert_eq!(status.clear_due(), None, "nothing was sent");
    status.wrote("Working…", &Answer::Done(()), now);
    assert!(status.clear_due().is_some_and(|at| at <= now));
    status.cleared(&Answer::RetryAfter(secs(600)), now);
    assert_eq!(status.clear_due(), Some(now + LONGEST_WAIT));
    status.cleared(&Answer::HopUnavailable, now);
    assert_eq!(status.clear_due(), Some(now + RETRY));
    status.cleared(&Answer::RetryAfter(secs(1)), now);
    assert_eq!(status.clear_due(), None);
    assert_eq!(status.due(), Some((now, "Working…".into())));
}
