#![cfg(unix)]
//! What the OmO driver launches and tells the engine: handshake, presets, scopes, tiers and names.
mod omo_rpc_support;

use goat2_contracts::{EngineDriver, EngineRef, ProviderInteractionMode, RuntimeMode};
use goat2_engine_api::{
    EngineError, EngineEvent, EngineFactory, LaunchSpec, ProviderTarget, TextGenerationRequest,
    TurnSettings,
};
use goat2_engine_sdk::pi::{PiFactory, PiProfile};
use omo_rpc_support::{Host, engine, finished, model, next, opened, settled, turn, ui, until};
use serde_json::{Value, json};
use std::time::Duration;

#[tokio::test]
async fn a_session_introduces_goat_and_runs_no_prompt_before_the_first_turn() {
    let host = Host::new();
    let spec = host.spec(
        RuntimeMode::FullAccess,
        &["--exclude-tools", "browser"],
        &[],
    );
    let handle = host.factory().start(spec).await.unwrap();
    assert_eq!(
        host.sent("set_client_info"),
        [json!({
            "type": "set_client_info",
            "width": 120,
            "capabilities": ["extension_events","question","custom_unsupported","background_set","interactive_user"],
        })]
    );
    assert_eq!(host.sent("get_protocol_info").len(), 1);
    assert!(host.sent("prompt").is_empty(), "{}", host.file("log"));
    let argv = host.file("argv");
    let argv: Vec<&str> = argv.lines().collect();
    assert!(
        argv.contains(&"--omo-senpi-computer-use-disabled"),
        "{argv:?}"
    );
    let excluded: Vec<&str> = argv
        .windows(2)
        .filter(|pair| pair[0] == "--exclude-tools")
        .map(|pair| pair[1])
        .collect();
    assert_eq!(excluded, ["browser,computer,computer_actions"]);
    handle.session.shutdown().await;
}

#[tokio::test]
async fn a_host_without_the_protocol_commands_still_starts() {
    let host = Host::new();
    let handle = host
        .start(RuntimeMode::ApprovalRequired, &[("HOST_OLD", "1")])
        .await;
    assert_eq!(handle.engine_ref.id, "/s.jsonl");
    assert_eq!(host.sent("get_protocol_info").len(), 1);
    assert!(host.sent("set_permission_preset").is_empty());
    handle.session.shutdown().await;
}

#[tokio::test]
async fn each_runtime_mode_names_its_engine_preset() {
    for (mode, plan, preset, gate_mode) in [
        (
            RuntimeMode::ApprovalRequired,
            false,
            "ask",
            "approval-required",
        ),
        (
            RuntimeMode::AutoAcceptEdits,
            false,
            "accept-edits",
            "auto-accept-edits",
        ),
        (RuntimeMode::Auto, false, "auto", "auto"),
        (RuntimeMode::FullAccess, false, "full-access", "full-access"),
        (RuntimeMode::FullAccess, true, "read-only", "full-access"),
        (
            RuntimeMode::Unknown("later".into()),
            false,
            "ask",
            "approval-required",
        ),
    ] {
        let host = Host::new();
        let mut spec = host.spec(mode.clone(), &[], &[]);
        if plan {
            spec.engine.interaction_mode = Some(ProviderInteractionMode::Plan);
        }
        let handle = host.factory().start(spec).await.unwrap();
        assert_eq!(
            host.sent("set_permission_preset"),
            [json!({"type":"set_permission_preset","permissionPreset":preset})],
            "{mode:?}"
        );
        assert!(
            host.file("env").contains(&format!("mode={gate_mode}\n")),
            "{mode:?}"
        );
        handle.session.shutdown().await;
    }
}

#[tokio::test]
async fn a_refused_preset_falls_back_to_asking() {
    let host = Host::new();
    let handle = host
        .start(RuntimeMode::Auto, &[("HOST_REFUSES", "auto")])
        .await;
    let presets: Vec<Value> = host
        .sent("set_permission_preset")
        .iter()
        .map(|record| record["permissionPreset"].clone())
        .collect();
    assert_eq!(presets, ["auto", "ask"]);
    handle.session.shutdown().await;
}

#[tokio::test]
async fn only_one_shot_processes_are_cut_to_a_millisecond() {
    let host = Host::new();
    let handle = host
        .start(
            RuntimeMode::FullAccess,
            &[("SENPI_RPC_HOST_IDLE_EXIT_MS", "4321")],
        )
        .await;
    handle.session.shutdown().await;
    assert!(
        host.file("env").starts_with("idle=4321 empty= mode="),
        "{}",
        host.file("env")
    );

    let host = Host::new().plays("turn", &[settled()]);
    host.factory()
        .generate_text(
            &host.target(&[], &[("SENPI_RPC_HOST_IDLE_EXIT_MS", "4321")]),
            TextGenerationRequest {
                thread_id: None,
                model: "p/b".into(),
                reasoning_effort: Some("high".into()),
                prompt: "title".into(),
                output_schema: json!({}),
                cwd: std::env::temp_dir(),
                timeout: Duration::from_secs(20),
            },
        )
        .await
        .unwrap();
    assert!(
        host.file("env").starts_with("idle=1 empty=1 "),
        "{}",
        host.file("env")
    );
    // Generating a title must not change the person's default model either.
    assert_eq!(host.sent("set_model")[0]["scope"], "session");
    assert_eq!(host.sent("set_thinking_level")[0]["scope"], "turn");
}

#[tokio::test]
async fn model_and_thinking_changes_stay_in_the_session() {
    let host = Host::new();
    let handle = host.start(RuntimeMode::FullAccess, &[]).await;
    let settings = TurnSettings::new(
        model("p/b", &[("thinking", "high")]),
        RuntimeMode::FullAccess,
    );
    handle.session.set_config(&settings).await.unwrap();
    assert_eq!(
        host.sent("set_model"),
        [json!({"type":"set_model","provider":"p","modelId":"b","scope":"session"})]
    );
    assert_eq!(
        host.sent("set_thinking_level"),
        [json!({"type":"set_thinking_level","level":"high","scope":"turn"})]
    );
    handle.session.shutdown().await;
}

#[tokio::test]
async fn a_host_that_can_only_change_the_default_model_is_not_asked_to_switch() {
    let old = [("HOST_OLD", "1")];
    let host = Host::new();
    let handle = host.start(RuntimeMode::FullAccess, &old).await;
    let set = |slug, options| TurnSettings::new(model(slug, options), RuntimeMode::FullAccess);
    let error = handle
        .session
        .set_config(&set("p/b", &[]))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("update OmO"), "{error}");
    // The model it already runs needs no switch.
    let same = set("p/a", &[("thinking", "high")]);
    handle.session.set_config(&same).await.unwrap();
    assert_eq!(host.sent("set_thinking_level")[0]["scope"], "turn");
    handle.session.shutdown().await;

    let request = TextGenerationRequest {
        thread_id: None,
        model: "p/b".into(),
        reasoning_effort: None,
        prompt: "title".into(),
        output_schema: json!({}),
        cwd: std::env::temp_dir(),
        timeout: Duration::from_secs(20),
    };
    let error = host
        .factory()
        .generate_text(&host.target(&[], &old), request)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("update OmO"), "{error}");
    assert_eq!(host.sent("set_model"), [] as [Value; 0]);
}

/// Applies each (model, tier) in turn; what fast mode and GOAT's command were told.
async fn tiers(env: &[(&str, &str)], steps: &[(&str, &str)]) -> (Vec<Value>, Vec<Value>) {
    let host = Host::new();
    let handle = host.start(RuntimeMode::FullAccess, env).await;
    for (slug, tier) in steps {
        let settings = TurnSettings::new(
            model(slug, &[("serviceTier", tier)]),
            RuntimeMode::FullAccess,
        );
        handle.session.set_config(&settings).await.unwrap();
    }
    handle.session.shutdown().await;
    let field = |kind: &str, name: &str| -> Vec<Value> {
        host.sent(kind)
            .iter()
            .map(|record| record[name].clone())
            .collect()
    };
    (
        field("set_fast_mode", "enabled"),
        field("prompt", "message"),
    )
}

#[tokio::test]
async fn fast_mode_carries_the_priority_tier_and_the_command_the_rest() {
    let fast_host = [("HOST_FAST", "1")];
    let (fast, commands) = tiers(
        &fast_host,
        &[
            ("p/a", "priority"),
            ("p/a", "priority"),
            ("p/a", "flex"),
            ("p/a", "default"),
        ],
    )
    .await;
    assert_eq!(fast, [true, false]);
    assert_eq!(commands, ["/goat-service-tier flex", "/goat-service-tier"]);

    // The engine remembers fast mode per model: an explicit tier is set on the new model too.
    let (fast, commands) = tiers(&fast_host, &[("p/a", "priority"), ("p/b", "flex")]).await;
    assert_eq!(fast, [true, false]);
    assert_eq!(commands, ["/goat-service-tier flex"]);
}

#[tokio::test]
async fn a_model_without_fast_mode_gets_every_tier_from_the_command() {
    let (fast, commands) =
        tiers(&[], &[("p/a", "fast"), ("p/a", "flex"), ("p/a", "default")]).await;
    assert_eq!(fast, [true, false], "asked first, refused");
    assert_eq!(
        commands,
        [
            "/goat-service-tier fast",
            "/goat-service-tier flex",
            "/goat-service-tier"
        ]
    );
}

#[tokio::test]
async fn engine_status_events_do_not_fill_a_background_wake() {
    let mut records = vec![json!({"type":"agent_start"})];
    records.extend((0..5000).map(|n| json!({"type":"extension_event","name":"monitor","data":n})));
    records.push(json!({"type":"background_set","items":[]}));
    records.push(ui(
        "last",
        "confirm",
        json!({"title":"Go on?","message":"m"}),
    ));
    let host = Host::new().plays("start", &records);
    let mut handle = host.start(RuntimeMode::FullAccess, &[]).await;
    assert!(matches!(
        next(&mut handle).await,
        EngineEvent::ContinuationRequested { .. }
    ));
    assert_eq!(
        opened(&mut handle).await.key,
        "last",
        "the session is still open"
    );
    handle.session.shutdown().await;
}

#[tokio::test]
async fn failures_carry_the_engines_own_name() {
    let end = json!({"type":"message_end","message":{"role":"assistant","stopReason":"error","errorMessage":"429 too many requests"}});
    let host = Host::new().plays(
        "turn",
        &[
            json!({"type":"extension_error","error":"x"}),
            end,
            settled(),
        ],
    );
    let mut handle = host.start(RuntimeMode::FullAccess, &[]).await;
    turn(&handle, RuntimeMode::FullAccess).await;
    let events = until(&mut handle, finished).await;
    let shown = format!("{events:?}");
    assert!(shown.contains("OmO extension failed."), "{shown}");
    assert!(
        events.iter().any(|event| matches!(event, EngineEvent::UsageLimited { message, .. } if message == "OmO usage limit reached.")),
        "{shown}"
    );
    assert!(!shown.contains("Pi "), "{shown}");
    handle.session.shutdown().await;
}

#[tokio::test]
async fn probe_lists_omo_slash_commands() {
    let commands = json!({"commands":[{"name":"review","description":"Review"}]});
    let target = ProviderTarget {
        instance_id: "omo".into(),
        launch: Some(LaunchSpec {
            binary: Some(env!("CARGO_BIN_EXE_goat2-fake-pi").into()),
            args: vec![],
            env: [("FAKE_PI_COMMANDS".to_owned(), commands.to_string())].into(),
        }),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let probe = PiFactory::new(PiProfile::Omo)
        .probe_instance(&target)
        .await
        .unwrap();
    let names: Vec<String> = probe
        .slash_commands
        .expect("OmO lists its commands")
        .into_iter()
        .map(|command| command.name)
        .collect();
    assert_eq!(names, ["compact", "review"]);
}

#[test]
fn a_full_access_session_reopens_in_the_terminal() {
    let factory = PiFactory::for_driver(EngineDriver::Omo).unwrap();
    let host = Host::new();
    let session = |driver| EngineRef {
        driver,
        id: "/s.jsonl".into(),
    };
    let launch = factory
        .terminal_resume(
            &host.target(&["--offline"], &[]),
            &session(EngineDriver::Omo),
            &engine(RuntimeMode::FullAccess),
        )
        .unwrap();
    assert_eq!(launch.program, host.0.join("omo"));
    assert_eq!(launch.args, ["--session", "/s.jsonl", "--offline"]);
    assert_eq!(launch.display_args, ["--session", "/s.jsonl"]);
    for (driver, mode) in [
        (EngineDriver::Omo, RuntimeMode::ApprovalRequired),
        (EngineDriver::Pi, RuntimeMode::FullAccess),
    ] {
        assert!(matches!(
            factory.terminal_resume(&host.target(&[], &[]), &session(driver), &engine(mode)),
            Err(EngineError::Unsupported(_))
        ));
    }
}

#[tokio::test]
async fn session_errors_carry_the_engines_own_name() {
    let host = Host::new();
    let handle = host.start(RuntimeMode::FullAccess, &[]).await;
    let switched = TurnSettings::new(model("p/a", &[]), RuntimeMode::Auto);
    let error = handle.session.set_config(&switched).await.unwrap_err();
    assert!(error.to_string().contains("OmO runtime mode"), "{error}");
    let unknown = TurnSettings::new(model("nameless", &[]), RuntimeMode::FullAccess);
    let error = handle.session.set_config(&unknown).await.unwrap_err();
    assert!(error.to_string().contains("OmO model"), "{error}");
    handle.session.shutdown().await;
}
