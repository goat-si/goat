use std::path::PathBuf;

use goat2_contracts::{AgentSurfaceErrorCode, CommandError, MachineInterest, UsageLedgerWindow};
use serde_json::{Value, json};

use super::args::{CliCommand, ParsedCli, parse};
use super::client::{map_command_error, scrub_text, validate_credential_file};
use super::output::format_outcome;
use super::{CliOutcome, EXIT_ERROR, EXIT_NEEDS_APPROVAL, EXIT_OK};

fn parse_slice(args: &[&str]) -> Result<ParsedCli, super::args::ParseError> {
    parse(args.iter().copied())
}

#[test]
fn parses_all_subcommands_cleanly() {
    assert_eq!(
        parse_slice(&["settings", "get"]).unwrap().command,
        CliCommand::SettingsGet { key: None }
    );
    assert_eq!(
        parse_slice(&["settings", "get", "computerUseEnabled"])
            .unwrap()
            .command,
        CliCommand::SettingsGet {
            key: Some("computerUseEnabled".into()),
        }
    );
    assert_eq!(
        parse_slice(&["settings", "set", "computerUseEnabled", "false"])
            .unwrap()
            .command,
        CliCommand::SettingsSet {
            key: "computerUseEnabled".into(),
            value: "false".into(),
        }
    );
    assert_eq!(
        parse_slice(&["provider", "list"]).unwrap().command,
        CliCommand::ProviderList
    );
    assert_eq!(
        parse_slice(&["provider", "enable", "codex"])
            .unwrap()
            .command,
        CliCommand::ProviderEnable {
            instance_id: "codex".into(),
        }
    );
    assert_eq!(
        parse_slice(&["provider", "disable", "claude"])
            .unwrap()
            .command,
        CliCommand::ProviderDisable {
            instance_id: "claude".into(),
        }
    );
    assert_eq!(
        parse_slice(&["provider", "default", "codex"])
            .unwrap()
            .command,
        CliCommand::ProviderDefault {
            instance_id: "codex".into(),
            model: None,
        }
    );
    assert_eq!(
        parse_slice(&["provider", "default", "codex", "gpt-6-luna"])
            .unwrap()
            .command,
        CliCommand::ProviderDefault {
            instance_id: "codex".into(),
            model: Some("gpt-6-luna".into()),
        }
    );
    assert_eq!(
        parse_slice(&["provider", "check"]).unwrap().command,
        CliCommand::ProviderCheck {
            instance_id: None,
            refresh_models: false,
        }
    );
    assert_eq!(
        parse_slice(&["provider", "check", "codex", "--refresh-models"])
            .unwrap()
            .command,
        CliCommand::ProviderCheck {
            instance_id: Some("codex".into()),
            refresh_models: true,
        }
    );
    assert_eq!(
        parse_slice(&["provider", "check", "--refresh-models", "claude"])
            .unwrap()
            .command,
        CliCommand::ProviderCheck {
            instance_id: Some("claude".into()),
            refresh_models: true,
        }
    );
    assert_eq!(
        parse_slice(&["machines", "status"]).unwrap().command,
        CliCommand::MachinesStatus { node_id: None }
    );
    assert_eq!(
        parse_slice(&["machine", "status", "workstation-1"])
            .unwrap()
            .command,
        CliCommand::MachinesStatus {
            node_id: Some("workstation-1".into()),
        }
    );
    assert_eq!(
        parse_slice(&[
            "machines",
            "connect",
            "node-1",
            "--name",
            "Build Mac",
            "--interest",
            "focus",
        ])
        .unwrap()
        .command,
        CliCommand::MachinesConnect {
            node_id: "node-1".into(),
            name: Some("Build Mac".into()),
            interest: Some(MachineInterest::Focus),
        }
    );
    assert_eq!(
        parse_slice(&[
            "machines",
            "connect",
            "--interest=summary",
            "--name=Lab",
            "node-2",
        ])
        .unwrap()
        .command,
        CliCommand::MachinesConnect {
            node_id: "node-2".into(),
            name: Some("Lab".into()),
            interest: Some(MachineInterest::Summary),
        }
    );
    assert_eq!(
        parse_slice(&["machines", "trust", "abcdefghijklmnopqrstuvwxyz", "dev-1"])
            .unwrap()
            .command,
        CliCommand::MachinesTrust {
            pen_node_id: "abcdefghijklmnopqrstuvwxyz".into(),
            device_id: "dev-1".into(),
        }
    );
    assert_eq!(
        parse_slice(&["machines", "forget", "dev-1"])
            .unwrap()
            .command,
        CliCommand::MachinesForget {
            node_id: "dev-1".into(),
        }
    );
    assert_eq!(
        parse_slice(&["computer-use", "on"]).unwrap().command,
        CliCommand::ComputerUse { enabled: true }
    );
    assert_eq!(
        parse_slice(&["computer-use", "off"]).unwrap().command,
        CliCommand::ComputerUse { enabled: false }
    );
    assert_eq!(parse_slice(&["--help"]).unwrap().command, CliCommand::Help);
    assert_eq!(
        parse_slice(&["settings", "-h"]).unwrap().command,
        CliCommand::Help
    );
}

#[test]
fn global_flags_work_in_any_position() {
    let leading = parse_slice(&[
        "--json",
        "--data-dir",
        "/tmp/goat-a",
        "settings",
        "get",
        "computerUseEnabled",
    ])
    .unwrap();
    assert!(leading.json);
    assert_eq!(leading.data_dir, Some(PathBuf::from("/tmp/goat-a")));
    assert_eq!(
        leading.command,
        CliCommand::SettingsGet {
            key: Some("computerUseEnabled".into()),
        }
    );

    let middle = parse_slice(&[
        "provider",
        "--data-dir=/tmp/goat-b",
        "check",
        "--json",
        "--refresh-models",
        "codex",
    ])
    .unwrap();
    assert!(middle.json);
    assert_eq!(middle.data_dir, Some(PathBuf::from("/tmp/goat-b")));
    assert_eq!(
        middle.command,
        CliCommand::ProviderCheck {
            instance_id: Some("codex".into()),
            refresh_models: true,
        }
    );

    let trailing =
        parse_slice(&["computer-use", "off", "--json", "--data-dir", "/tmp/goat-c"]).unwrap();
    assert!(trailing.json);
    assert_eq!(trailing.data_dir, Some(PathBuf::from("/tmp/goat-c")));
    assert_eq!(trailing.command, CliCommand::ComputerUse { enabled: false });
}

#[test]
fn rejects_invalid_arguments_without_echoing_secret_values() {
    let empty = parse_slice(&[]).unwrap_err();
    assert_eq!(empty.code, "missing_command");
    assert!(!empty.json);

    let unknown = parse_slice(&["bogus", "--json"]).unwrap_err();
    assert_eq!(unknown.code, "unknown_command");
    assert!(unknown.json);

    let missing_dir = parse_slice(&["--data-dir"]).unwrap_err();
    assert_eq!(missing_dir.code, "invalid_arguments");

    let empty_dir = parse_slice(&["--data-dir=", "provider", "list"]).unwrap_err();
    assert_eq!(empty_dir.code, "invalid_arguments");

    let bad_cu = parse_slice(&["computer-use", "maybe", "--json"]).unwrap_err();
    assert_eq!(bad_cu.code, "invalid_arguments");
    assert!(bad_cu.json);

    let bad_interest =
        parse_slice(&["machines", "connect", "node-1", "--interest", "invalid"]).unwrap_err();
    assert_eq!(bad_interest.code, "invalid_interest");

    let bad_pen = parse_slice(&["machines", "trust", "TOO_SHORT", "dev-1"]).unwrap_err();
    assert_eq!(bad_pen.code, "invalid_pen_node_id");

    let bad_provider = parse_slice(&["provider", "enable", "../escape"]).unwrap_err();
    assert_eq!(bad_provider.code, "invalid_instance_id");

    // Extra arg on settings set must not echo secret payloads back in the error.
    let extra_secret = parse_slice(&[
        "settings",
        "set",
        "mcpServers",
        "sk-secret-canary-1234567890",
        "extra-secret-999",
    ])
    .unwrap_err();
    assert_eq!(extra_secret.code, "invalid_arguments");
    assert!(!extra_secret.message.contains("sk-secret-canary-1234567890"));
    assert!(!extra_secret.message.contains("extra-secret-999"));
}

#[test]
fn maps_exit_codes_and_approval_errors() {
    assert_eq!(CliOutcome::Applied(json!({})).exit_code(), EXIT_OK);
    assert_eq!(CliOutcome::error("err", "failed").exit_code(), EXIT_ERROR);
    assert_eq!(
        CliOutcome::NeedsApproval {
            handoff_id: Some("hoff-1".into()),
            message: "approve in desktop".into(),
            details: None,
        }
        .exit_code(),
        EXIT_NEEDS_APPROVAL
    );

    for reason in ["approval_required", "needs_human", "needs_approval"] {
        let outcome = map_command_error(
            Some(CommandError {
                code: AgentSurfaceErrorCode::PermissionDenied,
                reason: reason.into(),
                message: "Human confirmation required with Bearer tok-secret-abc".into(),
                retryable: false,
                details: Some(json!({
                    "handoffId": "handoff-42",
                    "note": "contains tok-secret-abc",
                })),
            }),
            &["tok-secret-abc".into()],
        );
        assert_eq!(outcome.exit_code(), EXIT_NEEDS_APPROVAL);
        match outcome {
            CliOutcome::NeedsApproval {
                handoff_id,
                message,
                details,
            } => {
                assert_eq!(handoff_id.as_deref(), Some("handoff-42"));
                assert!(!message.contains("tok-secret-abc"));
                assert!(!details.unwrap().to_string().contains("tok-secret-abc"));
            }
            other => panic!("expected NeedsApproval, got {other:?}"),
        }
    }

    let refusal = map_command_error(
        Some(CommandError {
            code: AgentSurfaceErrorCode::NotFound,
            reason: "provider_not_found".into(),
            message: "provider missing".into(),
            retryable: false,
            details: None,
        }),
        &[],
    );
    assert_eq!(refusal.exit_code(), EXIT_ERROR);
    assert_eq!(
        refusal,
        CliOutcome::Error {
            code: "provider_not_found".into(),
            message: "provider missing".into(),
        }
    );
}

#[test]
fn validates_host_json_mode_and_refuses_symlinks() {
    let dir = tempfile::tempdir().unwrap();
    let host_json = dir.path().join("host.json");

    // Missing host.json -> host_not_running.
    let missing = validate_credential_file(&host_json).unwrap_err();
    assert_eq!(
        missing,
        CliOutcome::Error {
            code: "host_not_running".into(),
            message: "no running goat2-host found for this data directory".into(),
        }
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};

        // Regular file with 0600 -> accepted.
        std::fs::write(&host_json, b"{}").unwrap();
        std::fs::set_permissions(&host_json, std::fs::Permissions::from_mode(0o600)).unwrap();
        validate_credential_file(&host_json).unwrap();

        // Overly open modes (0644, 0640, 0604) -> insecure_credential_file.
        for mode in [0o644, 0o640, 0o604] {
            std::fs::set_permissions(&host_json, std::fs::Permissions::from_mode(mode)).unwrap();
            let err = validate_credential_file(&host_json).unwrap_err();
            match err {
                CliOutcome::Error { code, .. } => assert_eq!(code, "insecure_credential_file"),
                other => {
                    panic!("expected insecure_credential_file for mode {mode:o}, got {other:?}")
                }
            }
        }

        // Symlink to a 0600 file -> insecure_credential_file.
        let target = dir.path().join("real-host.json");
        std::fs::write(&target, b"{}").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::remove_file(&host_json).unwrap();
        symlink(&target, &host_json).unwrap();
        let err = validate_credential_file(&host_json).unwrap_err();
        match err {
            CliOutcome::Error { code, .. } => assert_eq!(code, "insecure_credential_file"),
            other => panic!("expected insecure_credential_file for symlink, got {other:?}"),
        }
    }
}

#[test]
fn scrubs_credentials_in_text_and_formatted_outputs() {
    let token = "cli-secret-token-9876543210";
    let scrubbed = scrub_text(
        &format!("connect failed Authorization: Bearer {token} and sk-abcdef1234567890abcdef"),
        &[token.to_owned()],
    );
    assert!(!scrubbed.contains(token));
    assert!(!scrubbed.contains("sk-abcdef1234567890abcdef"));

    // JSON output redacts secret patterns while staying valid JSON.
    let json_out = format_outcome(
        &CliOutcome::Applied(json!({
            "note": "Authorization: Bearer super_secret_token_value_12345"
        })),
        None,
        true,
    );
    assert_eq!(json_out.exit_code, EXIT_OK);
    assert!(json_out.stderr.is_empty());
    assert!(!json_out.stdout.contains("super_secret_token_value_12345"));
    let parsed: Value = serde_json::from_str(&json_out.stdout).unwrap();
    assert_eq!(parsed["status"], "ok");

    // Human output also redacts secret patterns and routes errors to stderr.
    let err_out = format_outcome(
        &CliOutcome::Error {
            code: "setting_not_allowed".into(),
            message: "Authorization: Bearer another_secret_token_value_999".into(),
        },
        None,
        false,
    );
    assert_eq!(err_out.exit_code, EXIT_ERROR);
    assert!(err_out.stdout.is_empty());
    assert!(!err_out.stderr.contains("another_secret_token_value_999"));

    // NeedsApproval JSON output carries exit code 2 and status "needs_approval".
    let approval_out = format_outcome(
        &CliOutcome::NeedsApproval {
            handoff_id: Some("hoff-99".into()),
            message: "Confirm action in GOAT".into(),
            details: Some(json!({"action": "trust_machine"})),
        },
        None,
        true,
    );
    assert_eq!(approval_out.exit_code, EXIT_NEEDS_APPROVAL);
    let parsed: Value = serde_json::from_str(&approval_out.stdout).unwrap();
    assert_eq!(parsed["status"], "needs_approval");
    assert_eq!(parsed["handoffId"], "hoff-99");
}

#[test]
fn parses_usage_command_and_formats_output() {
    assert_eq!(
        parse_slice(&["usage"]).unwrap().command,
        CliCommand::Usage {
            window: UsageLedgerWindow::Today,
            refresh: false,
        }
    );
    assert_eq!(
        parse_slice(&["usage", "--window", "7d", "--refresh"])
            .unwrap()
            .command,
        CliCommand::Usage {
            window: UsageLedgerWindow::Week7d,
            refresh: true,
        }
    );
    assert_eq!(
        parse_slice(&["usage", "--window=30d"]).unwrap().command,
        CliCommand::Usage {
            window: UsageLedgerWindow::Month30d,
            refresh: false,
        }
    );
    assert_eq!(
        parse_slice(&["usage", "--window=90d"]).unwrap().command,
        CliCommand::Usage {
            window: UsageLedgerWindow::Quarter90d,
            refresh: false,
        }
    );
    assert_eq!(
        parse_slice(&["usage", "--window", "all"]).unwrap().command,
        CliCommand::Usage {
            window: UsageLedgerWindow::All,
            refresh: false,
        }
    );
    assert!(parse_slice(&["usage", "--window", "year"]).is_err());
    assert!(parse_slice(&["usage", "--window"]).is_err());
    assert!(parse_slice(&["usage", "--unknown"]).is_err());

    let cmd = CliCommand::Usage {
        window: UsageLedgerWindow::Today,
        refresh: false,
    };
    let payload = json!({
        "generatedAt": "2026-12-01T18:00:00Z",
        "window": "today",
        "bucket": {
            "window": "today",
            "totals": {
                "eventCount": 2,
                "inputTokens": 1000,
                "cacheReadTokens": 500,
                "cacheWriteTokens": 0,
                "outputTokens": 250,
                "reasoningTokens": 50,
                "totalTokens": 1800,
                "cacheHitRate": 0.3333,
                "estimatedCostUsd": 0.0125,
                "effectiveCostUsd": 0.0125,
                "pricedEventCount": 2,
                "unpricedEventCount": 0
            },
            "byProvider": [
                {
                    "provider": "codex",
                    "aggregate": {
                        "eventCount": 2,
                        "totalTokens": 1800,
                        "effectiveCostUsd": 0.0125
                    }
                }
            ],
            "byModel": [
                {
                    "provider": "codex",
                    "model": "gpt-5.4",
                    "aggregate": {
                        "eventCount": 2,
                        "totalTokens": 1800,
                        "effectiveCostUsd": 0.0125
                    }
                }
            ],
            "byDay": [],
            "bySession": []
        }
    });

    let human = format_outcome(&CliOutcome::Applied(payload.clone()), Some(&cmd), false);
    assert_eq!(human.exit_code, EXIT_OK);
    assert!(human.stderr.is_empty());
    assert!(
        human
            .stdout
            .contains("Usage (today, generated 2026-12-01T18:00:00Z)")
    );
    assert!(human.stdout.contains("1800 tokens"));
    assert!(human.stdout.contains("$0.0125"));
    assert!(human.stdout.contains("By provider:"));
    assert!(human.stdout.contains("codex\t1800 tokens"));
    assert!(human.stdout.contains("By model:"));
    assert!(human.stdout.contains("codex/gpt-5.4\t1800 tokens"));

    let as_json = format_outcome(&CliOutcome::Applied(payload), Some(&cmd), true);
    assert_eq!(as_json.exit_code, EXIT_OK);
    let decoded: Value = serde_json::from_str(&as_json.stdout).unwrap();
    assert_eq!(decoded["status"], "ok");
    assert_eq!(decoded["window"], "today");
    assert_eq!(decoded["bucket"]["totals"]["totalTokens"], 1800);
}
