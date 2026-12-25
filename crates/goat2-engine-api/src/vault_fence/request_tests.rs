use super::*;

fn request() -> FenceRequest {
    FenceRequest::new(
        "/opt/goat/goat2-sandbox-exec",
        &b"{\"hidden\":\"/home/me/.goat2\"}"[..],
    )
}

fn failed(code: &str) -> Option<FenceOutcome> {
    Some(FenceOutcome::Failed { code: code.into() })
}

/// An attempt whose launcher said exec.
fn started() -> FenceRequest {
    let attempt = request();
    attempt.claim().unwrap();
    attempt.launcher_said_exec();
    attempt
}

#[test]
fn exec_alone_confirms_nothing_and_a_handshake_alone_neither() {
    let attempt = started();
    assert_eq!(
        attempt.outcome(),
        None,
        "exec only means it was about to start"
    );
    attempt.record_confirmed().unwrap();
    assert_eq!(attempt.outcome(), Some(FenceOutcome::Confirmed));
    attempt.record_confirmed().unwrap();

    // An engine that talks to a program no launcher started has no fence, whatever the program says.
    let never_started = request();
    let error = never_started.record_confirmed().unwrap_err();
    assert_eq!(error.failure, FenceFailure::NotConfirmed);
    assert_eq!(never_started.outcome(), failed("not_confirmed"));
}

#[test]
fn a_failure_stays() {
    let attempt = started();
    attempt.record_confirmed().unwrap();
    attempt.record_failed("agent_replaced");
    attempt.record_failed("later");
    assert_eq!(attempt.outcome(), failed("agent_replaced"));
    assert!(attempt.record_confirmed().is_err());
    assert_eq!(attempt.outcome(), failed("agent_replaced"));
}

#[test]
fn one_request_is_one_start_and_attempts_do_not_share_it() {
    let session = request();
    let first = session.attempt();
    let second = session.attempt();
    first.claim().unwrap();
    assert_eq!(
        first.claim().unwrap_err().failure,
        FenceFailure::AlreadyUsed
    );
    first.record_failed("kernel_too_old");
    second.claim().unwrap();
    second.launcher_said_exec();
    second.record_confirmed().unwrap();
    assert_eq!(first.outcome(), failed("kernel_too_old"));
    assert_eq!(second.outcome(), Some(FenceOutcome::Confirmed));
    assert_eq!(
        session.outcome(),
        None,
        "the session has not said which attempt serves it"
    );
    assert_eq!(second.clone().outcome(), Some(FenceOutcome::Confirmed));
}

#[test]
fn a_session_takes_over_only_a_confirmed_attempt_of_its_own_fence() {
    let session = request();
    let winner = started();
    winner.record_confirmed().unwrap();
    session.adopt(&winner).unwrap();
    assert_eq!(session.outcome(), Some(FenceOutcome::Confirmed));

    // The program of a running session is replaced and the new one does not confirm.
    assert!(session.adopt(&started()).is_err());
    assert_eq!(session.outcome(), failed("not_confirmed"));
    assert!(
        session.adopt(&winner).is_err(),
        "a failed session stays failed"
    );
    assert_eq!(session.outcome(), failed("not_confirmed"));

    let other = FenceRequest::new("/opt/goat/goat2-sandbox-exec", &b"{}"[..]);
    assert!(other.adopt(&winner).is_err(), "another policy");
    assert_eq!(other.outcome(), failed("not_confirmed"));
}

#[test]
fn equality_leaves_out_the_outcome_and_debug_names_no_path() {
    let first = request();
    first.record_failed("kernel_too_old");
    assert_eq!(first, request());
    assert_ne!(
        first,
        FenceRequest::new("/opt/other", &b"{\"hidden\":\"/home/me/.goat2\"}"[..])
    );
    assert_ne!(
        first,
        FenceRequest::new("/opt/goat/goat2-sandbox-exec", &b"{}"[..])
    );
    let debug = format!("{first:?}");
    assert!(!debug.contains('/') && !debug.contains("hidden"), "{debug}");
    assert!(debug.contains("kernel_too_old"), "{debug}");
}

#[cfg(unix)]
#[test]
fn a_compiled_profile_goes_after_the_policy_and_is_no_other_fence() {
    let plain = FenceRequest::new("/opt/goat/launcher", *b"policy");
    assert_eq!(plain.message(), b"6\npolicy");
    assert!(!plain.has_compiled_profile());
    let compiled = plain
        .clone()
        .with_compiled_profile(Some(Arc::from(*b"a profile")));
    for request in [
        &compiled,
        &compiled.attempt(),
        &compiled.clone().watched().0,
    ] {
        assert!(request.has_compiled_profile());
        assert_eq!(request.message(), b"6\npolicy9\na profile");
        assert_eq!(*request, plain);
    }
}
