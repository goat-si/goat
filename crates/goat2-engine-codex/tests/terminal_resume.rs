//! The interactive resume keeps the configuration GOAT's app-server runs with.

use std::ffi::OsString;

use goat2_contracts::RuntimeMode;
use goat2_engine_codex::engine::config_overrides;
use goat2_engine_codex::runtime::terminal_overrides;

fn words(text: &[&str]) -> Vec<OsString> {
    text.iter().map(OsString::from).collect()
}

/// The thread's runtime mode reaches the terminal UI as the policies the app-server gets per
/// turn, in config values codex 0.167.0's CLI accepts (it refuses `approval_policy="untrusted"`).
#[test]
fn runtime_modes_map_to_cli_config_overrides() {
    let cases = [
        (
            RuntimeMode::ApprovalRequired,
            [r#""on-request""#, r#""user""#, r#""read-only""#],
        ),
        (
            RuntimeMode::Unknown("later".into()),
            [r#""on-request""#, r#""user""#, r#""read-only""#],
        ),
        (
            RuntimeMode::AutoAcceptEdits,
            [r#""on-request""#, r#""user""#, r#""workspace-write""#],
        ),
        (
            RuntimeMode::Auto,
            [
                r#""on-request""#,
                r#""auto_review""#,
                r#""workspace-write""#,
            ],
        ),
        (
            RuntimeMode::FullAccess,
            [
                "{granular={mcp_elicitations=true,request_permissions=false,rules=false,sandbox_approval=false,skill_approval=false}}",
                r#""user""#,
                r#""danger-full-access""#,
            ],
        ),
    ];
    for (mode, [approval, reviewer, sandbox]) in cases {
        assert_eq!(
            terminal_overrides(mode.clone()),
            words(&[
                "-c",
                &format!("approval_policy={approval}"),
                "-c",
                &format!("approvals_reviewer={reviewer}"),
                "-c",
                &format!("sandbox_mode={sandbox}"),
            ]),
            "{mode:?}"
        );
    }
}

#[test]
fn only_config_overrides_and_feature_toggles_reach_the_terminal_ui() {
    let launch = words(&[
        "-c",
        "model_reasoning_effort=high",
        "--listen",
        "stdio://",
        "--config=sandbox_mode=\"workspace-write\"",
        "-capproval_policy=never",
        "--enable",
        "web_search",
        "--disable=unified_exec",
        "--analytics-default-enabled",
        "-c",
    ]);
    assert_eq!(
        config_overrides(&launch),
        words(&[
            "-c",
            "model_reasoning_effort=high",
            "--config=sandbox_mode=\"workspace-write\"",
            "-capproval_policy=never",
            "--enable",
            "web_search",
            "--disable=unified_exec",
        ])
    );
}
