use super::*;
use goat2_contracts::{ProviderOptionSelection, ProviderOptionSelectionValue};

fn compile(model: &str, thinking: Option<bool>) -> CompiledModel {
    CompiledModel::compile(&ModelSelection {
        instance_id: goat2_contracts::ProviderInstanceId::new("claudeAgent"),
        model: model.into(),
        options: thinking.map(|value| {
            vec![ProviderOptionSelection {
                id: "thinking".into(),
                value: ProviderOptionSelectionValue::Flag(value),
            }]
        }),
    })
}

fn options(launch_args: &[&str]) -> LaunchOptions {
    LaunchOptions {
        launch_args: launch_args.iter().map(|arg| (*arg).to_owned()).collect(),
        ..LaunchOptions::default()
    }
}

fn request<'a>(model: &'a CompiledModel, identity: &'a SessionIdentity) -> LaunchRequest<'a> {
    LaunchRequest {
        cwd: "/tmp",
        model,
        permission_mode: PermissionMode::Default,
        identity,
        mcp_url: None,
        subagents: SubagentPolicy::Default,
    }
}

fn words(launch: &Launch) -> Vec<String> {
    let text = |arg: &OsString| arg.to_string_lossy().into_owned();
    launch.args.iter().map(text).collect()
}

fn settings_of(argv: &[String]) -> Value {
    argv.iter()
        .position(|arg| arg == "--settings")
        .map(|at| serde_json::from_str(&argv[at + 1]).expect("settings json"))
        .unwrap_or(Value::Null)
}

/// The values of the two flags and the summaries setting of a launch.
fn thinking(model: &CompiledModel, launch_args: &[&str]) -> (Vec<String>, Vec<String>, Value) {
    let identity = SessionIdentity::New("s".into());
    let (launch, folds, _) =
        build_launch(&options(launch_args), &request(model, &identity)).expect("launch");
    let argv = words(&launch);
    let values = |flag: &str| {
        assert!(
            !argv.iter().any(|arg| arg.starts_with(&format!("{flag}="))),
            "{argv:?}"
        );
        argv.windows(2)
            .filter(|pair| pair[0] == flag)
            .map(|pair| pair[1].clone())
            .collect::<Vec<_>>()
    };
    let settings = settings_of(&argv);
    if model.mandatory_thinking {
        assert_ne!(settings["alwaysThinkingEnabled"], json!(false), "{argv:?}");
    }
    drop(folds);
    (
        values("--thinking"),
        values("--thinking-display"),
        settings["showThinkingSummaries"].clone(),
    )
}

#[test]
fn an_explicit_display_is_kept_and_only_omitted_hides_summaries() {
    let model = compile("claude-opus-5-6", None);
    for display in ["summarized", "titles", "highlights"] {
        let expected = (vec!["adaptive".into()], vec![display.into()], json!(true));
        assert_eq!(thinking(&model, &["--thinking-display", display]), expected);
        let joined = format!("--thinking-display={display}");
        assert_eq!(thinking(&model, &[&joined]), expected);
    }
    assert_eq!(
        thinking(&model, &["--thinking-display", "omitted"]),
        (vec![], vec!["omitted".into()], Value::Null)
    );
    // Without a choice, or with one Claude does not know, GOAT asks for summaries.
    for launch_args in [&[][..], &["--thinking-display", "loud"]] {
        assert_eq!(
            thinking(&model, launch_args),
            (
                vec!["adaptive".into()],
                vec!["summarized".into()],
                json!(true)
            )
        );
    }
}

#[test]
fn a_model_that_always_thinks_never_starts_with_thinking_limited() {
    for slug in [
        "claude-opus-5-6",
        "claude-sonnet-5-6",
        "claude-opus-5-6[1m]",
        "us.anthropic.claude-opus-5-6-v1:0",
        "claude-sonnet-5-6@20261201",
        "claude-opus-5-5",
        "opus",
    ] {
        let model = compile(slug, Some(false));
        assert!(model.mandatory_thinking, "{slug}");
        for launch_args in [
            &["--thinking", "disabled"][..],
            &["--thinking=disabled"],
            &["--thinking", "between_tools"],
            &["--thinking=between_tools"],
            &["--settings", r#"{"alwaysThinkingEnabled":false}"#],
        ] {
            assert_eq!(
                thinking(&model, launch_args),
                (
                    vec!["adaptive".into()],
                    vec!["summarized".into()],
                    json!(true)
                ),
                "{slug} {launch_args:?}"
            );
        }
        assert_eq!(
            thinking(&model, &["--thinking", "enabled"]).0,
            vec!["enabled".to_owned()]
        );
    }
}

#[test]
fn a_model_with_a_thinking_switch_can_still_turn_it_off() {
    let model = compile("claude-haiku-4-5", None);
    assert!(!model.mandatory_thinking);
    assert_eq!(
        thinking(&model, &["--thinking", "disabled"]),
        (vec!["disabled".into()], vec![], Value::Null)
    );
    let off = compile("claude-haiku-4-5", Some(false));
    assert_eq!(thinking(&off, &[]), (vec![], vec![], Value::Null));
    assert!(!compile("gateway/internal-1", None).mandatory_thinking);
}

#[test]
fn confined_launches_drop_a_thinking_choice_the_model_refuses() {
    // As after a live report: compiled for an unlisted model, then marked.
    let mut reported = compile("gateway/internal-1", Some(false));
    assert_eq!(
        reported.settings,
        vec![("alwaysThinkingEnabled".to_owned(), false)]
    );
    reported.require_thinking();
    assert!(reported.settings.is_empty());
    // Also when a caller sets the flag alone.
    let mut flagged = compile("gateway/internal-1", Some(false));
    flagged.mandatory_thinking = true;
    let identity = SessionIdentity::New("s".into());
    for model in [&reported, &flagged] {
        let request = request(model, &identity);
        let strict = build_strict_mcp_launch(&options(&[]), &request, &["memory_list".into()]);
        let confined = build_bot_api_confined_launch(&options(&[]), &request);
        for launch in [strict, confined] {
            let argv = words(&launch.expect("launch").0);
            assert_eq!(settings_of(&argv)["alwaysThinkingEnabled"], Value::Null);
            assert!(!argv.iter().any(|arg| arg.starts_with("--thinking")));
        }
    }
}

#[test]
fn terminal_resume_drops_both_thinking_flags() {
    for launch_args in [
        &["--thinking", "enabled", "--thinking-display", "titles"][..],
        &["--thinking=enabled", "--thinking-display=omitted"],
    ] {
        for slug in ["claude-opus-5-6", "claude-haiku-4-5"] {
            let argv = terminal_resume_args(
                &options(launch_args),
                "/tmp",
                &compile(slug, None),
                PermissionMode::Default,
                "s-1",
            )
            .expect("args");
            for word in ["--thinking", "enabled", "titles", "omitted"] {
                assert!(
                    !argv.iter().any(|arg| arg.to_string_lossy().contains(word)
                        && !arg.to_string_lossy().starts_with('{')),
                    "{word} in {argv:?}"
                );
            }
        }
    }
}

#[test]
fn launch_arguments_that_limit_thinking_are_recognised() {
    let limits = |args: &[&str], settings: Value| {
        launch_limits_thinking(
            &options(args).launch_args,
            settings.as_object().expect("object"),
        )
    };
    assert!(limits(&["--thinking", "disabled"], json!({})));
    assert!(limits(&["--thinking=between_tools"], json!({})));
    assert!(limits(&[], json!({"alwaysThinkingEnabled": false})));
    assert!(!limits(&[], json!({"alwaysThinkingEnabled": true})));
    assert!(!limits(
        &["--thinking", "disabled", "--thinking", "adaptive"],
        json!({})
    ));
}
