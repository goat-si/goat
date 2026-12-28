use super::*;
use goat2_contracts::{InputAccepted, InputMode, InputSource};

fn result(input: &str, run: Option<(&str, u64)>) -> HeldResult {
    HeldResult {
        input_id: InputId::new(input),
        thread_id: ThreadId::new("bot"),
        worker_id: ThreadId::new(format!("worker-{input}")),
        worker_run: None,
        title: input.into(),
        status: ChildResultStatus::Completed,
        silent: false,
        reported_at_ms: 0,
        reader: run.map(|(run, after_seq)| Reader {
            run_id: RunId::new(run),
            after_seq,
        }),
        wake: None,
        line_due: false,
    }
}

fn line(seq: u64, event: LogEvent) -> LogLine {
    LogLine::new(seq, "2026-12-26T08:00:00Z", event)
}

fn said(run: &str, kind: NotifyKind) -> LogEvent {
    LogEvent::UserNotified(UserNotified {
        work: None,
        stall: None,
        webhook: None,
        run_id: Some(RunId::new(run)),
        kind,
        text: "words".into(),
        source: Some(NotificationSource::Session),
    })
}

fn accepted(key: &str, input: &str) -> LogEvent {
    LogEvent::InputAccepted(InputAccepted {
        input_id: InputId::new(input),
        from: InputSource::System,
        mode: InputMode::Followup,
        text: "wake".into(),
        attachments: vec![],
        context_records: vec![],
        client_request_id: key.into(),
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        kind: None,
        source: None,
        request_hash: None,
        starts_run: true,
        model_override: None,
        quoted_message: None,
        trigger: None,
    })
}

#[test]
fn a_restart_settles_only_what_the_log_says_was_told() {
    let thread = ThreadId::new("bot");
    let mut book = HeldResults::default();
    book.hold(result("told", Some(("run-1", 5))));
    book.hold(result("unread", None));
    // An answer before the run took the report, and an acknowledgement after it, tell nothing.
    let early = [
        line(4, said("run-1", NotifyKind::Result)),
        line(6, said("run-1", NotifyKind::Ack)),
    ];
    assert!(!reconcile(&mut book, &thread, &early));
    assert!(reconcile(
        &mut book,
        &thread,
        &[line(7, said("run-1", NotifyKind::Result))]
    ));
    assert_eq!(book.held.len(), 1);
    assert_eq!(book.held[0].input_id, InputId::new("unread"));
}

/// A stored silent marker is no answer: what its run read stays held.
#[test]
fn a_silent_line_in_the_log_settles_nothing_after_a_restart() {
    let thread = ThreadId::new("bot");
    let mut book = HeldResults::default();
    book.hold(result("a", Some(("run-1", 1))));
    let mut silent = said("run-1", NotifyKind::Result);
    if let LogEvent::UserNotified(n) = &mut silent {
        n.text = "`NO_REPLY`".into();
    }
    assert!(!reconcile(&mut book, &thread, &[line(2, silent)]));
    assert_eq!(book.held.len(), 1);
}

#[test]
fn a_line_written_just_before_a_restart_is_not_written_twice() {
    let thread = ThreadId::new("bot");
    let mut book = HeldResults::default();
    book.hold(result("a", None));
    book.hold(result("b", None));
    let written = LogEvent::UserNotified(UserNotified {
        work: Some(NotifiedWork {
            kind: NotifiedWorkKind::Child,
            title: "a".into(),
            state: ChildResultStatus::Completed,
            thread_id: Some(ThreadId::new("worker-a")),
            run_id: None,
            task_id: None,
        }),
        stall: None,
        webhook: None,
        run_id: None,
        kind: NotifyKind::Result,
        text: "a finished.".into(),
        source: Some(NotificationSource::Fallback),
    });
    assert!(reconcile(&mut book, &thread, &[line(9, written)]));
    assert_eq!(book.held.len(), 1);
    assert_eq!(book.held[0].input_id, InputId::new("b"));
}

#[test]
fn a_wake_the_thread_never_took_is_sent_again_after_a_restart() {
    let thread = ThreadId::new("bot");
    let inputs = [InputId::new("a")];
    let mut book = HeldResults::default();
    book.hold(result("a", Some(("run-1", 1))));
    book.wake(&inputs, "held-results:k", 10);
    let mut taken = book.clone();
    assert!(reconcile(&mut book, &thread, &[]));
    assert!(book.held[0].wake.is_none());
    reconcile(
        &mut taken,
        &thread,
        &[line(3, accepted("held-results:k", "wake"))],
    );
    let wake = taken.held[0].wake.as_ref().expect("kept");
    assert_eq!(wake.input_id, Some(InputId::new("wake")));
}

#[test]
fn the_line_names_the_work_in_the_persons_language_without_the_report() {
    let done = ChildResultStatus::Completed;
    assert_eq!(
        format_child_fallback("OpenGame 이식", &done, ReceiptLang::Ko),
        "OpenGame 이식 완료."
    );
    assert_eq!(
        format_child_fallback("Port", &ChildResultStatus::Failed, ReceiptLang::En),
        "Port failed."
    );
    let secret = "ghp_abcdefghijklmnopqrstuvwxyz1234567890ABCD";
    let text = format_child_fallback(
        &format!("{secret} {}", "가".repeat(150)),
        &done,
        ReceiptLang::Ko,
    );
    assert!(!text.contains(secret), "{text}");
    assert!(text.ends_with("… 완료."), "{text}");
    assert!(text.chars().count() <= 80 + " 완료.".chars().count());
}
