use super::{OutcomeKind, outcome_sentence};

#[test]
fn outcome_sentence_v1_messages() {
    assert_eq!(
        outcome_sentence(OutcomeKind::Refused, None),
        "Nothing was sent."
    );
    assert_eq!(
        outcome_sentence(OutcomeKind::UnknownOutcome, None),
        "It may have taken effect; get the state before retrying, and do not resend."
    );
    assert_eq!(
        outcome_sentence(OutcomeKind::PausedUnsent, Some(" Slack ")),
        "The person worked in Slack and GOAT paused, so nothing was sent."
    );
    assert_eq!(
        outcome_sentence(OutcomeKind::PausedDispatched, Some(" ")),
        "The person worked in the app and GOAT paused. It may have taken effect; get the state before retrying, and do not resend."
    );
}
