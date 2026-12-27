//! The interactive CLI for a session GOAT's ACP engine owns (EngineFactory::terminal_resume):
//! Grok resumes with `grok --resume <id>` and the session's launch program and environment;
//! agents without a checked terminal resume refuse.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;

use goat2_contracts::{EngineConfig, EngineDriver, EngineRef, ModelSelection, RuntimeMode};
use goat2_engine_acp::AcpEngineFactory;
use goat2_engine_acp::agents::{fx::Fx, grok::Grok};
use goat2_engine_api::{EngineError, EngineFactory, LaunchSpec, ProviderTarget};

const ID: &str = "01a22cbc-a9cc-7cc0-86e8-0a2635f630be";

fn target(launch: Option<LaunchSpec>) -> ProviderTarget {
    ProviderTarget {
        instance_id: goat2_contracts::ProviderInstanceId::new("grok-2"),
        launch,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    }
}

fn engine(mode: RuntimeMode) -> EngineConfig {
    EngineConfig {
        additional_workspace_roots: None,
        interaction_mode: None,
        provider_instance_id: "grok-2".into(),
        model_selection: ModelSelection {
            instance_id: "grok-2".into(),
            model: "grok-build".into(),
            options: None,
        },
        runtime_mode: mode,
        cwd: "/work".into(),
    }
}

fn grok_ref() -> EngineRef {
    EngineRef {
        driver: EngineDriver::Grok,
        id: ID.into(),
    }
}

fn grok() -> AcpEngineFactory {
    AcpEngineFactory::new(Arc::new(Grok {
        binary_path: Some("/opt/grok".into()),
        ..Grok::default()
    }))
}

fn args(launch: &goat2_engine_api::TerminalLaunch) -> Vec<&str> {
    launch.args.iter().map(|a| a.to_str().unwrap()).collect()
}

#[test]
fn grok_resumes_the_session_with_the_thread_runtime_mode() {
    for (mode, flags) in [
        (RuntimeMode::FullAccess, vec!["--always-approve"]),
        (RuntimeMode::Auto, vec!["--permission-mode", "auto"]),
        (
            RuntimeMode::ApprovalRequired,
            vec!["--permission-mode", "default"],
        ),
        (
            RuntimeMode::AutoAcceptEdits,
            vec!["--permission-mode", "acceptEdits"],
        ),
    ] {
        let launch = grok()
            .terminal_resume(&target(None), &grok_ref(), &engine(mode.clone()))
            .unwrap();
        assert_eq!(launch.program, PathBuf::from("/opt/grok"), "{mode:?}");
        let mut expected = flags;
        expected.extend(["--resume", ID]);
        assert_eq!(args(&launch), expected, "{mode:?}");
        assert_eq!(launch.display_args, ["--resume", ID]);
    }
}

#[test]
fn grok_takes_the_instance_binary_and_environment_but_not_its_acp_arguments() {
    let env: BTreeMap<String, String> = [
        ("XAI_API_KEY", "instance-key"),
        ("GROK_EXTRA", "1"),
        ("GOAT_THREAD_ID", "t"),
        ("GOAT2_HOST_TOKEN", "ui"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .collect();
    let launch = grok()
        .terminal_resume(
            &target(Some(LaunchSpec {
                binary: Some("/opt/other-grok".into()),
                args: vec!["agent".into(), "stdio".into()],
                env,
            })),
            &grok_ref(),
            &engine(RuntimeMode::FullAccess),
        )
        .unwrap();
    assert_eq!(launch.program, PathBuf::from("/opt/other-grok"));
    assert_eq!(args(&launch), ["--always-approve", "--resume", ID]);
    let get = |name: &str| launch.env.get(&OsString::from(name)).cloned();
    assert_eq!(get("XAI_API_KEY"), Some("instance-key".into()));
    assert_eq!(get("GROK_EXTRA"), Some("1".into()));
    assert_eq!(get("GROK_OAUTH2_REFERRER"), Some("goat2".into()));
    assert_eq!(get("GOAT_THREAD_ID"), None);
    assert_eq!(get("GOAT2_HOST_TOKEN"), None);
}

#[test]
fn other_drivers_and_agents_without_a_checked_resume_refuse() {
    let other = EngineRef {
        driver: EngineDriver::Fx,
        id: ID.into(),
    };
    assert!(matches!(
        grok().terminal_resume(&target(None), &other, &engine(RuntimeMode::Auto)),
        Err(EngineError::Unsupported(_))
    ));
    let fx = AcpEngineFactory::new(Arc::new(Fx::default()));
    assert!(matches!(
        fx.terminal_resume(&target(None), &other, &engine(RuntimeMode::Auto)),
        Err(EngineError::Unsupported(_))
    ));
}
