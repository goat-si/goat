use super::{LineState, redact_log_line, setup_command_preview};
use crate::worktree::prep_log::PreparationLog;

#[test]
fn scoped_npm_and_docker_global_options_mask_preview_and_trace() {
    for (command, secret) in [
        ("npm config set '//registry.example/:_authToken' synthetic-npm-canary", "synthetic-npm-canary"),
        ("npm config set --location=project '//registry.example/:_authToken' synthetic-npm-canary", "synthetic-npm-canary"),
        ("docker --context test login -p synthetic-docker-canary registry.example", "synthetic-docker-canary"),
    ] {
        let preview = setup_command_preview(command);
        assert!(!preview.contains(secret));
        assert!(preview.contains("***"));
        let mut log = PreparationLog::new();
        log.append(&format!("+ {command}"));
        assert!(!log.render().unwrap().contains(secret));
    }
    assert_eq!(setup_command_preview("docker --context test ps"), "docker --context test ps");
    assert_eq!(setup_command_preview("npm config set color always"), "npm config set color always");
}

#[test]
fn unquoted_trace_credential_fails_closed_across_lines_and_persistence() {
    for name in ["AWS_SECRET_ACCESS_KEY", "MYSQL_PWD", "REDISCLI_AUTH"] {
        let mut first = LineState::default();
        let mut log = PreparationLog::new();
        for line in [format!("+ {name}=synthetic-first"), "synthetic-second".to_owned(), "ordinary output".to_owned()] {
            let redacted = redact_log_line(&line, &mut first);
            log.append(&redacted);
        }
        let persisted = log.render().unwrap();
        assert!(!persisted.contains("synthetic-first"));
        assert!(!persisted.contains("synthetic-second"));
    }
}
