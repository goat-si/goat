use super::*;
#[test]
fn classifies_positive_evidence_and_keeps_messages_secret_free() {
    for (e, c) in [
        ("not logged in token=secret", FailureClass::Auth),
        ("HTTP 429 secret", FailureClass::UsageLimit),
        ("out of free requests", FailureClass::UsageLimit),
        ("unexpected secret", FailureClass::Provider),
    ] {
        let result = ResultEvent {
            is_error: true,
            error: Some(e.into()),
            ..Default::default()
        };
        let f = classify(Some(&result), None, Some(1), "").unwrap();
        assert_eq!(f.class, c);
        assert!(!f.message.contains("secret"));
    }
    assert_eq!(
        classify(None, None, Some(2), "").unwrap().class,
        FailureClass::Transport
    );
    assert_eq!(
        classify(Some(&ResultEvent::default()), None, Some(0), ""),
        None
    );
    assert_eq!(classify(None, None, Some(0), ""), None);
}
