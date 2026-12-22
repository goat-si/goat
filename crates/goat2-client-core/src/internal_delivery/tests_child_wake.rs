//! Child wakes keep the child's title and outcome (IA1-07).

use super::*;

const FINISHED: &str = "[child thread thr_child \"Fix the build\" finished: failed]\nThe linker ran out of memory.\nLog: /tmp/x";
const PREPARATION_FAILED: &str = "[child thread thr_child \"Fix the build\" workspace preparation failed]\nThe base branch is gone.";

fn classify(text: &str, created_by: Option<&str>) -> InternalDeliveryClassification {
    classify_internal_delivery(&InternalDeliveryInput {
        text: text.to_owned(),
        created_by: created_by.map(str::to_owned),
        ..Default::default()
    })
    .expect("a child wake is an internal delivery")
}

#[test]
fn child_wake_keeps_title_and_outcome_for_every_creator() {
    for created_by in [None, Some("system"), Some("agent")] {
        let wake = classify(FINISHED, created_by);
        assert_eq!(wake.kind, InternalDeliveryKind::CrossThread);
        assert_eq!(wake.sender_label.as_deref(), Some("Fix the build"));
        assert_eq!(wake.sender_thread_id.as_deref(), Some("thr_child"));
        assert_eq!(wake.summary, "Delegated task \"Fix the build\" failed");
        assert_eq!(wake.body, "The linker ran out of memory.\nLog: /tmp/x");
    }
}

#[test]
fn workspace_preparation_failure_is_a_child_wake() {
    for created_by in [None, Some("system")] {
        let wake = classify(PREPARATION_FAILED, created_by);
        assert_eq!(wake.kind, InternalDeliveryKind::CrossThread);
        assert_eq!(wake.sender_label.as_deref(), Some("Fix the build"));
        assert_eq!(wake.sender_thread_id.as_deref(), Some("thr_child"));
        assert_eq!(
            wake.summary,
            "Delegated task \"Fix the build\" failed: workspace preparation failed"
        );
        assert_eq!(wake.body, "The base branch is gone.");
    }
    let header = parse_child_completion_wake_header(PREPARATION_FAILED).expect("header");
    assert_eq!(header.child_thread_id, "thr_child");
    assert_eq!(header.title, "Fix the build");
    assert_eq!(header.status, "failed");
}

#[test]
fn child_wake_title_survives_arrows_and_quotes() {
    let arrow = classify("[child thread t1 \"A → B\" finished: completed]\nok", None);
    assert_eq!(arrow.sender_label.as_deref(), Some("A → B"));
    let quoted = classify(
        "[child thread t1 \"Say \"hi\" finished: x\" workspace preparation failed]\nno",
        None,
    );
    assert_eq!(
        quoted.sender_label.as_deref(),
        Some("Say \"hi\" finished: x")
    );
}

#[test]
fn child_wake_without_title_or_body_falls_back() {
    let wake = classify(
        "[child thread thr_12345678 \"\" finished: interrupted_by_restart]",
        None,
    );
    let short = short_thread_id_label("thr_12345678");
    assert_eq!(wake.sender_label.as_deref(), Some(short.as_str()));
    assert_eq!(wake.summary, format!("Delegated task \"{short}\" stopped"));
    assert_eq!(wake.body, wake.summary);
}

#[test]
fn text_that_only_mentions_a_header_is_not_a_wake() {
    for text in [
        "Why did [child thread t1 \"A\" workspace preparation failed] happen?",
        "[child thread t1 workspace preparation failed]",
        "[child thread  \"A\" workspace preparation failed]",
    ] {
        assert!(parse_child_completion_wake_header(text).is_none(), "{text}");
    }
}
