use std::path::PathBuf;

use goat2_contracts::{
    AgentSurfaceErrorCode, CommandError, MachineInterest, ProviderCodeMode, UsageLedgerWindow,
};
use serde_json::{Value, json};

use super::args::{
    BotCommand, ChannelCommand, CliCommand, ConfigCommand, McpCommand, ParsedCli, ScheduleCommand,
    SecretCommand, SecretValueSource, SshCommand, parse,
};
use super::client::{map_command_error, scrub_text, validate_credential_file};
use super::domains::{config_cmd, schedule_cmd, secret_cmd};
use super::output::format_outcome;
use super::{CliOutcome, EXIT_ERROR, EXIT_NEEDS_APPROVAL, EXIT_OK};
use crate::scheduled_tasks::{
    LastRunStatus, ScheduleStore, StoredNotificationPolicy, StoredSchedule, TaskRecord,
};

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
        CliCommand::Provider(super::args::ProviderCommand::List {
            host: None,
            all_hosts: false,
        })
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
        parse_slice(&["provider", "update", "claude", "--code-mode", "off"])
            .unwrap()
            .command,
        CliCommand::ProviderUpdate {
            instance_id: "claude".into(),
            enabled: None,
            code_mode: Some(ProviderCodeMode::Off),
        }
    );
    assert_eq!(
        parse_slice(&[
            "provider",
            "update",
            "--enabled=false",
            "--code-mode=auto",
            "codex",
        ])
        .unwrap()
        .command,
        CliCommand::ProviderUpdate {
            instance_id: "codex".into(),
            enabled: Some(false),
            code_mode: Some(ProviderCodeMode::Auto),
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
    assert_eq!(
        parse_slice(&["computer-use", "install-driver"])
            .unwrap()
            .command,
        CliCommand::ComputerUseInstallDriver
    );
    assert_eq!(parse_slice(&["--help"]).unwrap().command, CliCommand::Help);
    assert_eq!(
        parse_slice(&["settings", "-h"]).unwrap().command,
        CliCommand::Help
    );
    assert!(super::args::HELP_TEXT.contains("-V, --version"));
    assert_eq!(
        parse_slice(&["--version"]).unwrap().command,
        CliCommand::Version
    );
    assert_eq!(parse_slice(&["-V"]).unwrap().command, CliCommand::Version);
    let version_json = parse_slice(&["--version", "--json"]).unwrap();
    assert!(version_json.json);
    assert_eq!(version_json.command, CliCommand::Version);
    let short_version_json = parse_slice(&["--json", "-V"]).unwrap();
    assert!(short_version_json.json);
    assert_eq!(short_version_json.command, CliCommand::Version);
    assert_eq!(
        parse_slice(&["update", "check", "--version", "1.2.3"])
            .unwrap()
            .command,
        CliCommand::UpdateCheck {
            version: Some("1.2.3".into()),
            base_url: None,
            prefix: None,
        }
    );
    assert!(parse_slice(&["--version", "extra"]).is_err());
    assert!(parse_slice(&["--", "--version"]).is_err());
    assert!(parse_slice(&["settings", "--version"]).is_err());
}

#[tokio::test]
async fn version_flags_render_text_and_json_cleanly() {
    let expected = goat2_host_kit::build_info::version();

    for flag in ["--version", "-V"] {
        let out = super::run_args(vec![flag.into()]).await;
        assert_eq!(out.exit_code, EXIT_OK, "stderr={}", out.stderr);
        assert!(out.stderr.is_empty(), "stderr={}", out.stderr);
        assert_eq!(out.stdout, format!("goat2 {expected}"));
    }

    let json_out = super::run_args(vec!["--version".into(), "--json".into()]).await;
    assert_eq!(json_out.exit_code, EXIT_OK, "stderr={}", json_out.stderr);
    assert!(json_out.stderr.is_empty(), "stderr={}", json_out.stderr);
    assert_eq!(
        json_out.stdout,
        serde_json::json!({ "version": expected }).to_string()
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

#[test]
fn parses_service_and_update_subcommands() {
    use super::service_cmd::ServicePlatform;

    assert_eq!(
        parse_slice(&[
            "service",
            "install",
            "--dry-run",
            "--platform",
            "launchd",
            "--host-bin",
            "/usr/local/bin/goat2-host",
            "--label",
            "si.goat.custom",
        ])
        .unwrap()
        .command,
        CliCommand::ServiceInstall {
            dry_run: true,
            platform: Some(ServicePlatform::Launchd),
            host_bin: Some(PathBuf::from("/usr/local/bin/goat2-host")),
            label: Some("si.goat.custom".into()),
        }
    );

    assert_eq!(
        parse_slice(&[
            "service",
            "uninstall",
            "--dry-run",
            "--platform=systemd",
            "--label=goat2-alt",
        ])
        .unwrap()
        .command,
        CliCommand::ServiceUninstall {
            dry_run: true,
            platform: Some(ServicePlatform::Systemd),
            label: Some("goat2-alt".into()),
        }
    );

    assert_eq!(
        parse_slice(&["service", "status", "--platform", "systemd"])
            .unwrap()
            .command,
        CliCommand::ServiceStatus {
            platform: Some(ServicePlatform::Systemd),
            label: None,
        }
    );

    // Default `goat2 update` routes to UpdateCheck.
    assert_eq!(
        parse_slice(&["update"]).unwrap().command,
        CliCommand::UpdateCheck {
            version: None,
            base_url: None,
            prefix: None,
        }
    );
    assert_eq!(
        parse_slice(&[
            "update",
            "check",
            "--version",
            "2.1.0",
            "--base-url=https://releases.example.com/goat2",
            "--prefix",
            "/opt/goat2",
        ])
        .unwrap()
        .command,
        CliCommand::UpdateCheck {
            version: Some("2.1.0".into()),
            base_url: Some("https://releases.example.com/goat2".into()),
            prefix: Some(PathBuf::from("/opt/goat2")),
        }
    );
    assert_eq!(
        parse_slice(&[
            "update",
            "apply",
            "--archive",
            "/tmp/release.tar.gz",
            "--sha256",
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "--prefix=/opt/goat2",
            "--stage-only",
        ])
        .unwrap()
        .command,
        CliCommand::UpdateApply {
            archive: Some(PathBuf::from("/tmp/release.tar.gz")),
            sha256: Some("a".repeat(64)),
            base_url: None,
            version: None,
            prefix: Some(PathBuf::from("/opt/goat2")),
            stage_only: true,
            yes: false,
        }
    );

    // Reject invalid combinations and bad platforms/labels.
    assert!(parse_slice(&["service", "install", "--platform", "invalid"]).is_err());
    assert!(parse_slice(&["service", "status", "--label", "../escape"]).is_err());
    assert!(parse_slice(&["update", "apply", "--stage-only", "--yes"]).is_err());
    assert!(parse_slice(&["update", "bogus"]).is_err());
}

#[tokio::test]
async fn run_args_dispatches_service_and_update_locally_without_running_host() {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    let prefix = dir.path().join("prefix");
    std::fs::create_dir_all(&data_dir).unwrap();

    // `goat2 --json service install --dry-run` works offline without host.json.
    let out = super::run_args(vec![
        "--json".into(),
        "--data-dir".into(),
        data_dir.to_string_lossy().into_owned(),
        "service".into(),
        "install".into(),
        "--dry-run".into(),
        "--platform".into(),
        "systemd".into(),
        "--host-bin".into(),
        "/usr/local/bin/goat2-host".into(),
    ])
    .await;
    assert_eq!(out.exit_code, EXIT_OK, "stderr={}", out.stderr);
    let parsed: Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(parsed["status"], "ok");
    assert_eq!(parsed["dryRun"], true);
    assert_eq!(parsed["platform"], "systemd");

    // `goat2 --json update check --prefix <dir>` works offline without host.json.
    let upd = super::run_args(vec![
        "--json".into(),
        "--data-dir".into(),
        data_dir.to_string_lossy().into_owned(),
        "update".into(),
        "check".into(),
        "--prefix".into(),
        prefix.to_string_lossy().into_owned(),
    ])
    .await;
    assert_eq!(upd.exit_code, EXIT_OK, "stderr={}", upd.stderr);
    let parsed_upd: Value = serde_json::from_str(&upd.stdout).unwrap();
    assert_eq!(parsed_upd["status"], "ok");
    assert_eq!(parsed_upd["action"], "check");
    assert!(parsed_upd["stagedVersions"].as_array().unwrap().is_empty());
}

#[test]
fn parses_all_connect_subcommands_and_flags() {
    use crate::connect::{ConnectCommand, DEFAULT_INVITE_TTL_SECS};
    use goat2_contracts::AccountProvider;

    // `goat2 connect` defaults to status.
    assert_eq!(
        parse_slice(&["connect"]).unwrap().command,
        CliCommand::Connect(ConnectCommand::Status)
    );
    assert_eq!(
        parse_slice(&["connect", "status"]).unwrap().command,
        CliCommand::Connect(ConnectCommand::Status)
    );

    // invite defaults, --phone, --wait, and explicit --ttl forms.
    assert_eq!(
        parse_slice(&["connect", "invite"]).unwrap().command,
        CliCommand::Connect(ConnectCommand::Invite {
            ttl_secs: DEFAULT_INVITE_TTL_SECS,
            phone: false,
            wait: false,
        })
    );
    assert_eq!(
        parse_slice(&["connect", "invite", "--ttl", "1200"])
            .unwrap()
            .command,
        CliCommand::Connect(ConnectCommand::Invite {
            ttl_secs: 1200,
            phone: false,
            wait: false,
        })
    );
    assert_eq!(
        parse_slice(&["connect", "invite", "--ttl=300"])
            .unwrap()
            .command,
        CliCommand::Connect(ConnectCommand::Invite {
            ttl_secs: 300,
            phone: false,
            wait: false,
        })
    );
    assert_eq!(
        parse_slice(&["connect", "invite", "--phone"])
            .unwrap()
            .command,
        CliCommand::Connect(ConnectCommand::Invite {
            ttl_secs: DEFAULT_INVITE_TTL_SECS,
            phone: true,
            wait: false,
        })
    );
    assert_eq!(
        parse_slice(&["connect", "invite", "--phone", "--wait"])
            .unwrap()
            .command,
        CliCommand::Connect(ConnectCommand::Invite {
            ttl_secs: DEFAULT_INVITE_TTL_SECS,
            phone: true,
            wait: true,
        })
    );
    let wait_without_phone = parse_slice(&["connect", "invite", "--wait"]).unwrap_err();
    assert_eq!(wait_without_phone.code, "invalid_arguments");
    assert!(
        wait_without_phone
            .message
            .contains("--wait is only valid with --phone")
    );
    // --ttl cannot be combined with --phone (phone invites use a host-managed TTL).
    for combo in [
        &["connect", "invite", "--phone", "--ttl", "300"][..],
        &["connect", "invite", "--phone", "--wait", "--ttl", "120"][..],
        &["connect", "invite", "--ttl", "600", "--phone"][..],
        &["connect", "invite", "--phone", "--ttl=300"][..],
    ] {
        let err = parse_slice(combo).unwrap_err();
        assert_eq!(err.code, "invalid_arguments");
        assert!(
            err.message
                .contains("--ttl cannot be combined with --phone"),
            "unexpected error: {}",
            err.message
        );
    }

    // connect phone / phones subcommands.
    use crate::connect::ConnectPhoneCommand;
    assert_eq!(
        parse_slice(&["connect", "phone"]).unwrap().command,
        CliCommand::Connect(ConnectCommand::Phone(ConnectPhoneCommand::List))
    );
    assert_eq!(
        parse_slice(&["connect", "phones", "list"]).unwrap().command,
        CliCommand::Connect(ConnectCommand::Phone(ConnectPhoneCommand::List))
    );
    assert_eq!(
        parse_slice(&["--json", "connect", "phone", "pending"])
            .unwrap()
            .command,
        CliCommand::Connect(ConnectCommand::Phone(ConnectPhoneCommand::Pending))
    );
    assert_eq!(
        parse_slice(&["connect", "phone", "approve", "AbCdEfGhIjKlMnOp"])
            .unwrap()
            .command,
        CliCommand::Connect(ConnectCommand::Phone(ConnectPhoneCommand::Approve {
            request_id: "AbCdEfGhIjKlMnOp".into(),
            verify_code: None,
        }))
    );
    assert_eq!(
        parse_slice(&[
            "connect",
            "phone",
            "approve",
            "AbCdEfGhIjKlMnOp",
            "--verify-code",
            "482913",
        ])
        .unwrap()
        .command,
        CliCommand::Connect(ConnectCommand::Phone(ConnectPhoneCommand::Approve {
            request_id: "AbCdEfGhIjKlMnOp".into(),
            verify_code: Some("482913".into()),
        }))
    );
    assert_eq!(
        parse_slice(&[
            "connect",
            "phone",
            "approve",
            "--verify-code=482 913",
            "AbCdEfGhIjKlMnOp",
        ])
        .unwrap()
        .command,
        CliCommand::Connect(ConnectCommand::Phone(ConnectPhoneCommand::Approve {
            request_id: "AbCdEfGhIjKlMnOp".into(),
            verify_code: Some("482913".into()),
        }))
    );
    assert_eq!(
        parse_slice(&["connect", "phone", "deny", "AbCdEfGhIjKlMnOp"])
            .unwrap()
            .command,
        CliCommand::Connect(ConnectCommand::Phone(ConnectPhoneCommand::Deny {
            request_id: "AbCdEfGhIjKlMnOp".into(),
        }))
    );
    // Reject bad verify codes without echoing raw input.
    for bad_code in ["12345", "1234567", "abcdef", "482913\n"] {
        let err = parse_slice(&[
            "connect",
            "phone",
            "approve",
            "AbCdEfGhIjKlMnOp",
            "--verify-code",
            bad_code,
        ])
        .unwrap_err();
        assert_eq!(err.code, "invalid_verify_code");
        assert!(!err.message.contains(bad_code));
    }
    // Reject bad request IDs and unknown flags.
    for bad_id in ["short", "../etc", "bad id", "a/b/c/d/e/f"] {
        let err = parse_slice(&["connect", "phone", "approve", bad_id]).unwrap_err();
        assert_eq!(err.code, "invalid_request_id");
    }
    assert_eq!(
        parse_slice(&["connect", "phone", "approve", "AbCdEfGhIjKlMnOp", "--bogus"])
            .unwrap_err()
            .code,
        "invalid_arguments"
    );
    assert_eq!(
        parse_slice(&["connect", "phone", "deny", "AbCdEfGhIjKlMnOp", "extra"])
            .unwrap_err()
            .code,
        "invalid_arguments"
    );

    // join with and without --name.
    assert_eq!(
        parse_slice(&["connect", "join", "pen1:ABC123"])
            .unwrap()
            .command,
        CliCommand::Connect(ConnectCommand::Join {
            token: "pen1:ABC123".into(),
            name: None,
        })
    );
    assert_eq!(
        parse_slice(&["connect", "join", "--name", "Studio Mac", "pen1:ABC123"])
            .unwrap()
            .command,
        CliCommand::Connect(ConnectCommand::Join {
            token: "pen1:ABC123".into(),
            name: Some("Studio Mac".into()),
        })
    );
    assert_eq!(
        parse_slice(&["connect", "join", "pen1:ABC123", "--name=Lab"])
            .unwrap()
            .command,
        CliCommand::Connect(ConnectCommand::Join {
            token: "pen1:ABC123".into(),
            name: Some("Lab".into()),
        })
    );

    // login defaults (wait=true), --no-wait, --wait, providers, and --login-url.
    assert_eq!(
        parse_slice(&["connect", "login"]).unwrap().command,
        CliCommand::Connect(ConnectCommand::Login {
            provider: AccountProvider::Google,
            login_url: None,
            wait: true,
        })
    );
    assert_eq!(
        parse_slice(&["connect", "login", "--no-wait"])
            .unwrap()
            .command,
        CliCommand::Connect(ConnectCommand::Login {
            provider: AccountProvider::Google,
            login_url: None,
            wait: false,
        })
    );
    assert_eq!(
        parse_slice(&[
            "connect",
            "login",
            "--provider",
            "github",
            "--login-url",
            "https://accounts.example.com/",
            "--no-wait",
        ])
        .unwrap()
        .command,
        CliCommand::Connect(ConnectCommand::Login {
            provider: AccountProvider::Github,
            login_url: Some("https://accounts.example.com".into()),
            wait: false,
        })
    );
    assert_eq!(
        parse_slice(&[
            "connect",
            "login",
            "--provider=apple",
            "--login-url=http://127.0.0.1:8787",
            "--wait",
        ])
        .unwrap()
        .command,
        CliCommand::Connect(ConnectCommand::Login {
            provider: AccountProvider::Apple,
            login_url: Some("http://127.0.0.1:8787".into()),
            wait: true,
        })
    );

    // logout, unbind, leave, revoke (including --compromised).
    assert_eq!(
        parse_slice(&["connect", "logout"]).unwrap().command,
        CliCommand::Connect(ConnectCommand::Logout {
            delete_account: false,
            confirm_delete: false,
        })
    );
    assert_eq!(
        parse_slice(&["connect", "logout", "--delete-account"])
            .unwrap()
            .command,
        CliCommand::Connect(ConnectCommand::Logout {
            delete_account: true,
            confirm_delete: false,
        })
    );
    assert_eq!(
        parse_slice(&["connect", "logout", "--delete-account", "--confirm-delete"])
            .unwrap()
            .command,
        CliCommand::Connect(ConnectCommand::Logout {
            delete_account: true,
            confirm_delete: true,
        })
    );
    assert_eq!(
        parse_slice(&["connect", "unbind"]).unwrap().command,
        CliCommand::Connect(ConnectCommand::Unbind)
    );
    assert_eq!(
        parse_slice(&["connect", "leave"]).unwrap().command,
        CliCommand::Connect(ConnectCommand::Leave { force: false })
    );
    assert_eq!(
        parse_slice(&["connect", "leave", "--force"])
            .unwrap()
            .command,
        CliCommand::Connect(ConnectCommand::Leave { force: true })
    );
    assert_eq!(
        parse_slice(&["connect", "revoke", "bbbbbbbbbbbbbbbbbbbbbbbbbb"])
            .unwrap()
            .command,
        CliCommand::Connect(ConnectCommand::Revoke {
            target_id: "bbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
            compromised: false,
        })
    );
    assert_eq!(
        parse_slice(&[
            "connect",
            "revoke",
            "bbbbbbbbbbbbbbbbbbbbbbbbbb",
            "--compromised"
        ])
        .unwrap()
        .command,
        CliCommand::Connect(ConnectCommand::Revoke {
            target_id: "bbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
            compromised: true,
        })
    );
    assert_eq!(
        parse_slice(&[
            "connect",
            "revoke",
            "--compromised",
            "bbbbbbbbbbbbbbbbbbbbbbbbbb"
        ])
        .unwrap()
        .command,
        CliCommand::Connect(ConnectCommand::Revoke {
            target_id: "bbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
            compromised: true,
        })
    );
    assert_eq!(
        parse_slice(&["connect", "redeem", "goat-ab12-cd34"])
            .unwrap()
            .command,
        CliCommand::Connect(ConnectCommand::Redeem {
            code: "GOAT-AB12-CD34".into(),
            login_url: None,
        })
    );
    assert_eq!(
        parse_slice(&[
            "connect",
            "redeem",
            "GOAT-9999-AAAA",
            "--login-url",
            "https://auth.trygoat.ai"
        ])
        .unwrap()
        .command,
        CliCommand::Connect(ConnectCommand::Redeem {
            code: "GOAT-9999-AAAA".into(),
            login_url: Some("https://auth.trygoat.ai".into()),
        })
    );
    assert!(parse_slice(&["connect", "redeem"]).is_err());
    assert!(parse_slice(&["connect", "redeem", "BAD-CODE"]).is_err());
}

#[test]
fn rejects_invalid_connect_arguments_without_echoing_join_tokens() {
    assert!(parse_slice(&["connect", "status", "extra"]).is_err());
    assert!(parse_slice(&["connect", "unknown"]).is_err());
    assert!(parse_slice(&["connect", "invite", "--ttl", "5"]).is_err());
    assert!(parse_slice(&["connect", "invite", "--ttl", "999999"]).is_err());
    assert!(parse_slice(&["connect", "invite", "--ttl", "abc"]).is_err());
    assert!(parse_slice(&["connect", "invite", "--ttl"]).is_err());
    assert!(parse_slice(&["connect", "join"]).is_err());
    assert!(parse_slice(&["connect", "join", "--unknown"]).is_err());
    assert!(parse_slice(&["connect", "login", "--provider", "twitter"]).is_err());
    assert!(
        parse_slice(&[
            "connect",
            "login",
            "--login-url",
            "http://remote.example.com"
        ])
        .is_err()
    );
    assert!(parse_slice(&["connect", "login", "--login-url", "javascript:alert(1)"]).is_err());
    assert!(parse_slice(&["connect", "logout", "--bogus"]).is_err());
    assert!(parse_slice(&["connect", "logout", "--confirm-delete"]).is_err());
    assert!(parse_slice(&["connect", "unbind", "extra"]).is_err());
    assert!(parse_slice(&["connect", "leave", "--bogus"]).is_err());
    assert!(parse_slice(&["connect", "revoke"]).is_err());
    assert!(parse_slice(&["connect", "revoke", "--compromised"]).is_err());
    assert!(parse_slice(&["connect", "revoke", "id-1", "id-2"]).is_err());
    assert!(parse_slice(&["connect", "revoke", "../bad"]).is_err());
    assert!(parse_slice(&["connect", "revoke", "--flag"]).is_err());

    // Invalid join token (contains space) must not be echoed in ParseError.
    let bad_tok = parse_slice(&["connect", "join", "SECRET_JOIN_CANARY with space"]).unwrap_err();
    assert_eq!(bad_tok.code, "invalid_join_token");
    assert!(!bad_tok.message.contains("SECRET_JOIN_CANARY"));

    // Extra positional token must not be echoed either.
    let extra_tok =
        parse_slice(&["connect", "join", "tok-first-secret", "tok-second-secret"]).unwrap_err();
    assert_eq!(extra_tok.code, "invalid_arguments");
    assert!(!extra_tok.message.contains("tok-first-secret"));
    assert!(!extra_tok.message.contains("tok-second-secret"));
}

#[test]
fn formats_connect_human_and_json_outputs_cleanly() {
    use crate::connect::ConnectCommand;
    use goat2_contracts::AccountProvider;

    let status_cmd = CliCommand::Connect(ConnectCommand::Status);
    let status_payload = json!({
        "hostRunning": true,
        "pid": 4242,
        "owner": "service",
        "version": "0.2.0",
        "wsUrl": "ws://127.0.0.1:41234/ws",
        "dataDir": "/tmp/goat2-test",
        "hint": "The token is in host.json (0600, readable only by this user).",
        "penNodeId": "aaaaaaaaaaaaaaaaaaaaaaaaaa",
        "meshId": "mmmmmmmmmmmmmmmmmmmmmmmmmm",
        "relayMode": "directAndRelay",
        "linkedMachines": 2,
        "pairedDevices": 1,
        "account": {
            "status": "signedIn",
            "accountId": "acct-1",
            "anonymousMode": false
        }
    });
    let human = format_outcome(
        &CliOutcome::Applied(status_payload.clone()),
        Some(&status_cmd),
        false,
    );
    assert_eq!(human.exit_code, EXIT_OK);
    assert!(human.stdout.contains("Host: running (pid 4242"));
    assert!(human.stdout.contains("Relay mode: directAndRelay"));
    assert!(human.stdout.contains("Account: signedIn (acct-1)"));

    let json_out = format_outcome(
        &CliOutcome::Applied(status_payload),
        Some(&status_cmd),
        true,
    );
    let parsed: Value = serde_json::from_str(&json_out.stdout).unwrap();
    assert_eq!(parsed["status"], "ok");
    assert_eq!(parsed["relayMode"], "directAndRelay");

    // Invite formatting preserves code, URI, and nested invite.status ("active").
    let invite_cmd = CliCommand::Connect(ConnectCommand::Invite {
        ttl_secs: 600,
        phone: false,
        wait: false,
    });
    let invite_payload = json!({
        "invite": {
            "inviteId": "inv-1",
            "code": "pen1:JOINCODE123",
            "uri": "goat2://connect/join?code=pen1:JOINCODE123",
            "createdAt": "2026-12-01T12:00:00Z",
            "expiresAt": "2026-12-01T12:10:00Z",
            "singleUse": true,
            "status": "active"
        }
    });
    let invite_human = format_outcome(
        &CliOutcome::Applied(invite_payload.clone()),
        Some(&invite_cmd),
        false,
    );
    assert!(invite_human.stdout.contains("Invite ID: inv-1"));
    assert!(invite_human.stdout.contains("Code: pen1:JOINCODE123"));
    assert!(
        invite_human
            .stdout
            .contains("URI: goat2://connect/join?code=pen1:JOINCODE123")
    );
    assert!(invite_human.stdout.contains("Status: active"));

    let invite_json = format_outcome(
        &CliOutcome::Applied(invite_payload),
        Some(&invite_cmd),
        true,
    );
    let invite_decoded: Value = serde_json::from_str(&invite_json.stdout).unwrap();
    assert_eq!(invite_decoded["status"], "ok");
    assert_eq!(invite_decoded["invite"]["status"], "active");
    assert_eq!(invite_decoded["invite"]["code"], "pen1:JOINCODE123");

    // Phone invite formatting preserves phone QR/URI and pairing guidance.
    let phone_invite_cmd = CliCommand::Connect(ConnectCommand::Invite {
        ttl_secs: 600,
        phone: true,
        wait: false,
    });
    let phone_invite_payload = json!({
        "invite": {
            "inviteId": "_AbCdEfGhIjKlMnO",
            "kind": "phone",
            "qr": "goat://pair?p=phone_qr_test_value",
            "expiresAt": "2026-12-01T12:10:00Z",
            "status": "active"
        }
    });
    let phone_human = format_outcome(
        &CliOutcome::Applied(phone_invite_payload),
        Some(&phone_invite_cmd),
        false,
    );
    assert!(
        phone_human
            .stdout
            .contains("Phone invite ID: _AbCdEfGhIjKlMnO")
    );
    assert!(
        phone_human
            .stdout
            .contains("Pair URI / QR: goat://pair?p=phone_qr_test_value")
    );
    assert!(phone_human.stdout.contains("GOAT mobile app"));

    // Phone wait + connect phone subcommand human and JSON formatting.
    let wait_cmd = CliCommand::Connect(ConnectCommand::Invite {
        ttl_secs: 600,
        phone: true,
        wait: true,
    });
    let wait_out = format_outcome(
        &CliOutcome::Applied(json!({
            "inviteId": "_AbCdEfGhIjKlMnO",
            "pairingId": "aaaaaaaaaaaaaaaaaaaaaaaaaa",
            "deviceName": "Jun's iPhone",
            "platform": "ios",
            "accepted": true,
            "decision": "approved",
            "state": "approved"
        })),
        Some(&wait_cmd),
        false,
    );
    assert!(
        wait_out
            .stdout
            .contains("Paired phone Jun's iPhone (ios, pairing ID aaaaaaaaaaaaaaaaaaaaaaaaaa).")
    );

    use crate::connect::ConnectPhoneCommand;
    let pending_cmd = CliCommand::Connect(ConnectCommand::Phone(ConnectPhoneCommand::Pending));
    let pending_payload = json!({
        "requests": [{
            "id": "AbCdEfGhIjKlMnOp",
            "kind": "account_admit",
            "deviceName": "Jun's iPhone",
            "platform": "ios",
            "email": "owner@trygoat.ai",
            "code": "482913",
            "fingerprint": "8D65 E213 AAAA BBBB",
            "expiresAt": "2026-12-01T12:10:00Z"
        }]
    });
    let pending_human = format_outcome(
        &CliOutcome::Applied(pending_payload.clone()),
        Some(&pending_cmd),
        false,
    );
    assert!(
        pending_human
            .stdout
            .contains("Request AbCdEfGhIjKlMnOp [account_admit]: Jun's iPhone (ios)")
    );
    assert!(!pending_human.stdout.contains("482 913"));
    assert!(!pending_human.stdout.contains("482913"));
    assert!(
        pending_human
            .stdout
            .contains("<shown only on an interactive terminal>")
    );
    assert!(
        pending_human
            .stdout
            .contains("goat2 connect phone approve AbCdEfGhIjKlMnOp --verify-code <6-digit>")
    );
    let pending_shown = format_outcome(
        &CliOutcome::Applied(json!({
            "requests": [{
                "id": "AbCdEfGhIjKlMnOp",
                "kind": "account_admit",
                "deviceName": "Jun's iPhone",
                "platform": "ios"
            }],
            "shownOnTerminal": true
        })),
        Some(&pending_cmd),
        false,
    );
    assert!(
        pending_shown
            .stdout
            .contains("Shown 1 pending phone request on your terminal.")
    );
    let pending_json = format_outcome(
        &CliOutcome::Applied(pending_payload),
        Some(&pending_cmd),
        true,
    );
    assert!(!pending_json.stdout.contains("482913"));
    let pending_decoded: Value = serde_json::from_str(&pending_json.stdout).unwrap();
    assert_eq!(pending_decoded["status"], "ok");
    assert!(pending_decoded["requests"][0].get("code").is_none());

    let approve_cmd = CliCommand::Connect(ConnectCommand::Phone(ConnectPhoneCommand::Approve {
        request_id: "AbCdEfGhIjKlMnOp".into(),
        verify_code: Some("482913".into()),
    }));
    let approve_human = format_outcome(
        &CliOutcome::Applied(json!({
            "id": "AbCdEfGhIjKlMnOp",
            "kind": "account_admit",
            "state": "approved",
            "deviceId": "bbbbbbbbbbbbbbbbbbbbbbbbbb",
            "deviceName": "Jun's iPhone",
            "platform": "ios"
        })),
        Some(&approve_cmd),
        false,
    );
    assert!(approve_human.stdout.contains("Phone request AbCdEfGhIjKlMnOp (Jun's iPhone, ios) approved (device ID: bbbbbbbbbbbbbbbbbbbbbbbbbb)."));

    // Login formatting.
    let login_cmd = CliCommand::Connect(ConnectCommand::Login {
        provider: AccountProvider::Github,
        login_url: None,
        wait: true,
    });
    let login_payload = json!({
        "provider": "github",
        "loginUrl": "https://accounts.example.com",
        "verificationUri": "https://accounts.example.com/device",
        "userCode": "ABCD-EFGH",
        "account": { "status": "anonymous", "anonymousMode": true }
    });
    let login_human = format_outcome(&CliOutcome::Applied(login_payload), Some(&login_cmd), false);
    assert!(login_human.stdout.contains("Login provider: github"));
    assert!(login_human.stdout.contains("User code: ABCD-EFGH"));

    // Compromised revoke human output deduplicates the rotation warning (strips single-line
    // ACTION REQUIRED suffix before printing structured WARNING block), while JSON output keeps
    // the full message intact.
    let revoke_cmd = CliCommand::Connect(ConnectCommand::Revoke {
        target_id: "bbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
        compromised: true,
    });
    let revoke_payload = json!({
        "targetId": "bbbbbbbbbbbbbbbbbbbbbbbbbb",
        "revoked": true,
        "targetKind": "member",
        "message": format!(
            "Revoked compromised member bbbbbbbbbbbbbbbbbbbbbbbbbb. {}",
            crate::connect::COMPROMISED_ROTATION_WARNING
        )
    });
    let revoke_human = format_outcome(
        &CliOutcome::Applied(revoke_payload.clone()),
        Some(&revoke_cmd),
        false,
    );
    assert!(
        revoke_human
            .stdout
            .contains("Revoked compromised member bbbbbbbbbbbbbbbbbbbbbbbbbb.")
    );
    assert!(
        !revoke_human.stdout.contains("ACTION REQUIRED:"),
        "human output must not duplicate ACTION REQUIRED line alongside WARNING block: {}",
        revoke_human.stdout
    );
    assert!(revoke_human.stdout.contains(
        "WARNING: Target was revoked as COMPROMISED. Mandatory key & credential rotation required:"
    ));
    assert_eq!(revoke_human.stdout.matches("Rotate SSH keys").count(), 1);
    assert!(revoke_human.stdout.contains("provider API keys"));
    assert!(revoke_human.stdout.contains("webhook signing secrets"));
    assert!(revoke_human.stdout.contains("guest share links"));

    let revoke_json = format_outcome(
        &CliOutcome::Applied(revoke_payload),
        Some(&revoke_cmd),
        true,
    );
    let revoke_decoded: Value = serde_json::from_str(&revoke_json.stdout).unwrap();
    assert!(
        revoke_decoded["message"]
            .as_str()
            .unwrap()
            .contains("ACTION REQUIRED:")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn run_args_connect_status_and_invite_end_to_end() {
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

    let dir = tempfile::Builder::new()
        .prefix("p10cli")
        .tempdir_in("/tmp")
        .unwrap();
    let data = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::create_dir_all(data.join("pen")).unwrap();
    std::fs::write(data.join("pen/channel"), "release\n").unwrap();
    let listener = tokio::net::UnixListener::bind(data.join("pen/control.sock")).unwrap();

    let server = tokio::spawn(async move {
        for _ in 0..3 {
            let (stream, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            let req: Value = serde_json::from_str(&line).unwrap();
            let reply = match req["op"].as_str() {
                Some("ls") => json!({
                    "self": "aaaaaaaaaaaaaaaaaaaaaaaaaa",
                    "meshId": "mmmmmmmmmmmmmmmmmmmmmmmmmm",
                    "relay": "https://relay.example.com",
                    "uplink": "up",
                    "members": [{"nodeId": "aaaaaaaaaaaaaaaaaaaaaaaaaa", "self": true}]
                }),
                Some("account.status") => json!({
                    "bound": true,
                    "accountId": "acct-cli-01",
                    "provider": "github",
                    "email": "cli@example.com",
                    "deleting": false,
                    "uplink": "up"
                }),
                Some("invite") => json!({
                    "id": "inv_cli_01",
                    "token": "pen1:CLI_INVITE_999",
                    "meshId": "mmmmmmmmmmmmmmmmmmmmmmmmmm",
                    "expiresAt": "2026-12-01T15:00:00Z"
                }),
                other => json!({"error": format!("unexpected {other:?}")}),
            };
            reader
                .get_mut()
                .write_all(format!("{reply}\n").as_bytes())
                .await
                .unwrap();
        }
    });

    let data_arg = data.display().to_string();
    let status_out = super::run_args(vec![
        "--json".into(),
        "--data-dir".into(),
        data_arg.clone(),
        "connect".into(),
    ])
    .await;
    assert_eq!(
        status_out.exit_code, EXIT_OK,
        "stderr: {}",
        status_out.stderr
    );
    let status_json: Value = serde_json::from_str(&status_out.stdout).unwrap();
    assert_eq!(status_json["status"], "ok");
    assert_eq!(status_json["penNodeId"], "aaaaaaaaaaaaaaaaaaaaaaaaaa");
    assert_eq!(status_json["account"]["accountId"], "acct-cli-01");

    let invite_out = super::run_args(vec![
        "--json".into(),
        "--data-dir".into(),
        data_arg,
        "connect".into(),
        "invite".into(),
        "--ttl".into(),
        "600".into(),
    ])
    .await;
    server.await.unwrap();

    assert_eq!(
        invite_out.exit_code, EXIT_OK,
        "stderr: {}",
        invite_out.stderr
    );
    let invite_json: Value = serde_json::from_str(&invite_out.stdout).unwrap();
    assert_eq!(invite_json["status"], "ok");
    assert_eq!(invite_json["invite"]["inviteId"], "inv_cli_01");
    assert_eq!(invite_json["invite"]["code"], "pen1:CLI_INVITE_999");
    assert_eq!(invite_json["invite"]["status"], "active");
}

#[tokio::test]
async fn run_args_connect_delete_account_requires_confirm_flag_and_login_requires_url() {
    let dir = tempfile::tempdir().unwrap();
    let data_arg = dir.path().display().to_string();

    // `connect logout --delete-account` without `--confirm-delete` exits with code 2 (NeedsApproval) without calling Pen.
    let del_out = super::run_args(vec![
        "--json".into(),
        "--data-dir".into(),
        data_arg.clone(),
        "connect".into(),
        "logout".into(),
        "--delete-account".into(),
    ])
    .await;
    assert_eq!(del_out.exit_code, EXIT_NEEDS_APPROVAL);
    let del_json: Value = serde_json::from_str(&del_out.stdout).unwrap();
    assert_eq!(del_json["status"], "needs_approval");
    assert_eq!(del_json["details"]["action"], "account.delete");
    assert_eq!(del_json["details"]["confirmFlag"], "--confirm-delete");

    // `connect login` without `--login-url` (when GOAT2_LOGIN_URL is unset) fails with login_service_unavailable.
    if std::env::var("GOAT2_LOGIN_URL")
        .ok()
        .is_none_or(|v| v.trim().is_empty())
    {
        let login_out = super::run_args(vec![
            "--json".into(),
            "--data-dir".into(),
            data_arg,
            "connect".into(),
            "login".into(),
        ])
        .await;
        assert_eq!(login_out.exit_code, EXIT_ERROR);
        let login_json: Value = serde_json::from_str(&login_out.stdout).unwrap();
        assert_eq!(login_json["status"], "error");
        assert_eq!(login_json["code"], "login_service_unavailable");
        assert!(!login_out.stdout.contains("accounts.goat.sh"));
    }
}

#[test]
fn parses_slot_run_and_validates_flags_without_echoing_env_values() {
    use super::args::SlotRunArgs;
    use super::slot::{DEFAULT_MAX_SLOTS, DEFAULT_TIMEOUT_SECS, DEFAULT_WAIT_SECS};

    let basic = parse_slice(&["slot", "run", "--", "echo", "hello"]).unwrap();
    assert!(!basic.json);
    assert_eq!(
        basic.command,
        CliCommand::SlotRun(SlotRunArgs {
            slot: None,
            dir: None,
            max_slots: DEFAULT_MAX_SLOTS,
            timeout_secs: DEFAULT_TIMEOUT_SECS,
            wait_secs: DEFAULT_WAIT_SECS,
            env: Vec::new(),
            command: vec!["echo".into(), "hello".into()],
        })
    );

    // Flags after `--` belong to the child command, not to `goat2` or `slot run`.
    let full = parse_slice(&[
        "--json",
        "slot",
        "run",
        "--slot",
        "worker_1.a-b",
        "--dir=/tmp/work",
        "--max-slots",
        "8",
        "--timeout-secs=60",
        "--wait-secs",
        "10",
        "--env",
        "FOO=bar=baz",
        "--env=SECOND=2",
        "--",
        "echo",
        "--slot",
        "ignored",
        "-h",
        "--json",
    ])
    .unwrap();
    assert!(full.json);
    assert_eq!(
        full.command,
        CliCommand::SlotRun(SlotRunArgs {
            slot: Some("worker_1.a-b".into()),
            dir: Some(PathBuf::from("/tmp/work")),
            max_slots: 8,
            timeout_secs: 60,
            wait_secs: 10,
            env: vec![
                ("FOO".into(), "bar=baz".into()),
                ("SECOND".into(), "2".into()),
            ],
            command: vec![
                "echo".into(),
                "--slot".into(),
                "ignored".into(),
                "-h".into(),
                "--json".into(),
            ],
        })
    );

    // Path traversal and unsafe characters in --slot are rejected.
    for bad_slot in [
        "../escape",
        "a/b",
        "a\\b",
        ".hidden",
        "bad..name",
        "",
        "a\0b",
        &"x".repeat(65),
    ] {
        let err = parse_slice(&["slot", "run", "--slot", bad_slot, "--", "true"]).unwrap_err();
        assert_eq!(err.code, "invalid_slot_name", "slot={bad_slot:?}");
    }

    // Missing command and invalid numeric bounds are rejected.
    assert_eq!(
        parse_slice(&["slot", "run"]).unwrap_err().code,
        "invalid_arguments"
    );
    assert_eq!(
        parse_slice(&["slot", "run", "--"]).unwrap_err().code,
        "invalid_arguments"
    );
    assert_eq!(
        parse_slice(&["slot", "run", "--max-slots", "0", "--", "true"])
            .unwrap_err()
            .code,
        "invalid_arguments"
    );
    assert_eq!(
        parse_slice(&["slot", "run", "--max-slots", "65", "--", "true"])
            .unwrap_err()
            .code,
        "invalid_arguments"
    );
    assert_eq!(
        parse_slice(&["slot", "run", "--timeout-secs", "0", "--", "true"])
            .unwrap_err()
            .code,
        "invalid_arguments"
    );
    assert_eq!(
        parse_slice(&["slot", "run", "--timeout-secs", "86401", "--", "true"])
            .unwrap_err()
            .code,
        "invalid_arguments"
    );
    assert_eq!(
        parse_slice(&["slot", "run", "--wait-secs", "3601", "--", "true"])
            .unwrap_err()
            .code,
        "invalid_arguments"
    );

    // Malformed --env errors MUST never echo secret values.
    let no_eq = parse_slice(&[
        "slot",
        "run",
        "--env",
        "SUPER_SECRET_CANARY_NO_EQUALS",
        "--",
        "true",
    ])
    .unwrap_err();
    assert_eq!(no_eq.code, "invalid_arguments");
    assert!(!no_eq.message.contains("SUPER_SECRET_CANARY_NO_EQUALS"));

    let bad_key = parse_slice(&[
        "slot",
        "run",
        "--env=1BAD=secret-token-canary-998877",
        "--",
        "true",
    ])
    .unwrap_err();
    assert_eq!(bad_key.code, "invalid_arguments");
    assert!(!bad_key.message.contains("secret-token-canary-998877"));
}

#[cfg(unix)]
#[tokio::test]
async fn slot_run_executes_injects_slot_env_and_scrubs_secrets() {
    let data = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let secret = "slot-secret-canary-424242";

    let out = super::run_args(vec![
        "--json".into(),
        "--data-dir".into(),
        data.path().display().to_string(),
        "slot".into(),
        "run".into(),
        "--slot".into(),
        "build-1".into(),
        "--dir".into(),
        work.path().display().to_string(),
        "--env".into(),
        format!("MY_SECRET={secret}"),
        "--".into(),
        "/bin/sh".into(),
        "-c".into(),
        "printf 'id=%s dir=%s pwd=%s sec=%s' \"$GOAT_SLOT_ID\" \"$GOAT_SLOT_DIR\" \"$(pwd -P)\" \"$MY_SECRET\"".into(),
    ])
    .await;

    assert_eq!(out.exit_code, EXIT_OK, "stderr={}", out.stderr);
    assert!(out.stderr.is_empty());
    let decoded: Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(decoded["status"], "ok");
    assert_eq!(decoded["slotId"], "build-1");
    assert_eq!(decoded["exitCode"], 0);
    assert_eq!(decoded["timedOut"], false);

    let expected_slot_dir = data.path().join("slots").join("work").join("build-1");
    assert_eq!(
        decoded["slotDir"].as_str().unwrap(),
        expected_slot_dir.display().to_string()
    );
    assert!(expected_slot_dir.is_dir());

    let stdout = decoded["stdout"].as_str().unwrap();
    assert!(stdout.contains("id=build-1"), "stdout={stdout}");
    assert!(
        stdout.contains(&format!("dir={}", expected_slot_dir.display())),
        "stdout={stdout}"
    );
    let canonical_work = std::fs::canonicalize(work.path()).unwrap();
    assert!(
        stdout.contains(&format!("pwd={}", canonical_work.display())),
        "stdout={stdout}"
    );
    assert!(!stdout.contains(secret), "secret leaked in stdout");
    assert!(!out.stdout.contains(secret), "secret leaked in json output");
    // Lockfile is released (truncated and unlocked, never unlinked) and immediately re-acquirable.
    let lock_path = data.path().join("slots").join("build-1.lock");
    assert_eq!(std::fs::read_to_string(&lock_path).unwrap(), "");
    let reacquired =
        super::slot::acquire_slot(data.path(), Some("build-1"), 1, std::time::Duration::ZERO)
            .await
            .expect("slot lock should be released after completion");
    drop(reacquired);
}

#[cfg(unix)]
#[tokio::test]
async fn slot_run_propagates_nonzero_exit_code_and_rejects_bad_dir() {
    let data = tempfile::tempdir().unwrap();

    let out = super::run_args(vec![
        "--json".into(),
        "--data-dir".into(),
        data.path().display().to_string(),
        "slot".into(),
        "run".into(),
        "--".into(),
        "/bin/sh".into(),
        "-c".into(),
        "echo fail-msg >&2; exit 42".into(),
    ])
    .await;

    assert_eq!(out.exit_code, 42);
    let decoded: Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(decoded["status"], "error");
    assert_eq!(decoded["code"], "command_failed");
    assert_eq!(decoded["exitCode"], 42);
    assert_eq!(decoded["timedOut"], false);
    assert!(decoded["stderr"].as_str().unwrap().contains("fail-msg"));

    // Non-existent --dir returns invalid_dir.
    let bad_dir = data.path().join("does-not-exist");
    let bad_out = super::run_args(vec![
        "--json".into(),
        "--data-dir".into(),
        data.path().display().to_string(),
        "slot".into(),
        "run".into(),
        "--dir".into(),
        bad_dir.display().to_string(),
        "--".into(),
        "true".into(),
    ])
    .await;
    assert_eq!(bad_out.exit_code, EXIT_ERROR);
    let bad_json: Value = serde_json::from_str(&bad_out.stdout).unwrap();
    assert_eq!(bad_json["code"], "invalid_dir");
}

#[cfg(unix)]
#[tokio::test]
async fn slot_run_enforces_max_slots_concurrency_cap_and_wait_recovery() {
    use std::time::Duration;

    let data = tempfile::tempdir().unwrap();
    // Hold the single slot in a 1-slot pool.
    let lease = super::slot::acquire_slot(data.path(), None, 1, Duration::ZERO)
        .await
        .expect("acquire slot-0");
    assert_eq!(lease.slot_id(), "slot-0");

    // Immediate run with --max-slots 1 and --wait-secs 0 must fail with slot_busy.
    let busy_out = super::run_args(vec![
        "--json".into(),
        "--data-dir".into(),
        data.path().display().to_string(),
        "slot".into(),
        "run".into(),
        "--max-slots".into(),
        "1".into(),
        "--wait-secs".into(),
        "0".into(),
        "--".into(),
        "true".into(),
    ])
    .await;
    assert_eq!(busy_out.exit_code, EXIT_ERROR);
    let busy_json: Value = serde_json::from_str(&busy_out.stdout).unwrap();
    assert_eq!(busy_json["code"], "slot_busy");

    // With --max-slots 2, a second run acquires slot-1 cleanly while slot-0 is still held.
    let second_out = super::run_args(vec![
        "--json".into(),
        "--data-dir".into(),
        data.path().display().to_string(),
        "slot".into(),
        "run".into(),
        "--max-slots".into(),
        "2".into(),
        "--".into(),
        "/bin/sh".into(),
        "-c".into(),
        "printf '%s' \"$GOAT_SLOT_ID\"".into(),
    ])
    .await;
    assert_eq!(second_out.exit_code, EXIT_OK);
    let second_json: Value = serde_json::from_str(&second_out.stdout).unwrap();
    assert_eq!(second_json["slotId"], "slot-1");

    // Releasing slot-0 lets a waiting runner acquire slot-0.
    let data_path = data.path().to_path_buf();
    let release_task = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(80)).await;
        drop(lease);
    });
    let waited = super::slot::acquire_slot(&data_path, None, 1, Duration::from_secs(5))
        .await
        .expect("waited slot acquisition should succeed after release");
    assert_eq!(waited.slot_id(), "slot-0");
    release_task.await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn slot_run_timeout_kills_and_reaps_child_after_startup_signal() {
    use super::args::SlotRunArgs;
    use std::time::Duration;

    let data = tempfile::tempdir().unwrap();
    let ready_file = data.path().join("child.ready");
    let pid_file = data.path().join("child.pid");

    // Child proves startup by writing its PID and creating the ready marker BEFORE the short
    // timeout deadline is armed, then sleeps indefinitely until killed.
    let script = format!(
        "echo $$ > '{}'; touch '{}'; exec sleep 60",
        pid_file.display(),
        ready_file.display()
    );
    let args = SlotRunArgs {
        slot: Some("timeout-slot".into()),
        dir: Some(data.path().to_path_buf()),
        max_slots: 1,
        timeout_secs: 1,
        wait_secs: 0,
        env: Vec::new(),
        command: vec!["/bin/sh".into(), "-c".into(), script],
    };

    let outcome = super::slot::execute_with_options(
        data.path(),
        &args,
        Duration::from_millis(150),
        Duration::ZERO,
        Some(&ready_file),
    )
    .await;

    match outcome {
        CliOutcome::Exited { exit_code, payload } => {
            assert_eq!(exit_code, EXIT_ERROR);
            assert_eq!(payload["slotId"], "timeout-slot");
            assert_eq!(payload["timedOut"], true);
            assert!(payload["exitCode"].is_null());
        }
        other => panic!("expected Exited on timeout, got {other:?}"),
    }

    // Slot lock must be released after timeout (truncated and immediately re-acquirable).
    let lock_path = data.path().join("slots").join("timeout-slot.lock");
    assert_eq!(std::fs::read_to_string(&lock_path).unwrap(), "");
    let reacquired =
        super::slot::acquire_slot(data.path(), Some("timeout-slot"), 1, Duration::ZERO)
            .await
            .expect("slot lock should be released after timeout");
    drop(reacquired);

    // Child process must be dead and reaped.
    let pid_text = std::fs::read_to_string(&pid_file).expect("child wrote pid before timeout");
    let child_pid: u32 = pid_text.trim().parse().expect("valid child pid");
    // Brief bounded poll for kernel process table update after SIGKILL + waitpid.
    let mut alive = true;
    for _ in 0..20 {
        if !super::slot::is_pid_alive(child_pid) {
            alive = false;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(!alive, "timed-out child process {child_pid} still alive");
}

#[cfg(unix)]
#[tokio::test]
async fn slot_run_recovers_stale_or_unheld_lockfiles() {
    let data = tempfile::tempdir().unwrap();
    let slots_dir = data.path().join("slots");
    std::fs::create_dir_all(&slots_dir).unwrap();

    // Write a stale lockfile referencing a dead PID (and holding no flock).
    let stale_lock = slots_dir.join("slot-0.lock");
    std::fs::write(
        &stale_lock,
        r#"{"pid":4194300,"acquiredAt":"2020-01-01T00:00:00Z","slot":"slot-0"}"#,
    )
    .unwrap();

    let out = super::run_args(vec![
        "--json".into(),
        "--data-dir".into(),
        data.path().display().to_string(),
        "slot".into(),
        "run".into(),
        "--max-slots".into(),
        "1".into(),
        "--".into(),
        "/bin/sh".into(),
        "-c".into(),
        "printf 'recovered:%s' \"$GOAT_SLOT_ID\"".into(),
    ])
    .await;

    assert_eq!(
        out.exit_code, EXIT_OK,
        "stdout={} stderr={}",
        out.stdout, out.stderr
    );
    let decoded: Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(decoded["slotId"], "slot-0");
    assert_eq!(decoded["stdout"], "recovered:slot-0");
    assert_eq!(
        std::fs::read_to_string(&stale_lock).unwrap(),
        "",
        "stale lockfile metadata cleared after recovery run"
    );
    let reacquired =
        super::slot::acquire_slot(data.path(), Some("slot-0"), 1, std::time::Duration::ZERO)
            .await
            .expect("slot-0 should be unlocked after recovery run");
    drop(reacquired);
}

#[cfg(unix)]
#[tokio::test]
async fn slot_run_kills_background_descendants_and_preserves_stdout() {
    use std::time::{Duration, Instant};

    let data = tempfile::tempdir().unwrap();
    let ready_file = data.path().join("bg.ready");
    let pid_file = data.path().join("bg.pid");

    // Spawn a background descendant that proves startup (ready marker + PID file) while
    // inheriting stdout/stderr, then print visible output and exit immediately.
    let script = format!(
        "(touch '{}'; exec sleep 20) & bg=$!; echo \"$bg\" > '{}'; while [ ! -f '{}' ]; do :; done; echo visible-output",
        ready_file.display(),
        pid_file.display(),
        ready_file.display(),
    );

    let started = Instant::now();
    let out = super::run_args(vec![
        "--json".into(),
        "--data-dir".into(),
        data.path().display().to_string(),
        "slot".into(),
        "run".into(),
        "--slot".into(),
        "bg-descendant".into(),
        "--".into(),
        "/bin/sh".into(),
        "-c".into(),
        script,
    ])
    .await;

    assert!(
        started.elapsed() < Duration::from_secs(5),
        "background descendant should be killed immediately rather than holding pipes open"
    );
    assert_eq!(
        out.exit_code, EXIT_OK,
        "stdout={} stderr={}",
        out.stdout, out.stderr
    );
    let decoded: Value = serde_json::from_str(&out.stdout).unwrap();
    let stdout = decoded["stdout"].as_str().unwrap();
    assert!(
        stdout.contains("visible-output"),
        "expected visible-output in stdout, got: {stdout:?}"
    );

    let bg_pid: u32 = std::fs::read_to_string(&pid_file)
        .expect("background pid recorded")
        .trim()
        .parse()
        .expect("valid background pid");
    let mut alive = true;
    for _ in 0..40 {
        if !super::slot::is_pid_alive(bg_pid) {
            alive = false;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        !alive,
        "background descendant {bg_pid} must be terminated on child exit"
    );
}

#[tokio::test]
async fn collect_stream_preserves_partial_bytes_on_drain_timeout() {
    use std::time::Duration;
    use tokio::io::AsyncWriteExt;

    let (mut writer, reader) = tokio::io::duplex(1024);
    let task = super::slot::spawn_stream_reader(reader, 1024);
    writer.write_all(b"partial-visible-output\n").await.unwrap();
    writer.flush().await.unwrap();

    // Keep `writer` open so the reader blocks until drain timeout expires.
    let captured =
        super::slot::collect_stream_with_timeout(Some(task), Duration::from_millis(80)).await;
    drop(writer);

    assert!(
        captured.truncated,
        "drain timeout must set truncated = true"
    );
    assert_eq!(
        String::from_utf8_lossy(&captured.bytes),
        "partial-visible-output\n",
        "partial bytes must be preserved on drain timeout"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn slot_run_smart_env_scrubbing_preserves_benign_values_and_redacts_secrets() {
    let data = tempfile::tempdir().unwrap();
    let token = "supersecret_token_1234";
    let opaque = "opaque0123456789xyz";

    let collected = super::slot::collect_secret_env_values(&[
        ("DEBUG".into(), "1".into()),
        ("NODE_ENV".into(), "production".into()),
        ("PATH".into(), "/usr/bin:/bin".into()),
        ("AUTH".into(), "ab".into()),
        ("API_TOKEN".into(), token.into()),
        ("GH_PAT".into(), "pat_val_99".into()),
        ("CUSTOM_KEY".into(), "kval".into()),
        ("NOTES".into(), "a normal sentence with spaces".into()),
        ("OPAQUE_FLAG".into(), opaque.into()),
    ]);
    assert!(!collected.contains(&"1".to_owned()));
    assert!(!collected.contains(&"production".to_owned()));
    assert!(!collected.contains(&"/usr/bin:/bin".to_owned()));
    assert!(!collected.contains(&"ab".to_owned()));
    assert!(!collected.contains(&"a normal sentence with spaces".to_owned()));
    assert!(collected.contains(&token.to_owned()));
    assert!(collected.contains(&"pat_val_99".to_owned()));
    assert!(collected.contains(&"kval".to_owned()));
    assert!(collected.contains(&opaque.to_owned()));

    let out = super::run_args(vec![
        "--json".into(),
        "--data-dir".into(),
        data.path().display().to_string(),
        "slot".into(),
        "run".into(),
        "--slot".into(),
        "smart-scrub".into(),
        "--env".into(),
        "DEBUG=1".into(),
        "--env".into(),
        "NODE_ENV=production".into(),
        "--env".into(),
        format!("API_TOKEN={token}"),
        "--env".into(),
        format!("OPAQUE_FLAG={opaque}"),
        "--".into(),
        "/bin/sh".into(),
        "-c".into(),
        "printf 'build 1 of 10 done env=%s tok=%s op=%s' \"$NODE_ENV\" \"$API_TOKEN\" \"$OPAQUE_FLAG\"".into(),
    ])
    .await;

    assert_eq!(out.exit_code, EXIT_OK, "stderr={}", out.stderr);
    let decoded: Value = serde_json::from_str(&out.stdout).unwrap();
    let stdout = decoded["stdout"].as_str().unwrap();
    assert!(
        stdout.contains("build 1 of 10 done env=production"),
        "benign env values must not corrupt normal output: {stdout:?}"
    );
    assert!(
        stdout.contains("tok=[REDACTED]"),
        "secret token must be scrubbed to [REDACTED]: {stdout:?}"
    );
    assert!(
        stdout.contains("op=[REDACTED]"),
        "opaque token must be scrubbed to [REDACTED]: {stdout:?}"
    );
    assert!(!stdout.contains(token));
    assert!(!stdout.contains(opaque));
    assert!(!out.stdout.contains(token));
    assert!(!out.stdout.contains(opaque));
}

#[test]
fn parses_new_domain_subcommands_and_aliases() {
    // config
    assert_eq!(
        parse_slice(&["config", "keys"]).unwrap().command,
        CliCommand::Config(ConfigCommand::Keys)
    );
    assert_eq!(
        parse_slice(&["config", "export", "--json"])
            .unwrap()
            .command,
        CliCommand::Config(ConfigCommand::Export)
    );

    // mcp
    assert_eq!(
        parse_slice(&["mcp", "list"]).unwrap().command,
        CliCommand::Mcp(McpCommand::List)
    );
    assert_eq!(
        parse_slice(&["mcp", "get", "github"]).unwrap().command,
        CliCommand::Mcp(McpCommand::Get {
            name: "github".into(),
        })
    );
    assert_eq!(
        parse_slice(&[
            "mcp",
            "add",
            "fs",
            "--stdio",
            "npx",
            "--arg",
            "-y",
            "--arg=@modelcontextprotocol/server-filesystem",
            "--env",
            "API_KEY=val1",
            "--env=MODE=ro",
            "--env-from-env",
            "TOKEN_VAR",
            "--env-from-env=CUSTOM_KEY=HOST_ENV_VAR",
            "--disabled",
        ])
        .unwrap()
        .command,
        CliCommand::Mcp(McpCommand::AddStdio {
            name: "fs".into(),
            command: "npx".into(),
            args: vec![
                "-y".into(),
                "@modelcontextprotocol/server-filesystem".into(),
            ],
            env: vec![
                ("API_KEY".into(), "val1".into()),
                ("MODE".into(), "ro".into()),
            ],
            env_from_env: vec![
                ("TOKEN_VAR".into(), "TOKEN_VAR".into()),
                ("CUSTOM_KEY".into(), "HOST_ENV_VAR".into()),
            ],
            disabled: true,
        })
    );
    assert_eq!(
        parse_slice(&[
            "mcp",
            "add",
            "remote",
            "--http=https://mcp.example.com/rpc",
            "--header",
            "Authorization=Bearer tok",
            "--header=X-Client=goat",
            "--header-from-env",
            "X-Api-Key=REMOTE_API_KEY",
        ])
        .unwrap()
        .command,
        CliCommand::Mcp(McpCommand::AddHttp {
            name: "remote".into(),
            url: "https://mcp.example.com/rpc".into(),
            headers: vec![
                ("Authorization".into(), "Bearer tok".into()),
                ("X-Client".into(), "goat".into()),
            ],
            headers_from_env: vec![("X-Api-Key".into(), "REMOTE_API_KEY".into())],
            disabled: false,
        })
    );
    assert_eq!(
        parse_slice(&["mcp", "enable", "fs"]).unwrap().command,
        CliCommand::Mcp(McpCommand::Enable { name: "fs".into() })
    );
    assert_eq!(
        parse_slice(&["mcp", "disable", "fs"]).unwrap().command,
        CliCommand::Mcp(McpCommand::Disable { name: "fs".into() })
    );
    assert_eq!(
        parse_slice(&["mcp", "remove", "fs"]).unwrap().command,
        CliCommand::Mcp(McpCommand::Remove { name: "fs".into() })
    );

    // bot / bots
    assert_eq!(
        parse_slice(&["bot", "list"]).unwrap().command,
        CliCommand::Bot(BotCommand::List)
    );
    assert_eq!(
        parse_slice(&["bots", "get", "main"]).unwrap().command,
        CliCommand::Bot(BotCommand::Get {
            bot_id: "main".into(),
        })
    );
    assert_eq!(
        parse_slice(&[
            "bot",
            "create",
            "--name",
            "Release Bot",
            "--provider",
            "codex",
            "--model=gpt-6-luna",
            "--instructions",
            "Check CI status.",
        ])
        .unwrap()
        .command,
        CliCommand::Bot(BotCommand::Create {
            name: "Release Bot".into(),
            provider: Some("codex".into()),
            model: Some("gpt-6-luna".into()),
            instructions: Some("Check CI status.".into()),
        })
    );
    assert_eq!(
        parse_slice(&[
            "bot",
            "update",
            "bot-123",
            "--name=Renamed",
            "--provider=codex",
            "--model",
            "gpt-5.4",
            "--instructions=Be concise.",
        ])
        .unwrap()
        .command,
        CliCommand::Bot(BotCommand::Update {
            bot_id: "bot-123".into(),
            name: Some("Renamed".into()),
            provider: Some("codex".into()),
            model: Some("gpt-5.4".into()),
            instructions: Some("Be concise.".into()),
        })
    );

    // secret / secrets
    assert_eq!(
        parse_slice(&["secret", "list"]).unwrap().command,
        CliCommand::Secret(SecretCommand::List)
    );
    assert_eq!(
        parse_slice(&["secrets", "set", "api_key", "--stdin"])
            .unwrap()
            .command,
        CliCommand::Secret(SecretCommand::Set {
            name: "api_key".into(),
            source: SecretValueSource::Stdin,
        })
    );
    assert_eq!(
        parse_slice(&["secret", "set", "api_key", "--from-env", "MY_API_KEY"])
            .unwrap()
            .command,
        CliCommand::Secret(SecretCommand::Set {
            name: "api_key".into(),
            source: SecretValueSource::FromEnv("MY_API_KEY".into()),
        })
    );
    assert_eq!(
        parse_slice(&["secret", "set", "api_key", "--from-env=MY_API_KEY"])
            .unwrap()
            .command,
        CliCommand::Secret(SecretCommand::Set {
            name: "api_key".into(),
            source: SecretValueSource::FromEnv("MY_API_KEY".into()),
        })
    );
    assert_eq!(
        parse_slice(&["secret", "delete", "api_key"])
            .unwrap()
            .command,
        CliCommand::Secret(SecretCommand::Delete {
            name: "api_key".into(),
        })
    );

    // schedule / schedules
    assert_eq!(
        parse_slice(&["schedule", "list"]).unwrap().command,
        CliCommand::Schedule(ScheduleCommand::List)
    );
    assert_eq!(
        parse_slice(&["schedules", "status"]).unwrap().command,
        CliCommand::Schedule(ScheduleCommand::Status)
    );
    assert_eq!(
        parse_slice(&["schedule", "run", "task-1"]).unwrap().command,
        CliCommand::Schedule(ScheduleCommand::Run {
            id: "task-1".into(),
        })
    );
    assert_eq!(
        parse_slice(&["schedule", "delete", "task-1"])
            .unwrap()
            .command,
        CliCommand::Schedule(ScheduleCommand::Delete {
            id: "task-1".into(),
        })
    );

    // ssh
    assert_eq!(
        parse_slice(&["ssh", "list"]).unwrap().command,
        CliCommand::Ssh(SshCommand::List)
    );
    assert_eq!(
        parse_slice(&["ssh", "status"]).unwrap().command,
        CliCommand::Ssh(SshCommand::Status { host: None })
    );
    assert_eq!(
        parse_slice(&["ssh", "status", "Build Mac"])
            .unwrap()
            .command,
        CliCommand::Ssh(SshCommand::Status {
            host: Some("Build Mac".into()),
        })
    );

    // channel / channels
    assert_eq!(
        parse_slice(&["channel", "list"]).unwrap().command,
        CliCommand::Channel(ChannelCommand::List)
    );
    assert_eq!(
        parse_slice(&["channels", "status", "--data-dir", "/tmp/goat-ch", "--json"])
            .unwrap()
            .command,
        CliCommand::Channel(ChannelCommand::Status)
    );
}

#[test]
fn rejects_invalid_domain_flags_without_leaking_secrets() {
    // Positional secret argument on `secret set` must be explicitly refused without echoing it.
    let canary = "raw-secret-canary-do-not-echo-98765";
    let err = parse_slice(&["secret", "set", "my_token", canary, "--json"]).unwrap_err();
    assert_eq!(err.code, "insecure_secret_argument");
    assert!(err.json);
    assert!(!err.message.contains(canary));

    let err_with_stdin =
        parse_slice(&["secret", "set", "my_token", canary, "--stdin"]).unwrap_err();
    assert_eq!(err_with_stdin.code, "insecure_secret_argument");
    assert!(!err_with_stdin.message.contains(canary));

    // Secret source conflicts / missing source.
    assert_eq!(
        parse_slice(&["secret", "set", "my_token"])
            .unwrap_err()
            .code,
        "invalid_arguments"
    );
    assert_eq!(
        parse_slice(&["secret", "set", "my_token", "--stdin", "--from-env", "FOO"])
            .unwrap_err()
            .code,
        "invalid_arguments"
    );

    // MCP add validation and secret-safe parse errors.
    let header_secret = "Bearer super-secret-mcp-header-canary-54321";
    let bad_mix = parse_slice(&[
        "mcp",
        "add",
        "srv",
        "--stdio",
        "npx",
        "--header",
        &format!("Authorization={header_secret}"),
    ])
    .unwrap_err();
    assert_eq!(bad_mix.code, "invalid_arguments");
    assert!(!bad_mix.message.contains(header_secret));

    let bad_http_env = parse_slice(&[
        "mcp",
        "add",
        "srv",
        "--http",
        "https://mcp.example.com",
        "--env",
        &format!("TOKEN={header_secret}"),
    ])
    .unwrap_err();
    assert_eq!(bad_http_env.code, "invalid_arguments");
    assert!(!bad_http_env.message.contains(header_secret));

    let bad_pair = parse_slice(&[
        "mcp",
        "add",
        "srv",
        "--http",
        "https://mcp.example.com",
        "--header",
        header_secret,
    ])
    .unwrap_err();
    assert_eq!(bad_pair.code, "invalid_arguments");
    assert!(!bad_pair.message.contains(header_secret));

    let empty_header_key = parse_slice(&[
        "mcp",
        "add",
        "srv",
        "--http",
        "https://mcp.example.com",
        "--header",
        &format!("={header_secret}"),
    ])
    .unwrap_err();
    assert_eq!(empty_header_key.code, "invalid_arguments");
    assert!(!empty_header_key.message.contains(header_secret));

    // Unknown --flag=secret must not echo the value after '='.
    let unknown_flag_with_secret = parse_slice(&[
        "mcp",
        "add",
        "srv",
        "--http",
        "https://mcp.example.com",
        &format!("--headers={header_secret}"),
    ])
    .unwrap_err();
    assert_eq!(unknown_flag_with_secret.code, "invalid_arguments");
    assert!(!unknown_flag_with_secret.message.contains(header_secret));

    // Both or neither transport.
    assert_eq!(
        parse_slice(&[
            "mcp",
            "add",
            "srv",
            "--stdio",
            "npx",
            "--http",
            "https://mcp.example.com",
        ])
        .unwrap_err()
        .code,
        "invalid_arguments"
    );
    assert_eq!(
        parse_slice(&["mcp", "add", "srv"]).unwrap_err().code,
        "invalid_arguments"
    );

    // Bot validation.
    assert_eq!(
        parse_slice(&["bot", "create"]).unwrap_err().code,
        "invalid_arguments"
    );
    assert_eq!(
        parse_slice(&["bot", "create", "--name", "Ops", "--provider", "../bad"])
            .unwrap_err()
            .code,
        "invalid_instance_id"
    );
    assert_eq!(
        parse_slice(&["bot", "update", "bot-1"]).unwrap_err().code,
        "invalid_arguments"
    );
    assert_eq!(
        parse_slice(&["config", "keys", "extra"]).unwrap_err().code,
        "invalid_arguments"
    );
    assert_eq!(
        parse_slice(&["schedule", "run"]).unwrap_err().code,
        "invalid_arguments"
    );
    assert_eq!(
        parse_slice(&["ssh", "status", "a", "b"]).unwrap_err().code,
        "invalid_arguments"
    );
    assert_eq!(
        parse_slice(&["channel", "list", "extra"]).unwrap_err().code,
        "invalid_arguments"
    );
}

#[tokio::test]
async fn config_keys_lists_all_31_settings_offline() {
    let dir = tempfile::tempdir().unwrap();
    let cmd = CliCommand::Config(ConfigCommand::Keys);
    let outcome = config_cmd::execute(dir.path(), &ConfigCommand::Keys).await;

    let json_out = format_outcome(&outcome, Some(&cmd), true);
    assert_eq!(json_out.exit_code, EXIT_OK);
    let parsed: Value = serde_json::from_str(&json_out.stdout).unwrap();
    assert_eq!(parsed["status"], "ok");
    let keys = parsed["keys"].as_array().unwrap();
    // Derive expected totals from the single contract catalog (SETTINGS_SCHEMA) so adding a new
    // HostSettings field cannot leave a stale hardcoded count across CLI and host tests (#6675).
    let schema = &goat2_host_ports::mcp::control_extended::SETTINGS_SCHEMA;
    let expected_agent_count = schema
        .iter()
        .filter(|spec| spec.writable_by == "agent")
        .count();
    let expected_person_only_count = schema
        .iter()
        .filter(|spec| spec.writable_by == "person_only")
        .count();
    assert_eq!(keys.len(), schema.len());

    let agent_count = keys
        .iter()
        .filter(|entry| entry["scope"] == "agent" && entry["agentWritable"] == true)
        .count();
    let person_only_count = keys
        .iter()
        .filter(|entry| entry["scope"] == "person_only" && entry["agentWritable"] == false)
        .count();
    assert_eq!(agent_count, expected_agent_count);
    assert_eq!(person_only_count, expected_person_only_count);
    assert!(
        keys.iter()
            .any(|entry| entry["key"] == "automaticGitFetchInterval" && entry["scope"] == "agent"),
        "automaticGitFetchInterval must be listed as agent"
    );
    assert!(
        keys.iter()
            .any(|entry| entry["key"] == "mcpLazyStartServers"
                && entry["scope"] == "agent"
                && entry["agentWritable"] == true),
        "mcpLazyStartServers must be listed as agent writable"
    );
    for key in [
        "lanConnections",
        "directMode",
        "cuaStrictInputGuards",
        "finalConfirm",
        "vaultFenceEnabled",
        "enforceWorkspaceTransferInFullAccess",
        "proactiveBot",
        "enableAgentBrowserAccess",
        "memoryEpisodicRetention",
        "memoryDreamEnabled",
        "memoryDreamRequireL1Approval",
        "memorySemanticEnabled",
        "tailscaleProxyRouting",
        "cliProxyEnabled",
        "cliProxyEndpoint",
    ] {
        assert!(
            keys.iter()
                .any(|entry| entry["key"] == key && entry["scope"] == "person_only"),
            "{key} must be listed as person_only"
        );
    }

    let human_out = format_outcome(&outcome, Some(&cmd), false);
    assert_eq!(human_out.exit_code, EXIT_OK);
    assert!(human_out.stdout.contains("KEY\tTYPE\tSCOPE\tDESCRIPTION"));
    assert!(
        human_out
            .stdout
            .contains("computerUseEnabled\tboolean\tagent")
    );
    assert!(human_out.stdout.contains("mcpServers\tobject\tperson_only"));
    assert!(
        human_out
            .stdout
            .contains("memoryEnabled\tboolean\tperson_only")
    );
    assert!(
        human_out
            .stdout
            .contains("memorySyncEnabled\tboolean\tperson_only")
    );
}

#[tokio::test]
async fn secret_cmd_round_trip_never_prints_secret_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let secret_canary = "sk-top-secret-canary-bytes-never-print-777888";

    // Initially empty.
    let list_empty =
        secret_cmd::execute_with_reader(dir.path(), &SecretCommand::List, std::io::empty()).await;
    let empty_human = format_outcome(
        &list_empty,
        Some(&CliCommand::Secret(SecretCommand::List)),
        false,
    );
    assert_eq!(empty_human.exit_code, EXIT_OK);
    assert_eq!(empty_human.stdout, "No secrets stored.");

    // Store secret via stdin reader.
    let set_cmd = SecretCommand::Set {
        name: "service_api_key".into(),
        source: SecretValueSource::Stdin,
    };
    let set_outcome = secret_cmd::execute_with_reader(
        dir.path(),
        &set_cmd,
        format!("{secret_canary}\n").as_bytes(),
    )
    .await;
    let set_cli = CliCommand::Secret(set_cmd);
    let set_human = format_outcome(&set_outcome, Some(&set_cli), false);
    let set_json = format_outcome(&set_outcome, Some(&set_cli), true);
    assert_eq!(set_human.exit_code, EXIT_OK);
    assert_eq!(set_human.stdout, "Stored secret service_api_key.");
    assert!(!set_human.stdout.contains(secret_canary));
    assert!(!set_human.stderr.contains(secret_canary));
    assert!(!set_json.stdout.contains(secret_canary));
    assert!(!set_json.stderr.contains(secret_canary));

    // List secrets returns only names, never values.
    let list_outcome =
        secret_cmd::execute_with_reader(dir.path(), &SecretCommand::List, std::io::empty()).await;
    let list_cli = CliCommand::Secret(SecretCommand::List);
    let list_human = format_outcome(&list_outcome, Some(&list_cli), false);
    let list_json = format_outcome(&list_outcome, Some(&list_cli), true);
    assert_eq!(list_human.exit_code, EXIT_OK);
    assert!(list_human.stdout.contains("service_api_key\tset"));
    assert!(!list_human.stdout.contains(secret_canary));
    assert!(!list_json.stdout.contains(secret_canary));

    // Delete secret.
    let del_cmd = SecretCommand::Delete {
        name: "service_api_key".into(),
    };
    let del_outcome = secret_cmd::execute_with_reader(dir.path(), &del_cmd, std::io::empty()).await;
    let del_cli = CliCommand::Secret(del_cmd);
    let del_human = format_outcome(&del_outcome, Some(&del_cli), false);
    assert_eq!(del_human.exit_code, EXIT_OK);
    assert_eq!(del_human.stdout, "Deleted secret service_api_key.");
    assert!(!del_human.stdout.contains(secret_canary));

    // Deleting again returns secret_not_found.
    let del_missing = secret_cmd::execute_with_reader(
        dir.path(),
        &SecretCommand::Delete {
            name: "service_api_key".into(),
        },
        std::io::empty(),
    )
    .await;
    assert_eq!(del_missing.exit_code(), EXIT_ERROR);
    match del_missing {
        CliOutcome::Error { code, .. } => assert_eq!(code, "secret_not_found"),
        other => panic!("expected secret_not_found, got {other:?}"),
    }

    // F1 regression guard: host-internal secrets in `<data_dir>/secrets` are isolated from
    // CLI secrets in `<data_dir>/secrets/cli` and reserved prefixes are rejected.
    use crate::secrets::{FileSecretStore, SecretStore};
    let host_store = FileSecretStore::open(dir.path().join("secrets")).unwrap();
    host_store
        .set("mcp_server_docs_env_b64_TOKEN", b"{\"kind\":\"raw\"}")
        .unwrap();
    host_store
        .set("secret-request-deadbeef", b"pending")
        .unwrap();

    // CLI list must NOT expose host-internal entries.
    let isolated_list =
        secret_cmd::execute_with_reader(dir.path(), &SecretCommand::List, std::io::empty()).await;
    match isolated_list {
        CliOutcome::Applied(val) => {
            assert_eq!(val["secrets"].as_array().map(Vec::len), Some(0), "{val}");
        }
        other => panic!("expected Applied, got {other:?}"),
    }

    // CLI set/delete must reject host-internal reserved prefixes.
    for reserved in ["mcp_server_docs_env_b64_TOKEN", "secret-request-deadbeef"] {
        let set_err = secret_cmd::execute_with_reader(
            dir.path(),
            &SecretCommand::Set {
                name: reserved.into(),
                source: SecretValueSource::Stdin,
            },
            std::io::Cursor::new(b"value\n"),
        )
        .await;
        match set_err {
            CliOutcome::Error { code, .. } => assert_eq!(code, "reserved_secret_name"),
            other => panic!("expected reserved_secret_name for {reserved}, got {other:?}"),
        }
        let del_err = secret_cmd::execute_with_reader(
            dir.path(),
            &SecretCommand::Delete {
                name: reserved.into(),
            },
            std::io::empty(),
        )
        .await;
        match del_err {
            CliOutcome::Error { code, .. } => assert_eq!(code, "reserved_secret_name"),
            other => panic!("expected reserved_secret_name for {reserved}, got {other:?}"),
        }
    }
    // Host-internal entries remain intact.
    assert!(
        host_store
            .get("mcp_server_docs_env_b64_TOKEN")
            .unwrap()
            .is_some()
    );
    assert!(host_store.get("secret-request-deadbeef").unwrap().is_some());
}

fn sample_task_record(
    id: &str,
    title: &str,
    enabled: bool,
    schedule: StoredSchedule,
    next_run_at_ms: Option<i64>,
    last_run_status: LastRunStatus,
) -> TaskRecord {
    TaskRecord {
        id: id.to_owned(),
        project_id: "proj-1".to_owned(),
        title: title.to_owned(),
        prompt: "Run daily check".to_owned(),
        enabled,
        bound_thread_id: None,
        fresh_session: false,
        schedule,
        notification_policy: StoredNotificationPolicy::AllRuns,
        next_run_at_ms,
        last_run_status,
        last_run: None,
        recent_runs: Vec::new(),
        last_run_error: None,
        run_count: 0,
        last_run_at_ms: None,
        webhook_token: None,
        webhook_secret_digest: None,
        webhook_signature_secret_ref: None,
        creator_model_selection: None,
        creator_runtime_mode: None,
        creator_cwd: None,
        creator_project_id: None,
        gate_script: None,
        gate_timeout_ms: None,
        timing: Default::default(),
        created_at_ms: 1_700_000_000_000,
        updated_at_ms: 1_700_000_000_000,
        starts_at_ms: None,
        expires_at_ms: None,
    }
}

#[tokio::test]
async fn schedule_cmd_list_status_and_delete_against_real_store() {
    let dir = tempfile::tempdir().unwrap();

    // Before any DB exists, list returns empty and status reports 0 tasks.
    let empty_list = schedule_cmd::execute(dir.path(), &ScheduleCommand::List).await;
    let empty_list_human = format_outcome(
        &empty_list,
        Some(&CliCommand::Schedule(ScheduleCommand::List)),
        false,
    );
    assert_eq!(empty_list_human.exit_code, EXIT_OK);
    assert_eq!(empty_list_human.stdout, "No scheduled tasks found.");

    let empty_delete = schedule_cmd::execute(
        dir.path(),
        &ScheduleCommand::Delete {
            id: "missing-task".into(),
        },
    )
    .await;
    match empty_delete {
        CliOutcome::Error { code, .. } => assert_eq!(code, "scheduled_task_not_found"),
        other => panic!("expected scheduled_task_not_found, got {other:?}"),
    }

    // Seed real SQLite schedule store.
    let mut store = ScheduleStore::open(dir.path()).unwrap();
    store
        .insert_task(&sample_task_record(
            "task-interval",
            "Hourly Health",
            true,
            StoredSchedule::Interval {
                every_ms: 3_600_000,
            },
            Some(1_800_000_000_000),
            LastRunStatus::Succeeded,
        ))
        .unwrap();
    store
        .insert_task(&sample_task_record(
            "task-fixed",
            "Nightly Audit",
            false,
            StoredSchedule::FixedTime {
                time_of_day: "03:00".into(),
                weekdays: None,
            },
            None,
            LastRunStatus::Failed,
        ))
        .unwrap();
    store
        .insert_task(&sample_task_record(
            "task-webhook",
            "PR Hook",
            true,
            StoredSchedule::Webhook {
                signature: None,
                max_delivery_age_minutes: None,
                dedupe: None,
                filters: None,
                allow_checks_without_pull_request: None,
                capture_mode: None,
            },
            None,
            LastRunStatus::Never,
        ))
        .unwrap();
    drop(store);

    // List tasks.
    let list_outcome = schedule_cmd::execute(dir.path(), &ScheduleCommand::List).await;
    let list_cli = CliCommand::Schedule(ScheduleCommand::List);
    let list_json = format_outcome(&list_outcome, Some(&list_cli), true);
    assert_eq!(list_json.exit_code, EXIT_OK);
    let decoded: Value = serde_json::from_str(&list_json.stdout).unwrap();
    assert_eq!(decoded["tasks"].as_array().unwrap().len(), 3);

    let list_human = format_outcome(&list_outcome, Some(&list_cli), false);
    assert!(
        list_human
            .stdout
            .contains("task-interval\tHourly Health\tenabled\tinterval")
    );
    assert!(
        list_human
            .stdout
            .contains("task-fixed\tNightly Audit\tdisabled\tfixed_time\tfailed")
    );

    // Status summary.
    let status_outcome = schedule_cmd::execute(dir.path(), &ScheduleCommand::Status).await;
    let status_cli = CliCommand::Schedule(ScheduleCommand::Status);
    let status_json = format_outcome(&status_outcome, Some(&status_cli), true);
    let decoded: Value = serde_json::from_str(&status_json.stdout).unwrap();
    assert_eq!(decoded["hostRunning"], false);
    assert_eq!(decoded["total"], 3);
    assert_eq!(decoded["enabled"], 2);
    assert_eq!(decoded["disabled"], 1);
    assert_eq!(decoded["succeeded"], 1);
    assert_eq!(decoded["failed"], 1);
    assert_eq!(decoded["neverRun"], 1);
    assert_eq!(decoded["nextTaskId"], "task-interval");
    assert!(decoded["nextRunAt"].as_str().is_some());

    let status_human = format_outcome(&status_outcome, Some(&status_cli), false);
    assert!(
        status_human
            .stdout
            .contains("Schedule status: host=stopped | total=3 (enabled=2, disabled=1)")
    );
    assert!(status_human.stdout.contains("Next run:"));
    assert!(status_human.stdout.contains("(task-interval)"));

    // F2 regression guard: targeted schedule_immediate_run updates ONLY next_run_at_ms &
    // updated_at_ms without overwriting run_count/last_run_status, and refuses disabled tasks.
    {
        let mut store = ScheduleStore::open(dir.path()).unwrap();
        assert!(
            store
                .schedule_immediate_run("task-interval", 1_750_000_000_000)
                .unwrap()
        );
        assert!(
            !store
                .schedule_immediate_run("task-fixed", 1_750_000_000_000)
                .unwrap()
        );
        let updated = store.get_task("task-interval").unwrap().unwrap();
        assert_eq!(updated.next_run_at_ms, Some(1_750_000_000_000));
        assert_eq!(updated.last_run_status, LastRunStatus::Succeeded);
        assert_eq!(updated.run_count, 0);
    }

    // Run refuses when host is not running.
    let run_stopped = schedule_cmd::execute(
        dir.path(),
        &ScheduleCommand::Run {
            id: "task-interval".into(),
        },
    )
    .await;
    match run_stopped {
        CliOutcome::Error { code, .. } => assert_eq!(code, "host_not_running"),
        other => panic!("expected host_not_running, got {other:?}"),
    }

    // Delete removes the task cleanly.
    let del_outcome = schedule_cmd::execute(
        dir.path(),
        &ScheduleCommand::Delete {
            id: "task-fixed".into(),
        },
    )
    .await;
    let del_cli = CliCommand::Schedule(ScheduleCommand::Delete {
        id: "task-fixed".into(),
    });
    let del_human = format_outcome(&del_outcome, Some(&del_cli), false);
    assert_eq!(del_human.exit_code, EXIT_OK);
    assert_eq!(del_human.stdout, "Deleted scheduled task task-fixed.");

    // Second delete returns scheduled_task_not_found.
    let del_again = schedule_cmd::execute(
        dir.path(),
        &ScheduleCommand::Delete {
            id: "task-fixed".into(),
        },
    )
    .await;
    match del_again {
        CliOutcome::Error { code, .. } => assert_eq!(code, "scheduled_task_not_found"),
        other => panic!("expected scheduled_task_not_found, got {other:?}"),
    }
}

#[test]
fn formats_all_new_domains_in_human_and_json_with_redaction() {
    let secret_tok = "Authorization: Bearer format_secret_canary_999888777";

    // mcp list
    let mcp_list_cmd = CliCommand::Mcp(McpCommand::List);
    let mcp_payload = json!({
        "servers": [
            {
                "name": "docs",
                "transport": "http",
                "enabled": true,
                "url": "https://docs.example.com/mcp",
                "headerKeys": ["Authorization"],
                "headers": { "Authorization": { "hasValue": true, "source": "stored" } }
            }
        ]
    });
    let mcp_human = format_outcome(
        &CliOutcome::Applied(mcp_payload.clone()),
        Some(&mcp_list_cmd),
        false,
    );
    assert!(
        mcp_human
            .stdout
            .contains("NAME\tTRANSPORT\tSTATE\tTARGET\tSECRETS")
    );
    assert!(
        mcp_human
            .stdout
            .contains("docs\thttp\tenabled\thttps://docs.example.com/mcp\t1")
    );

    // bot list
    let bot_list_cmd = CliCommand::Bot(BotCommand::List);
    let bot_payload = json!({
        "bots": [
            {
                "botId": "main",
                "name": "GOAT",
                "role": "main",
                "defaultModelSelection": { "instanceId": "codex", "model": "gpt-6-luna" },
                "instructions": secret_tok
            }
        ]
    });
    let bot_human = format_outcome(
        &CliOutcome::Applied(bot_payload.clone()),
        Some(&bot_list_cmd),
        false,
    );
    assert!(
        bot_human
            .stdout
            .contains("main\tGOAT\tmain\tcodex/gpt-6-luna")
    );
    assert!(!bot_human.stdout.contains("format_secret_canary_999888777"));
    let bot_json = format_outcome(&CliOutcome::Applied(bot_payload), Some(&bot_list_cmd), true);
    assert!(!bot_json.stdout.contains("format_secret_canary_999888777"));

    // ssh status
    let ssh_cmd = CliCommand::Ssh(SshCommand::Status { host: None });
    let ssh_payload = json!({
        "hosts": [
            { "host": "mac-studio", "name": "Build Studio", "state": "online", "reachable": true },
            { "host": "mini-1", "name": "Lab Mini", "state": "offline", "reachable": false }
        ],
        "total": 2,
        "reachable": 1,
        "alerts": []
    });
    let ssh_human = format_outcome(
        &CliOutcome::Applied(ssh_payload.clone()),
        Some(&ssh_cmd),
        false,
    );
    assert!(ssh_human.stdout.contains("Hosts: 1/2 reachable"));
    assert!(
        ssh_human
            .stdout
            .contains("mac-studio\tBuild Studio\tonline\tyes")
    );
    assert!(ssh_human.stdout.contains("mini-1\tLab Mini\toffline\tno"));

    // channel list & status
    let ch_list_cmd = CliCommand::Channel(ChannelCommand::List);
    let ch_list_payload = json!({
        "channels": [
            { "kind": "bot", "id": "main", "name": "GOAT", "status": "active" },
            { "kind": "phone", "id": "aaaaaaaaaaaaaaaaaaaaaaaaaa", "name": "Dev Phone", "status": "connected" }
        ],
        "phonesAvailable": true,
        "alertsPolicy": "needs_you",
        "externalMcpCount": 2
    });
    let ch_list_human = format_outcome(
        &CliOutcome::Applied(ch_list_payload),
        Some(&ch_list_cmd),
        false,
    );
    assert!(
        ch_list_human
            .stdout
            .contains("Alerts policy: needs_you | External MCP servers: 2 | Phones: available")
    );
    assert!(ch_list_human.stdout.contains("bot\tmain\tGOAT\tactive"));
    assert!(
        ch_list_human
            .stdout
            .contains("phone\taaaaaaaaaaaaaaaaaaaaaaaaaa\tDev Phone\tconnected")
    );

    let ch_status_cmd = CliCommand::Channel(ChannelCommand::Status);
    let ch_status_payload = json!({
        "alertsPolicy": "needs_you",
        "botCount": 2,
        "phonesAvailable": true,
        "phonesTotal": 1,
        "phonesConnected": 1,
        "recentAttentionCount": 3,
        "externalMcpCount": 2,
        "hostPressure": "ok"
    });
    let ch_status_human = format_outcome(
        &CliOutcome::Applied(ch_status_payload.clone()),
        Some(&ch_status_cmd),
        false,
    );
    assert!(
        ch_status_human
            .stdout
            .contains("Channels status: alerts=needs_you | hostPressure=ok")
    );
    assert!(
        ch_status_human
            .stdout
            .contains("Bots: 2 | Phones: 1/1 connected (available)")
    );
    let ch_status_json = format_outcome(
        &CliOutcome::Applied(ch_status_payload),
        Some(&ch_status_cmd),
        true,
    );
    let decoded: Value = serde_json::from_str(&ch_status_json.stdout).unwrap();
    assert_eq!(decoded["status"], "ok");
    assert_eq!(decoded["botCount"], 2);
}

#[test]
fn repl_parse_supports_inline_file_stdin_guide_screen_alias_and_usage_exit_2() {
    use super::args::{ReplCommand, ReplSource};
    use super::domains::repl_cmd::EXIT_REPL_USAGE_OR_HOST;

    // Inline + alias `screen` + flags.
    let parsed = parse([
        "screen",
        "--session",
        "sess-1",
        "--timeout",
        "5000",
        "--reset",
        "return 1 + 1",
    ])
    .unwrap();
    assert_eq!(
        parsed.command,
        CliCommand::Repl(ReplCommand::Run {
            source: ReplSource::Inline("return 1 + 1".into()),
            thread_id: None,
            session_id: Some("sess-1".into()),
            timeout_ms: Some(5000),
            reset: true,
        })
    );

    // File + --thread + global --json.
    let parsed_file = parse([
        "repl",
        "--file",
        "/tmp/demo.js",
        "--thread=thread-9",
        "--json",
    ])
    .unwrap();
    assert!(parsed_file.json);
    assert_eq!(
        parsed_file.command,
        CliCommand::Repl(ReplCommand::Run {
            source: ReplSource::File(std::path::PathBuf::from("/tmp/demo.js")),
            thread_id: Some("thread-9".into()),
            session_id: None,
            timeout_ms: None,
            reset: false,
        })
    );

    // Stdin `-`.
    let parsed_stdin = parse(["repl", "-", "--session=s2"]).unwrap();
    assert_eq!(
        parsed_stdin.command,
        CliCommand::Repl(ReplCommand::Run {
            source: ReplSource::Stdin,
            thread_id: None,
            session_id: Some("s2".into()),
            timeout_ms: None,
            reset: false,
        })
    );

    // Literal code after `--`.
    let parsed_dd = parse(["repl", "--", "-1"]).unwrap();
    assert_eq!(
        parsed_dd.command,
        CliCommand::Repl(ReplCommand::Run {
            source: ReplSource::Inline("-1".into()),
            thread_id: None,
            session_id: None,
            timeout_ms: None,
            reset: false,
        })
    );

    // Guide (both `repl` and `screen` aliases).
    assert_eq!(
        parse(["repl", "guide"]).unwrap().command,
        CliCommand::Repl(ReplCommand::Guide)
    );
    assert_eq!(
        parse(["screen", "guide", "--json"]).unwrap().command,
        CliCommand::Repl(ReplCommand::Guide)
    );

    // Invalid usage returns exit_code Some(2).
    for bad in [
        vec!["repl"],
        vec!["repl", "return 1", "--file", "a.js"],
        vec!["repl", "--thread", "t1", "--session", "s1", "return 1"],
        vec!["repl", "--thread", "same", "--session", "same", "return 1"],
        vec!["repl", "--thread", "repl-session:x", "return 1"],
        vec!["repl", "--timeout", "10", "return 1"],
        vec!["repl", "--session", "../bad", "return 1"],
    ] {
        let err = parse(bad.clone()).unwrap_err();
        assert_eq!(err.exit_code, Some(EXIT_REPL_USAGE_OR_HOST), "bad={bad:?}");
    }
}

#[tokio::test]
async fn repl_guide_and_usage_errors_work_offline_and_stay_clean_room() {
    use super::run_args;
    let out = run_args(vec!["repl".into(), "guide".into()]).await;
    assert_eq!(out.exit_code, EXIT_OK);
    assert!(out.stdout.contains("tab.observe({ selector:"));
    assert!(out.stdout.contains("getByRole"));
    assert!(out.stdout.contains("locator"));
    assert!(out.stdout.contains("drag({ path:"));
    assert!(out.stdout.contains("scroll({ x:"));
    assert!(out.stdout.contains("sleep(3000)"));
    assert!(out.stdout.contains("screen.app("));
    // Zero-vault boundary & hands-free autonomous sign-in delegation policy.
    assert!(out.stdout.contains("without secret-vault access"));
    assert!(
        out.stdout
            .contains("delegate to an authenticated GOAT 2 agent run first")
    );
    assert!(out.stdout.contains("zero-exposure handle autofill"));
    assert!(
        out.stdout
            .contains("only after the authenticated agent itself reports")
    );

    let out_json = run_args(vec!["repl".into(), "guide".into(), "--json".into()]).await;
    assert_eq!(out_json.exit_code, EXIT_OK);
    let parsed: Value = serde_json::from_str(&out_json.stdout).unwrap();
    assert_eq!(parsed["ok"], true);
    assert!(parsed["guide"].as_str().unwrap().contains("goat2 repl"));

    // Usage error -> exit code 2 even with --json.
    let bad = run_args(vec!["repl".into(), "--json".into()]).await;
    assert_eq!(bad.exit_code, 2);
    let bad_json: Value = serde_json::from_str(&bad.stdout).unwrap();
    assert_eq!(bad_json["ok"], false);
    assert_eq!(bad_json["error"]["code"], "invalid_arguments");

    // Host not running -> exit code 2.
    let empty_dir = tempfile::tempdir().unwrap();
    let missing_host = run_args(vec![
        "--data-dir".into(),
        empty_dir.path().to_string_lossy().into_owned(),
        "--json".into(),
        "repl".into(),
        "return 1".into(),
    ])
    .await;
    assert_eq!(missing_host.exit_code, 2);
    let mh_json: Value = serde_json::from_str(&missing_host.stdout).unwrap();
    assert_eq!(mh_json["ok"], false);
    assert_eq!(mh_json["error"]["code"], "host_not_running");
}

#[tokio::test]
async fn repl_cli_routes_inline_file_and_stdin_over_verified_host_with_redaction_and_exit_codes() {
    use super::run_args;
    use axum::{
        Json, Router,
        extract::State,
        http::{HeaderMap, StatusCode, header},
        routing::{get, post},
    };
    use std::sync::Arc;

    #[derive(Clone)]
    struct MockReplHost {
        instance: String,
        pid: u32,
        data_dir: String,
        token: String,
        received: Arc<std::sync::Mutex<Vec<Value>>>,
    }

    async fn health(State(st): State<MockReplHost>) -> Json<Value> {
        Json(json!({
            "ok": true,
            "instance": st.instance,
            "pid": st.pid,
            "dataDir": st.data_dir,
        }))
    }

    async fn run_repl(
        State(st): State<MockReplHost>,
        headers: HeaderMap,
        Json(body): Json<Value>,
    ) -> (StatusCode, Json<Value>) {
        let auth = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if auth != format!("Bearer {}", st.token) {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({
                    "ok": false,
                    "error": { "code": "unauthorized", "message": "bad token" }
                })),
            );
        }
        st.received.lock().unwrap().push(body.clone());
        let code = body["code"].as_str().unwrap_or("");
        if code.contains("THROW") {
            return (
                StatusCode::OK,
                Json(json!({
                    "ok": false,
                    "sessionId": body.get("sessionId").cloned().unwrap_or(json!("s-err")),
                    "result": null,
                    "console": ["before throw"],
                    "screenRun": { "cellId": "cell-err", "status": "failed" },
                    "calls": [],
                    "error": { "code": "downstream_failure", "message": "boom" },
                    "elapsedMs": 7
                })),
            );
        }
        if code.contains("NO_RELAY") {
            return (
                StatusCode::OK,
                Json(json!({
                    "ok": false,
                    "sessionId": "s-relay",
                    "result": null,
                    "console": [],
                    "screenRun": null,
                    "calls": [],
                    "error": { "code": "browser_unavailable", "message": "browser relay not ready" },
                    "elapsedMs": 3
                })),
            );
        }
        (
            StatusCode::OK,
            Json(json!({
                "ok": true,
                "sessionId": body.get("sessionId").or_else(|| body.get("threadId")).cloned().unwrap_or(json!("repl-auto")),
                "result": {
                    "echo": code,
                    "leakedToken": st.token,
                    "leakedKey": "sk-proj-abcdefghijklmnopqrstuvwxyz0123456789"
                },
                "console": ["log line"],
                "screenRun": { "cellId": "cell-1", "status": "completed", "durationMs": 5 },
                "calls": [{ "method": "observe", "ok": true }],
                "error": null,
                "elapsedMs": 5
            })),
        )
    }

    let dir = tempfile::tempdir().unwrap();
    let canonical_dir = std::fs::canonicalize(dir.path()).unwrap();
    let token = "host-secret-token-canary-987654321".to_owned();
    let instance = "inst-repl-test".to_owned();
    let pid = std::process::id();
    let received = Arc::new(std::sync::Mutex::new(Vec::new()));

    let state = MockReplHost {
        instance: instance.clone(),
        pid,
        data_dir: canonical_dir.to_string_lossy().into_owned(),
        token: token.clone(),
        received: received.clone(),
    };

    let app = Router::new()
        .route("/health", get(health))
        .route("/api/repl/run", post(run_repl))
        .with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let host_json_path = dir.path().join("host.json");
    std::fs::write(
        &host_json_path,
        json!({
            "port": port,
            "pid": pid,
            "pgid": pid as i32,
            "generation": 1,
            "token": token,
            "instance": instance,
            "dataDir": canonical_dir.to_string_lossy(),
        })
        .to_string(),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&host_json_path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }

    // 1. Inline --json: exit 0, deterministic fields, secrets redacted!
    let out_inline = run_args(vec![
        "--data-dir".into(),
        dir.path().to_string_lossy().into_owned(),
        "--json".into(),
        "repl".into(),
        "--session".into(),
        "sess-a".into(),
        "--timeout".into(),
        "4000".into(),
        "return 42".into(),
    ])
    .await;
    assert_eq!(
        out_inline.exit_code, EXIT_OK,
        "stderr={}",
        out_inline.stderr
    );
    assert!(!out_inline.stdout.contains(&token));
    assert!(
        !out_inline
            .stdout
            .contains("sk-proj-abcdefghijklmnopqrstuvwxyz0123456789")
    );
    let decoded: Value = serde_json::from_str(&out_inline.stdout).unwrap();
    assert_eq!(decoded["ok"], true);
    assert_eq!(decoded["sessionId"], "sess-a");
    assert_eq!(decoded["result"]["echo"], "return 42");
    assert_eq!(decoded["screenRun"]["cellId"], "cell-1");
    assert_eq!(decoded["calls"].as_array().unwrap().len(), 1);
    assert!(decoded["error"].is_null());
    assert_eq!(decoded["elapsedMs"], 5);

    // 2. --file input: reads file and forwards to host.
    let script_file = dir.path().join("cell.js");
    std::fs::write(&script_file, "return 'from-file'").unwrap();
    let out_file = run_args(vec![
        "--data-dir".into(),
        dir.path().to_string_lossy().into_owned(),
        "repl".into(),
        "--file".into(),
        script_file.to_string_lossy().into_owned(),
        "--thread".into(),
        "thr-7".into(),
    ])
    .await;
    assert_eq!(out_file.exit_code, EXIT_OK);
    assert!(out_file.stdout.contains("from-file"));
    assert_eq!(out_file.stderr, "log line");

    // 3. Stdin `-` via execute_with_stdin.
    let stdin_cmd = super::args::ReplCommand::Run {
        source: super::args::ReplSource::Stdin,
        thread_id: None,
        session_id: Some("sess-stdin".into()),
        timeout_ms: Some(2500),
        reset: true,
    };
    let out_stdin = super::domains::repl_cmd::execute_with_stdin(
        dir.path(),
        &stdin_cmd,
        true,
        std::io::Cursor::new("return 'from-stdin'"),
    )
    .await;
    assert_eq!(out_stdin.exit_code, EXIT_OK);
    let stdin_json: Value = serde_json::from_str(&out_stdin.stdout).unwrap();
    assert_eq!(stdin_json["result"]["echo"], "return 'from-stdin'");

    // 4. JS throw -> exit code 1.
    let out_throw = run_args(vec![
        "--data-dir".into(),
        dir.path().to_string_lossy().into_owned(),
        "--json".into(),
        "repl".into(),
        "THROW".into(),
    ])
    .await;
    assert_eq!(out_throw.exit_code, EXIT_ERROR);
    let throw_json: Value = serde_json::from_str(&out_throw.stdout).unwrap();
    assert_eq!(throw_json["ok"], false);
    assert_eq!(throw_json["error"]["code"], "downstream_failure");

    // 5. Relay not ready -> exit code 2.
    let out_relay = run_args(vec![
        "--data-dir".into(),
        dir.path().to_string_lossy().into_owned(),
        "--json".into(),
        "repl".into(),
        "NO_RELAY".into(),
    ])
    .await;
    assert_eq!(out_relay.exit_code, 2);

    assert_eq!(received.lock().unwrap().len(), 5);
    server.abort();
}

/// #4145 / #4146: `goat2 computer-use install-driver` reports a refused install with its reason and
/// the step that works, and a successful one without host paths, never claiming computer use is on.
#[test]
fn install_driver_outcome_names_the_reason_and_never_turns_computer_use_on() {
    use goat2_host_cua::driver_setup::{DriverInstallError, DriverMissingCause};
    use goat2_host_cua::provision::{ProvisionSource, ProvisionedDriver, TargetPlatform};

    let refused = super::computer_use_cmd::install_driver_outcome(Err(
        DriverInstallError::Unsupported(DriverMissingCause::MacOutsideApp),
    ));
    let super::CliOutcome::Error { code, message } = &refused else {
        panic!("macOS must be refused: {refused:?}");
    };
    assert_eq!(code, "computer_use_unsupported");
    assert!(message.contains(DriverMissingCause::MacOutsideApp.next_step()));
    assert_eq!(refused.exit_code(), super::EXIT_ERROR);

    let failed = super::computer_use_cmd::install_driver_outcome(Err(DriverInstallError::Failed(
        goat2_host_cua::provision::ProvisionError::Sha256Mismatch {
            expected: "a".into(),
            actual: "b".into(),
        },
    )));
    let super::CliOutcome::Error { code, message } = &failed else {
        panic!("a failed install is an error: {failed:?}");
    };
    assert_eq!(code, "computer_use_driver_install_failed");
    assert!(message.contains("SHA-256 check"));

    // A raw provisioning error can name host paths; the CLI shows only the typed summary.
    let packaged =
        super::computer_use_cmd::install_driver_outcome(Err(DriverInstallError::Failed(
            goat2_host_cua::provision::ProvisionError::PackagedDriverUnavailable(
                "expected regular bundled cua-driver.exe beside C:/Users/secret/goat2-host.exe"
                    .into(),
            ),
        )));
    let super::CliOutcome::Error { message, .. } = &packaged else {
        panic!("a refused bundle is an error: {packaged:?}");
    };
    assert!(!message.contains("secret"), "{message}");
    assert!(message.contains(DriverMissingCause::BundledDriverIncomplete.next_step()));

    let ok = super::computer_use_cmd::install_driver_outcome(Ok(ProvisionedDriver {
        executable: "/secret/data/cua-driver/x/cua-driver".into(),
        root_dir: "/secret/data/cua-driver/x".into(),
        source: ProvisionSource::AutoInstalled,
        platform: TargetPlatform::LinuxX86_64,
    }));
    let super::CliOutcome::Applied(value) = &ok else {
        panic!("an install is applied: {ok:?}");
    };
    assert_eq!(value["driverInstalled"], true);
    assert_eq!(value["platform"], "linux-x86_64");
    assert_eq!(value["source"], "installed");
    assert!(value.get("computerUseEnabled").is_none());
    assert!(!value.to_string().contains("/secret"));
    let human =
        super::output::format_outcome(&ok, Some(&CliCommand::ComputerUseInstallDriver), false);
    assert!(
        human.stdout.starts_with("Computer use driver "),
        "{}",
        human.stdout
    );
}

/// On this Mac the command refuses before touching the data dir (macOS needs the signed app).
#[cfg(target_os = "macos")]
#[tokio::test]
async fn install_driver_on_macos_refuses_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let out = super::run_args(vec![
        "computer-use".into(),
        "install-driver".into(),
        "--json".into(),
        "--data-dir".into(),
        data.display().to_string(),
    ])
    .await;
    assert_eq!(out.exit_code, super::EXIT_ERROR, "{out:?}");
    assert!(
        out.stdout.contains("computer_use_unsupported")
            || out.stderr.contains("computer_use_unsupported"),
        "{out:?}"
    );
    assert!(!data.join("cua-driver").exists());
}

/// P15-9: a machine that waits for approval and has no person at the terminal is told so without a line an agent could
/// run to put the code into its own pseudo-terminal (`ssh -t ...`), and `--json` carries the state only.
#[test]
fn join_qr_without_a_terminal_names_no_command_to_get_the_code() {
    use super::args::CliCommand;
    use crate::connect::ConnectCommand;
    let cmd = CliCommand::Connect(ConnectCommand::JoinQr);
    let outcome = json!({"state": "pending_approval", "shownOnTerminal": false});
    let human = format_outcome(&CliOutcome::Applied(outcome.clone()), Some(&cmd), false);
    assert_eq!(human.exit_code, EXIT_OK);
    assert!(
        human.stdout.contains("your own SSH session"),
        "{}",
        human.stdout
    );
    assert!(!human.stdout.contains("ssh "), "{}", human.stdout);
    let as_json = format_outcome(&CliOutcome::Applied(outcome.clone()), Some(&cmd), true);
    let decoded: Value = serde_json::from_str(&as_json.stdout).unwrap();
    assert_eq!(
        decoded,
        json!({"status": "ok", "state": "pending_approval", "shownOnTerminal": false})
    );
}

#[test]
fn host_restart_takes_only_force() {
    let command = |args: &[&str]| parse_slice(args).map(|parsed| parsed.command);
    assert_eq!(
        command(&["host", "restart"]),
        Ok(CliCommand::HostRestart { force: false })
    );
    assert_eq!(
        command(&["host", "restart", "--force", "--json"]),
        Ok(CliCommand::HostRestart { force: true })
    );
    for bad in [
        &["host"][..],
        &["host", "stop"],
        &["host", "restart", "--now"],
    ] {
        assert_eq!(
            command(bad).unwrap_err().code,
            "invalid_arguments",
            "{bad:?}"
        );
    }
}
