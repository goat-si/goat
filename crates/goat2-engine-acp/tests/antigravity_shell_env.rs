//! The shells an Antigravity runtime opens never run Electron apps as Node.
//!
//! `agy` runs its shell commands itself, with its own environment, so `ELECTRON_RUN_AS_NODE` in
//! the runtime's environment reaches every command it runs: `code`, Cursor, Slack or the GOAT app
//! started from such a shell runs as Node and exits (fuck-powershell case
//! `electron-run-as-node-leaks-into-electron-apps`). The runtime here is a stand-in `agy` that
//! opens a shell the way `agy` does, writes only whether the variable is present, then runs the
//! offline ACP mock; GOAT starts it through the real Antigravity launch.
//!
//! Each case runs this test again in a child process whose environment has or lacks
//! `ELECTRON_RUN_AS_NODE` from the start (a host started from such a shell or not), so no process
//! changes its own environment.
#![cfg(unix)]

#[path = "support/script.rs"]
mod script;

use std::collections::BTreeMap;
use std::sync::Arc;

use goat2_contracts::{EngineConfig, ModelSelection, RuntimeMode};
use goat2_engine_acp::AcpEngineFactory;
use goat2_engine_acp::agents::antigravity::{
    Antigravity, AntigravityInstallation, AntigravityLaunch,
};
use goat2_engine_acp::agents::antigravity_auth::AntigravityProfile;
use goat2_engine_api::{EngineFactory, LaunchSpec, McpEndpoint, SessionSpec};

const SWITCH: &str = "ELECTRON_RUN_AS_NODE";
/// Set in the child runs: the case to check, in a process started with or without [SWITCH].
const CHILD: &str = "GOAT2_TEST_ANTIGRAVITY_SHELL_ENV_CHILD";

const FAKE_AGY: &str = "#!/bin/sh
/bin/sh -c 'if [ -n \"${ELECTRON_RUN_AS_NODE+x}\" ]; then echo present; else echo absent; fi' > \"$GOAT2_TEST_SHELL_MARKER\"
exec \"$GOAT2_TEST_MOCK_AGENT\" \"$@\"
";

/// Starts Antigravity on the stand-in `agy`; what the shell it opened saw.
async fn shell_saw_switch() -> String {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    let agy = dir.path().join("agy");
    script::write_script(&agy, FAKE_AGY);
    let marker = dir.path().join("shell-marker");
    let env: BTreeMap<String, String> = [
        ("GOAT_ACP_ANTIGRAVITY", "1"),
        ("GOAT2_TEST_SHELL_MARKER", marker.to_str().unwrap()),
        (
            "GOAT2_TEST_MOCK_AGENT",
            env!("CARGO_BIN_EXE_goat2-acp-mock-agent"),
        ),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .collect();
    let spec = SessionSpec {
        instance: Some(goat2_engine_api::ProviderTarget {
            instance_id: goat2_contracts::ProviderInstanceId::new("test"),
            launch: Some(LaunchSpec {
                binary: None,
                args: vec![],
                env,
            }),
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        }),
        ..SessionSpec::new(
            "t".into(),
            EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "agent".into(),
                model_selection: ModelSelection {
                    instance_id: "agent".into(),
                    model: "gemini-test-low".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::ApprovalRequired,
                cwd: cwd.to_string_lossy().into_owned(),
            },
            McpEndpoint {
                url: "http://127.0.0.1:9/mcp".into(),
                bearer_token: "fake".into(),
            },
        )
    };
    let profile_dir = dir.path().join("profile");
    let flavor = Antigravity {
        launch: Some(AntigravityLaunch {
            installation: AntigravityInstallation {
                executable_path: agy.clone(),
                harness_path: None,
                version: Some("1.5.25".into()),
                managed: false,
            },
            profile: AntigravityProfile::new(&profile_dir, "true".into()),
            runtime_temp_directory: None,
            base_env: None,
        }),
        ..Default::default()
    };
    let handle = AcpEngineFactory::new(Arc::new(flavor))
        .with_mcp_bridge(goat2_engine_acp::McpBridgeCommand::new(
            "/goat2-test/bin/goat2-acp-mcp-bridge",
            Vec::<String>::new(),
        ))
        .start(spec)
        .await
        .expect("start");
    handle.session.shutdown().await;
    std::fs::read_to_string(&marker)
        .expect("the stand-in agy opened its shell before the handshake")
        .trim()
        .to_owned()
}

#[tokio::test]
async fn antigravity_shells_never_inherit_electron_run_as_node() {
    if std::env::var_os(CHILD).is_some() {
        assert_eq!(
            shell_saw_switch().await,
            "absent",
            "host has the switch: {}",
            std::env::var_os(SWITCH).is_some()
        );
        return;
    }
    for inherited in [false, true] {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
            .args([
                "--exact",
                "antigravity_shells_never_inherit_electron_run_as_node",
                "--test-threads=1",
            ])
            .env(CHILD, "1")
            .env_remove(SWITCH);
        if inherited {
            child.env(SWITCH, "1");
        }
        let status = child.status().unwrap();
        assert!(status.success(), "host has the switch: {inherited}");
    }
}
