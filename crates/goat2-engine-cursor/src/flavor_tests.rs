use super::*;
use goat2_contracts::{EngineConfig, ModelSelection};
use goat2_engine_api::{McpEndpoint, ProviderTarget};

fn spec(home: Option<PathBuf>) -> SessionSpec {
    let mut spec = SessionSpec::new(
        "t".into(),
        EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: "cursor".into(),
            model_selection: ModelSelection {
                instance_id: "cursor".into(),
                model: "default".into(),
                options: None,
            },
            runtime_mode: RuntimeMode::FullAccess,
            cwd: ".".into(),
        },
        McpEndpoint {
            url: "http://127.0.0.1:9/mcp".into(),
            bearer_token: "test".into(),
        },
    );
    spec.instance = Some(ProviderTarget {
        instance_id: "cursor".into(),
        launch: None,
        home,
        shared_home: None,
        server_url: None,
        server_password: None,
    });
    spec
}

#[test]
fn launch_and_private_config() {
    let dir = tempfile::tempdir().unwrap();
    let flavor = Cursor::default();
    let plain = flavor.launch(&spec(None)).unwrap();
    assert_eq!(plain.program, PathBuf::from("cursor-agent"));
    assert_eq!(plain.args, ["--disable-auto-update", "acp"]);
    assert!(plain.env.is_empty());
    let private = flavor.launch(&spec(Some(dir.path().to_owned()))).unwrap();
    assert_eq!(
        private.env,
        [(
            "CURSOR_CONFIG_DIR".into(),
            dir.path().join("cursor").to_string_lossy().into_owned()
        )]
    );
    let mut overridden = private.clone();
    overridden
        .env
        .push(("CURSOR_CONFIG_DIR".into(), "outside".into()));
    flavor
        .finish_launch_for(&spec(Some(dir.path().to_owned())), &mut overridden)
        .unwrap();
    assert_eq!(overridden.env, private.env);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(dir.path().join("cursor"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
    }
}

#[cfg(unix)]
#[test]
fn rejects_symlink_config() {
    let dir = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(dir.path(), dir.path().join("cursor")).unwrap();
    assert!(
        Cursor::default()
            .launch(&spec(Some(dir.path().to_owned())))
            .is_err()
    );
}

#[test]
fn refusal_mode_and_auth() {
    let flavor = Cursor::default();
    assert!(
        flavor
            .initialize_refusal(&InitializeInfo {
                agent_name: Some("Grok Build".into()),
                ..Default::default()
            })
            .is_some()
    );
    assert!(
        flavor
            .initialize_refusal(&InitializeInfo {
                agent_name: Some("Cursor".into()),
                ..Default::default()
            })
            .is_none()
    );
    let modes = ModeState {
        current_mode_id: "ask".into(),
        available: vec![
            ("agent".into(), "Agent".into()),
            ("plan".into(), "Plan".into()),
        ],
    };
    assert_eq!(
        flavor
            .session_mode_for(RuntimeMode::ApprovalRequired, Some(&modes))
            .as_deref(),
        Some("agent")
    );
    assert!(
        flavor
            .session_mode_for(RuntimeMode::FullAccess, None)
            .is_none()
    );
    assert!(
        flavor
            .is_prompt_auth_error(&PromptError {
                code: 401,
                message: "unauthorized".into(),
                data: None
            })
            .is_some()
    );
    assert!(
        flavor
            .is_prompt_auth_error(&PromptError {
                code: -1,
                message: "other error".into(),
                data: None
            })
            .is_none()
    );
}

#[test]
fn plan_mode_prefers_plan_then_ask_and_leaves_normal_mode_unchanged() {
    let flavor = Cursor::default();
    let choices = vec![
        ("agent".into(), "Agent".into()),
        ("ask".into(), "Ask".into()),
        ("plan".into(), "Plan".into()),
    ];
    assert_eq!(flavor.plan_session_mode(&choices).as_deref(), Some("plan"));
    assert_eq!(
        flavor.plan_session_mode(&choices[..2]).as_deref(),
        Some("ask")
    );
    assert_eq!(flavor.plan_session_mode(&choices[..1]), None);
    let modes = ModeState {
        current_mode_id: "plan".into(),
        available: choices,
    };
    assert_eq!(
        flavor
            .session_mode_for(RuntimeMode::FullAccess, Some(&modes))
            .as_deref(),
        Some("agent")
    );
}
