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

#[test]
fn prompt_usage_limit_classifies_quota_and_rate_limit_errors_with_optional_reset_at() {
    let flavor = Cursor::default();

    let with_utc = PromptError {
        code: 429,
        message: "Rate limit exceeded".into(),
        data: Some(json!({"resetAt": "2026-12-21T16:45:00Z"})),
    };
    let (msg, reset_at) = flavor
        .prompt_usage_limit(&with_utc, &[])
        .expect("429 rate limit maps to UsageLimited");
    assert!(msg.contains("Cursor"));
    assert_eq!(reset_at.as_deref(), Some("2026-12-21T16:45:00Z"));

    let with_offset = PromptError {
        code: -32603,
        message: "Monthly limit reached. Try again after 2026-12-22T09:00:00+09:00".into(),
        data: None,
    };
    let (_, offset_reset) = flavor
        .prompt_usage_limit(&with_offset, &[])
        .expect("monthly limit maps to UsageLimited");
    assert_eq!(offset_reset.as_deref(), Some("2026-12-22T09:00:00+09:00"));

    // Naive timestamp without UTC/offset is dropped.
    let naive = PromptError {
        code: -32603,
        message: "Usage limit reached; resets at 2026-12-22T09:00:00".into(),
        data: None,
    };
    let (_, naive_reset) = flavor
        .prompt_usage_limit(&naive, &[])
        .expect("usage limit maps to UsageLimited");
    assert_eq!(naive_reset, None);

    // Auth errors take priority over usage-limit classification.
    let auth_err = PromptError {
        code: 401,
        message: "Not logged in (rate limit check)".into(),
        data: None,
    };
    assert!(flavor.is_prompt_auth_error(&auth_err).is_some());
    assert!(flavor.prompt_usage_limit(&auth_err, &[]).is_none());

    let unrelated = PromptError {
        code: -32603,
        message: "Workspace path does not exist".into(),
        data: None,
    };
    assert!(flavor.prompt_usage_limit(&unrelated, &[]).is_none());
}
