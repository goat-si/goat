use super::*;
use crate::providers::usage_ledger::{
    TokenCounts, UsageEvent, UsageLedger, UsageLedgerConfig, UsageProvider,
};

fn now() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-12-24T12:00:00Z")
        .unwrap()
        .with_timezone(&Utc)
}

/// A data folder whose ledger the host's own code wrote.
fn ledger(model: &str) -> tempfile::TempDir {
    let data = tempfile::tempdir().unwrap();
    let config = UsageLedgerConfig::new(data.path().join("none"), Some(data.path().to_owned()));
    let mut ledger = UsageLedger::open(config);
    for input in [1_000, 2_345] {
        ledger.record_event(UsageEvent {
            provider: UsageProvider::Claude,
            model: model.into(),
            session_id: "session-canary".into(),
            dedup_key: Some(format!("key-canary-{input}")),
            timestamp: Some(now() - chrono::Duration::days(2)),
            tokens: TokenCounts {
                input_tokens: input,
                ..Default::default()
            },
            reported_cost_usd: Some(0.1),
            accepted: true,
            credential_header_id: None,
        });
    }
    data
}

fn made(data: &Path) -> Value {
    let output = create(data, &UsageLedgerWindow::Week7d, now(), true);
    assert_eq!(output.exit_code, EXIT_OK, "{output:?}");
    serde_json::from_str(&output.stdout).unwrap()
}

fn check(text: &str) -> CliOutput {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("receipt.json");
    std::fs::write(&file, text).unwrap();
    verify(&file, true)
}

#[test]
fn a_saved_receipt_checks_and_a_changed_one_does_not() {
    let data = ledger("claude-opus-4-6");
    let receipt = made(data.path());
    assert_eq!(receipt["status"], "ok");
    assert_eq!(receipt["totals"]["inputTokens"], 3_345);
    assert_eq!(receipt["totals"]["costMicroUsd"], 200_000);
    assert_eq!(receipt["models"][0]["model"], "claude-opus-4-6");
    assert_eq!(check(&receipt.to_string()).exit_code, EXIT_OK);
    assert_eq!(
        check(&serde_json::to_string_pretty(&receipt).unwrap()).exit_code,
        EXIT_OK
    );
    for change in [
        |r: &mut Value| r["totals"]["inputTokens"] = json!(3_346),
        |r: &mut Value| r["window"] = json!("30d"),
        |r: &mut Value| r["models"] = json!([]),
        |r: &mut Value| r["added"] = json!(1),
        |r: &mut Value| r[DIGEST] = Value::Null,
    ] {
        let mut changed = receipt.clone();
        change(&mut changed);
        let output = check(&changed.to_string());
        assert!(
            output.exit_code != EXIT_OK && output.stdout.contains("receipt_changed"),
            "{output:?}"
        );
    }
}

#[test]
fn a_receipt_names_no_session_key_or_path() {
    let data = ledger("claude-opus-4-6");
    let text = made(data.path()).to_string();
    assert!(
        !text.contains("canary") && !text.contains(data.path().to_str().unwrap()),
        "{text}"
    );
    let human = create(data.path(), &UsageLedgerWindow::All, now(), false).stdout;
    assert!(
        human.contains("not a signature") && human.contains("3345 tokens in 2 events, $0.20"),
        "{human}"
    );
}

/// This digest holds a run of digits that looks like a card number. A receipt that was masked after
/// its digest was made would fail its own check.
#[test]
fn digests_are_printed_as_they_are() {
    let digest = format!("b9db6196710516964c43{}", "0".repeat(44));
    let usage = StoredUsage {
        events_sha256: digest.clone(),
        ..read_stored_usage(ledger("m").path(), UsageWindow::All, now()).unwrap()
    };
    let receipt = receipt("all", &usage, now());
    assert!(human(&receipt).contains(&digest));
    assert_eq!(check(&receipt.to_string()).exit_code, EXIT_OK);
}

#[test]
fn a_secret_in_a_model_name_is_masked_before_the_digest() {
    let key = format!("ghp_{}", "a1B2".repeat(9));
    let data = ledger(&format!("model\u{1b}[31m {key}"));
    let receipt = made(data.path());
    assert!(!receipt.to_string().contains(&key));
    assert!(
        !create(data.path(), &UsageLedgerWindow::All, now(), false)
            .stdout
            .contains('\u{1b}')
    );
    assert_eq!(check(&receipt.to_string()).exit_code, EXIT_OK);
}

#[test]
fn verify_never_prints_what_the_file_says() {
    for text in [
        "canary",
        "{\"kind\":\"canary\"}",
        "",
        "[1]",
        "{\"kind\":\"goat2.usage-receipt\",\"version\":1,\"note\":\"canary\",\"receiptSha256\":\"canary\"}",
    ] {
        let output = check(text);
        assert_ne!(output.exit_code, EXIT_OK);
        assert!(
            !output.stdout.contains("canary") && !output.stderr.contains("canary"),
            "{text}: {output:?}"
        );
    }
    assert!(
        verify(Path::new("/nonexistent-canary"), true)
            .stdout
            .contains("receipt_unreadable")
    );
}

#[test]
fn a_folder_without_a_ledger_says_so_and_stays_empty() {
    let data = tempfile::tempdir().unwrap();
    let output = create(data.path(), &UsageLedgerWindow::Today, now(), true);
    assert!(
        output.exit_code != EXIT_OK && output.stdout.contains("no_usage_ledger"),
        "{output:?}"
    );
    assert_eq!(std::fs::read_dir(data.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn the_command_runs_without_a_host() {
    let data = ledger("claude-opus-4-6");
    let folder = data.path().to_str().unwrap();
    let argv = [
        "--json",
        "--data-dir",
        folder,
        "usage",
        "receipt",
        "--window=all",
    ]
    .map(str::to_owned);
    let output = crate::cli::run_args(argv.to_vec()).await;
    assert_eq!(output.exit_code, EXIT_OK, "{output:?}");
    assert_eq!(check(&output.stdout).exit_code, EXIT_OK);
}
