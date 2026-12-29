use super::*;

#[test]
fn a_reported_run_is_settled_and_only_a_completed_run_end_waits() {
    use RunEndDecision::*;
    let completed = RunOutcome::Completed;
    assert_eq!(decide_run_end(&completed, false, false), Deliver);
    assert_eq!(decide_run_end(&completed, false, true), Hold);
    for outcome in [
        RunOutcome::Failed,
        RunOutcome::Interrupted,
        RunOutcome::KnownUnknown,
    ] {
        for busy in [false, true] {
            assert_eq!(decide_run_end(&outcome, false, busy), Deliver);
        }
    }
    for outcome in [
        completed,
        RunOutcome::Failed,
        RunOutcome::Interrupted,
        RunOutcome::KnownUnknown,
    ] {
        for busy in [false, true] {
            assert_eq!(decide_run_end(&outcome, true, busy), Settled);
        }
    }
}

#[test]
fn only_completed_and_failed_reports_are_terminal() {
    assert!(is_terminal_report(OriginReportStatus::Completed));
    assert!(is_terminal_report(OriginReportStatus::Failed));
    assert!(!is_terminal_report(OriginReportStatus::Progress));
    assert!(!is_terminal_report(OriginReportStatus::NeedsInput));
}

#[test]
fn local_wake_refusal_classification_separates_settled_permanent_and_transient() {
    use super::super::completion::{LocalWakeOutcome, classify_local_wake_refusal};
    use crate::api::{Reason, Refusal};

    // Launcher gone or ThreadNotFound => Settled.
    assert_eq!(
        classify_local_wake_refusal(&Refusal::new(Reason::Internal, "stopped"), true),
        LocalWakeOutcome::Settled
    );
    assert_eq!(
        classify_local_wake_refusal(&Refusal::new(Reason::ThreadNotFound, "deleted"), false),
        LocalWakeOutcome::Settled
    );

    // Permanent refusals => quarantined so completion_seq never freezes.
    for refusal in [
        Refusal::new(Reason::NotAllowed, "stopped by person"),
        Refusal::passing(Reason::PayloadTooLarge, "> 64 KB"),
        Refusal::passing(Reason::InvalidRequest, "bad line"),
        Refusal::new(Reason::CapabilityDenied, "denied"),
        Refusal::new(Reason::RuntimeModeEscalationDenied, "mode"),
        Refusal::new(Reason::UnknownOutcome, "unknown"),
    ] {
        assert_eq!(
            classify_local_wake_refusal(&refusal, false),
            LocalWakeOutcome::PermanentRefusal,
            "{refusal:?}"
        );
    }

    // Transient refusals => backoff and retry without losing last_seq/completion_seq.
    for refusal in [
        Refusal::new(Reason::Internal, "actor stopped"),
        Refusal::passing(Reason::RestartRequired, "fenced"),
        Refusal::passing(Reason::BrainFenced, "permit ran out"),
        Refusal::new(Reason::NotAvailable, "held"),
        Refusal::new(Reason::WorkspaceNotResponding, "disk stall"),
        Refusal::passing(Reason::NotAllowed, "TUI holds thread"),
    ] {
        assert_eq!(
            classify_local_wake_refusal(&refusal, false),
            LocalWakeOutcome::TransientRefusal,
            "{refusal:?}"
        );
    }
}
