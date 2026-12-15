use std::cell::RefCell;

use goat2_contracts::{LogEvent, PromptSuggestion, RunId, ThreadId};
use serde_json::json;

use super::SuggestionBook;

fn event(value: serde_json::Value) -> LogEvent {
    serde_json::from_value(value).expect("a log event")
}

fn finished(run: &str, outcome: &str) -> LogEvent {
    event(json!({ "type": "run.finished", "runId": run, "outcome": outcome }))
}

fn suggestion(run: &str, text: &str) -> PromptSuggestion {
    PromptSuggestion {
        text: text.to_owned(),
        source_run_id: RunId::new(run),
        generated_at: "2026-12-12T00:00:00Z".to_owned(),
    }
}

/// What subscribers heard, in order: Some(text) for a suggestion, None for a clear.
#[derive(Default)]
struct Heard(RefCell<Vec<Option<String>>>);

impl Heard {
    fn store(
        &self,
        book: &SuggestionBook,
        id: &ThreadId,
        s: PromptSuggestion,
        native: bool,
    ) -> bool {
        book.store(
            id,
            s,
            native,
            || true,
            |s| self.0.borrow_mut().push(Some(s.text)),
        )
    }
    fn observe(&self, book: &SuggestionBook, id: &ThreadId, event: &LogEvent) -> Option<RunId> {
        book.observe(id, [event], || self.0.borrow_mut().push(None))
    }
    fn take(&self) -> Vec<Option<String>> {
        std::mem::take(&mut self.0.borrow_mut())
    }
}

#[test]
fn a_completed_run_opens_the_thread_and_anything_newer_closes_it() {
    let (book, heard) = (SuggestionBook::default(), Heard::default());
    let id = ThreadId::new("thr-1");
    assert_eq!(
        heard.observe(&book, &id, &finished("run-1", "completed")),
        Some(RunId::new("run-1"))
    );
    assert!(heard.store(&book, &id, suggestion("run-1", "Run the tests"), false));
    assert!(heard.store(&book, &id, suggestion("run-1", "Run the tests"), false));
    assert_eq!(
        heard.take(),
        vec![Some("Run the tests".to_owned())],
        "the same one is sent once"
    );
    assert_eq!(
        book.current(&id).map(|s| s.text).as_deref(),
        Some("Run the tests")
    );

    let input = event(json!({
        "type": "input.accepted", "inputId": "in-2", "from": {"kind": "user"}, "mode": "followup",
        "text": "next", "clientRequestId": "c-2"
    }));
    assert_eq!(heard.observe(&book, &id, &input), None);
    assert_eq!(heard.take(), vec![None], "subscribers hear the clear");
    assert_eq!(book.current(&id), None);
    assert_eq!(book.eligible(&id), None);
    // A late offer for the older run stays out and nobody hears it.
    assert!(!heard.store(&book, &id, suggestion("run-1", "Commit it"), true));
    assert!(heard.take().is_empty());
}

#[test]
fn a_run_that_did_not_complete_and_plan_mode_leave_nothing_to_follow() {
    let (book, heard) = (SuggestionBook::default(), Heard::default());
    let id = ThreadId::new("thr-2");
    heard.observe(&book, &id, &finished("run-1", "completed"));
    heard.store(&book, &id, suggestion("run-1", "Run the tests"), false);
    assert_eq!(
        heard.observe(&book, &id, &finished("run-2", "failed")),
        None
    );
    heard.observe(&book, &id, &finished("run-3", "completed"));
    let plan = event(json!({ "type": "thread.changed", "interactionMode": "plan" }));
    assert_eq!(heard.observe(&book, &id, &plan), None);
    assert!(!heard.store(&book, &id, suggestion("run-3", "Ship it"), false));
}

#[test]
fn a_native_suggestion_wins_over_a_fallback_answer_that_comes_later() {
    let (book, heard) = (SuggestionBook::default(), Heard::default());
    let id = ThreadId::new("thr-3");
    heard.observe(&book, &id, &finished("run-a", "completed"));
    assert!(!book.native_stored(&id, &RunId::new("run-a")));
    assert!(heard.store(&book, &id, suggestion("run-a", "Open a pull request"), true));
    assert!(book.native_stored(&id, &RunId::new("run-a")));
    // The fallback's call was already out when the native one came.
    assert!(!heard.store(&book, &id, suggestion("run-a", "Run the tests"), false));
    assert_eq!(
        book.current(&id).map(|s| s.text).as_deref(),
        Some("Open a pull request")
    );
}

#[test]
fn switching_off_refuses_offers_and_clears_every_thread() {
    let book = SuggestionBook::default();
    let (a, b) = (ThreadId::new("thr-a"), ThreadId::new("thr-b"));
    book.observe(&a, [&finished("run-a", "completed")], || {});
    book.observe(&b, [&finished("run-b", "completed")], || {});
    assert!(!book.store(
        &a,
        suggestion("run-a", "Too late"),
        true,
        || false,
        |_| panic!("not sent")
    ));
    book.store(
        &a,
        suggestion("run-a", "Open a pull request"),
        true,
        || true,
        |_| {},
    );
    let mut cleared = Vec::new();
    book.clear_all(|id| cleared.push(id.clone()));
    assert_eq!(cleared, vec![a.clone()]);
    assert_eq!(book.current(&a), None);
    assert_eq!(book.eligible(&b), None);
}

#[tokio::test]
async fn attach_aborts_stale_job_when_run_was_superseded_and_steering_clears_eligibility() {
    let (book, heard) = (SuggestionBook::default(), Heard::default());
    let id = ThreadId::new("thr-attach");
    let run1 = RunId::new("run-1");
    let run2 = RunId::new("run-2");
    heard.observe(&book, &id, &finished("run-1", "completed"));
    let t1 = tokio::spawn(std::future::pending::<()>());
    book.attach(&id, &run1, t1.abort_handle());
    assert!(!t1.is_finished());

    // Newer run finishes: attaching an older run's job must immediately abort it without
    // displacing run-2's job.
    heard.observe(&book, &id, &finished("run-2", "completed"));
    assert!(t1.await.is_err(), "previous run's job aborted on reset");
    let stale = tokio::spawn(std::future::pending::<()>());
    book.attach(&id, &run1, stale.abort_handle());
    assert!(
        stale.await.is_err(),
        "stale run's attach is aborted at once"
    );

    let t2 = tokio::spawn(std::future::pending::<()>());
    book.attach(&id, &run2, t2.abort_handle());
    let steering = event(json!({
        "type": "input.steering", "inputId": "in-s", "runId": "run-3"
    }));
    assert_eq!(heard.observe(&book, &id, &steering), None);
    assert_eq!(book.eligible(&id), None);
    assert!(t2.await.is_err(), "input.steering aborts active fallback");
}
