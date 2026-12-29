//! argv, environment and launch-arg folds (v1 `makeClaudeQueryOptions`, `ClaudeLaunchArgs.ts`,
//! `ClaudeHome.ts`).

use goat2_contracts::{
    ModelSelection, ProviderOptionSelection, ProviderOptionSelectionValue, RuntimeMode,
};
use goat2_engine_claude::launch::{
    CompiledModel, LaunchOptions, LaunchRequest, PermissionMode, SessionIdentity, SubagentPolicy,
    build_launch,
};

fn args(launch: &goat2_engine_claude::process::Launch) -> Vec<String> {
    launch
        .args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

fn model(options: Option<Vec<ProviderOptionSelection>>) -> CompiledModel {
    model_of("claude-opus-5-5", options)
}

fn model_of(slug: &str, options: Option<Vec<ProviderOptionSelection>>) -> CompiledModel {
    CompiledModel::compile(&ModelSelection {
        instance_id: "claudeAgent".into(),
        model: slug.into(),
        options,
    })
}

#[test]
fn runtime_modes_map_to_v1_permission_modes() {
    assert_eq!(
        PermissionMode::for_runtime_mode(RuntimeMode::ApprovalRequired),
        PermissionMode::Default
    );
    assert_eq!(
        PermissionMode::for_runtime_mode(RuntimeMode::AutoAcceptEdits),
        PermissionMode::AcceptEdits
    );
    assert_eq!(
        PermissionMode::for_runtime_mode(RuntimeMode::Auto),
        PermissionMode::Auto
    );
    assert_eq!(
        PermissionMode::for_runtime_mode(RuntimeMode::FullAccess),
        PermissionMode::BypassPermissions
    );
    // A mode this build does not know (lane C step 3h-1) is the most restrictive, never bypass.
    assert_eq!(
        PermissionMode::for_runtime_mode(RuntimeMode::Unknown("futureMode".into())),
        PermissionMode::Default
    );
}

/// Owner decision 2026-11-29 (full-access is every engine's default): full access launches and
/// resumes Claude in its widest mode, `bypassPermissions` with the dangerous-skip allowance; an
/// unknown runtime mode launches in `default` without it.
#[test]
fn full_access_launches_and_resumes_with_bypass_permissions() {
    let model = model(None);
    for identity in [
        SessionIdentity::New("s-1".into()),
        SessionIdentity::Resume("s-1".into()),
    ] {
        for (runtime, expected, allow) in [
            (RuntimeMode::FullAccess, "bypassPermissions", true),
            (RuntimeMode::Unknown("futureMode".into()), "default", false),
        ] {
            let (launch, _, mode) = build_launch(
                &LaunchOptions::default(),
                &LaunchRequest {
                    cwd: "/tmp",
                    model: &model,
                    permission_mode: PermissionMode::for_runtime_mode(runtime),
                    identity: &identity,
                    mcp_url: None,
                    subagents: SubagentPolicy::Default,
                },
            )
            .unwrap();
            assert_eq!(mode.as_str(), expected);
            let argv = args(&launch);
            let at = argv.iter().position(|a| a == "--permission-mode").unwrap();
            assert_eq!(argv[at + 1], expected, "{identity:?}");
            assert_eq!(
                argv.iter()
                    .any(|a| a == "--allow-dangerously-skip-permissions"),
                allow,
                "{identity:?} {argv:?}"
            );
            assert_eq!(
                argv.iter().any(|a| a.starts_with("--resume=")),
                matches!(identity, SessionIdentity::Resume(_))
            );
        }
    }
}

#[test]
fn argv_follows_the_sdk_order_and_options() {
    let model = model(Some(vec![
        ProviderOptionSelection {
            id: "effort".into(),
            value: ProviderOptionSelectionValue::Text("high".into()),
        },
        ProviderOptionSelection {
            id: "fastMode".into(),
            value: ProviderOptionSelectionValue::Flag(true),
        },
    ]));
    let identity = SessionIdentity::New("s-1".into());
    let (launch, folds, mode) = build_launch(
        &LaunchOptions::default(),
        &LaunchRequest {
            cwd: "/tmp",
            model: &model,
            permission_mode: PermissionMode::Default,
            identity: &identity,
            mcp_url: Some("http://127.0.0.1:4555/mcp"),
            subagents: SubagentPolicy::Default,
        },
    )
    .unwrap();
    assert_eq!(mode, PermissionMode::Default);
    assert!(folds.append_system_prompt.is_empty());
    let argv = args(&launch);
    assert_eq!(
        &argv[..5],
        [
            "--output-format",
            "stream-json",
            "--verbose",
            "--input-format",
            "stream-json"
        ]
    );
    let pos = |w: &str| {
        argv.iter()
            .position(|a| a == w)
            .unwrap_or_else(|| panic!("{w} in {argv:?}"))
    };
    assert_eq!(argv[pos("--thinking") + 1], "adaptive");
    assert_eq!(argv[pos("--thinking-display") + 1], "summarized");
    assert_eq!(argv[pos("--effort") + 1], "high");
    assert_eq!(argv[pos("--model") + 1], "claude-opus-5-5");
    assert_eq!(argv[pos("--permission-prompt-tool") + 1], "stdio");
    assert_eq!(argv[pos("--allowedTools") + 1], "mcp__goat__goat_describe");
    assert!(!argv.contains(&"mcp__goat__*".to_string()));
    assert_eq!(argv[pos("--tools") + 1], "default");
    assert_eq!(argv[pos("--permission-mode") + 1], "default");
    assert_eq!(argv[pos("--add-dir") + 1], "/tmp");
    assert!(argv.contains(&"--session-id=s-1".to_string()));
    assert!(!argv.contains(&"--allow-dangerously-skip-permissions".to_string()));
    let settings: serde_json::Value = serde_json::from_str(&argv[pos("--settings") + 1]).unwrap();
    assert_eq!(settings["showThinkingSummaries"], true);
    assert_eq!(settings["fastMode"], true);
    let env: Vec<(String, String)> = launch
        .env_set
        .iter()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.to_string_lossy().into_owned(),
            )
        })
        .collect();
    assert!(env.contains(&("CLAUDE_CODE_ENTRYPOINT".into(), "goat2".into())));
    assert!(
        env.iter()
            .any(|(k, v)| k == "NO_PROXY" && v.split(',').any(|h| h == "127.0.0.1"))
    );
    for removed in [
        "CLAUDECODE",
        "CLAUDE_CODE_SESSION_ID",
        "NODE_OPTIONS",
        "ELECTRON_RUN_AS_NODE",
        "CODEX_THREAD_ID",
        "GOAT2_HOST_TOKEN",
        "GOAT2_DATA_DIR",
        "GOAT2_HOST_PORT",
        "GOAT2_HOST_OWNER",
        "GOAT2_APP_OWNER_ID",
        "GOAT2_ENGINE_HELPER_ENTRY",
        "GOAT2_FORGE_HELPER_ENTRY",
    ] {
        assert!(launch.env_remove.iter().any(|n| n == removed), "{removed}");
    }
    assert!(launch.env_remove_prefixes.iter().any(|p| p == "GOAT_"));
    assert_eq!(launch.nice, 10);
}

#[test]
fn thinking_off_drops_summaries() {
    // A catalog model that offers the thinking choice (v1 compiles it only for those).
    let model = model_of(
        "claude-haiku-4-5",
        Some(vec![ProviderOptionSelection {
            id: "thinking".into(),
            value: ProviderOptionSelectionValue::Flag(false),
        }]),
    );
    let identity = SessionIdentity::Resume("s-2".into());
    let (launch, _, _) = build_launch(
        &LaunchOptions::default(),
        &LaunchRequest {
            cwd: "",
            model: &model,
            permission_mode: PermissionMode::BypassPermissions,
            identity: &identity,
            mcp_url: None,
            subagents: SubagentPolicy::Default,
        },
    )
    .unwrap();
    let argv = args(&launch);
    assert!(!argv.contains(&"--thinking".to_string()));
    assert!(argv.contains(&"--resume=s-2".to_string()));
    assert!(argv.contains(&"--allow-dangerously-skip-permissions".to_string()));
    assert!(!argv.contains(&"--allowedTools".to_string()));
    assert!(
        launch
            .env_set
            .iter()
            .any(|(k, v)| k == "MCP_CONNECTION_NONBLOCKING" && v == "true")
    );
}

/// The thread's mode is the most its launch arguments can give; they may still narrow it.
#[test]
fn launch_arguments_never_widen_the_threads_mode() {
    use PermissionMode as P;
    let model = model(None);
    let identity = SessionIdentity::New("s".into());
    let skip = "--dangerously-skip-permissions";
    for (words, asked, expected) in [
        (vec![skip], P::Default, P::Default),
        (vec![skip], P::AcceptEdits, P::AcceptEdits),
        (vec![skip], P::Auto, P::Auto),
        (vec![skip], P::Plan, P::Plan),
        (vec![skip], P::BypassPermissions, P::BypassPermissions),
        (
            vec!["--permission-mode=bypassPermissions"],
            P::Auto,
            P::Auto,
        ),
        (
            vec!["--permission-mode", "auto"],
            P::AcceptEdits,
            P::AcceptEdits,
        ),
        (
            vec!["--permission-mode", "acceptEdits"],
            P::Default,
            P::Default,
        ),
        (vec!["--permission-mode", "default"], P::Plan, P::Plan),
        (vec!["--permission-mode", "default"], P::Auto, P::Default),
        (vec!["--permission-mode", "dontAsk"], P::Default, P::DontAsk),
        (
            vec!["--permission-mode", "plan"],
            P::BypassPermissions,
            P::Plan,
        ),
        (
            vec!["--allow-dangerously-skip-permissions"],
            P::Auto,
            P::Auto,
        ),
        // The flag takes no value, so the short flag after it stays.
        (
            vec!["--allow-dangerously-skip-permissions", "-d"],
            P::Auto,
            P::Auto,
        ),
    ] {
        let options = LaunchOptions {
            launch_args: words.iter().map(|w| (*w).to_owned()).collect(),
            ..LaunchOptions::default()
        };
        let (launch, _, mode) = build_launch(
            &options,
            &LaunchRequest {
                cwd: "",
                model: &model,
                permission_mode: asked,
                identity: &identity,
                mcp_url: None,
                subagents: SubagentPolicy::Default,
            },
        )
        .unwrap();
        assert_eq!(mode, expected, "{words:?} on {asked:?}");
        let argv = args(&launch);
        let modes: Vec<_> = argv
            .windows(2)
            .filter(|w| w[0] == "--permission-mode")
            .map(|w| w[1].as_str())
            .collect();
        assert_eq!(modes, [expected.as_str()], "{words:?} on {asked:?}");
        assert_eq!(argv.iter().any(|a| a == "-d"), words.contains(&"-d"));
        assert_eq!(
            argv.iter().any(|a| a.contains("skip-permissions")),
            expected == P::BypassPermissions,
            "{words:?} on {asked:?}: {argv:?}"
        );
    }
}

#[test]
fn launch_args_fold_like_v1() {
    let dir = std::env::temp_dir().join(format!("goat2-claude-launch-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("extra.md"), "From file\n").unwrap();
    let options = LaunchOptions {
        launch_args: [
            "--append-system-prompt-file",
            "extra.md",
            "--append-system-prompt",
            "From flag",
            "--permission-mode",
            "plan",
            "--add-dir",
            "/opt/shared",
            "--strict-mcp-config",
            "--settings",
            "{\"cleanupPeriodDays\":3}",
        ]
        .map(String::from)
        .to_vec(),
        ..LaunchOptions::default()
    };
    let model = model(None);
    let identity = SessionIdentity::New("s".into());
    let cwd = dir.display().to_string();
    let (launch, folds, mode) = build_launch(
        &options,
        &LaunchRequest {
            cwd: &cwd,
            model: &model,
            permission_mode: PermissionMode::Default,
            identity: &identity,
            mcp_url: None,
            subagents: SubagentPolicy::Default,
        },
    )
    .unwrap();
    assert_eq!(
        folds.append_system_prompt,
        vec!["From file".to_string(), "From flag".to_string()]
    );
    assert_eq!(mode, PermissionMode::Plan, "a launch-arg mode wins");
    let argv = args(&launch);
    assert!(
        !argv.iter().any(|a| a.starts_with("--append-system-prompt")),
        "folded out of argv"
    );
    assert!(
        argv.windows(2)
            .any(|w| w[0] == "--add-dir" && w[1] == "/opt/shared")
    );
    assert!(argv.contains(&"--strict-mcp-config".to_string()));
    let settings_at = argv.iter().position(|a| a == "--settings").unwrap();
    let settings: serde_json::Value = serde_json::from_str(&argv[settings_at + 1]).unwrap();
    assert_eq!(settings["cleanupPeriodDays"], 3);

    let missing = LaunchOptions {
        launch_args: vec!["--append-system-prompt-file".into(), "nope.md".into()],
        ..LaunchOptions::default()
    };
    let error = build_launch(
        &missing,
        &LaunchRequest {
            cwd: &cwd,
            model: &model,
            permission_mode: PermissionMode::Default,
            identity: &identity,
            mcp_url: None,
            subagents: SubagentPolicy::Default,
        },
    )
    .unwrap_err();
    assert!(
        error.starts_with("Claude could not read the --append-system-prompt-file launch argument"),
        "{error}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// The interactive resume keeps the engine's configuration (model, effort, permission mode,
/// merged settings, directories, the person's launch arguments) and drops the stream-json flags.
#[test]
fn terminal_resume_keeps_configuration_and_drops_stream_json_flags() {
    let mcp_dir = tempfile::tempdir().unwrap();
    let mcp_file = mcp_dir.path().join("mcp.json");
    std::fs::write(&mcp_file, r#"{"mcpServers":{}}"#).unwrap();
    let mcp_arg = mcp_file.to_string_lossy().into_owned();
    let options = LaunchOptions {
        launch_args: [
            "--output-format",
            "text",
            "--tools",
            "Bash,Read",
            "--thinking-display",
            "omitted",
            "--mcp-config",
            mcp_arg.as_str(),
            "--settings",
            r#"{"cleanupPeriodDays":3}"#,
            "--append-system-prompt",
            "Be brief.",
            "--verbose",
        ]
        .map(String::from)
        .to_vec(),
        ..LaunchOptions::default()
    };
    let model = model(Some(vec![ProviderOptionSelection {
        id: "effort".into(),
        value: ProviderOptionSelectionValue::Text("high".into()),
    }]));
    let argv: Vec<String> = goat2_engine_claude::launch::terminal_resume_args(
        &options,
        "/work",
        &model,
        PermissionMode::AcceptEdits,
        "session-1",
    )
    .unwrap()
    .into_iter()
    .map(|a| a.into_string().unwrap())
    .collect();
    assert_eq!(
        argv,
        [
            "--effort",
            "high",
            "--model",
            "claude-opus-5-5",
            "--permission-mode",
            "acceptEdits",
            "--add-dir",
            "/work",
            "--tools",
            "Bash,Read",
            "--mcp-config",
            r#"{"mcpServers":{}}"#,
            "--settings",
            // v1 compiles Fast Mode off for a model that offers it (claudeModelOptions.ts).
            r#"{"cleanupPeriodDays":3,"fastMode":false}"#,
            "--append-system-prompt",
            "Be brief.",
            "--resume",
            "session-1",
        ]
    );
}

#[test]
fn auto_compact_window_env_folds_into_settings_and_preserves_user_keys() {
    let model = model(None);
    let identity = SessionIdentity::New("s-compact".into());
    let options = LaunchOptions {
        launch_args: vec![
            "--settings".into(),
            r#"{"cleanupPeriodDays":7,"env":{"CUSTOM_FLAG":"yes"}}"#.into(),
        ],
        env: vec![("CLAUDE_CODE_AUTO_COMPACT_WINDOW".into(), "300000".into())],
        ..LaunchOptions::default()
    };
    let (launch, folds, _) = build_launch(
        &options,
        &LaunchRequest {
            cwd: "/tmp",
            model: &model,
            permission_mode: PermissionMode::Default,
            identity: &identity,
            mcp_url: None,
            subagents: SubagentPolicy::Default,
        },
    )
    .unwrap();
    let argv = args(&launch);
    let settings_at = argv.iter().position(|a| a == "--settings").unwrap();
    let settings: serde_json::Value = serde_json::from_str(&argv[settings_at + 1]).unwrap();
    assert_eq!(settings["cleanupPeriodDays"], 7);
    assert_eq!(settings["autoCompactWindow"], 300_000);
    assert_eq!(settings["env"]["CUSTOM_FLAG"], "yes");
    assert_eq!(settings["env"]["CLAUDE_CODE_AUTO_COMPACT_WINDOW"], "300000");

    // `folds.settings` also carries the folded window so `usage::resolve_auto_compact_window`
    // stays in sync with Claude CLI.
    assert_eq!(
        folds.settings.get("autoCompactWindow"),
        Some(&serde_json::json!(300_000))
    );
    assert_eq!(
        goat2_engine_claude::usage::resolve_auto_compact_window(
            "claude-opus-5-5",
            &folds.settings,
            &[],
            &|_| None,
        ),
        Some(300_000)
    );

    // Invalid/out-of-range env values are not folded into `--settings`.
    let invalid_options = LaunchOptions {
        env: vec![("CLAUDE_CODE_AUTO_COMPACT_WINDOW".into(), "99999".into())],
        ..LaunchOptions::default()
    };
    let (invalid_launch, invalid_folds, _) = build_launch(
        &invalid_options,
        &LaunchRequest {
            cwd: "/tmp",
            model: &model,
            permission_mode: PermissionMode::Default,
            identity: &identity,
            mcp_url: None,
            subagents: SubagentPolicy::Default,
        },
    )
    .unwrap();
    let invalid_argv = args(&invalid_launch);
    let invalid_at = invalid_argv.iter().position(|a| a == "--settings").unwrap();
    let invalid_settings: serde_json::Value =
        serde_json::from_str(&invalid_argv[invalid_at + 1]).unwrap();
    assert!(invalid_settings.get("autoCompactWindow").is_none());
    assert!(invalid_folds.settings.get("autoCompactWindow").is_none());
}

#[test]
fn default_effort_omits_effort_flag() {
    for raw in ["default", "Default", "  DEFAULT  "] {
        let compiled = model(Some(vec![ProviderOptionSelection {
            id: "effort".into(),
            value: ProviderOptionSelectionValue::Text(raw.into()),
        }]));
        assert_eq!(compiled.effort, None, "{raw} must not become --effort");
        let identity = SessionIdentity::New("s-default-effort".into());
        let (launch, _, _) = build_launch(
            &LaunchOptions::default(),
            &LaunchRequest {
                cwd: "/tmp",
                model: &compiled,
                permission_mode: PermissionMode::Default,
                identity: &identity,
                mcp_url: None,
                subagents: SubagentPolicy::Default,
            },
        )
        .unwrap();
        let argv = args(&launch);
        assert!(
            !argv.contains(&"--effort".to_string()),
            "{raw} must omit --effort: {argv:?}"
        );
    }
}

/// v1 claudeNativeSubagentPolicy (ClaudeNativeSubagentPolicy.ts): zero removes Agent and Task, a
/// positive limit caps them in the process env and the flag-tier settings env, none keeps
/// Claude Code's default.
#[test]
fn subagent_policy_shapes_the_launch_like_v1() {
    let model = model(None);
    let identity = SessionIdentity::New("s-subagents".into());
    let launch_for = |subagents| {
        build_launch(
            &LaunchOptions::default(),
            &LaunchRequest {
                cwd: "/tmp",
                model: &model,
                permission_mode: PermissionMode::Default,
                identity: &identity,
                mcp_url: None,
                subagents,
            },
        )
        .unwrap()
        .0
    };
    let cap_env = |launch: &goat2_engine_claude::process::Launch| {
        launch
            .env_set
            .iter()
            .find(|(k, _)| k == "CLAUDE_CODE_MAX_CONCURRENT_SUBAGENTS")
            .map(|(_, v)| v.to_string_lossy().into_owned())
    };
    let settings_env = |argv: &[String]| {
        argv.iter()
            .position(|a| a == "--settings")
            .and_then(|at| serde_json::from_str::<serde_json::Value>(&argv[at + 1]).ok())
            .and_then(|s| {
                s.pointer("/env/CLAUDE_CODE_MAX_CONCURRENT_SUBAGENTS")
                    .cloned()
            })
    };

    let off = launch_for(SubagentPolicy::Off);
    let argv = args(&off);
    let at = argv
        .iter()
        .position(|a| a == "--disallowedTools")
        .expect("disallowed");
    assert_eq!(argv[at + 1], "Agent,Task");
    assert_eq!(cap_env(&off), None);

    let cap = launch_for(SubagentPolicy::Cap(3));
    let argv = args(&cap);
    assert!(!argv.contains(&"--disallowedTools".to_string()));
    assert_eq!(cap_env(&cap).as_deref(), Some("3"));
    assert_eq!(settings_env(&argv), Some(serde_json::json!("3")));

    let default = launch_for(SubagentPolicy::Default);
    let argv = args(&default);
    assert!(!argv.contains(&"--disallowedTools".to_string()));
    assert_eq!(cap_env(&default), None);
    assert_eq!(settings_env(&argv), None);

    assert_eq!(SubagentPolicy::for_limit(None), SubagentPolicy::Default);
    assert_eq!(SubagentPolicy::for_limit(Some(0)), SubagentPolicy::Off);
    assert_eq!(SubagentPolicy::for_limit(Some(4)), SubagentPolicy::Cap(4));
}

/// v1 claudeIgnoresSubagentCap: older (before 2.1.217) or unreadable versions ignore the cap.
#[test]
fn an_old_or_unreadable_cli_ignores_the_subagent_cap() {
    use goat2_engine_claude::launch::ignores_subagent_cap;
    assert!(ignores_subagent_cap(None));
    assert!(ignores_subagent_cap(Some("garbage")));
    assert!(ignores_subagent_cap(Some("2.1.216")));
    assert!(!ignores_subagent_cap(Some("2.1.217")));
    assert!(!ignores_subagent_cap(Some("2.1.332")));
    assert!(!ignores_subagent_cap(Some("3.0.0")));
}

/// v1 claudeToolSearchOverride with Claude Code's auto:N parse (ClaudeAdapterV2.ts:560-574,
/// ClaudeQueryFlags.ts:21-33).
#[test]
fn tool_search_auto_becomes_true_like_v1() {
    use goat2_engine_claude::launch::{parse_claude_integer, tool_search_override};
    assert!(!tool_search_override(None));
    assert!(tool_search_override(Some("auto")));
    assert!(tool_search_override(Some("auto:50")));
    assert!(
        tool_search_override(Some("auto:abc")),
        "unparsable N counts as auto"
    );
    assert!(
        !tool_search_override(Some("auto:0")),
        "auto:0 already means on"
    );
    assert!(
        !tool_search_override(Some("auto:100")),
        "auto:100 means off"
    );
    assert!(!tool_search_override(Some("auto:250")), "clamped to 100");
    assert!(!tool_search_override(Some("true")));
    assert!(!tool_search_override(Some("false")));
    assert_eq!(parse_claude_integer("1e1"), Some(10));
    assert_eq!(parse_claude_integer("1.5e0"), None);
    assert_eq!(parse_claude_integer("1_000"), Some(1000));
    assert_eq!(parse_claude_integer("1,000"), Some(1000));
    assert_eq!(parse_claude_integer("12abc"), Some(12));
    assert_eq!(parse_claude_integer(" -7 "), Some(-7));
    assert_eq!(parse_claude_integer("abc"), None);
}

/// The effective value comes from the launch arguments' settings env first, then the Claude
/// home's settings, then the launch environment (v1 resolveToolSearchOverride, :2352-2362); an
/// `auto` one adds `ENABLE_TOOL_SEARCH: "true"` to the --settings env.
#[test]
fn tool_search_override_reads_launch_settings_then_files_then_env() {
    let home = std::env::temp_dir().join(format!("goat2-claude-toolsearch-{}", std::process::id()));
    let cwd = home.join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    let model = model(None);
    let identity = SessionIdentity::New("s-toolsearch".into());
    let settings_env = |options: &LaunchOptions| {
        let (launch, _, _) = build_launch(
            options,
            &LaunchRequest {
                cwd: cwd.to_str().unwrap(),
                model: &model,
                permission_mode: PermissionMode::Default,
                identity: &identity,
                mcp_url: None,
                subagents: SubagentPolicy::Default,
            },
        )
        .unwrap();
        let argv = args(&launch);
        argv.iter()
            .position(|a| a == "--settings")
            .and_then(|at| serde_json::from_str::<serde_json::Value>(&argv[at + 1]).ok())
            .and_then(|s| s.pointer("/env/ENABLE_TOOL_SEARCH").cloned())
    };
    let options_with = |env: Vec<(&str, &str)>, launch_args: Vec<&str>| LaunchOptions {
        env: env
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
        launch_args: launch_args.into_iter().map(String::from).collect(),
        ..LaunchOptions::default()
    };
    let home_str = home.to_str().unwrap();
    // Nothing set anywhere (an empty Claude home): no override.
    let plain = options_with(
        vec![("CLAUDE_CONFIG_DIR", home_str), ("ENABLE_TOOL_SEARCH", "")],
        vec![],
    );
    assert_eq!(settings_env(&plain), None);
    // The launch environment says auto.
    let env_auto = options_with(
        vec![
            ("CLAUDE_CONFIG_DIR", home_str),
            ("ENABLE_TOOL_SEARCH", "auto"),
        ],
        vec![],
    );
    assert_eq!(settings_env(&env_auto), Some(serde_json::json!("true")));
    // The Claude home's settings beat the environment.
    std::fs::write(
        home.join("settings.json"),
        r#"{"env":{"ENABLE_TOOL_SEARCH":"auto:100"}}"#,
    )
    .unwrap();
    assert_eq!(settings_env(&env_auto), None, "user settings say auto:100");
    // The launch arguments' settings beat the files.
    let launch_auto = options_with(
        vec![("CLAUDE_CONFIG_DIR", home_str)],
        vec!["--settings", r#"{"env":{"ENABLE_TOOL_SEARCH":"auto:10"}}"#],
    );
    assert_eq!(settings_env(&launch_auto), Some(serde_json::json!("true")));
    let _ = std::fs::remove_dir_all(&home);
}

/// A read-only folder adds Edit and Write deny rules after the person's own (`--settings`
/// permissions), so the thread's attachments and stored tool outputs cannot be rewritten.
#[test]
fn read_only_dirs_deny_edits_and_keep_the_persons_rules() {
    let model = model(None);
    let identity = SessionIdentity::New("s-readonly".into());
    let options = LaunchOptions {
        launch_args: vec![
            "--settings".into(),
            r#"{"permissions":{"deny":["Bash(rm:*)"],"allow":["Read"]}}"#.into(),
        ],
        read_only_dirs: vec![std::path::PathBuf::from("/data/threads/t1/blobs/")],
        ..LaunchOptions::default()
    };
    let (launch, _, _) = build_launch(
        &options,
        &LaunchRequest {
            cwd: "/tmp",
            model: &model,
            permission_mode: PermissionMode::AcceptEdits,
            identity: &identity,
            mcp_url: None,
            subagents: SubagentPolicy::Default,
        },
    )
    .unwrap();
    let argv = args(&launch);
    let at = argv.iter().position(|a| a == "--settings").unwrap();
    let settings: serde_json::Value = serde_json::from_str(&argv[at + 1]).unwrap();
    assert_eq!(
        settings["permissions"]["deny"],
        serde_json::json!([
            "Bash(rm:*)",
            "Edit(//data/threads/t1/blobs/**)",
            "Write(//data/threads/t1/blobs/**)"
        ])
    );
    assert_eq!(
        settings["permissions"]["allow"],
        serde_json::json!(["Read"])
    );
}

/// `#49420` parity: `CLAUDE_CODE_TASK_LIST_ID` defaults to the GOAT thread id so `/clear` keeps
/// the same task list, preserves an explicit non-empty override, sanitizes task-list directory
/// names, and adopts legacy session-keyed task lists on resume without overwriting existing ones.
#[test]
fn task_list_id_persists_per_thread_and_adopts_legacy_session_tasks_on_resume() {
    use goat2_engine_claude::launch::{
        CLAUDE_TASK_LIST_ID_ENV, adopt_session_task_list, claude_task_list_directory,
        claude_task_list_id, sanitize_task_list_id,
    };

    assert_eq!(CLAUDE_TASK_LIST_ID_ENV, "CLAUDE_CODE_TASK_LIST_ID");
    assert_eq!(sanitize_task_list_id("thread:abc/123"), "thread-abc-123");
    assert_eq!(sanitize_task_list_id("thread_1-ok"), "thread_1-ok");

    // Default uses thread_id; whitespace-only falls back to thread_id; explicit override wins.
    assert_eq!(claude_task_list_id(&[], "thread-42"), "thread-42");
    assert_eq!(
        claude_task_list_id(
            &[(CLAUDE_TASK_LIST_ID_ENV.into(), "   ".into())],
            "thread-42"
        ),
        "thread-42"
    );
    assert_eq!(
        claude_task_list_id(
            &[(CLAUDE_TASK_LIST_ID_ENV.into(), "  custom-list  ".into())],
            "thread-42"
        ),
        "custom-list"
    );

    let root = std::env::temp_dir().join(format!("goat2-claude-tasklist-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let config_dir = root.join("claude-home");
    let env = vec![(
        "CLAUDE_CONFIG_DIR".to_string(),
        config_dir.to_string_lossy().into_owned(),
    )];
    let legacy_dir = claude_task_list_directory(&env, "/tmp", "sess-old-1").unwrap();
    let target_dir = claude_task_list_directory(&env, "/tmp", "thread:42").unwrap();
    assert!(target_dir.ends_with("tasks/thread-42"), "{target_dir:?}");

    std::fs::create_dir_all(&legacy_dir).unwrap();
    std::fs::write(legacy_dir.join("1.json"), r#"{"subject":"keep me"}"#).unwrap();

    // Resume adopts the legacy session task list into the thread-keyed directory.
    assert!(adopt_session_task_list(
        &env,
        "/tmp",
        "thread:42",
        "sess-old-1"
    ));
    assert_eq!(
        std::fs::read_to_string(target_dir.join("1.json")).unwrap(),
        r#"{"subject":"keep me"}"#
    );

    // Calling again does not overwrite an existing target directory.
    std::fs::write(target_dir.join("1.json"), r#"{"subject":"updated"}"#).unwrap();
    assert!(!adopt_session_task_list(
        &env,
        "/tmp",
        "thread:42",
        "sess-old-1"
    ));
    assert_eq!(
        std::fs::read_to_string(target_dir.join("1.json")).unwrap(),
        r#"{"subject":"updated"}"#
    );

    // Explicit CLAUDE_CODE_TASK_LIST_ID override skips adoption.
    let explicit_env = vec![
        (
            "CLAUDE_CONFIG_DIR".to_string(),
            config_dir.to_string_lossy().into_owned(),
        ),
        (CLAUDE_TASK_LIST_ID_ENV.to_string(), "shared-list".into()),
    ];
    assert!(!adopt_session_task_list(
        &explicit_env,
        "/tmp",
        "thread-other",
        "sess-old-1"
    ));

    // P1 safety: empty/whitespace IDs must return None (never the shared tasks/ root) and must
    // not adopt or delete the shared tasks/ directory.
    assert_eq!(claude_task_list_directory(&env, "/tmp", ""), None);
    assert_eq!(claude_task_list_directory(&env, "/tmp", "   "), None);
    assert!(!adopt_session_task_list(&env, "/tmp", "", "sess-old-1"));
    assert!(!adopt_session_task_list(
        &env,
        "/tmp",
        "thread-empty-src",
        ""
    ));
    assert!(
        config_dir.join("tasks").is_dir(),
        "shared tasks/ root must stay intact"
    );

    // P1 safety: symlinked source and dangling-symlink target must be refused (no traversal).
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let outside = root.join("outside-secret");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.txt"), "do-not-copy").unwrap();

        let symlink_src = config_dir.join("tasks").join("sess-symlink-src");
        symlink(&outside, &symlink_src).unwrap();
        assert!(
            !adopt_session_task_list(&env, "/tmp", "thread-no-traversal", "sess-symlink-src"),
            "symlinked top-level source must be refused"
        );
        assert!(
            !config_dir
                .join("tasks")
                .join("thread-no-traversal")
                .exists(),
            "no files copied from symlinked source"
        );

        let dangling_target = config_dir.join("tasks").join("thread-dangling-target");
        symlink(root.join("nonexistent-outside-dest"), &dangling_target).unwrap();
        assert!(
            !adopt_session_task_list(&env, "/tmp", "thread-dangling-target", "sess-old-1"),
            "dangling symlink target must be refused"
        );
        assert!(
            !root.join("nonexistent-outside-dest").exists(),
            "must not materialize dangling symlink target"
        );
    }

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn fresh_and_resumed_launches_keep_mcp_nonblocking_unless_overridden() {
    let model = model(None);
    for identity in [
        SessionIdentity::New("fresh-1".into()),
        SessionIdentity::Resume("resume-1".into()),
    ] {
        let (launch, _, _) = build_launch(
            &LaunchOptions::default(),
            &LaunchRequest {
                cwd: "/tmp",
                model: &model,
                permission_mode: PermissionMode::Default,
                identity: &identity,
                mcp_url: Some("http://127.0.0.1:4242/mcp"),
                subagents: SubagentPolicy::Default,
            },
        )
        .unwrap();
        let argv = args(&launch);
        match &identity {
            SessionIdentity::New(id) => {
                assert!(argv.contains(&format!("--session-id={id}")));
                assert!(!argv.iter().any(|a| a.starts_with("--resume")));
            }
            SessionIdentity::Resume(id) => {
                assert!(argv.contains(&format!("--resume={id}")));
                assert!(!argv.iter().any(|a| a.starts_with("--session-id")));
            }
        }
        assert!(
            argv.windows(2)
                .any(|w| w == ["--allowedTools", "mcp__goat__goat_describe"])
        );
        let nonblocking: Vec<_> = launch
            .env_set
            .iter()
            .filter(|(k, _)| k == "MCP_CONNECTION_NONBLOCKING")
            .map(|(_, v)| v.to_string_lossy().into_owned())
            .collect();
        if std::env::var_os("MCP_CONNECTION_NONBLOCKING").is_none() {
            assert_eq!(nonblocking, vec!["true".to_string()], "{identity:?}");
        }
        assert!(
            !nonblocking.iter().any(|v| v == "0"),
            "must never force blocking MCP_CONNECTION_NONBLOCKING=0 by default: {identity:?}"
        );

        // Explicit instance override is preserved verbatim.
        let opts = LaunchOptions {
            env: vec![("MCP_CONNECTION_NONBLOCKING".into(), "0".into())],
            ..LaunchOptions::default()
        };
        let (overridden, _, _) = build_launch(
            &opts,
            &LaunchRequest {
                cwd: "/tmp",
                model: &model,
                permission_mode: PermissionMode::Default,
                identity: &identity,
                mcp_url: None,
                subagents: SubagentPolicy::Default,
            },
        )
        .unwrap();
        let vals: Vec<_> = overridden
            .env_set
            .iter()
            .filter(|(k, _)| k == "MCP_CONNECTION_NONBLOCKING")
            .map(|(_, v)| v.to_string_lossy().into_owned())
            .collect();
        assert_eq!(vals, vec!["0".to_string()], "override for {identity:?}");
    }
}

#[test]
fn restore_config_default_preserves_explicit_values() {
    const KEY: &str = "CLAUDE_CODE_RESTORE_CONFIG_FROM_BACKUP";
    let model = model(None);
    let request = LaunchRequest {
        cwd: "",
        model: &model,
        permission_mode: PermissionMode::Default,
        identity: &SessionIdentity::New("restore".into()),
        mcp_url: None,
        subagents: SubagentPolicy::Default,
    };
    for value in [Some("0"), Some(""), None] {
        let mut options = LaunchOptions::default();
        if let Some(value) = value {
            options.env.push((KEY.into(), value.into()));
        }
        let (launch, _, _) = build_launch(&options, &request).unwrap();
        let values: Vec<_> = launch
            .env_set
            .iter()
            .filter(|(k, _)| k == KEY)
            .map(|(_, v)| v.to_str().unwrap())
            .collect();
        let expected = value.or_else(|| std::env::var_os(KEY).is_none().then_some("1"));
        assert_eq!(values, expected.into_iter().collect::<Vec<_>>());
    }
}

/// `ENABLE_PROMPT_CACHING_1H` of a launch with this effort, instance environment and launch settings,
/// away from the settings files of the machine.
fn long_cache(effort: Option<&str>, env: &[(&str, &str)], settings: Option<&str>) -> Vec<String> {
    let home = tempfile::tempdir().unwrap();
    let mut options = LaunchOptions::default();
    let config = home.path().display().to_string();
    options
        .env
        .push(("CLAUDE_CONFIG_DIR".into(), config.clone()));
    let own = env.iter().map(|(k, v)| (k.to_string(), v.to_string()));
    options.env.extend(own);
    if let Some(settings) = settings {
        options.launch_args = vec!["--settings".into(), settings.into()];
    }
    let mut model = model(None);
    model.effort = effort.map(str::to_owned);
    let (launch, _, _) = build_launch(
        &options,
        &LaunchRequest {
            cwd: &config,
            model: &model,
            permission_mode: PermissionMode::Default,
            identity: &SessionIdentity::New("s".into()),
            mcp_url: None,
            subagents: SubagentPolicy::Default,
        },
    )
    .unwrap();
    let set = launch.env_set.iter();
    set.filter(|(k, _)| k == "ENABLE_PROMPT_CACHING_1H")
        .map(|(_, v)| v.to_string_lossy().into_owned())
        .collect()
}

#[test]
fn a_launch_for_long_turns_asks_for_the_one_hour_cache() {
    for effort in ["high", "xhigh", "max"] {
        assert_eq!(long_cache(Some(effort), &[], None), ["1"], "{effort}");
    }
    for effort in [None, Some("low"), Some("medium")] {
        assert!(long_cache(effort, &[], None).is_empty(), "{effort:?}");
    }
    // A budget the person set counts wherever it was set; the model's own default never does.
    for name in ["MAX_THINKING_TOKENS", "CLAUDE_CODE_MAX_OUTPUT_TOKENS"] {
        for (budget, long) in [("16383", false), ("16384", true), ("many", false)] {
            let expected: &[&str] = if long { &["1"] } else { &[] };
            assert_eq!(long_cache(None, &[(name, budget)], None), expected);
            let settings = format!(r#"{{"env":{{"{name}":"{budget}"}}}}"#);
            assert_eq!(long_cache(None, &[], Some(&settings)), expected);
        }
    }
}

#[test]
fn a_configured_cache_choice_is_left_alone() {
    for (name, value) in [
        ("FORCE_PROMPT_CACHING_5M", "1"),
        ("CLAUDE_CODE_PROMPT_CACHE_TTL", "5m"),
        ("CLAUDE_CODE_SUBAGENT_PROMPT_CACHE_TTL", "5m"),
        ("ENABLE_PROMPT_CACHING_1H_BEDROCK", "0"),
        ("DISABLE_PROMPT_CACHING", "1"),
        ("DISABLE_PROMPT_CACHING_OPUS", "1"),
    ] {
        let own = long_cache(Some("max"), &[(name, value)], None);
        assert!(own.is_empty(), "{name}");
        let settings = format!(r#"{{"env":{{"{name}":"{value}"}}}}"#);
        let own = long_cache(Some("max"), &[], Some(&settings));
        assert!(own.is_empty(), "{name} in settings");
    }
    for settings in [
        r#"{"env":{"DISABLE_PROMPT_CACHING":true}}"#,
        r#"{"env":{"FORCE_PROMPT_CACHING_5M":1}}"#,
    ] {
        assert!(long_cache(Some("max"), &[], Some(settings)).is_empty());
    }
    let budget = r#"{"env":{"MAX_THINKING_TOKENS":20000}}"#;
    assert_eq!(long_cache(None, &[], Some(budget)), ["1"]);
    let own = long_cache(Some("max"), &[("ENABLE_PROMPT_CACHING_1H", "0")], None);
    assert_eq!(own, ["0"]);
}
