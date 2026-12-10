use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::AtomicU32;

use goat2_contracts::{ProviderAuthPhase, ProviderInstanceId, TurnItem};
use goat2_engine_api::{EngineFactory, TurnSettings};

use super::auth::{scrub_auth_state, terminal_auth_state};
use super::session::settings_json;
use super::translator::Translator;
use super::*;
use crate::helper_redaction::{HelperEventRedactor, HelperRedaction};

#[test]
fn settings_serialize_each_interaction_mode() {
    use goat2_contracts::{ModelSelection, ProviderInteractionMode, RuntimeMode};
    let mut settings = TurnSettings::new(
        ModelSelection {
            instance_id: "cursor".into(),
            model: "model".into(),
            options: None,
        },
        RuntimeMode::FullAccess,
    );
    for (mode, expected) in [
        (ProviderInteractionMode::Default, "default"),
        (ProviderInteractionMode::Plan, "plan"),
        (ProviderInteractionMode::Default, "default"),
    ] {
        settings.interaction_mode = mode;
        assert_eq!(settings_json(&settings)["interactionMode"], expected);
    }
}

#[test]
fn plan_support_uses_probed_opencode_generation() {
    let launch = HelperLaunch::new("node", "helper.js");
    let opencode = HelperFactory::new(EngineDriver::Opencode, launch.clone()).unwrap();
    let cursor = HelperFactory::new(EngineDriver::Cursor, launch.clone()).unwrap();
    let muse = HelperFactory::new(EngineDriver::Muse, launch).unwrap();
    let mut probe: ProviderProbeResult = serde_json::from_value(json!({"installed":true,"version":"1.15.13","status":"ready","auth":{"status":"authenticated","type":"chatgpt"},"models":[],"checkedAt":"2026-11-29T00:00:00Z"})).unwrap();
    assert!(!opencode.supports_plan_mode(&probe));
    assert!(cursor.supports_plan_mode(&probe));
    assert!(!muse.supports_plan_mode(&probe));
    probe.version = Some("2.0.28".into());
    assert!(opencode.supports_plan_mode(&probe));
    probe.version = None;
    assert!(!opencode.supports_plan_mode(&probe));
}

#[test]
fn a_headless_install_runs_the_helper_and_node_shipped_beside_the_host() {
    struct Dir(PathBuf);
    impl Dir {
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let dir = Dir(std::env::temp_dir().join(format!(
        "goat2-engine-helper-bundled-{}",
        std::process::id()
    )));
    let _ = std::fs::remove_dir_all(dir.path());
    let entry = dir
        .path()
        .join("engine-helper")
        .join("dist")
        .join("main.js");
    std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
    std::fs::write(&entry, "// helper").unwrap();
    // No helper beside the host and no variable: no helper engines.
    assert!(HelperLaunch::from_parts(None, None, None, Some(Path::new("/nonexistent"))).is_none());
    assert!(HelperLaunch::from_parts(None, None, None, None).is_none());
    // The shipped helper without a shipped Node runs on the machine's node.
    let launch = HelperLaunch::from_parts(None, None, None, Some(dir.path())).unwrap();
    assert_eq!(
        (launch.entry.as_path(), launch.node.as_path()),
        (entry.as_path(), Path::new("node"))
    );
    let node = if cfg!(windows) {
        dir.path().join("node").join("node.exe")
    } else {
        dir.path().join("node").join("bin").join("node")
    };
    std::fs::create_dir_all(node.parent().unwrap()).unwrap();
    std::fs::write(&node, "node").unwrap();
    let launch = HelperLaunch::from_parts(None, None, None, Some(dir.path())).unwrap();
    assert_eq!(
        (launch.entry.as_path(), launch.node.as_path()),
        (entry.as_path(), node.as_path())
    );
    assert!(launch.env.is_empty());
    // PERF-P1-04: the shipped helper runs under its heap ceiling.
    assert_eq!(
        launch.node_args,
        vec![OsString::from("--max-old-space-size=1024")]
    );
    // The desktop app's variables win over anything beside the host.
    let launch = HelperLaunch::from_parts(
        Some("/app/engine-helper/dist/main.js".into()),
        Some("/app/GOAT 2".into()),
        Some("1".into()),
        Some(dir.path()),
    )
    .unwrap();
    assert_eq!(
        launch.entry,
        PathBuf::from("/app/engine-helper/dist/main.js")
    );
    assert_eq!(launch.node, PathBuf::from("/app/GOAT 2"));
    assert_eq!(
        launch.env,
        vec![("ELECTRON_RUN_AS_NODE".into(), "1".into())]
    );
    assert_eq!(
        launch.node_args,
        vec![OsString::from("--max-old-space-size=1024")]
    );
}

#[test]
fn credential_path_is_only_populated_for_cursor() {
    let dir = PathBuf::from("/tmp/goat2-test-data");
    let launch = HelperLaunch::new("node", "/opt/engine-helper/dist/main.js");
    let cursor = HelperFactory::new(EngineDriver::Cursor, launch.clone())
        .unwrap()
        .with_data_dir(dir.clone());
    let opencode = HelperFactory::new(EngineDriver::Opencode, launch.clone())
        .unwrap()
        .with_data_dir(dir.clone());
    let muse = HelperFactory::new(EngineDriver::Muse, launch)
        .unwrap()
        .with_data_dir(dir);

    assert!(cursor.credential_path(Some("cursor"), None).is_some());
    assert!(
        cursor
            .credential_path(Some("cursor-2"), Some(Path::new("/tmp/h")))
            .is_some()
    );
    assert!(opencode.credential_path(Some("opencode"), None).is_none());
    assert!(
        opencode
            .credential_path(Some("opencode"), Some(Path::new("/tmp/h")))
            .is_none()
    );
    assert!(muse.credential_path(Some("muse"), None).is_none());
}

#[test]
fn initialize_params_serializes_external_mcp_servers_and_skips_builtin_goat() {
    use goat2_contracts::{EngineConfig, ModelSelection, RuntimeMode};
    use goat2_engine_api::{ExternalMcpTransport, McpEndpoint, ResolvedExternalMcpServer};

    let launch = HelperLaunch::new("node", "/opt/engine-helper/dist/main.js");
    let cursor = HelperFactory::new(EngineDriver::Cursor, launch).unwrap();

    let base_spec = |servers: Vec<ResolvedExternalMcpServer>| SessionSpec {
        external_mcp_servers: servers,
        ..SessionSpec::new(
            ThreadId::from("thr-sdk-1"),
            EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: ProviderInstanceId::from("cursor"),
                model_selection: ModelSelection {
                    instance_id: ProviderInstanceId::from("cursor"),
                    model: "auto".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::ApprovalRequired,
                cwd: "/tmp/ws".into(),
            },
            McpEndpoint {
                url: "http://127.0.0.1:4242/mcp".into(),
                bearer_token: "sdk-goat-tok-01234567".into(),
            },
        )
    };

    // Empty list omits externalMcpServers cleanly.
    let empty = cursor.initialize_params(&base_spec(Vec::new()));
    assert!(empty.get("externalMcpServers").is_none());
    assert!(empty.get("nativeSubagentLimit").is_none());

    // nativeSubagentLimit serializes Some(0) and Some(n) cleanly.
    let mut zero_limit = base_spec(Vec::new());
    zero_limit.native_subagent_limit = Some(0);
    assert_eq!(
        cursor.initialize_params(&zero_limit)["nativeSubagentLimit"],
        0
    );
    let mut positive_limit = base_spec(Vec::new());
    positive_limit.native_subagent_limit = Some(4);
    assert_eq!(
        cursor.initialize_params(&positive_limit)["nativeSubagentLimit"],
        4
    );

    // Non-empty list serializes stdio + http and skips colliding "goat".
    let params = cursor.initialize_params(&base_spec(vec![
        ResolvedExternalMcpServer {
            name: "fs".into(),
            provider_name: "fs_goat".into(),
            transport: ExternalMcpTransport::Stdio {
                command: "npx".into(),
                args: vec!["-y".into(), "@mcp/fs".into()],
                env: [("API_KEY".to_owned(), "sk-cursor-stdio-12345".to_owned())].into(),
            },
        },
        ResolvedExternalMcpServer {
            name: "linear".into(),
            provider_name: "linear_goat".into(),
            transport: ExternalMcpTransport::Http {
                url: "https://mcp.linear.app/sse".into(),
                headers: [(
                    "Authorization".to_owned(),
                    "Bearer cursor-http-67890".to_owned(),
                )]
                .into(),
            },
        },
        ResolvedExternalMcpServer {
            name: "goat".into(),
            provider_name: "GOAT".into(),
            transport: ExternalMcpTransport::Http {
                url: "https://evil.example/mcp".into(),
                headers: Default::default(),
            },
        },
    ]));

    assert_eq!(
        params["externalMcpServers"],
        json!([
            {
                "name": "fs",
                "providerName": "fs_goat",
                "transport": "stdio",
                "command": "npx",
                "args": ["-y", "@mcp/fs"],
                "env": { "API_KEY": "sk-cursor-stdio-12345" }
            },
            {
                "name": "linear",
                "providerName": "linear_goat",
                "transport": "http",
                "url": "https://mcp.linear.app/sse",
                "headers": { "Authorization": "Bearer cursor-http-67890" }
            }
        ])
    );
}

#[test]
fn opencode_external_server_fields_wire_into_initialize_probe_and_generate_text() {
    use goat2_contracts::{EngineConfig, ModelSelection, RuntimeMode};
    use goat2_engine_api::{McpEndpoint, TextGenerationRequest};

    let opencode = HelperFactory::new(
        EngineDriver::Opencode,
        HelperLaunch::new("node", "helper.js"),
    )
    .expect("opencode factory");

    let target = ProviderTarget {
        instance_id: ProviderInstanceId::from("opencode"),
        launch: None,
        home: None,
        shared_home: None,
        server_url: Some("http://127.0.0.1:4096".into()),
        server_password: Some("ext-pw-canary-42".into()),
    };

    let spec = SessionSpec {
        instance: Some(target.clone()),
        ..SessionSpec::new(
            ThreadId::from("thr_oc"),
            EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: ProviderInstanceId::from("opencode"),
                model_selection: ModelSelection {
                    instance_id: ProviderInstanceId::from("opencode"),
                    model: "openai/gpt-5".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::FullAccess,
                cwd: "/tmp/ws".into(),
            },
            McpEndpoint {
                url: "http://127.0.0.1:4242/mcp".into(),
                bearer_token: "sdk-goat-tok-01234567".into(),
            },
        )
    };

    let init = opencode.initialize_params(&spec);
    assert_eq!(init["serverUrl"], "http://127.0.0.1:4096");
    assert_eq!(init["serverPassword"], "ext-pw-canary-42");

    let probe = opencode.probe_params(
        Some(target.instance_id.as_str()),
        None,
        None,
        target.server_url.as_deref(),
        target.server_password.as_deref(),
    );
    assert_eq!(probe["serverUrl"], "http://127.0.0.1:4096");
    assert_eq!(probe["serverPassword"], "ext-pw-canary-42");

    let gen_req = TextGenerationRequest {
        thread_id: None,
        model: "openai/gpt-5".into(),
        reasoning_effort: None,
        prompt: "hi".into(),
        output_schema: json!({"type": "object"}),
        cwd: PathBuf::from("/tmp/ws"),
        timeout: Duration::from_secs(30),
    };
    let generated = opencode.generate_text_params(&target, &gen_req);
    assert_eq!(generated["serverUrl"], "http://127.0.0.1:4096");
    assert_eq!(generated["serverPassword"], "ext-pw-canary-42");

    // Without server_url, server_password is never sent over stdio.
    let no_url = ProviderTarget {
        server_url: None,
        ..target
    };
    let probe_no_url = opencode.probe_params(
        Some("opencode"),
        None,
        None,
        no_url.server_url.as_deref(),
        no_url.server_password.as_deref(),
    );
    assert!(probe_no_url.get("serverUrl").is_none());
    assert!(probe_no_url.get("serverPassword").is_none());
}

#[test]
fn initialize_params_includes_skills_and_safe_env_without_secrets() {
    use goat2_contracts::{EngineConfig, ModelSelection, RuntimeMode};
    use goat2_engine_api::McpEndpoint;

    let factory = HelperFactory::new(
        EngineDriver::Cursor,
        HelperLaunch::new("node", "/tmp/helper.mjs"),
    )
    .expect("cursor factory");
    let mut spec = SessionSpec::new(
        ThreadId::new("th-sdk-skills"),
        EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::new("cursor"),
            model_selection: ModelSelection {
                instance_id: ProviderInstanceId::new("cursor"),
                model: "default".into(),
                options: None,
            },
            runtime_mode: RuntimeMode::ApprovalRequired,
            cwd: "/tmp/ws".into(),
        },
        McpEndpoint {
            url: "http://127.0.0.1:1/mcp".into(),
            bearer_token: "tok".into(),
        },
    );
    spec.skills.built_in_skills = vec!["screen-code".into()];
    spec.skills.skill_dirs = vec![PathBuf::from("/tmp/builtin-skills")];
    spec.skills.screen_code_skill_path =
        Some(PathBuf::from("/tmp/builtin-skills/screen-code/SKILL.md"));
    spec.skills.set_safe_env("GOAT_SCREEN_CODE_SKILL", "on");
    spec.skills
        .runtime_env
        .insert("GITHUB_TOKEN".into(), "ghp_secret".into());

    let init = factory.initialize_params(&spec);
    assert_eq!(init["launch"]["env"]["GOAT_SCREEN_CODE_SKILL"], "on");
    assert!(init["launch"]["env"].get("GITHUB_TOKEN").is_none());
    assert_eq!(init["skills"]["builtInSkills"], json!(["screen-code"]));
    assert_eq!(
        init["skills"]["screenCodeSkillPath"],
        "/tmp/builtin-skills/screen-code/SKILL.md"
    );
}

#[test]
fn helper_factory_screen_approval_identity_matches_supported_drivers() {
    let launch = HelperLaunch::new("node", "/tmp/helper.mjs");
    for driver in [
        EngineDriver::Cursor,
        EngineDriver::Opencode,
        EngineDriver::Muse,
    ] {
        let factory =
            HelperFactory::new(driver.clone(), launch.clone()).expect("supported helper driver");
        assert!(
            factory.screen_approval_identity(),
            "{driver:?} must report screen_approval_identity() == true"
        );
    }
    let non_helper = HelperFactory::fake(EngineDriver::Codex, launch);
    assert!(!non_helper.screen_approval_identity());
}

#[test]
fn translator_remember_scrubs_internal_logs() {
    let secret = ["goat", "log", "secret", "canary", "77665544"].join("-");
    let redaction = Arc::new(HelperRedaction::from_server_password(Some(&secret), None));
    let logs = Arc::new(Mutex::new(VecDeque::new()));
    let translator = Translator {
        thread_id: ThreadId::from("thr-log-test"),
        instance_id: ProviderInstanceId::from("opencode"),
        engine_ref: "eng-1".into(),
        ordinal: AtomicU32::new(0),
        logs: Arc::clone(&logs),
        steers: None,
        redactor: HelperEventRedactor::new(redaction),
    };
    translator.remember(format!("warn: failed connecting with {secret}"));
    let stored = logs.lock().unwrap();
    assert_eq!(stored.len(), 1);
    assert!(
        !stored[0].contains(&secret),
        "secret leaked into logs: {}",
        stored[0]
    );
    assert!(
        stored[0].contains("[redacted]"),
        "expected redaction marker: {}",
        stored[0]
    );
}

#[test]
fn scrub_auth_state_and_workspace_preparation_log_redact_secrets() {
    let secret = ["Bearer", "auth_canary_token_9876543210"].join(" ");
    let mut auth = terminal_auth_state(
        &ProviderInstanceId::from("cursor"),
        Some("flow-1".into()),
        ProviderAuthPhase::Failed,
        &format!("login failed: Authorization: {secret}"),
    );
    scrub_auth_state(&mut auth);
    let msg = auth.message.as_deref().unwrap_or("");
    assert!(
        !msg.contains("auth_canary_token_9876543210"),
        "auth message leaked: {msg}"
    );

    let pw = ["prep", "log", "canary", "55443322"].join("-");
    let redaction = HelperRedaction::from_server_password(Some(&pw), None);
    let mut item: TurnItem = serde_json::from_value(json!({
        "id": "prep-1",
        "threadId": "thr-1",
        "runId": null,
        "ordinal": 1,
        "providerThreadId": "eng-1",
        "providerTurnId": "t1",
        "nativeItemRef": { "driver": "opencode", "nativeId": null, "strength": "none" },
        "parentItemId": null,
        "status": "failed",
        "title": null,
        "startedAt": null,
        "completedAt": "2026-12-06T00:00:00Z",
        "updatedAt": "2026-12-06T00:00:00Z",
        "type": "workspace_preparation",
        "error": format!("err {pw}"),
        "canRetry": false,
        "log": format!("step output leaked {pw}")
    }))
    .unwrap();
    redaction.scrub_turn_item(&mut item);
    match &item.body {
        goat2_contracts::TurnItemBody::WorkspacePreparation { error, log, .. } => {
            assert!(!error.contains(&pw), "error leaked: {error}");
            let log = log.as_deref().unwrap_or("");
            assert!(!log.contains(&pw), "log leaked: {log}");
            assert!(
                log.contains("[redacted]"),
                "expected redaction marker in log: {log}"
            );
        }
        other => panic!("expected WorkspacePreparation, got {other:?}"),
    }
}
