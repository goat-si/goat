use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::ProjectSecretBinding;

use super::*;
use crate::read_options::{PROCESS_START_BUDGET, ReadFailureCode};

fn binding(key: &str, reference: &str) -> ProjectSecretBinding {
    ProjectSecretBinding {
        key: key.to_owned(),
        reference: reference.to_owned(),
    }
}

fn secrets(env: &[(&str, &str)]) -> ProjectSecrets {
    ProjectSecrets {
        env: env.iter().map(|(k, r)| binding(k, r)).collect(),
        ..ProjectSecrets::default()
    }
}

/// Answers by reference; records each read's options and every forget.
#[derive(Default)]
struct MapReader {
    answers: HashMap<String, Result<String, ReadFailure>>,
    seen: Mutex<Vec<ReadOptions>>,
    forgets: AtomicUsize,
    delay: Option<Duration>,
}

impl MapReader {
    fn with(answers: &[(&str, Result<&str, ReadFailure>)]) -> Self {
        Self {
            answers: answers
                .iter()
                .map(|(r, a)| ((*r).to_owned(), a.clone().map(str::to_owned)))
                .collect(),
            ..Self::default()
        }
    }
}

#[async_trait]
impl ReferenceReader for MapReader {
    async fn read(&self, _reference: &SecretReference) -> Result<SecretValue, ()> {
        unreachable!("project secrets read with options")
    }

    async fn read_with(
        &self,
        reference: &SecretReference,
        options: &ReadOptions,
    ) -> Result<SecretValue, ReadFailure> {
        assert_eq!(reference.provider, PROJECT_SECRET_PROVIDER);
        self.seen.lock().unwrap().push(options.clone());
        if let Some(delay) = self.delay {
            // discipline-allow: test-fixed-sleep the fake reader is slow on the paused tokio clock; the budget under test cuts it
            tokio::time::sleep(delay).await;
        }
        match self.answers.get(&reference.reference) {
            Some(Ok(value)) => Ok(SecretValue::new(value.clone())),
            Some(Err(failure)) => Err(failure.clone()),
            None => Err(ReadFailure::unavailable()),
        }
    }

    fn forget_cached_values(&self) {
        self.forgets.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn validation_accepts_good_secrets_and_names_what_is_wrong() {
    let mut good = secrets(&[
        ("DATABASE_URL", "aws://us-east-1/prod/db#url"),
        ("_token", "op://Private/api/token"),
        ("API_KEY", "op://api/key"),
    ]);
    good.one_password_vault = Some("Team".into());
    good.aws_profile = Some("prod".into());
    good.one_password_account = Some("team.example.com".into());
    validate_project_secrets(&good).unwrap();

    let refused = |s: ProjectSecrets| validate_project_secrets(&s).unwrap_err();
    assert!(
        refused(secrets(&[("API_KEY", "op://api/key")])).contains("API_KEY"),
        "two segments need a default vault"
    );
    for key in [
        "1ABC",
        "A-B",
        "",
        "GOAT2_HOST_TOKEN",
        "ELECTRON_RUN_AS_NODE",
        "A B",
    ] {
        assert!(!is_secret_env_key(key), "{key:?}");
        refused(secrets(&[(key, "op://v/i/f")]));
    }
    assert!(refused(secrets(&[("A", "op://v/i/f"), ("a", "op://v/i/g")])).contains("twice"));
    for reference in ["https://x", "op://v", "aws://us-east-1/--x", "env:HOME"] {
        refused(secrets(&[("A", reference)]));
    }
    let many: Vec<(String, String)> = (0..=MAX_PROJECT_SECRETS)
        .map(|i| (format!("K{i}"), "op://v/i/f".to_owned()))
        .collect();
    let many: Vec<(&str, &str)> = many.iter().map(|(k, r)| (k.as_str(), r.as_str())).collect();
    refused(secrets(&many));
    for (profile, account, vault) in [
        (Some("--x"), None, None),
        (None, Some("--help"), None),
        (None, None, Some("a/b")),
    ] {
        let mut s = secrets(&[]);
        s.aws_profile = profile.map(Into::into);
        s.one_password_account = account.map(Into::into);
        s.one_password_vault = vault.map(Into::into);
        refused(s);
    }
}

#[tokio::test]
async fn a_process_start_reads_every_secret_with_the_project_options() {
    let reader = MapReader::with(&[
        ("op://v/i/a", Ok("value-aaaa")),
        ("aws://us-east-1/b", Ok("value-bbbb")),
    ]);
    let mut project = secrets(&[("A", "op://v/i/a"), ("B", "aws://us-east-1/b")]);
    project.aws_profile = Some("dev".into());
    project.one_password_account = Some("acct".into());
    let env = resolve_project_env(&reader, &project).await.unwrap();
    assert_eq!(
        env.vars().collect::<Vec<_>>(),
        [("A", "value-aaaa"), ("B", "value-bbbb")]
    );
    assert!(!format!("{env:?}").contains("value-"));
    for options in reader.seen.lock().unwrap().iter() {
        assert_eq!(options.budget, ReadBudget::ProcessStart);
        assert_eq!(options.aws_profile.as_deref(), Some("dev"));
        assert_eq!(options.one_password_account.as_deref(), Some("acct"));
    }

    // No secrets, no reads.
    let empty = resolve_project_env(&reader, &secrets(&[])).await.unwrap();
    assert!(empty.is_empty());
    assert_eq!(reader.seen.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn a_start_with_a_failed_secret_is_refused_by_key_without_values() {
    // A row edited outside GOAT (never validated) that names one of GOAT's variables is refused at
    // read time, without a read; the refused name is not echoed by validation either.
    let reader = MapReader::with(&[("op://v/i/a", Ok("value-aaaa-1234"))]);
    let tampered = secrets(&[("GOAT2_HOST_TOKEN", "op://v/i/a")]);
    let refused = resolve_project_env(&reader, &tampered).await.unwrap_err();
    assert_eq!(refused.failures[0].key, "GOAT2_HOST_TOKEN");
    assert!(reader.seen.lock().unwrap().is_empty(), "nothing was read");
    let pasted =
        validate_project_secrets(&secrets(&[("value pasted here", "op://v/i/a")])).unwrap_err();
    assert!(!pasted.contains("pasted"), "{pasted}");
    let token_key = format!("ghp_{}", "a".repeat(36));
    assert!(
        !is_secret_env_key(&token_key),
        "a credential-shaped name is refused"
    );
    assert!(validate_project_secrets(&secrets(&[(&token_key, "op://v/i/a")])).is_err());

    let reader = MapReader::with(&[
        ("op://v/i/a", Ok("value-aaaa-1234")),
        (
            "aws://us-east-1/b",
            Err(ReadFailure::cli_failed(
                "The AWS CLI (aws)",
                "denied near value-aaaa-1234",
            )),
        ),
    ]);
    let refused = resolve_project_env(
        &reader,
        &secrets(&[("A", "op://v/i/a"), ("B", "aws://us-east-1/b")]),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.failures.len(), 1);
    assert_eq!(refused.failures[0].key, "B");
    let shown = refused.to_string();
    assert!(shown.starts_with("Project secrets are not ready on this machine: B (The AWS CLI (aws) failed: denied near"), "{shown}");
    assert!(!shown.contains("value-aaaa-1234"), "{shown}");
}

#[tokio::test(start_paused = true)]
async fn a_start_waits_at_most_3_5_s_for_all_its_secrets() {
    let reader = MapReader {
        delay: Some(Duration::from_secs(30)),
        ..MapReader::with(&[
            ("op://v/i/a", Ok("value-aaaa")),
            ("op://v/i/b", Ok("value-bbbb")),
        ])
    };
    let started = tokio::time::Instant::now();
    let refused = resolve_project_env(
        &reader,
        &secrets(&[("A", "op://v/i/a"), ("B", "op://v/i/b")]),
    )
    .await
    .unwrap_err();
    assert_eq!(
        started.elapsed(),
        PROCESS_START_BUDGET,
        "both read at once, one budget"
    );
    assert_eq!(refused.failures.len(), 2);
    assert!(refused.failures.iter().all(|f| {
        f.error_redacted
            .as_deref()
            .is_some_and(|e| e.contains("3.5 s"))
    }));
}

#[tokio::test]
async fn a_started_process_s_values_are_redacted_while_registered() {
    let reader = MapReader::with(&[("op://v/i/a", Ok("p15-live-canary-value"))]);
    let env = resolve_project_env(&reader, &secrets(&[("A", "op://v/i/a")]))
        .await
        .unwrap();
    let live = env.register_live();
    assert_eq!(live.len(), 1);
    assert_eq!(
        goat2_secret_redaction::redact_text("log: p15-live-canary-value"),
        "log: [REDACTED]"
    );
    drop(live);
    assert_eq!(
        goat2_secret_redaction::redact_text("log: p15-live-canary-value"),
        "log: p15-live-canary-value"
    );

    // A multi-line value (a PEM key, a JSON blob) is redacted line by line, as output is split.
    let reader = MapReader::with(&[(
        "op://v/i/pem",
        Ok("-----BEGIN P15 KEY-----\np15-line-one-of-key\np15-line-two-of-key\n"),
    )]);
    let env = resolve_project_env(&reader, &secrets(&[("PEM", "op://v/i/pem")]))
        .await
        .unwrap();
    let live = env.register_live();
    assert_eq!(
        goat2_secret_redaction::redact_text("> p15-line-two-of-key"),
        "> [REDACTED]"
    );
    drop(live);
    assert_eq!(
        goat2_secret_redaction::redact_text("> p15-line-two-of-key"),
        "> p15-line-two-of-key"
    );
}

// The check payload carries key, source, status and a redacted reason: never a value, even when a
// CLI prints one (or a token) in its error.
#[tokio::test]
async fn a_check_never_returns_a_value_and_reads_fresh() {
    let reader = MapReader::with(&[
        ("op://v/i/a", Ok("check-value-aaaa")),
        (
            "aws://us-east-1/b",
            Err(ReadFailure::cli_failed(
                "The AWS CLI (aws)",
                "denied: check-value-aaaa ghp_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
            )),
        ),
    ]);
    let project = secrets(&[
        ("A", "op://v/i/a"),
        ("B", "aws://us-east-1/b"),
        ("C", "vault://x"),
    ]);
    let checks = check_project_secrets(&reader, &project).await;
    assert_eq!(
        reader.forgets.load(Ordering::SeqCst),
        1,
        "the cache is cleared first"
    );
    assert!(
        reader
            .seen
            .lock()
            .unwrap()
            .iter()
            .all(|o| o.budget == ReadBudget::Interactive)
    );
    let payload = serde_json::to_string(&checks).unwrap();
    assert!(!payload.contains("check-value-aaaa"), "{payload}");
    assert!(!payload.contains("ghp_bbbb"), "{payload}");
    assert_eq!(
        serde_json::to_value(&checks[0]).unwrap(),
        serde_json::json!({"key": "A", "source": "one_password", "status": "ready", "errorRedacted": null})
    );
    assert_eq!(checks[1].source, SecretSource::AwsSecretsManager);
    assert_eq!(checks[1].status, SecretCheckStatus::Failed);
    assert!(
        checks[1]
            .error_redacted
            .as_deref()
            .unwrap()
            .starts_with("The AWS CLI (aws) failed: denied: [REDACTED]")
    );
    assert_eq!(checks[2].source, SecretSource::Unknown);
    assert_eq!(checks[2].status, SecretCheckStatus::Failed);
    assert_eq!(
        reader.seen.lock().unwrap().len(),
        2,
        "an unknown reference is never read"
    );
    let _ = ReadFailureCode::Busy;
}

/// The same promise through real processes: the host's reader running a fake AWS CLI that prints the
/// first secret's value in the second one's error.
#[cfg(unix)]
#[tokio::test]
async fn a_check_through_fake_cli_processes_never_returns_a_value() {
    use crate::aws_secrets_manager::AwsSecretsManagerReader;
    use crate::host_reader::HostReferenceReader;
    use crate::one_password::OnePasswordReader;

    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("aws.sh");
    std::fs::write(
        &script,
        r#"case "$4" in
  --secret-id=a) printf '%s' '{"Name":"a","SecretString":"{\"pw\":\"cli-s3cret-aaaa\"}"}' ;;
  *) printf 'An error occurred (AccessDenied): saw cli-s3cret-aaaa\n' >&2; exit 254 ;;
esac"#,
    )
    .unwrap();
    let aws = AwsSecretsManagerReader::with_script(HashMap::new(), &script);
    let reader = HostReferenceReader::new(OnePasswordReader::new(HashMap::new()), aws);
    let checks = check_project_secrets(
        &reader,
        &secrets(&[("A", "aws://us-east-1/a#pw"), ("B", "aws://us-east-1/b")]),
    )
    .await;
    let payload = serde_json::to_string(&checks).unwrap();
    assert!(!payload.contains("cli-s3cret-aaaa"), "{payload}");
    assert_eq!(checks[0].status, SecretCheckStatus::Ready);
    assert_eq!(checks[1].status, SecretCheckStatus::Failed);
    assert!(payload.contains("AccessDenied"), "{payload}");
}
