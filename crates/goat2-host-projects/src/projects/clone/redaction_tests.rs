use super::{
    classify_git_clone_failure, is_git_filter_progress_line, parse_git_clone_progress_line,
    redact_remote_url, redact_url_credentials,
};
use goat2_contracts::{ProjectCloneFailureReason as Reason, ProjectCloneStage as Stage};

#[test]
fn progress_lines_follow_git_stages_and_trim_done() {
    for (line, stage) in [
        ("remote: Enumerating objects: 2, done.", Stage::Counting),
        (
            "Receiving objects: 101% (2/2), 1 MiB | 1 MiB/s, done.",
            Stage::Receiving,
        ),
        ("Resolving deltas: 50% (1/2)", Stage::Resolving),
        ("Filtering content: 10% (1/10)", Stage::Checkout),
    ] {
        assert_eq!(parse_git_clone_progress_line(line).unwrap().stage, stage);
    }
    let progress =
        parse_git_clone_progress_line("Receiving objects: 101% (2/2), 1 MiB | 1 MiB/s, done.")
            .unwrap();
    assert_eq!(progress.percent, Some(100));
    assert_eq!(progress.detail.as_deref(), Some("1 MiB | 1 MiB/s"));
    assert!(is_git_filter_progress_line(" Filtering content: 1%"));
    assert!(parse_git_clone_progress_line("remote: unrelated").is_none());
}

#[test]
fn classification_ignores_remote_hook_diagnostics() {
    for (text, reason) in [
        ("fatal: Authentication failed", Reason::AuthenticationFailed),
        ("Host key verification failed", Reason::HostKeyUnverified),
        (
            "fatal: Could not read from remote repository",
            Reason::RemoteUnreachable,
        ),
        (
            "fatal: destination path 'x' already exists",
            Reason::PathAlreadyExists,
        ),
        ("remote: fatal: Authentication failed", Reason::CloneFailed),
    ] {
        assert_eq!(classify_git_clone_failure(text), reason);
    }
}

#[test]
fn redact_url_credentials_applies_shared_ruleset_alongside_url_stripping() {
    assert_eq!(
        redact_url_credentials("Authorization: Bearer secret-token-12345"),
        "Authorization: [REDACTED]"
    );
    assert_eq!(
        redact_url_credentials("remote: Authorization: Bearer secret-token-12345"),
        "remote: Authorization: Bearer [REDACTED]"
    );
    assert_eq!(
        redact_url_credentials(
            "fatal: token ghp_0123456789abcdefghij on 'https://u:p@h.com/o/r?t=1'"
        ),
        "fatal: token [REDACTED] on 'https://h.com/o/r"
    );
    assert_eq!(
        redact_url_credentials("helper --auth-token=secret123456 failed"),
        "helper --auth-token=[REDACTED] failed"
    );
    // Benign repository names (e.g. `sk-learn-...`) are never mangled by `redact_remote_url`.
    assert_eq!(
        redact_remote_url("https://u:p@github.com/o/sk-learn-something-long.git?token=secret"),
        "https://github.com/o/sk-learn-something-long.git"
    );
    assert_eq!(
        redact_remote_url("https://github.com/o/r.git"),
        "https://github.com/o/r.git"
    );
    assert_eq!(
        redact_remote_url("git@github.com:o/r.git"),
        "git@github.com:o/r.git"
    );
}
