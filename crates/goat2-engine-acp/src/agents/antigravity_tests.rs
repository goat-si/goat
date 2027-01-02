//! Antigravity launch, selection and permission mode tests.

use super::*;
use goat2_contracts::ProviderOptionSelection;

fn setup() -> SessionSetup {
    SessionSetup {
        config_options: vec![
            json!({"id":"model", "type":"select", "category":"model", "currentValue":"gemini-3.8-flash", "options":[{"value":"gemini-3.8-flash", "name":"Flash"}, {"value":"gemini-3.8-pro", "name":"Pro"}]}),
            json!({"id":"thought_level", "type":"select", "category":"thought_level", "currentValue":"high", "options":[{"value":"low"}, {"value":"high"}]}),
        ],
        ..Default::default()
    }
}

fn selection(model: &str) -> ModelSelection {
    ModelSelection {
        instance_id: "agy".into(),
        model: model.into(),
        options: None,
    }
}

#[test]
fn model_selection_writes_listed_legacy_and_dependent_options() {
    let a = Antigravity::default();
    assert_eq!(
        a.model_write(&selection("gemini-3.8-pro"), &setup()),
        ModelWrite::ConfigOptions(vec![ConfigWrite::new("model", "gemini-3.8-pro")])
    );
    assert_eq!(
        a.model_write(&selection("gemini-3.8-flash-high"), &setup()),
        ModelWrite::ConfigOptions(vec![
            ConfigWrite::new("model", "gemini-3.8-flash-high").allow_unlisted()
        ])
    );
    assert!(matches!(
        a.model_write(&selection("claude-x"), &setup()),
        ModelWrite::Unavailable { message } if message == "Antigravity model 'claude-x' is unavailable for this Google account. Select an available model."
    ));
    assert_eq!(
        a.model_write(&selection(ANTIGRAVITY_DEFAULT_MODEL), &setup()),
        ModelWrite::Keep
    );
    let with_default = Antigravity {
        default_model: Some("gemini-3.8-pro".into()),
        ..Default::default()
    };
    assert_eq!(
        with_default.model_write(&selection("default"), &setup()),
        ModelWrite::ConfigOptions(vec![ConfigWrite::new("model", "gemini-3.8-pro")])
    );
    let mut thinking = selection("gemini-3.8-pro");
    thinking.options = Some(vec![ProviderOptionSelection {
        id: "thought_level".into(),
        value: ProviderOptionSelectionValue::Text("low".into()),
    }]);
    assert_eq!(
        a.model_write(&thinking, &setup()),
        ModelWrite::ConfigOptions(vec![
            ConfigWrite::new("model", "gemini-3.8-pro"),
            ConfigWrite::new("thought_level", "low").optional()
        ])
    );
}

#[test]
fn harness_takes_permission_modes_and_the_cli_its_own() {
    let modes = ModeState {
        current_mode_id: "default".into(),
        available: vec![("default".into(), "Default".into())],
    };
    let harness = Antigravity::default();
    assert_eq!(
        harness
            .session_mode_for(RuntimeMode::FullAccess, Some(&modes))
            .as_deref(),
        Some("yolo")
    );
    let cli = Antigravity {
        launch: Some(AntigravityLaunch {
            installation: AntigravityInstallation {
                executable_path: "agy".into(),
                harness_path: None,
                version: Some("1.5.1".into()),
                managed: false,
            },
            profile: AntigravityProfile::new(std::path::Path::new("/p"), String::new()),
            runtime_temp_directory: None,
            base_env: Some(HashMap::new()),
        }),
        ..Default::default()
    };
    for mode in [
        RuntimeMode::FullAccess,
        RuntimeMode::AutoAcceptEdits,
        RuntimeMode::Auto,
    ] {
        assert_eq!(
            cli.session_mode_for(mode, Some(&modes)).as_deref(),
            Some("default")
        );
    }
    assert_eq!(
        runtime_mode_for_session_mode("auto_edit"),
        Some(RuntimeMode::AutoAcceptEdits)
    );
    let config = [
        json!({"id":"mode", "category":"mode", "type":"select", "currentValue":"default", "options":[{"value":"default"},{"value":"yolo"}]}),
    ];
    let context = ModeContext {
        modes: Some(&modes),
        config_options: &config,
        first_write: true,
        before_full_access: None,
    };
    assert_eq!(
        harness.mode_write(RuntimeMode::FullAccess, &context),
        ModeWrite::Config(ConfigWrite::new("mode", "yolo"))
    );
    assert_eq!(
        harness.mode_write(RuntimeMode::ApprovalRequired, &context),
        ModeWrite::Keep
    );
}

/// The refusal reaches the thread log as the run's failure reason: a home path in it is written
/// as ~ (round 7 part 5a.1; v1 AntigravityDriver.ts:408-427 prints the whole path).
#[test]
fn the_runtime_refusal_hides_the_home_directory() {
    let flavor = Antigravity {
        launch: Some(AntigravityLaunch {
            installation: AntigravityInstallation {
                executable_path: "/Users/alice/.local/bin/agy".into(),
                harness_path: None,
                version: None,
                managed: false,
            },
            profile: AntigravityProfile::new(std::path::Path::new("/p"), String::new()),
            runtime_temp_directory: None,
            base_env: Some([("HOME".to_owned(), "/Users/alice".to_owned())].into()),
        }),
        ..Default::default()
    };
    let init = InitializeInfo {
        agent_version: Some("1.4.3".into()),
        ..Default::default()
    };
    let refusal = flavor.initialize_refusal(&init).unwrap();
    assert!(refusal.contains("~/.local/bin/agy"), "{refusal}");
    assert!(!refusal.contains("/Users/alice"), "{refusal}");
}

/// Round 7 part 5a.2: a released session's repairs are forgotten, and the agent cannot grow
/// the map past its bound.
#[test]
fn session_repairs_are_released_and_bounded() {
    let flavor = Antigravity::default();
    flavor.with_session("s1", |_| ());
    flavor.release_runtime("s1");
    assert!(flavor.sessions.0.lock().unwrap().is_empty());
    for i in 0..200 {
        flavor.with_session(&format!("s{i}"), |_| ());
    }
    assert_eq!(
        flavor.sessions.0.lock().unwrap().len(),
        MAX_TRACKED_SESSIONS
    );
}

fn launched(profile: &std::path::Path, harness_path: Option<PathBuf>) -> Antigravity {
    Antigravity {
        launch: Some(AntigravityLaunch {
            installation: AntigravityInstallation {
                executable_path: "/opt/agy".into(),
                harness_path,
                version: None,
                managed: true,
            },
            profile: AntigravityProfile::new(profile, String::new()),
            runtime_temp_directory: Some("/data/antigravity-tmp/key".into()),
            base_env: Some(HashMap::new()),
        }),
        ..Default::default()
    }
}

/// The shells of the native program filled GOAT's private temp folder, which no system cleanup
/// reaches. Only the Python runtime unpacks itself there.
#[test]
fn only_the_python_runtime_gets_the_private_temp_folder() {
    let dir = tempfile::tempdir().unwrap();
    let spec = SessionSpec::new(
        "t".into(),
        serde_json::from_value(json!({
            "providerInstanceId": "antigravity",
            "modelSelection": {"instanceId": "antigravity", "model": "default"},
            "runtimeMode": "full-access",
            "cwd": "/tmp"
        }))
        .unwrap(),
        goat2_engine_api::McpEndpoint {
            url: String::new(),
            bearer_token: String::new(),
        },
    );
    let temp = |harness| {
        let command = launched(dir.path(), harness).build_launch(&spec).unwrap();
        let is_temp = |name: &str| matches!(name, "TMPDIR" | "TEMP" | "TMP");
        assert!(!command.env_remove.iter().any(|name| is_temp(name)));
        command.env.iter().filter(|(name, _)| is_temp(name)).count()
    };
    assert_eq!(temp(None), 0);
    assert!(temp(Some("/opt/harness".into())) > 0);
}

#[test]
fn telemetry_is_turned_off_only_where_the_flag_is_known() {
    let dir = tempfile::tempdir().unwrap();
    let spec = SessionSpec::new(
        "t".into(),
        serde_json::from_value(json!({
            "providerInstanceId": "antigravity",
            "modelSelection": {"instanceId": "antigravity", "model": "default"},
            "runtimeMode": "full-access",
            "cwd": "/tmp"
        }))
        .unwrap(),
        goat2_engine_api::McpEndpoint {
            url: String::new(),
            bearer_token: String::new(),
        },
    );
    let passes = |version: Option<&str>, harness: Option<PathBuf>| {
        let mut flavor = launched(dir.path(), harness);
        flavor.launch.as_mut().unwrap().installation.version = version.map(str::to_owned);
        let command = flavor.build_launch(&spec).unwrap();
        command.args.iter().any(|arg| arg == "--disable-telemetry")
    };
    assert!(passes(Some("1.6.3"), None));
    assert!(passes(Some("1.7.0"), None));
    assert!(!passes(Some("1.6.2"), None));
    assert!(!passes(None, None), "an unknown version starts as before");
    assert!(
        !passes(Some("1.6.3"), Some("/opt/harness".into())),
        "agy_acp_server was not seen to take the flag"
    );
}

fn launch_spec(roots: Option<Vec<String>>) -> SessionSpec {
    let mut spec = SessionSpec::new(
        "t".into(),
        serde_json::from_value(json!({
            "providerInstanceId": "antigravity",
            "modelSelection": {"instanceId": "antigravity", "model": "default"},
            "runtimeMode": "full-access",
            "cwd": "/tmp"
        }))
        .unwrap(),
        goat2_engine_api::McpEndpoint {
            url: String::new(),
            bearer_token: String::new(),
        },
    );
    spec.engine.additional_workspace_roots = roots;
    spec
}

/// The CLI takes one `--add-dir` for each additional workspace folder. The standalone server has no
/// such flag (it is told in the session setup).
#[test]
fn the_cli_is_started_with_each_additional_folder() {
    let dir = tempfile::tempdir().unwrap();
    let added = |roots: Option<Vec<String>>, harness: Option<PathBuf>| {
        let command = launched(dir.path(), harness)
            .build_launch(&launch_spec(roots))
            .unwrap();
        let args = command.args;
        if args.iter().any(|arg| arg == "--add-dir") {
            assert_eq!(args[0], "acp", "flags of the subcommand: {args:?}");
        }
        args.windows(2)
            .filter(|pair| pair[0] == "--add-dir")
            .map(|pair| pair[1].clone())
            .collect::<Vec<_>>()
    };
    let roots = || Some(vec!["/work/server".to_owned(), "/work/my docs".to_owned()]);
    assert_eq!(added(roots(), None), ["/work/server", "/work/my docs"]);
    assert!(added(roots(), Some("/opt/harness".into())).is_empty());
    assert!(added(None, None).is_empty());
    assert!(added(Some(vec![]), None).is_empty());
}

/// An `agy` found on PATH is started by its bare name, and its version decides the flag: read once
/// for each version of the file, and only when every `agy` the start may fall back to takes it.
#[cfg(unix)]
#[test]
fn telemetry_is_turned_off_for_an_agy_on_path_that_takes_the_flag() {
    use crate::test_script::write_script;
    let dir = tempfile::tempdir().unwrap();
    let [first, second] = ["first", "second"].map(|name| {
        let bin = dir.path().join(name);
        std::fs::create_dir(&bin).unwrap();
        bin.join("agy")
    });
    let runs = dir.path().join("runs");
    let install = |path: &std::path::Path, answer: &str| {
        write_script(
            path,
            &format!("#!/bin/sh\necho \"$@\" >> '{}'\n{answer}\n", runs.display()),
        );
    };
    let mut flavor = launched(&dir.path().join("profile"), None);
    let launch = flavor.launch.as_mut().unwrap();
    launch.installation = AntigravityInstallation::external(first.clone());
    launch.base_env = Some(
        [(
            "PATH".to_owned(),
            format!(
                "{}:{}",
                first.parent().unwrap().display(),
                second.parent().unwrap().display()
            ),
        )]
        .into(),
    );
    let passes = || {
        let command = flavor.build_launch(&launch_spec(None)).unwrap();
        assert_eq!(command.program, PathBuf::from("agy"));
        command.args.iter().any(|arg| arg == "--disable-telemetry")
    };
    install(&first, "echo 1.6.4");
    assert!(passes());
    assert!(passes());
    assert_eq!(
        std::fs::read_to_string(&runs).unwrap(),
        "--version\n",
        "one read for one version of the file"
    );
    // Updated or replaced in place: read again.
    install(&first, "echo 'agy 1.6.2'");
    assert!(!passes());
    install(&first, "echo '1.10.0' # newer");
    assert!(passes());
    // The start falls back to the next agy with the same arguments.
    install(&second, "echo 1.5.28");
    assert!(!passes(), "the older agy would refuse the flag");
    install(&second, "echo 'agy, some build'");
    assert!(!passes(), "an unknown version may refuse it");
    install(&second, "echo 'cannot start' >&2; exit 1");
    assert!(
        !passes(),
        "one that fails to say its version may still start"
    );
    install(&second, "echo 1.6.4");
    let asks = goat2_engine_api::macos_asks::test_support::ask_about(&second);
    let before = std::fs::read_to_string(&runs).unwrap();
    assert!(!passes(), "macOS would ask a person about it");
    assert_eq!(std::fs::read_to_string(&runs).unwrap(), before);
    drop(asks);
    assert!(passes());
    crate::test_script::write_script(&second, "#!/nonexistent/interpreter\n");
    assert!(passes(), "an agy that cannot run is never the one started");
    install(&first, "exit 1");
    assert!(!passes(), "no agy is known to take it");
}

/// The same for a program at a fixed path (`GOAT2_ANTIGRAVITY_BIN`), whose version is not known
/// without asking it either.
#[cfg(unix)]
#[test]
fn telemetry_is_turned_off_for_a_configured_agy_that_takes_the_flag() {
    let dir = tempfile::tempdir().unwrap();
    let agy = dir.path().join("agy");
    for (answer, expected) in [("1.6.3", true), ("1.6.2 (older)", false)] {
        crate::test_script::write_script(&agy, &format!("#!/bin/sh\necho '{answer}'\n"));
        let mut flavor = launched(&dir.path().join("profile"), None);
        flavor.custom_binary = true;
        flavor.launch.as_mut().unwrap().installation =
            AntigravityInstallation::external(agy.clone());
        let command = flavor.build_launch(&launch_spec(None)).unwrap();
        assert_eq!(command.program, agy);
        assert_eq!(
            command.args.iter().any(|arg| arg == "--disable-telemetry"),
            expected,
            "{answer}"
        );
    }
}

/// Auto-accept edits is the CLI's own `accept-edits` mode where it offers one.
#[test]
fn auto_accept_edits_selects_the_mode_the_cli_offers() {
    let modes = |ids: &[&str]| ModeState {
        current_mode_id: "default".into(),
        available: ids
            .iter()
            .map(|id| ((*id).to_owned(), (*id).to_owned()))
            .collect(),
    };
    for (offered, expected) in [
        (&["default", "accept-edits", "auto"][..], "accept-edits"),
        (&["default", "auto_edit", "accept-edits"], "accept-edits"),
        (&["default", "auto_edit"], "auto_edit"),
        (&["default", "auto"], "default"),
    ] {
        let modes = modes(offered);
        assert_eq!(cli_session_mode("auto_edit", Some(&modes)), expected);
        assert_eq!(cli_session_mode("yolo", Some(&modes)), "default");
    }
    assert_eq!(cli_session_mode("auto_edit", None), "default");
    assert_eq!(
        runtime_mode_for_session_mode("accept-edits"),
        Some(RuntimeMode::AutoAcceptEdits)
    );
}

#[test]
fn a_one_off_session_is_marked_beside_the_conversations() {
    const ID: &str = "11111111-1111-4111-8111-111111111111";
    let dir = tempfile::tempdir().unwrap();
    let flavor = launched(dir.path(), None);
    // No profile yet: none is made for a mark.
    flavor.session_was_one_off(ID);
    assert!(!dir.path().join("antigravity-acp").exists());
    let acp = dir.path().join("antigravity-acp");
    std::fs::create_dir(&acp).unwrap();
    for id in [
        ID,
        "../../escape",
        "s1",
        "",
        "11111111-1111-4111-8111-11111111111/",
    ] {
        flavor.session_was_one_off(id);
    }
    let marks: Vec<_> = std::fs::read_dir(acp.join(goat2_engine_api::ONE_OFF_SESSIONS_DIR))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(marks, [ID]);
}

/// Round 7 part 5a.6: Debug of the flavor leaves the inherited environment's values out.
#[test]
fn debug_leaves_the_base_environment_values_out() {
    let flavor = Antigravity {
        launch: Some(AntigravityLaunch {
            installation: AntigravityInstallation {
                executable_path: "agy".into(),
                harness_path: None,
                version: None,
                managed: false,
            },
            profile: AntigravityProfile::new(std::path::Path::new("/p"), String::new()),
            runtime_temp_directory: None,
            base_env: Some(
                [(
                    "OPENAI_API_KEY".to_owned(),
                    "sk-distinctive-value".to_owned(),
                )]
                .into(),
            ),
        }),
        ..Default::default()
    };
    let debug = format!("{flavor:?}");
    assert!(debug.contains("OPENAI_API_KEY"), "{debug}");
    assert!(!debug.contains("sk-distinctive-value"), "{debug}");
}

#[test]
fn versions_and_metadata() {
    assert_eq!(parse_version(Some("agy_acp_server_1.4.3")), Some((1, 4, 3)));
    assert_eq!(parse_version(Some("v1.5.0-rc1")), Some((1, 5, 0)));
    assert_eq!(parse_version(Some("dev")), None);
    assert!(serves_goat("dev") && serves_goat("1.5.1") && !serves_goat("1.5.0"));
    let old = InitializeInfo {
        agent_version: Some("1.4.3".into()),
        ..Default::default()
    };
    assert_eq!(
        Antigravity::default()
            .session_meta(&old, Some("x"))
            .unwrap()["antigravity"],
        json!({"disabledTools":["run_workflow","schedule"],"eagerMcpServers":["goat"]})
    );
    let advertised = InitializeInfo {
        agent_version: Some("1.6.0".into()),
        capabilities_meta: Some(json!({"antigravity": {"systemPrompt": {"append": true}}})),
        ..Default::default()
    };
    assert_eq!(
        Antigravity::default()
            .session_meta(&advertised, Some("x"))
            .unwrap()["antigravity"],
        json!({"disabledTools":["schedule"],"eagerMcpServers":["goat"],"systemPrompt":{"append":"x"}})
    );
    assert!(Antigravity::default().instructions_in_session_meta(&advertised));
    assert!(Antigravity::default().steers_with_prompt(&advertised));
    assert!(!Antigravity::default().client_capabilities().write_text_file);
    assert_eq!(
        Antigravity::default().idle_turn_settlement(),
        Some(IdleTurnSettlement {
            after_schedule: Duration::from_secs(2 * 60),
            after_silence: Duration::from_secs(15 * 60),
        })
    );
    assert!(Antigravity::default().restart_after_interrupt());
    assert_eq!(
        Antigravity::default().resume_method(),
        Some(ResumeMethod::Resume)
    );
    assert_eq!(
        Antigravity::default().transcript_settlement(),
        Some(TranscriptSettlementPolicy {
            settle_delay: Duration::from_secs(3),
            poll_interval: Duration::from_secs(10),
            ceiling: Duration::from_secs(30),
        })
    );
    assert_eq!(
        Antigravity::default().builtin_mcp_meta().map(Value::Object),
        Some(json!({"antigravity": {"forceAllToolsEager": true}}))
    );
}

#[test]
fn model_write_supports_category_model_and_setup_models_fallback() {
    let a = Antigravity::default();
    let by_category = SessionSetup {
        config_options: vec![json!({
            "id": "primary_model",
            "type": "select",
            "category": "model",
            "currentValue": "gemini-4-neon",
            "options": [
                {"value": "gemini-4-neon", "name": "Gemini 4 Neon"},
                {"value": "gemini-4-carbon", "name": "Gemini 4 Carbon"}
            ]
        })],
        ..Default::default()
    };
    assert_eq!(
        a.model_write(&selection("gemini-4-carbon"), &by_category),
        ModelWrite::ConfigOptions(vec![ConfigWrite::new("primary_model", "gemini-4-carbon")])
    );
    assert_eq!(
        a.model_write(&selection("gemini-4-neon"), &by_category),
        ModelWrite::ConfigOptions(vec![ConfigWrite::new("primary_model", "gemini-4-neon")])
    );

    let models_only = SessionSetup {
        config_options: vec![json!({
            "id": "thought_level",
            "type": "select",
            "category": "thought_level",
            "currentValue": "xhigh",
            "options": [{"value": "high"}, {"value": "xhigh"}]
        })],
        models: Some(crate::wire::ModelState {
            current_model_id: "gemini-4-neon".into(),
            available: vec![
                ("gemini-4-neon".into(), "Gemini 4 Neon".into(), None),
                ("gemini-4-carbon".into(), "Gemini 4 Carbon".into(), None),
            ],
        }),
        ..Default::default()
    };
    let mut sel = selection("gemini-4-carbon");
    sel.options = Some(vec![ProviderOptionSelection {
        id: "thought_level".into(),
        value: ProviderOptionSelectionValue::Text("high".into()),
    }]);
    assert_eq!(
        a.model_write(&sel, &models_only),
        ModelWrite::Sequence(vec![
            ModelWrite::SetModel {
                model_id: "gemini-4-carbon".into(),
                meta: None,
            },
            ModelWrite::ConfigOptions(vec![ConfigWrite::new("thought_level", "high").optional()]),
        ])
    );
}
