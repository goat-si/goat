#![cfg(unix)]
//! What the host asks a Pi, OmO or mhc session between turns: whether it ended, whether work still
//! runs in it, which program it runs, and a stop that does not wait.
mod omo_rpc_support;

use goat2_contracts::{ProviderInteractionMode, RequestOutcome, RuntimeMode};
use goat2_engine_api::{
    EngineError, EngineEvent, EngineFactory, EngineHandle, ProgramStatus, SteerResult, SteerStatus,
    TurnSettings,
};
use goat2_engine_sdk::pi::PiProfile;
use goat2_engine_sdk::process::group_exists;
use omo_rpc_support::{
    Host, SETTLED, answer, finished, input, model, next, opened, turn, ui, until,
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const FULL: RuntimeMode = RuntimeMode::FullAccess;
const STUBBORN: [(&str, &str); 1] = [("HOST_STUBBORN", "1")];

fn record(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

fn group(handle: &EngineHandle) -> u32 {
    handle.session.process_group_id().unwrap() as u32
}

/// Sends a prompt that runs no turn: its answer comes after everything the host wrote before it.
async fn settle(handle: &EngineHandle) {
    let settings = TurnSettings::new(model("p/a", &[]), FULL);
    handle.session.set_config(&settings).await.unwrap();
}

/// Waits until the session answers `busy`, for at most ten seconds.
async fn busy_is(handle: &EngineHandle, busy: bool) {
    let reached = tokio::time::timeout(Duration::from_secs(10), async {
        while handle.session.has_pending_background_work() != busy {
            settle(handle).await;
            tokio::task::yield_now().await;
        }
    });
    assert!(reached.await.is_ok(), "busy never became {busy}");
}

fn widget(runs: Value) -> Value {
    let snapshot = json!({"runs":runs});
    json!({"type":"extension_ui_request","id":"w","method":"setWidget","widgetKey":"subagent-async",
        "widgetLines":[format!("PI_SUBAGENT_ASYNC_JSON:{snapshot}")]})
}

#[tokio::test]
async fn a_session_reports_its_end_no_later_than_the_exited_event() {
    let host = Host::new();
    let mut handle = host.start(FULL, &[]).await;
    assert!(!handle.session.is_exited());
    // SAFETY: signals only the group this test started.
    unsafe { libc::kill(-(group(&handle) as i32), libc::SIGKILL) };
    until(&mut handle, |event| {
        matches!(event, EngineEvent::Exited { .. })
    })
    .await;
    assert!(handle.session.is_exited());
    assert!(!handle.session.has_pending_background_work());

    let handle = host.start(FULL, &[]).await;
    handle.session.shutdown().await;
    assert!(handle.session.is_exited());
}

#[tokio::test]
async fn a_held_wake_is_background_work_until_its_turn_ends() {
    let host = Host::new().plays(
        "start",
        &[record(r#"{"type":"agent_start"}"#), record(SETTLED)],
    );
    let mut handle = host.start(FULL, &[]).await;
    let key = loop {
        if let EngineEvent::ContinuationRequested { key, .. } = next(&mut handle).await {
            break key;
        }
    };
    busy_is(&handle, true).await;
    let settings = TurnSettings::new(model("p/a", &[]), FULL);
    handle
        .session
        .start_continuation(&key, vec![], &settings)
        .await;
    until(&mut handle, finished).await;
    busy_is(&handle, false).await;
    handle.session.shutdown().await;
}

#[tokio::test]
async fn an_open_dialog_is_background_work_until_it_is_answered() {
    let host = Host::new().plays("start", &[ui("ask", "confirm", json!({"title":"Go on?"}))]);
    let mut handle = host.start(FULL, &[]).await;
    let request = opened(&mut handle).await;
    assert!(request.session);
    busy_is(&handle, true).await;
    handle
        .session
        .answer_request(&request.key, answer(RequestOutcome::Accept))
        .await
        .unwrap();
    assert!(!handle.session.has_pending_background_work());
    handle.session.shutdown().await;
}

#[tokio::test]
async fn the_engines_background_set_is_background_work_until_it_is_empty() {
    let item =
        json!({"kind":"bash_session","id":"bash_1","description":"npm run dev","startedAtMs":1});
    let host = Host::new()
        .plays("start", &[json!({"type":"background_set","items":[item]})])
        .plays(
            "turn",
            &[json!({"type":"background_set","items":[]}), record(SETTLED)],
        );
    let mut handle = host.start(FULL, &[]).await;
    busy_is(&handle, true).await;
    turn(&handle, FULL).await;
    until(&mut handle, finished).await;
    busy_is(&handle, false).await;
    handle.session.shutdown().await;
}

#[tokio::test]
async fn an_async_subagent_is_background_work_until_its_run_ends() {
    let run = |state: &str| json!([{"id":"run-1","state":state,"children":[{"id":"c","kind":"step","agent":"worker","state":state}]}]);
    let host = Host::new()
        .plays(
            "turn",
            &[
                json!({"type":"tool_execution_start","toolCallId":"sub","toolName":"subagent","args":{}}),
                json!({"type":"tool_execution_end","toolCallId":"sub","toolName":"subagent","isError":false,
                    "result":{"details":{"results":[],"asyncId":"run-1"}}}),
                widget(run("running")),
                record(SETTLED),
            ],
        );
    let mut handle = host
        .factory_for(PiProfile::Pi)
        .start(host.spec(FULL, &[], &[]))
        .await
        .unwrap();
    turn(&handle, FULL).await;
    until(&mut handle, finished).await;
    busy_is(&handle, true).await;
    let _host = host.plays("turn", &[widget(run("complete")), record(SETTLED)]);
    turn(&handle, FULL).await;
    until(&mut handle, finished).await;
    busy_is(&handle, false).await;
    handle.session.shutdown().await;
}

#[tokio::test]
async fn a_forced_stop_settles_the_steer_and_ends_a_group_that_ignores_term() {
    let host = Host::new();
    let mut handle = host.start(FULL, &STUBBORN).await;
    let group = group(&handle);
    let turn_id = turn(&handle, FULL).await;
    let steered = handle
        .session
        .steer(&turn_id, vec![input("late", "steer this")])
        .await;
    assert!(matches!(steered, SteerResult::Accepted), "{steered:?}");

    let begun = Instant::now();
    handle.session.force_shutdown("stopped by the person").await;
    let took = begun.elapsed();
    assert!(took < Duration::from_secs(2), "{took:?}");
    assert!(!group_exists(group), "the group outlived the forced stop");
    assert!(handle.session.is_exited());

    let events = until(&mut handle, |event| {
        matches!(event, EngineEvent::Exited { .. })
    })
    .await;
    assert!(
        matches!(events.last(), Some(EngineEvent::Exited { reason }) if reason == "stopped by the person"),
        "{events:?}"
    );
    assert!(
        events.iter().any(|event| matches!(event,
            EngineEvent::SteerUpdated { input_ids, status: SteerStatus::Cancelled { .. }, .. }
                if input_ids.iter().any(|id| id.as_str() == "late"))),
        "{events:?}"
    );

    // A second one and an ordinary stop find nothing left.
    handle.session.force_shutdown("again").await;
    handle.session.shutdown().await;
    assert!(handle.events.try_recv().is_err());
}

#[tokio::test]
async fn a_forced_stop_cuts_a_graceful_one_short() {
    let host = Host::new();
    let handle = host.start(FULL, &STUBBORN).await;
    let group = group(&handle);
    let begun = Instant::now();
    tokio::join!(handle.session.shutdown(), async {
        // The graceful stop closed the input and now waits for the process.
        let closing = tokio::time::timeout(Duration::from_secs(10), async {
            while !handle.session.is_exited() {
                tokio::task::yield_now().await;
            }
        });
        assert!(closing.await.is_ok(), "the graceful stop never began");
        handle.session.force_shutdown("now").await;
    });
    let took = begun.elapsed();
    assert!(took < Duration::from_secs(2), "{took:?}");
    assert!(!group_exists(group));
}

#[tokio::test]
async fn a_session_names_its_program_and_notices_a_replacement() {
    let host = Host::new();
    let handle = host.start(FULL, &[]).await;
    let program = host.0.join("omo");
    let running = handle.session.running_program().expect("a known program");
    assert_eq!(running.path, program.to_string_lossy());
    assert_eq!(running.version.as_deref(), Some("5.1.0"));
    assert_eq!(handle.session.program_status(), ProgramStatus::Current);

    let next = host.0.join("next");
    std::fs::copy(&program, &next).unwrap();
    std::fs::rename(&next, &program).unwrap();
    assert_eq!(handle.session.program_status(), ProgramStatus::Stale);
    std::fs::remove_file(&program).unwrap();
    assert_eq!(handle.session.program_status(), ProgramStatus::Unknown);
    handle.session.shutdown().await;
}

#[tokio::test]
async fn a_program_found_earlier_on_path_makes_the_session_stale() {
    let host = Host::new();
    let first = host.0.join("first");
    std::fs::create_dir(&first).unwrap();
    let path = format!("{}:{}:/usr/bin:/bin", first.display(), host.0.display());
    let mut spec = host.spec(FULL, &[], &[("PATH", &path)]);
    let launch = spec.instance.as_mut().unwrap().launch.as_mut().unwrap();
    launch.binary = None;
    let handle = host.factory().start(spec).await.unwrap();
    let running = handle.session.running_program().expect("a known program");
    assert_eq!(running.path, host.0.join("omo").to_string_lossy());
    assert_eq!(handle.session.program_status(), ProgramStatus::Current);
    std::fs::copy(host.0.join("omo"), first.join("omo")).unwrap();
    assert_eq!(handle.session.program_status(), ProgramStatus::Stale);
    handle.session.shutdown().await;
}

#[tokio::test]
async fn a_changed_interaction_mode_needs_a_new_session() {
    use ProviderInteractionMode::{Default, Plan};
    for (started, asked, accepted) in [
        (None, Default, true),
        (None, Plan, false),
        (Some(Plan), Plan, true),
        (Some(Plan), Default, false),
    ] {
        let host = Host::new();
        let mut spec = host.spec(FULL, &[], &[]);
        spec.engine.interaction_mode = started.clone();
        let handle = host.factory().start(spec).await.unwrap();
        let settings =
            TurnSettings::new(model("p/a", &[]), FULL).with_interaction_mode(asked.clone());
        let result = handle.session.set_config(&settings).await;
        assert_eq!(
            result.is_ok(),
            accepted,
            "{started:?} {asked:?}: {result:?}"
        );
        assert!(accepted || matches!(result, Err(EngineError::Unsupported(_))));
        handle.session.shutdown().await;
    }
}

#[tokio::test]
async fn mhc_is_never_sent_the_service_tier_as_a_prompt() {
    let host = Host::new();
    let handle = host
        .factory_for(PiProfile::Mhc)
        .start(host.spec(FULL, &[], &[]))
        .await
        .unwrap();
    for tier in ["priority", "flex", "default"] {
        let settings = TurnSettings::new(model("p/a", &[("serviceTier", tier)]), FULL);
        handle.session.set_config(&settings).await.unwrap();
    }
    assert_eq!(host.sent("prompt"), [] as [Value; 0]);
    handle.session.shutdown().await;
}

#[tokio::test]
async fn mhc_events_never_show_its_private_mcp_config_path() {
    use std::os::unix::fs::PermissionsExt;
    let host = Host::new();
    let mut handle = host
        .factory_for(PiProfile::Mhc)
        .start(host.spec(FULL, &[], &[]))
        .await
        .unwrap();
    let argv = host.file("argv");
    let path = argv
        .lines()
        .skip_while(|arg| *arg != "--mcp-config")
        .nth(1)
        .expect("an MCP config argument")
        .to_owned();
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let host = host.plays(
        "turn",
        &[
            json!({"type":"tool_execution_start","toolCallId":"a","toolName":"bash","args":{"command":format!("cat {path}")}}),
            json!({"type":"tool_execution_end","toolCallId":"a","toolName":"bash","result":{"content":[{"type":"text","text":format!("{path}: ok")}]}}),
            json!({"type":"tool_execution_start","toolCallId":"b","toolName":"write","args":{"path":path,"content":"x"}}),
            json!({"type":"tool_execution_end","toolCallId":"b","toolName":"write","result":{"content":[]}}),
            record(SETTLED),
        ],
    );
    turn(&handle, FULL).await;
    let events = until(&mut handle, finished).await;
    let shown = format!("{events:?}");
    assert!(shown.contains("cat [redacted]"), "{shown}");
    assert!(!shown.contains(&path), "{shown}");
    handle.session.shutdown().await;
    drop(host);
}

#[tokio::test]
async fn an_older_host_is_asked_once_more_for_the_thinking_level_without_a_scope() {
    let set = |level| TurnSettings::new(model("p/a", &[("thinking", level)]), FULL);
    let host = Host::new();
    let handle = host.start(FULL, &[("HOST_NO_SCOPE", "1")]).await;
    handle.session.set_config(&set("high")).await.unwrap();
    assert_eq!(
        host.sent("set_thinking_level"),
        [
            json!({"type":"set_thinking_level","level":"high","scope":"turn"}),
            json!({"type":"set_thinking_level","level":"high"}),
        ]
    );
    handle.session.shutdown().await;

    // Any other refusal is an answer, not an older host.
    let host = Host::new();
    let handle = host.start(FULL, &[("HOST_NO_LEVEL", "1")]).await;
    assert!(handle.session.set_config(&set("high")).await.is_err());
    assert_eq!(host.sent("set_thinking_level").len(), 1);
    handle.session.shutdown().await;
}
