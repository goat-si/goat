#![cfg(unix)]
//! What a turn shows while it runs: a tool from its start, a provider retry while it waits, a
//! subagent's steps, and the file a read picture came from.
mod omo_rpc_support;

use goat2_contracts::{RuntimeMode, SubagentStepKind, TurnItem, TurnItemBody, TurnItemStatus};
use goat2_engine_api::{EngineEvent, EngineFactory, EngineHandle};
use goat2_engine_sdk::pi::PiProfile;
use omo_rpc_support::{Host, finished, turn, until};
use serde_json::{Value, json};

const FULL: RuntimeMode = RuntimeMode::FullAccess;
/// The GOAT MCP token of every spec [Host] makes.
const TOKEN: &str = "test-token";
const HOME: &str = "/srv/instances/private-one";

async fn play(profile: PiProfile, records: &[Value]) -> (Host, EngineHandle, Vec<EngineEvent>) {
    let host = Host::new().plays("turn", records);
    let mut spec = host.spec(FULL, &[], &[("HOME", "/home/person")]);
    spec.engine.cwd = host.0.to_string_lossy().into_owned();
    let mut handle = host.factory_for(profile).start(spec).await.unwrap();
    turn(&handle, FULL).await;
    let events = until(&mut handle, finished).await;
    (host, handle, events)
}

fn settled() -> Value {
    json!({"type":"agent_settled"})
}
fn start(id: &str, tool: &str, args: Value) -> Value {
    json!({"type":"tool_execution_start","toolCallId":id,"toolName":tool,"args":args})
}
fn end(id: &str, tool: &str, result: Value) -> Value {
    json!({"type":"tool_execution_end","toolCallId":id,"toolName":tool,"isError":false,"result":result})
}
fn text(text: &str) -> Value {
    json!({"content":[{"type":"text","text":text}]})
}

fn started(events: &[EngineEvent]) -> Vec<&TurnItem> {
    events
        .iter()
        .filter_map(|event| match event {
            EngineEvent::ItemStarted { item, .. } => Some(&**item),
            _ => None,
        })
        .collect()
}
fn completed(events: &[EngineEvent]) -> Vec<&TurnItem> {
    events
        .iter()
        .filter_map(|event| match event {
            EngineEvent::ItemCompleted { item, .. } => Some(&**item),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn every_tool_is_a_running_item_from_its_start() {
    let calls = [
        ("bash", json!({"command":format!("curl -H {TOKEN}")})),
        ("powershell", json!({"command":"dir"})),
        ("edit", json!({"path":"a.rs","edits":[]})),
        ("write", json!({"file_path":"b.rs","content":"x"})),
        ("task", json!({"prompt":format!("use {TOKEN}")})),
        ("team_create", json!({"name":"t"})),
        ("workpool", json!({})),
        ("workflow", json!({})),
        ("mcp__docs__search", json!({"q":"x"})),
    ];
    let mut records = Vec::new();
    for (index, (tool, args)) in calls.iter().enumerate() {
        let id = format!("call-{index}");
        records.push(start(&id, tool, args.clone()));
        // The engine may tell a start again.
        records.push(start(&id, tool, args.clone()));
        records.push(end(&id, tool, text("done")));
    }
    records.push(settled());
    let (_host, handle, events) = play(PiProfile::Omo, &records).await;
    let (started, completed) = (started(&events), completed(&events));
    assert_eq!(started.len(), calls.len(), "{events:?}");
    assert_eq!(completed.len(), calls.len(), "{events:?}");
    for (((tool, _), running), done) in calls.iter().zip(&started).zip(&completed) {
        assert_eq!(running.status, TurnItemStatus::Running, "{tool}");
        assert_eq!(running.completed_at, None, "{tool}");
        assert_eq!(running.id, done.id, "{tool}");
        assert_eq!(running.ordinal, done.ordinal, "{tool}");
        assert_eq!(running.started_at, done.started_at, "{tool}");
        match (*tool, &running.body) {
            ("bash" | "powershell", TurnItemBody::CommandExecution { output, .. }) => {
                assert_eq!(*output, None);
            }
            (
                "edit" | "write",
                TurnItemBody::FileChange {
                    file_name, patch, ..
                },
            ) => {
                assert!(file_name.ends_with(".rs"));
                assert_eq!(*patch, None);
            }
            (
                _,
                TurnItemBody::DynamicTool {
                    tool_name, output, ..
                },
            ) => {
                assert_eq!(tool_name.as_deref(), Some(*tool));
                assert_eq!(*output, None);
            }
            (tool, body) => panic!("{tool}: {body:?}"),
        }
    }
    let shown = format!("{events:?}");
    assert!(
        shown.contains("[redacted]") && !shown.contains(TOKEN),
        "{shown}"
    );
    let first = |wanted: fn(&EngineEvent) -> bool| events.iter().position(wanted).unwrap();
    assert!(
        first(|e| matches!(e, EngineEvent::ItemStarted { .. }))
            < first(|e| matches!(e, EngineEvent::ItemCompleted { .. }))
    );
    handle.session.shutdown().await;
}

/// A running item goes to everyone who watches the thread, without the pass a stored item gets.
#[tokio::test]
async fn a_running_item_shows_no_credential_the_shared_rules_know() {
    let secret = "ghp_abcdefghijklmnopqrstuvwxyz0123456789";
    let records = [
        start(
            "a",
            "bash",
            json!({"command":format!("GITHUB_TOKEN={secret} gh pr list")}),
        ),
        start(
            "b",
            "mcp__db__open",
            json!({"password":"hunter2-hunter2","nested":[{"token":secret}]}),
        ),
        start("c", "edit", json!({"path":format!("{secret}.txt")})),
        start("d", &format!("mcp__{TOKEN}__x"), json!({})),
        settled(),
    ];
    let (_host, handle, events) = play(PiProfile::Pi, &records).await;
    let items = started(&events);
    assert_eq!(items.len(), 4);
    let bodies: Vec<_> = items.iter().map(|item| (&item.title, &item.body)).collect();
    let shown = format!("{bodies:?}");
    for private in [secret, "hunter2", TOKEN] {
        assert!(!shown.contains(private), "{shown}");
    }
    handle.session.shutdown().await;
}

#[tokio::test]
async fn the_instances_private_home_is_shown_nowhere() {
    let host = Host::new().plays(
        "turn",
        &[
            start("a", "bash", json!({"command":format!("ls {HOME}/keys")})),
            start("sub", "subagent", json!({})),
            end(
                "sub",
                "subagent",
                json!({"details":{"results":[{"agent":"w","task":"t",
                "messages":[{"role":"user","content":format!("read {HOME}/keys")}]}]}}),
            ),
            settled(),
        ],
    );
    let mut spec = host.spec(FULL, &[], &[]);
    spec.instance.as_mut().unwrap().home = Some(HOME.into());
    let mut handle = host.factory_for(PiProfile::Pi).start(spec).await.unwrap();
    turn(&handle, FULL).await;
    let events = until(&mut handle, finished).await;
    let running = format!("{:?}", started(&events)[0].body);
    let item = completed(&events)
        .into_iter()
        .find(|item| matches!(item.body, TurnItemBody::Subagent { .. }))
        .expect("a finished subagent");
    let detail = handle.session.read_subagent_detail(item.id.as_str()).await;
    let detail = format!("{:?}", detail.unwrap().expect("the subagent's steps"));
    for shown in [running, detail] {
        assert!(shown.contains("keys") && !shown.contains(HOME), "{shown}");
    }
    handle.session.shutdown().await;
}

#[tokio::test]
async fn each_provider_retry_is_told_while_it_waits_and_settled_at_the_end() {
    let retry = |attempt: u32| {
        json!({"type":"auto_retry_start","attempt":attempt,"maxAttempts":3,"delayMs":2000,
            "errorMessage":"529 overloaded: Bearer sk-proj-SECRET123"})
    };
    let records = [
        retry(1),
        retry(2),
        json!({"type":"auto_retry_end","success":true,"attempt":2}),
        settled(),
    ];
    let (_host, handle, events) = play(PiProfile::Pi, &records).await;
    let told: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            EngineEvent::ProviderRetry { failure, retry, .. } => Some((failure, retry)),
            _ => None,
        })
        .collect();
    assert_eq!(told.len(), 2, "{events:?}");
    for (index, (failure, retry)) in told.iter().enumerate() {
        assert_eq!(retry.attempt as usize, index + 1);
        assert_eq!(retry.max_attempts, Some(3));
        assert_eq!(retry.retry_delay_ms, Some(2000));
        assert_eq!(failure.message, "Pi provider request failed.");
        assert_eq!(failure.retryable, Some(true));
    }
    assert!(!format!("{events:?}").contains("SECRET123"), "{events:?}");
    let settled = completed(&events);
    assert!(
        matches!(settled.as_slice(), [item] if item.status == TurnItemStatus::Completed
            && matches!(item.body, TurnItemBody::Error { retry: Some(_), .. })),
        "{settled:?}"
    );
    handle.session.shutdown().await;
}

#[tokio::test]
async fn a_subagents_steps_can_be_read_while_it_runs_and_after() {
    let secret = "ghp_abcdefghijklmnopqrstuvwxyz0123456789";
    let messages = [
        json!({"role":"user","content":"find the bug","timestamp":1_700_000_000_000_u64}),
        json!({"role":"assistant","model":"m-1","timestamp":1_700_000_001_000_u64,
            "content":[{"type":"text","text":"Reading."},{"type":"toolCall","name":"read","arguments":{"path":"secret-argument"}}]}),
        json!({"role":"toolResult","toolName":"read","isError":true,"content":[{"type":"text","text":format!("{TOKEN} {secret}")}]}),
        json!({"role":"assistant","content":[{"type":"text","text":"Found it."}]}),
    ];
    let update = |count: usize, finished: bool| {
        json!({"details":{"results":[{"agent":"worker","task":"find the bug","step":1,"model":"m-1",
            "finished":finished,"durationMs":1500,"messages":messages[..count]}]}})
    };
    let partial = |count: usize| json!({"type":"tool_execution_update","toolCallId":"sub","toolName":"subagent","partialResult":update(count, false)});
    let records = [
        start("sub", "subagent", json!({})),
        partial(1),
        partial(3),
        end("sub", "subagent", update(4, true)),
        settled(),
    ];
    let (_host, handle, events) = play(PiProfile::Pi, &records).await;
    let item = completed(&events)
        .into_iter()
        .find(|item| matches!(item.body, TurnItemBody::Subagent { .. }))
        .expect("a finished subagent");
    let detail = handle.session.read_subagent_detail(item.id.as_str()).await;
    let detail = detail.unwrap().expect("the subagent's steps");
    let kinds: Vec<_> = detail.activity.steps.iter().map(|s| &s.kind).collect();
    assert_eq!(
        kinds,
        [
            &SubagentStepKind::Input,
            &SubagentStepKind::Model,
            &SubagentStepKind::ToolOutput,
            &SubagentStepKind::Model,
        ]
    );
    assert_eq!(detail.activity.steps[1].tools, Some(vec!["read".into()]));
    assert_eq!(detail.activity.steps[2].error, Some(true));
    assert_eq!(detail.result.as_deref(), Some("Found it."));
    assert_eq!(detail.model.as_deref(), Some("m-1"));
    assert_eq!(detail.duration_ms, Some(1500));
    assert!(!detail.activity.truncated);
    let shown = format!("{detail:?}");
    for private in [TOKEN, secret, "secret-argument"] {
        assert!(!shown.contains(private), "{shown}");
    }
    assert_eq!(handle.session.read_subagent_detail("none").await, Ok(None));
    handle.session.shutdown().await;
}

#[tokio::test]
async fn an_async_run_shows_the_tools_and_progress_its_status_lists() {
    let status = |state: &str, tool: Option<&str>, progress: &str| {
        let child = json!({"id":"c","kind":"step","agent":"worker","state":state,"model":"m-2",
            "startedAt":1000,"endedAt":4000,"activity":{"currentTool":tool},"progressText":progress});
        let snapshot = json!({"runs":[{"id":"run","state":state,"children":[child]}]});
        json!({"type":"extension_ui_request","id":"w","method":"setWidget","widgetKey":"subagent-async",
            "widgetLines":[format!("PI_SUBAGENT_ASYNC_JSON:{snapshot}")]})
    };
    let records = [
        start("sub", "subagent", json!({})),
        end(
            "sub",
            "subagent",
            json!({"details":{"results":[],"asyncId":"run"}}),
        ),
        status("running", Some("read"), "Looking"),
        status("running", Some("read"), "Looking"),
        status("running", Some("bash"), &format!("Testing with {TOKEN}")),
        status("complete", None, "Done"),
        settled(),
    ];
    let (_host, handle, events) = play(PiProfile::Pi, &records).await;
    let item = completed(&events)
        .into_iter()
        .find(|item| matches!(item.body, TurnItemBody::Subagent { .. }))
        .expect("a finished subagent");
    let detail = handle.session.read_subagent_detail(item.id.as_str()).await;
    let detail = detail.unwrap().expect("the run's steps");
    let steps: Vec<_> = detail
        .activity
        .steps
        .iter()
        .map(|step| {
            (
                step.tools.clone().unwrap_or_default().concat(),
                step.text.as_deref(),
            )
        })
        .collect();
    assert_eq!(steps.len(), 3, "{steps:?}");
    assert_eq!(steps[0], ("read".into(), Some("Looking")));
    assert_eq!(steps[1].0, "bash");
    assert_eq!(steps[2], (String::new(), Some("Done")));
    assert!(!format!("{detail:?}").contains(TOKEN), "{detail:?}");
    assert_eq!(detail.model.as_deref(), Some("m-2"));
    assert_eq!(detail.duration_ms, Some(3000));
    handle.session.shutdown().await;
}

#[tokio::test]
async fn a_read_picture_names_its_file() {
    let picture = json!({"content":[{"type":"text","text":"Read image file"},{"type":"image","data":"AAEC","mimeType":"image/png"}]});
    let mut failed = end("e", "read", picture.clone());
    failed["isError"] = json!(true);
    let records = [
        start("a", "read", json!({"path":"shots/../one.png"})),
        end("a", "read", picture.clone()),
        start("b", "read", json!({"file_path":"/tmp/./two.png"})),
        end("b", "read", picture.clone()),
        start("c", "read", json!({"path":"~/three.png"})),
        end("c", "read", picture.clone()),
        start("d", "read", json!({"path":"notes.md"})),
        end("d", "read", text("notes")),
        start("e", "read", json!({"path":"four.png"})),
        failed,
        start("f", "mcp__x__shot", json!({"path":"five.png"})),
        end("f", "mcp__x__shot", picture),
        settled(),
    ];
    let (host, handle, events) = play(PiProfile::Pi, &records).await;
    let named: Vec<Option<String>> = completed(&events)
        .iter()
        .map(|item| match &item.body {
            TurnItemBody::DynamicTool {
                output: Some(output),
                ..
            } => output["viewedImagePath"].as_str().map(str::to_owned),
            body => panic!("{body:?}"),
        })
        .collect();
    let one = host.0.join("one.png").to_string_lossy().into_owned();
    let expected = [
        Some(one.as_str()),
        Some("/tmp/two.png"),
        Some("/home/person/three.png"),
    ];
    assert_eq!(named[..3], expected.map(|path| path.map(str::to_owned)));
    assert_eq!(named[3..], [None, None, None]);
    handle.session.shutdown().await;
}

fn empty_thinking(blocks: u32) -> Vec<Value> {
    let update = |kind: &str| json!({"type":"message_update","assistantMessageEvent":{"type":kind,"contentIndex":0,"delta":""}});
    let mut records = Vec::new();
    for _ in 0..blocks {
        records.push(json!({"type":"message_start","message":{"role":"assistant"}}));
        records.extend(["thinking_start", "thinking_delta", "thinking_end"].map(update));
    }
    records
}

/// The host goes on until it is told to stop; one that ignores that is ended.
#[tokio::test]
async fn a_loop_of_empty_thinking_is_stopped() {
    let failure = goat2_engine_api::empty_thinking_failure("Pi");
    for obeys in [true, false] {
        let mut host = Host::new().plays("turn", &empty_thinking(100));
        if obeys {
            let aborted =
                json!({"type":"message_end","message":{"role":"assistant","stopReason":"aborted"}});
            host = host.plays("aborted", &[aborted, settled()]);
        }
        let spec = host.spec(FULL, &[], &[]);
        let mut handle = host.factory_for(PiProfile::Pi).start(spec).await.unwrap();
        let running = turn(&handle, FULL).await;
        if !obeys {
            // Told to stop, but still in the turn: a message sent now must not vanish with it.
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
            while host.sent("abort").is_empty() {
                assert!(tokio::time::Instant::now() < deadline, "told to stop"); // discipline-allow: test-wall-clock upper bound of a readiness wait
                tokio::time::sleep(std::time::Duration::from_millis(10)).await; // discipline-allow: test-fixed-sleep poll interval of that bounded wait
            }
            let late = vec![omo_rpc_support::input("late", "steer me")];
            let steered = handle.session.steer(&running, late).await;
            let declined = matches!(steered, goat2_engine_api::SteerResult::Declined { .. });
            assert!(declined, "{steered:?}");
        }
        let events = until(&mut handle, finished).await;
        let failed = events.iter().any(|event| {
            matches!(event, EngineEvent::TurnFinished {
                outcome: goat2_engine_api::TurnOutcome::Failed { reason }, ..
            } if *reason == failure.message)
        });
        assert!(failed, "{obeys} {events:?}");
        let rows = completed(&events);
        let shown = |item: &&&TurnItem| matches!(&item.body, TurnItemBody::Error { failure: shown, .. } if *shown == failure);
        assert_eq!(rows.iter().filter(shown).count(), 1, "{obeys}");
        if !obeys {
            until(&mut handle, |event| {
                matches!(event, EngineEvent::Exited { .. })
            })
            .await;
        }
        handle.session.shutdown().await;
    }
}
