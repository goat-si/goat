use std::cell::RefCell;
use std::time::Duration;

use super::*;

fn failure() -> EngineError {
    EngineError::SchemaEnforcement {
        message: "schema".into(),
    }
}

#[test]
fn the_reason_is_recognised_alone_and_inside_an_error_text() {
    assert!(is_schema_enforcement_failure(" schema_enforcement_failed "));
    assert!(!is_schema_enforcement_failure("end_turn"));
    assert!(!is_schema_enforcement_failure(
        "schema_enforcement_failed_v2"
    ));
    for text in [
        "schema_enforcement_failed",
        "Unhandled stop reason: schema_enforcement_failed",
        "did not match a strict schema (schema_enforcement_failed); try again",
        "It was schema_enforcement_failed. Sorry",
        "error \"schema_enforcement_failed\"",
    ] {
        assert!(names_schema_enforcement_failure(text), "{text}");
    }
    for text in [
        "",
        "docs/schema_enforcement_failed.md",
        "my_schema_enforcement_failed",
        "schema_enforcement_failed_test",
        "schema enforcement failed",
    ] {
        assert!(!names_schema_enforcement_failure(text), "{text}");
    }
}

#[test]
fn shown_text_is_continued_and_retries_are_bounded() {
    for used in 0..MAX_SCHEMA_RETRIES {
        assert_eq!(schema_failure_step(used, false), SchemaFailureStep::Retry);
    }
    assert_eq!(
        schema_failure_step(MAX_SCHEMA_RETRIES, false),
        SchemaFailureStep::GiveUp
    );
    assert_eq!(
        schema_failure_step(0, true),
        SchemaFailureStep::ContinueHint
    );
    assert!(schema_failure_message("Pi", true).ends_with("Ask it to continue."));
    assert!(schema_failure_message("Pi", false).ends_with("Send the message again to retry."));
}

#[tokio::test(start_paused = true)]
async fn a_generation_that_keeps_failing_runs_four_times() {
    let seen = RefCell::new(Vec::new());
    let result: Result<(), _> = retry_schema_failures(Duration::from_secs(10), |left| {
        seen.borrow_mut().push(left);
        async {
            tokio::time::advance(Duration::from_secs(1)).await;
            Err(failure())
        }
    })
    .await;
    assert_eq!(result, Err(failure()));
    let secs: Vec<u64> = seen.borrow().iter().map(Duration::as_secs).collect();
    assert_eq!(secs, [10, 9, 8, 7], "each attempt gets what is left");
}

#[tokio::test(start_paused = true)]
async fn the_deadline_ends_the_retries_and_no_attempt_gets_zero_time() {
    let seen = RefCell::new(0);
    let result: Result<(), _> = retry_schema_failures(Duration::from_secs(3), |left| {
        assert!(!left.is_zero());
        *seen.borrow_mut() += 1;
        async {
            tokio::time::advance(Duration::from_secs(2)).await;
            Err(failure())
        }
    })
    .await;
    assert_eq!(result, Err(failure()));
    assert_eq!(*seen.borrow(), 2);
}

#[tokio::test]
async fn success_and_every_other_error_end_at_once() {
    for (first, runs) in [
        (Ok(1), 1),
        (Err(EngineError::Transport("lost".into())), 1),
        (Err(failure()), 2),
    ] {
        let seen = RefCell::new(0);
        let result = retry_schema_failures(Duration::from_secs(10), |_| {
            *seen.borrow_mut() += 1;
            let answer = if *seen.borrow() == 1 {
                first.clone()
            } else {
                Ok(2)
            };
            async { answer }
        })
        .await;
        assert_eq!(*seen.borrow(), runs);
        assert_eq!(
            result.is_ok(),
            first != Err(EngineError::Transport("lost".into()))
        );
    }
}

#[tokio::test]
async fn an_engines_own_retries_use_up_the_same_limit() {
    let failures = std::sync::atomic::AtomicU32::new(0);
    let runs = RefCell::new(0);
    let result: Result<(), _> =
        retry_schema_failures_counting(Duration::from_secs(10), &failures, |_| {
            *runs.borrow_mut() += 1;
            failures.fetch_add(2, std::sync::atomic::Ordering::Relaxed);
            async { Err(failure()) }
        })
        .await;
    assert_eq!(result, Err(failure()));
    assert_eq!(
        *runs.borrow(),
        2,
        "two runs with one own retry each make four attempts"
    );
}
