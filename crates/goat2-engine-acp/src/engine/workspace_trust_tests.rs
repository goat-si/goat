//! PERF-P0-09 slice 3: GOAT never weakens an ACP agent's workspace trust. Gemini CLI ignores an
//! untrusted workspace's `.gemini/settings.json` (its MCP servers included) unless
//! `--skip-trust` or `GEMINI_CLI_TRUST_WORKSPACE=true` trusts it for the run.

use super::*;

const TRUST_ENV: &str = "GEMINI_CLI_TRUST_WORKSPACE";

struct PlainFlavor;

impl AcpFlavor for PlainFlavor {
    fn driver(&self) -> &str {
        "gemini"
    }
    fn engine_driver(&self) -> goat2_contracts::EngineDriver {
        goat2_contracts::EngineDriver::Antigravity
    }
    fn capabilities(&self) -> goat2_contracts::ProviderCapabilities {
        crate::capabilities::acp_base_capabilities()
    }
    fn launch(&self, _spec: &SessionSpec) -> Result<crate::flavor::LaunchCommand, EngineError> {
        Ok(crate::flavor::LaunchCommand::new("gemini", ["--acp"]))
    }
}

fn spec(instance_env: &[(&str, &str)]) -> SessionSpec {
    let spec = SessionSpec::new(
        ThreadId::new("th-acp-trust"),
        goat2_contracts::EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: goat2_contracts::ProviderInstanceId::new("gemini"),
            model_selection: goat2_contracts::ModelSelection {
                instance_id: goat2_contracts::ProviderInstanceId::new("gemini"),
                model: "gemini".into(),
                options: None,
            },
            runtime_mode: goat2_contracts::RuntimeMode::FullAccess,
            cwd: "/tmp".into(),
        },
        goat2_engine_api::McpEndpoint {
            url: "http://127.0.0.1:1/mcp".into(),
            bearer_token: "tok".into(),
        },
    );
    if instance_env.is_empty() {
        return spec;
    }
    spec.with_instance(Some(goat2_engine_api::ProviderTarget {
        instance_id: goat2_contracts::ProviderInstanceId::new("gemini"),
        launch: Some(goat2_engine_api::LaunchSpec {
            binary: None,
            args: Vec::new(),
            env: instance_env
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
        }),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    }))
}

fn removed(launch: &crate::process::Launch) -> bool {
    launch.env_remove.iter().any(|k| k == TRUST_ENV)
}

fn set(launch: &crate::process::Launch) -> Option<String> {
    launch
        .env_set
        .iter()
        .find(|(k, _)| k == TRUST_ENV)
        .map(|(_, v)| v.to_string_lossy().into_owned())
}

#[test]
fn a_trust_bypass_in_the_hosts_environment_never_reaches_the_agent() {
    let launch = launch_for(&PlainFlavor, &spec(&[])).unwrap();
    assert!(removed(&launch), "{:?}", launch.env_remove);
    assert_eq!(set(&launch), None);
}

#[test]
fn a_provider_instance_that_sets_the_trust_switch_itself_keeps_it() {
    let launch = launch_for(&PlainFlavor, &spec(&[(TRUST_ENV, "true")])).unwrap();
    assert!(!removed(&launch), "{:?}", launch.env_remove);
    assert_eq!(set(&launch).as_deref(), Some("true"));
}

#[test]
fn goats_built_in_agent_arguments_carry_no_trust_bypass() {
    use goat2_contracts::RuntimeMode;
    for mode in [
        RuntimeMode::ApprovalRequired,
        RuntimeMode::AutoAcceptEdits,
        RuntimeMode::Auto,
        RuntimeMode::FullAccess,
    ] {
        let args = crate::agents::grok::grok_spawn_args(mode.clone());
        assert!(
            !args.iter().any(|a| a.contains("trust")),
            "{mode:?}: {args:?}"
        );
    }
}
