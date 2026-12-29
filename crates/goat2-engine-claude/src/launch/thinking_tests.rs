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
