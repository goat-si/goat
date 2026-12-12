use super::*;
// The fake AWS CLI tests (`mod cli`) are Unix only, and so are the imports and helpers only they use: on Windows they
// were unused and Windows cross-lint (-D warnings) refused the file.
#[cfg(unix)]
use {
    crate::read_options::ReadBudget,
    std::path::{Path, PathBuf},
    std::time::Instant,
};

#[cfg(unix)]
fn reference(provider: &str, value: &str) -> SecretReference {
    SecretReference {
        provider: provider.to_owned(),
        reference: value.to_owned(),
    }
}

#[cfg(unix)]
fn options(profile: Option<&str>) -> ReadOptions {
    ReadOptions {
        budget: ReadBudget::ProcessStart,
        aws_profile: profile.map(str::to_owned),
        ..ReadOptions::default()
    }
}

#[test]
fn parses_region_secret_id_and_json_key() {
    let parsed = parse_aws_reference("aws://us-east-1/prod/db#password").unwrap();
    assert_eq!(parsed.region, "us-east-1");
    assert_eq!(parsed.secret_id, "prod/db");
    assert_eq!(parsed.json_key.as_deref(), Some("password"));
    assert!(
        !format!("{parsed:?}").contains("prod/db"),
        "Debug shows the region only"
    );
    for good in [
        "aws://eu-central-1/app_key",
        "aws://us-gov-west-1/a+b=c.d@e-f",
        "aws://ap-southeast-2/arn:aws:secretsmanager:ap-southeast-2:123456789012:secret:db-AbCdEf",
        "aws://us-east-1/svc/api#nested.key",
    ] {
        assert!(is_aws_reference(good), "{good}");
    }
}

// Injection refusal: nothing that could become an option, a second argument or shell syntax gets
// past the parser, so no process ever starts with it.
#[test]
fn refuses_references_that_could_inject_flags_or_shell() {
    for bad in [
        "op://vault/item/field",
        "aws://us-east-1",
        "aws://us-east-1/",
        "aws://US-EAST-1/x",
        "aws://us-east/x",
        "aws://../x",
        "aws://us-east-1/--profile=evil",
        "aws://us-east-1/-x",
        "aws://us-east-1/a b",
        "aws://us-east-1/a\n--debug",
        "aws://us-east-1/$(id)",
        "aws://us-east-1/a;rm",
        "aws://us-east-1/`id`",
        "aws://us-east-1/x#",
        "aws://us-east-1/x#a b",
        "aws://us-east-1/x#a#b",
        "aws://us-east-1/arn:aws:secretsmanager:us-east-1:123:secret:x",
    ] {
        assert!(!is_aws_reference(bad), "{bad:?} was accepted");
    }
    let long = format!("aws://us-east-1/{}", "a".repeat(1020));
    assert!(!is_aws_reference(&long));
    for bad in ["-p", "a b", "", "x;y", &"p".repeat(65)] {
        assert!(!is_aws_profile(bad), "{bad:?}");
    }
    assert!(is_aws_profile("prod-admin.eu_1"));
}

#[test]
fn each_part_is_one_flag_value_argument() {
    let parsed = parse_aws_reference("aws://us-east-1/prod/db#password").unwrap();
    assert_eq!(
        aws_cli_args(&parsed, Some("dev")),
        [
            "secretsmanager",
            "get-secret-value",
            "--region=us-east-1",
            "--secret-id=prod/db",
            "--output=json",
            "--profile=dev"
        ]
    );
    assert_eq!(aws_cli_args(&parsed, None).len(), 5);
    assert_eq!(AWS_READ_TIMEOUT, Duration::from_millis(3_500));
    assert_eq!(
        AwsSecretsManagerReader::new(HashMap::new()).timeout(),
        AWS_READ_TIMEOUT
    );
}

#[test]
fn json_fields_are_picked_out_or_refused() {
    let found = |json: &str, key: &str| json_field(json, key).map(|v| v.expose().to_owned());
    assert_eq!(
        found(r#"{"user":"app","password":"pw-1"}"#, "password").unwrap(),
        "pw-1"
    );
    assert_eq!(
        found(r#"{"port":5432,"tls":true}"#, "port").unwrap(),
        "5432"
    );
    assert_eq!(found(r#"{"tls":true}"#, "tls").unwrap(), "true");
    assert_eq!(
        found(r#"{"a":1}"#, "b").unwrap_err().code,
        ReadFailureCode::KeyMissing
    );
    assert_eq!(
        found(r#"{"a":{"b":1}}"#, "a").unwrap_err().code,
        ReadFailureCode::NotText
    );
    assert_eq!(
        found(r#"{"a":null}"#, "a").unwrap_err().code,
        ReadFailureCode::NotText
    );
    assert_eq!(
        found("plain-text", "a").unwrap_err().code,
        ReadFailureCode::KeyMissing
    );
    assert!(
        found(r#"{"a":"1","a":"2"}"#, "a").is_err(),
        "a key given twice is refused"
    );
    assert_eq!(
        secret_string(br#"{"Name":"x","SecretBinary":"AAEC"}"#)
            .unwrap_err()
            .code,
        ReadFailureCode::NotText
    );
}

#[test]
fn loads_aws_providers_and_skips_invalid_ones() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("secret-providers.json"),
        serde_json::json!({
            "aws-prod": { "kind": "aws_secrets_manager", "config": { "profile": "prod" } },
            "aws-default": { "kind": "aws_secrets_manager" },
            "bad-profile": { "kind": "aws_secrets_manager", "config": { "profile": "--debug" } },
            "1password": { "kind": "one_password", "config": { "account": "team" } }
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(
        load_profiles_from_data_dir(dir.path()),
        HashMap::from([
            ("aws-prod".to_owned(), Some("prod".to_owned())),
            ("aws-default".to_owned(), None),
        ])
    );
}

/// Fake AWS CLIs: shell scripts run as `sh <script>`, each recording its arguments.
#[cfg(unix)]
mod cli {
    use super::*;

    const ANSWER: &str = r#"{"ARN":"arn:aws:secretsmanager:us-east-1:123456789012:secret:db-AbCdEf","Name":"db","SecretString":"plain-s3cret-value","VersionId":"v1"}"#;

    pub(super) fn script(dir: &Path, body: &str) -> PathBuf {
        let path = dir.join("aws.sh");
        let d = dir.display();
        std::fs::write(
            &path,
            format!("printf '%s\\n' \"$@\" > '{d}/args'\nprintf '%s|%s' \"$AWS_PAGER\" \"$AWS_CLI_AUTO_PROMPT\" > '{d}/env'\n{body}\n"),
        )
        .unwrap();
        path
    }

    pub(super) fn args(dir: &Path) -> Vec<String> {
        std::fs::read_to_string(dir.join("args"))
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn reader(dir: &Path, body: &str) -> AwsSecretsManagerReader {
        AwsSecretsManagerReader::with_script(HashMap::new(), &script(dir, body))
    }

    #[tokio::test]
    async fn reads_a_plain_secret_with_the_profile_and_no_pager_or_prompt() {
        let dir = tempfile::tempdir().unwrap();
        let reader = reader(dir.path(), &format!("printf '%s' '{ANSWER}'"));
        let value = reader
            .read_with(
                &reference("project", "aws://us-east-1/db"),
                &options(Some("dev")),
            )
            .await
            .unwrap();
        assert_eq!(value.expose(), "plain-s3cret-value");
        assert_eq!(
            args(dir.path()),
            [
                "secretsmanager",
                "get-secret-value",
                "--region=us-east-1",
                "--secret-id=db",
                "--output=json",
                "--profile=dev"
            ]
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("env")).unwrap(),
            "|off"
        );
    }

    #[tokio::test]
    async fn extracts_a_json_key() {
        let dir = tempfile::tempdir().unwrap();
        let answer =
            r#"{"Name":"db","SecretString":"{\"username\":\"app\",\"password\":\"pw-123456\"}"}"#;
        let reader = reader(dir.path(), &format!("printf '%s' '{answer}'"));
        let read = |key: &'static str| {
            let reader = &reader;
            async move {
                reader
                    .read_with(
                        &reference("project", &format!("aws://us-east-1/db#{key}")),
                        &options(None),
                    )
                    .await
            }
        };
        assert_eq!(read("password").await.unwrap().expose(), "pw-123456");
        assert_eq!(
            read("missing").await.unwrap_err().code,
            ReadFailureCode::KeyMissing
        );
    }

    #[tokio::test]
    async fn a_cli_error_comes_back_as_its_redacted_last_line() {
        let dir = tempfile::tempdir().unwrap();
        let reader = reader(
            dir.path(),
            "printf '\\nAn error occurred (AccessDeniedException) when calling the GetSecretValue operation: denied; token ghp_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\\n' >&2; exit 254",
        );
        let failure = reader
            .read_with(&reference("project", "aws://us-east-1/db"), &options(None))
            .await
            .unwrap_err();
        assert_eq!(failure.code, ReadFailureCode::CliFailed);
        assert!(
            failure
                .message
                .starts_with("The AWS CLI (aws) failed: An error occurred (AccessDeniedException)"),
            "{}",
            failure.message
        );
        assert!(!failure.message.contains("ghp_aaaa"), "{}", failure.message);
    }

    #[tokio::test]
    async fn more_than_1_mib_of_output_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let reader = reader(dir.path(), "head -c 1048577 /dev/zero");
        let failure = reader
            .read_with(&reference("project", "aws://us-east-1/db"), &options(None))
            .await
            .unwrap_err();
        assert_eq!(failure.code, ReadFailureCode::TooLarge);
    }

    #[tokio::test]
    async fn a_missing_cli_and_an_invalid_profile_never_start_a_process() {
        let missing =
            AwsSecretsManagerReader::with_program(HashMap::new(), "/nonexistent/goat2-aws");
        let failure = missing
            .read_with(&reference("project", "aws://us-east-1/db"), &options(None))
            .await
            .unwrap_err();
        assert_eq!(failure.code, ReadFailureCode::CliMissing);
        assert_eq!(
            failure.message,
            "The AWS CLI (aws) is not installed on this machine."
        );

        let dir = tempfile::tempdir().unwrap();
        let reader = reader(dir.path(), "printf x");
        for (value, profile) in [
            ("aws://us-east-1/--debug", None),
            ("aws://us-east-1/db", Some("--debug")),
        ] {
            assert_eq!(
                reader
                    .read_with(&reference("project", value), &options(profile))
                    .await
                    .unwrap_err()
                    .code,
                ReadFailureCode::InvalidReference
            );
        }
        assert!(!dir.path().join("args").exists(), "the fake CLI never ran");
    }

    #[tokio::test]
    async fn providers_choose_the_profile_and_unknown_ones_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let reader = AwsSecretsManagerReader::with_script(
            HashMap::from([("aws-prod".to_owned(), Some("prod".to_owned()))]),
            &script(dir.path(), &format!("printf '%s' '{ANSWER}'")),
        );
        assert!(
            reader
                .read(&reference("aws-prod", "aws://us-east-1/db"))
                .await
                .is_ok()
        );
        assert_eq!(args(dir.path()).last().unwrap(), "--profile=prod");
        assert!(
            reader
                .read(&reference("aws", "aws://us-east-1/db"))
                .await
                .is_ok()
        );
        assert_eq!(args(dir.path()).last().unwrap(), "--output=json");
        std::fs::remove_file(dir.path().join("args")).unwrap();
        assert!(
            reader
                .read(&reference("other", "aws://us-east-1/db"))
                .await
                .is_err()
        );
        assert!(
            !dir.path().join("args").exists(),
            "an unknown provider starts nothing"
        );
    }

    // The read gate: with every place taken, a direct read waits and runs nothing; it runs once a
    // place frees.
    #[tokio::test]
    async fn direct_reads_wait_for_the_gate() {
        let dir = tempfile::tempdir().unwrap();
        let gate = Arc::new(ReadAdmission::new());
        let reader = AwsSecretsManagerReader::with_script(
            HashMap::new(),
            &script(dir.path(), &format!("printf '%s' '{ANSWER}'")),
        )
        .with_admission(gate.clone());
        let mut held = Vec::new();
        for _ in 0..8 {
            held.push(gate.enter().await.unwrap());
        }
        let reference = reference("project", "aws://us-east-1/db");
        let options = options(None);
        let read = reader.read_with(&reference, &options);
        tokio::pin!(read);
        assert!(
            tokio::time::timeout(Duration::from_millis(300), &mut read)
                .await
                .is_err(),
            "the read waits for a place"
        );
        assert!(
            !dir.path().join("args").exists(),
            "nothing ran while it waited"
        );
        held.pop();
        assert_eq!(read.await.unwrap().expose(), "plain-s3cret-value");
    }

    /// Waits (bounded, 10 s) for a file the fake writes once it runs.
    async fn written(path: &Path) -> String {
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(10) {
            if let Ok(text) = std::fs::read_to_string(path)
                && text.ends_with('\n')
            {
                return text.trim().to_owned();
            }
            // discipline-allow: test-fixed-sleep poll step of a bounded wait (10 s) for a state the child or host reports, never a fixed-sleep read
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the fake CLI did not start within 10 s");
    }

    fn alive(pid: &str) -> bool {
        let out = std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", pid])
            .output()
            .unwrap();
        let stat = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        !stat.is_empty() && !stat.starts_with('Z')
    }

    // The 3.5 s deadline, armed only after the fake proved it runs (AGENTS.md fake-child rule): the
    // read ends at 3.5 s, not before, and the fake is gone afterwards.
    #[tokio::test]
    async fn a_hanging_cli_is_ended_at_3_5_s() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().display();
        let fake = script(dir.path(), &format!("echo $$ > '{d}/pid'; exec sleep 30"));
        let parsed = parse_aws_reference("aws://us-east-1/db").unwrap();
        let mut args = vec![fake.to_str().unwrap().to_owned()];
        args.extend(aws_cli_args(&parsed, None));
        let child = Contained::spawn_with("sh", &args, &CLI_ENV, true).unwrap();
        let pid = written(&dir.path().join("pid")).await;
        assert!(alive(&pid));
        let started = Instant::now();
        let ended = child
            .finish_capturing(AWS_READ_TIMEOUT, MAX_OUTPUT_BYTES)
            .await;
        let took = started.elapsed();
        assert_eq!(
            ended.unwrap_err(),
            crate::one_password::RunFailure::TimedOut
        );
        assert!(took >= AWS_READ_TIMEOUT, "ended after {took:?}");
        assert!(
            took < AWS_READ_TIMEOUT + Duration::from_secs(3),
            "ended after {took:?}"
        );
        let gone = Instant::now();
        while alive(&pid) && gone.elapsed() < Duration::from_secs(10) {
            // discipline-allow: test-fixed-sleep poll step of a bounded wait (10 s) for a state the child or host reports, never a fixed-sleep read
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(!alive(&pid), "the fake CLI {pid} was ended");

        // Through the reader: the same deadline, reported without a value.
        let reader = reader(dir.path(), "exec sleep 30");
        let failure = reader
            .read_with(&reference("project", "aws://us-east-1/db"), &options(None))
            .await
            .unwrap_err();
        assert_eq!(failure.code, ReadFailureCode::TimedOut);
        assert_eq!(
            failure.message,
            "The AWS CLI (aws) did not answer within 3.5 s."
        );
    }
}
