use goat2_contracts::{LogEvent, PromptSuggestion, RunId, ThreadId};
use serde_json::json;

use super::{Observed, Stored, SuggestionBook};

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

#[test]
fn a_completed_run_opens_the_thread_and_anything_newer_closes_it() {
    let book = SuggestionBook::default();
    let id = ThreadId::new("thr-1");
    assert_eq!(
        book.observe(&id, [&finished("run-1", "completed")]),
        Observed {
            cleared: false,
            completed: Some(RunId::new("run-1"))
        }
    );
    assert_eq!(
        book.store(&id, suggestion("run-1", "Run the tests"), false),
        Stored::New(suggestion("run-1", "Run the tests"))
    );
    assert_eq!(
        book.store(&id, suggestion("run-1", "Run the tests"), false),
        Stored::Same
    );
    assert_eq!(
        book.current(&id).map(|s| s.text).as_deref(),
        Some("Run the tests")
    );

    let input = event(json!({
        "type": "input.accepted", "inputId": "in-2", "from": {"kind": "user"}, "mode": "followup",
        "text": "next", "clientRequestId": "c-2"
    }));
    assert_eq!(
        book.observe(&id, [&input]),
        Observed {
            cleared: true,
            completed: None
        }
    );
    assert_eq!(book.current(&id), None);
    assert_eq!(book.eligible(&id), None);
    // A late offer for the older run stays out.
    assert_eq!(
        book.store(&id, suggestion("run-1", "Commit it"), true),
        Stored::Refused
    );
}

#[test]
fn a_run_that_did_not_complete_and_plan_mode_leave_nothing_to_follow() {
    let book = SuggestionBook::default();
    let id = ThreadId::new("thr-2");
    book.observe(&id, [&finished("run-1", "completed")]);
    book.store(&id, suggestion("run-1", "Run the tests"), false);
    assert_eq!(
        book.observe(&id, [&finished("run-2", "failed")]),
        Observed {
            cleared: true,
            completed: None
        }
    );
    book.observe(&id, [&finished("run-3", "completed")]);
    let plan = event(json!({ "type": "thread.changed", "interactionMode": "plan" }));
    assert_eq!(book.observe(&id, [&plan]).completed, None);
    assert_eq!(
        book.store(&id, suggestion("run-3", "Ship it"), false),
        Stored::Refused
    );
}

#[test]
fn a_native_suggestion_keeps_the_fallback_out_and_switching_off_clears_every_thread() {
    let book = SuggestionBook::default();
    let (a, b) = (ThreadId::new("thr-a"), ThreadId::new("thr-b"));
    book.observe(&a, [&finished("run-a", "completed")]);
    book.observe(&b, [&finished("run-b", "completed")]);
    assert!(!book.native_stored(&a, &RunId::new("run-a")));
    book.store(&a, suggestion("run-a", "Open a pull request"), true);
    assert!(book.native_stored(&a, &RunId::new("run-a")));
    assert_eq!(book.clear_all(), vec![a.clone()]);
    assert_eq!(book.current(&a), None);
    assert_eq!(book.eligible(&b), None);
}
