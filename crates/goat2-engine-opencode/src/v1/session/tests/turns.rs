//! Turns, requests, MCP registration, instructions and failures
//! (`opencode.test.ts`, the turn scenarios of `opencode-admission-lifecycle.test.ts`,
//! `opencode-mcp-prefix.test.ts` OpenCode 1 and `withdraw-memory.test.ts` OpenCode 1).

use std::collections::BTreeMap;

use goat2_contracts::RequestOutcome;
#[cfg(unix)]
use goat2_contracts::{ChatAttachment, ChatAttachmentType};
use goat2_engine_api::{
    ExternalMcpTransport, Instructions, RequestAnswer, ResolvedExternalMcpServer,
};
use serde_json::json;

use super::*;
use crate::runtime::http::basic_auth_token;

const BEARER: &str = "6f1b8f7e-3c1d-4f7e-9a59-mcp-bearer-token";

/// `opencode.test.ts` params: GOAT's MCP endpoint and instructions.
fn mcp_params() -> StartParams {
    StartParams {
        thread_id: ThreadId::new("thread"),
        mcp: McpEndpoint {
            url: "http://127.0.0.1:1/mcp".into(),
            bearer_token: BEARER.into(),
        },
        instructions: Some(Instructions {
            append_system_prompt: Some("system".into()),
            first_message_preamble: Some("preamble".into()),
        }),
        ..params()
    }
}

fn http_server(provider: &str, headers: &[(&str, &str)]) -> ResolvedExternalMcpServer {
    ResolvedExternalMcpServer {
        name: provider.into(),
        provider_name: provider.into(),
        transport: ExternalMcpTransport::Http {
            url: format!(
                "https://{}.example/mcp",
                provider.replace(|c: char| !c.is_ascii_alphanumeric(), "x")
            ),
            headers: headers
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
        },
    }
}

#[tokio::test]
async fn streams_a_turn_injects_mcp_and_resumes() {
    let fake = Fake::start().await;
    let h = start_with(&fake, mcp_params()).await;
    assert_eq!(h.engine_ref(), "session-fake");
    let mcp = &fake.calls_of("mcp.add")[0];
    assert_eq!(mcp["name"], "goat");
    assert_eq!(
        mcp["config"]["headers"]["Authorization"],
        format!("Bearer {BEARER}")
    );
    assert_eq!(mcp["config"]["oauth"], false);
    h.turn("hello").await;
    h.sink.finished().await;
    assert_eq!(h.sink.text(), "Hello world");
    assert_eq!(h.sink.items("command_execution").len(), 1);
    assert_eq!(h.sink.count(is_finished), 1);
    let prompt = &fake.calls_of("prompt")[0];
    assert_eq!(prompt["system"], "system");
    assert_eq!(prompt["parts"][0]["text"], "preamble\n\nhello");
    assert_eq!(
        prompt["model"],
        json!({"providerID": "test", "modelID": "model"})
    );
    // The turn's usage came from the owned step, with no catalog limit.
    let usage = h.sink.events().into_iter().find_map(|event| match event {
        Ev::Usage { usage, .. } => Some(usage),
        _ => None,
    });
    assert_eq!(usage.map(|usage| usage.used_tokens), Some(22));
    h.shutdown().await;
    assert_eq!(h.server.closes(), 1);
    let resumed = start_with(
        &fake,
        StartParams {
            resume: Some("session-fake".into()),
            ..mcp_params()
        },
    )
    .await;
    assert_eq!(resumed.engine_ref(), "session-fake");
    assert!(fake.count("get") >= 1);
    resumed.shutdown().await;
}

#[tokio::test]
async fn steering_interrupt_permission_reply_and_submission_failure() {
    let fake = Fake::start().await;
    let h = start_with(&fake, mcp_params()).await;
    let turn = h.turn("hold").await;
    assert_eq!(fake.count("prompt"), 1);
    h.settle().await;
    assert_eq!(
        h.session.steer(&turn, input("hold again")).await,
        SteerResult::Accepted
    );
    h.session.interrupt(&turn).await.unwrap();
    h.sink.wait(|events| events.iter().any(is_finished)).await;
    assert_eq!(h.sink.outcomes(), vec![TurnOutcome::Interrupted]);
    h.turn("approve").await;
    h.sink
        .wait(|events| {
            events
                .iter()
                .any(|event| matches!(event, Ev::Opened { .. }))
        })
        .await;
    h.session
        .answer_request(
            "request-1",
            RequestAnswer {
                outcome: RequestOutcome::Accept,
                text: None,
                answers: None,
            },
        )
        .await
        .unwrap();
    h.sink
        .wait(|events| events.iter().filter(|event| is_finished(event)).count() == 2)
        .await;
    assert_eq!(fake.calls_of("permission.reply")[0]["reply"], "once");
    assert!(matches!(
        h.start_turn("fail-prompt").await,
        TurnStartResult::Unknown { .. }
    ));
    assert_eq!(h.sink.count(is_finished), 2);
    h.shutdown().await;
}

#[tokio::test]
async fn structured_question_round_trip() {
    let h = start().await;
    h.turn("question").await;
    h.sink
        .wait(|events| {
            events
                .iter()
                .any(|event| matches!(event, Ev::Opened { .. }))
        })
        .await;
    let opened = h.sink.events().into_iter().find_map(|event| match event {
        Ev::Opened { kind, item, .. } => Some((kind, item)),
        _ => None,
    });
    let (kind, item) = opened.unwrap();
    assert_eq!(kind, RequestKind::Question);
    let item = item.unwrap();
    assert_eq!(item["type"], "user_input_request");
    assert_eq!(item["status"], "waiting");
    assert_eq!(
        item["questions"][0],
        json!({"id": "question-0-color", "header": "Color", "question": "Choose", "options": [{"label": "Blue", "description": "Color"}]})
    );
    let answers = serde_json::Map::from_iter([("question-0-color".to_owned(), json!("Blue"))]);
    h.session
        .answer_request(
            "question-1",
            RequestAnswer {
                outcome: RequestOutcome::Answered,
                text: None,
                answers: Some(answers),
            },
        )
        .await
        .unwrap();
    h.sink.finished().await;
    assert_eq!(
        h.fake.calls_of("question.reply")[0]["answers"],
        json!([["Blue"]])
    );
    assert!(h.sink.events().contains(&Ev::Closed {
        key: "question-1".into()
    }));
    let missing = h
        .session
        .answer_request(
            "question-1",
            RequestAnswer {
                outcome: RequestOutcome::Answered,
                text: Some("x".into()),
                answers: None,
            },
        )
        .await;
    assert_eq!(
        missing.unwrap_err().to_string(),
        "engine transport failed: No open OpenCode request"
    );
    h.shutdown().await;
}

#[tokio::test]
async fn shutdown_during_admission_never_reports_a_late_accepted_turn() {
    let h = start().await;
    let status = h.fake.hold_status(false);
    let starting = h.spawn_turn("hold");
    status.reached().await;
    h.shutdown().await;
    status.release();
    assert!(matches!(
        starting.await.unwrap(),
        TurnStartResult::Declined { .. }
    ));
    assert_eq!(h.fake.count("prompt"), 0);
    assert_eq!(h.sink.count(is_finished), 0);

    let h = start().await;
    let prompt = h.fake.hold_prompt();
    let starting = h.spawn_turn("hold");
    prompt.reached().await;
    h.shutdown().await;
    prompt.release();
    assert!(matches!(
        starting.await.unwrap(),
        TurnStartResult::Unknown { .. }
    ));
    assert_eq!(h.sink.count(is_finished), 0);
}

/// `redact.ts` `safeHost`: the server's password and Basic token are registered for redaction.
#[tokio::test]
async fn the_server_password_is_registered_for_redaction() {
    let fake = Fake::start().await;
    let Ok(h) = try_start(&fake, params(), "synthetic-server-password", false).await else {
        panic!("start failed");
    };
    assert_eq!(
        h.sink.secrets(),
        vec![
            "synthetic-server-password".to_owned(),
            basic_auth_token("synthetic-server-password")
        ]
    );
    h.shutdown().await;
}

#[tokio::test]
async fn external_mcp_servers_are_forwarded_goat_last_and_failures_warn_without_secrets() {
    let fake = Fake::start().await;
    let broken_secret = "oc1-broken-secret-token-99";
    fake.set_mcp_failure(
        "broken_goat",
        &format!("connect failed with {broken_secret}"),
    );
    let stdio = ResolvedExternalMcpServer {
        name: "fs".into(),
        provider_name: "fs_goat".into(),
        transport: ExternalMcpTransport::Stdio {
            command: "npx".into(),
            args: vec!["-y".into(), "@mcp/fs".into()],
            env: BTreeMap::from([("API_KEY".into(), "sk-oc1-stdio-secret-98765".into())]),
        },
    };
    let servers = vec![
        stdio,
        http_server(
            "linear_goat",
            &[("Authorization", "Bearer oc1-http-secret-54321")],
        ),
        http_server("broken_goat", &[("X-Api-Key", broken_secret)]),
        http_server("GOAT", &[]),
    ];
    let h = start_with(
        &fake,
        StartParams {
            external_mcp_servers: servers,
            ..mcp_params()
        },
    )
    .await;
    // External servers register at once and may arrive in any order; GOAT's own is always last.
    let mut adds = fake.calls_of("mcp.add");
    assert_eq!(adds.pop().unwrap()["name"], "goat");
    adds.sort_by_key(|add| add["name"].as_str().unwrap().to_owned());
    let names: Vec<&str> = adds
        .iter()
        .map(|add| add["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["broken_goat", "fs_goat", "linear_goat"]);
    assert_eq!(
        adds[1]["config"],
        json!({"type": "local", "command": ["npx", "-y", "@mcp/fs"], "environment": {"API_KEY": "sk-oc1-stdio-secret-98765"}})
    );
    assert_eq!(
        adds[2]["config"],
        json!({"type": "remote", "url": "https://linear_goat.example/mcp".replace('_', "x"), "headers": {"Authorization": "Bearer oc1-http-secret-54321"}, "oauth": false})
    );
    let logs = h.sink.logs();
    assert!(
        logs.iter()
            .any(|(level, message)| *level == LogLevel::Warn && message.contains("broken_goat"))
    );
    assert!(logs.iter().any(|(_, message)| message.contains("\"GOAT\"")));
    assert!(
        logs.iter()
            .all(|(_, message)| !message.contains(broken_secret)),
        "{logs:?}"
    );
    h.shutdown().await;
}

#[tokio::test]
async fn an_external_server_gets_no_external_mcp_servers() {
    let fake = Fake::start().await;
    let servers = vec![http_server(
        "remote_goat",
        &[("X-Token", "tok-remote-123456")],
    )];
    let Ok(h) = try_start(
        &fake,
        StartParams {
            external_mcp_servers: servers,
            ..mcp_params()
        },
        "",
        true,
    )
    .await
    else {
        panic!("start failed");
    };
    let names: Vec<String> = fake
        .calls_of("mcp.add")
        .iter()
        .map(|add| add["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(names, ["goat"]);
    assert!(
        h.sink
            .logs()
            .iter()
            .any(|(level, message)| *level == LogLevel::Warn
                && message.contains("external OpenCode server"))
    );
    h.shutdown().await;
}

#[tokio::test]
async fn reserved_and_unsafe_external_mcp_names_are_skipped_with_warnings() {
    let fake = Fake::start().await;
    let skipped_secret = "oc-skipped-header-secret-77777";
    let skipped = [
        "",
        "   ",
        "GOAT",
        "goat-direct",
        "GOAT_custom",
        "cua-driver",
        "CUA-DRIVER-abc",
        "cua_driver_xyz",
        "wild*card",
        "../traversal",
    ];
    let mut servers = vec![http_server("valid_fs_goat", &[])];
    for name in skipped {
        let header = if name == "GOAT" {
            format!("Bearer {skipped_secret}")
        } else {
            String::new()
        };
        servers.push(http_server(name, &[("Authorization", header.as_str())]));
    }
    servers.push(http_server("linear_goat", &[]));
    let h = start_with(
        &fake,
        StartParams {
            external_mcp_servers: servers,
            ..mcp_params()
        },
    )
    .await;
    let mut names: Vec<String> = fake
        .calls_of("mcp.add")
        .iter()
        .map(|add| add["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(names.pop().as_deref(), Some("goat"));
    names.sort();
    assert_eq!(names, ["linear_goat", "valid_fs_goat"]);
    let logs = h.sink.logs();
    for name in skipped {
        let quoted = serde_json::to_string(name).unwrap();
        assert!(
            logs.iter()
                .any(|(level, message)| *level == LogLevel::Warn && message.contains(&quoted)),
            "{name:?}: {logs:?}"
        );
    }
    assert!(
        logs.iter()
            .all(|(_, message)| !message.contains("valid_fs_goat")
                && !message.contains("linear_goat"))
    );
    assert!(
        logs.iter()
            .all(|(_, message)| !message.contains(skipped_secret))
    );
    h.shutdown().await;
}

#[tokio::test]
async fn withdraw_memory_replaces_the_instructions_later_prompts_carry() {
    let with_memory = Instructions {
        append_system_prompt: Some("GOAT rules\n<goat_memory>Prefers Rust</goat_memory>".into()),
        first_message_preamble: None,
    };
    let fake = Fake::start().await;
    let h = start_with(
        &fake,
        StartParams {
            instructions: Some(with_memory.clone()),
            ..params()
        },
    )
    .await;
    h.session
        .withdraw_memory(Some(Instructions {
            append_system_prompt: Some("GOAT rules".into()),
            first_message_preamble: None,
        }))
        .await
        .unwrap();
    h.turn("hello").await;
    let prompt = fake.calls_of("prompt").pop().unwrap();
    assert_eq!(prompt["system"], "GOAT rules");
    assert_eq!(prompt["parts"][0]["text"], "hello");
    h.shutdown().await;

    let fake = Fake::start().await;
    let h = start_with(
        &fake,
        StartParams {
            instructions: Some(with_memory),
            ..params()
        },
    )
    .await;
    h.session.withdraw_memory(None).await.unwrap();
    h.turn("hello").await;
    assert!(
        fake.calls_of("prompt")
            .pop()
            .unwrap()
            .get("system")
            .is_none()
    );
    h.shutdown().await;
}

#[tokio::test]
async fn external_mcp_servers_register_eight_at_a_time_and_goat_after_all_of_them() {
    let fake = Fake::start().await;
    let gate = fake.hold_external_mcp();
    let names: Vec<String> = (0..11).map(|i| format!("server_{i}")).collect();
    let servers = names.iter().map(|name| http_server(name, &[])).collect();
    let starting = tokio::spawn({
        let fake = fake.clone();
        async move {
            start_with(
                &fake,
                StartParams {
                    external_mcp_servers: servers,
                    ..mcp_params()
                },
            )
            .await
        }
    });
    let eight = async {
        while fake.count("mcp.add") < 8 {
            tokio::time::sleep(Duration::from_millis(5)).await; // discipline-allow: test-fixed-sleep poll interval inside the bounded WAIT timeout
        }
    };
    tokio::time::timeout(WAIT, eight)
        .await
        .expect("registrations did not run at once");
    tokio::time::sleep(Duration::from_millis(40)).await; // discipline-allow: test-fixed-sleep only precedes the check that no ninth registration started
    assert_eq!(fake.count("mcp.add"), 8);
    gate.release();
    let h = tokio::time::timeout(WAIT, starting).await.unwrap().unwrap();
    let mut added: Vec<String> = fake
        .calls_of("mcp.add")
        .iter()
        .map(|add| add["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(added.pop().as_deref(), Some("goat"));
    added.sort();
    let mut names = names;
    names.sort();
    assert_eq!(added, names);
    h.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn resolved_and_unavailable_attachments_use_v1_prompt_parts() {
    let h = start().await;
    let file = |id: &str, name: &str, mime: &str| ChatAttachment {
        kind: ChatAttachmentType::File,
        id: id.into(),
        name: name.into(),
        mime_type: mime.into(),
        size_bytes: 4,
        blob: None,
        duration_ms: None,
        width: None,
        height: None,
    };
    let inputs = vec![Input {
        input_id: InputId::new("input"),
        text: "hold".into(),
        attachments: vec![
            (
                file("a", "notes.txt", "text/plain"),
                Some("/tmp/has space.txt".into()),
            ),
            (file("b", "missing.pdf", "application/pdf"), None),
        ],
    }];
    assert!(matches!(
        h.session.start_turn(inputs, settings()).await,
        TurnStartResult::Accepted { .. }
    ));
    assert_eq!(
        h.fake.calls_of("prompt")[0]["parts"],
        json!([
            {"type": "text", "text": "hold\n\n[Attached file \"notes.txt\" is saved at: /tmp/has space.txt]\n\n[Attached file \"missing.pdf\" is unavailable: could not resolve a saved path for attachment 'b'.]"},
            {"type": "file", "mime": "text/plain", "filename": "notes.txt", "url": "file:///tmp/has%20space.txt"},
        ])
    );
    h.shutdown().await;
}

#[tokio::test]
async fn the_first_message_preamble_survives_an_initial_compact_turn() {
    let fake = Fake::start().await;
    let instructions = Instructions {
        append_system_prompt: None,
        first_message_preamble: Some("REQUIRED-PREAMBLE".into()),
    };
    let h = start_with(
        &fake,
        StartParams {
            instructions: Some(instructions),
            ..params()
        },
    )
    .await;
    h.turn("/compact").await;
    h.sink.finished().await;
    h.turn("hello").await;
    let text = fake.calls_of("prompt")[0]["parts"][0]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(text.contains("REQUIRED-PREAMBLE"), "{text}");
    h.shutdown().await;
}

#[tokio::test]
async fn provider_failures_are_classified_without_raw_text() {
    let cases = [
        (
            json!({"name": "APIError", "data": {"statusCode": 401, "message": "Incorrect API key provided: sk-proj-SECRET123"}}),
            "provider_error",
            "sign-in required",
            true,
        ),
        (
            json!({"name": "APIError", "data": {"statusCode": 402, "message": "Insufficient credits for sk-proj-SECRET123"}}),
            "provider_error",
            "billing or credits",
            false,
        ),
        (
            json!({"name": "UnknownError", "data": {"message": "Model not found: SECRET123/model"}}),
            "provider_error",
            "model was not found",
            false,
        ),
        (
            json!({"name": "APIError", "data": {"statusCode": 429, "message": "slow down SECRET123"}}),
            "usage_limit",
            "usage limit reached",
            false,
        ),
        (
            json!({"name": "ProviderAuthError", "data": {"message": "SECRET123"}}),
            "provider_error",
            "OpenCode provider sign-in required",
            true,
        ),
        (
            json!({"name": "UnknownError", "data": {"message": "synthetic SECRET123"}}),
            "provider_error",
            "OpenCode turn failed",
            false,
        ),
    ];
    for (error, class, pattern, auth) in cases {
        let h = start().await;
        h.turn("hold").await;
        h.busy().await;
        h.send(
            "session.error",
            json!({"sessionID": h.engine_ref(), "error": error}),
        )
        .await;
        let outcome = h.sink.finished().await;
        let TurnOutcome::Failed { reason } = outcome else {
            panic!("{outcome:?}")
        };
        assert!(reason.contains(pattern), "{reason}");
        let failure = &h.sink.items("error")[0]["failure"];
        assert_eq!(failure["class"], class);
        assert!(failure["message"].as_str().unwrap().contains(pattern));
        assert_eq!(
            h.sink.count(|event| matches!(event, Ev::Auth { .. })),
            usize::from(auth)
        );
        assert!(!format!("{:?}", h.sink.events()).contains("SECRET123"));
        // The account hears about refused, unpaid and limited requests, without provider text.
        let accounts = h.sink.accounts.lock().unwrap().clone();
        let about_account = auth || class == "usage_limit" || pattern == "billing or credits";
        assert_eq!(accounts.len(), usize::from(about_account), "{pattern}");
        assert!(!format!("{accounts:?}").contains("SECRET123"));
        h.shutdown().await;
    }
}

#[tokio::test]
async fn only_the_latest_todo_snapshot_is_emitted_once_before_every_outcome() {
    for outcome in ["done", "failed", "interrupted"] {
        let h = start().await;
        let turn = h.turn("hold").await;
        h.settle().await;
        let session = h.engine_ref();
        h.send("todo.updated", json!({"sessionID": session, "todos": [{"content": "work", "status": "pending", "priority": "high"}]})).await;
        h.send("todo.updated", json!({"sessionID": session, "todos": [{"content": "work", "status": "completed", "priority": "high"}, {"content": " ", "status": "in_progress"}, {"content": "x", "status": "cancelled"}]})).await;
        assert!(h.sink.items("todo_list").is_empty());
        match outcome {
            "failed" => h.send("session.error", json!({"sessionID": session, "error": {"name": "UnknownError", "data": {"message": "synthetic"}}})).await,
            "interrupted" => h.session.interrupt(&turn).await.unwrap(),
            _ => h.idle().await,
        }
        h.sink.finished().await;
        let todos = h.sink.items("todo_list");
        assert_eq!(todos.len(), 1, "{outcome}");
        let id = format!("{turn}:todo");
        assert_eq!(
            todos[0]["steps"],
            json!([{"id": format!("{id}:1"), "text": "work", "status": "completed"}, {"id": format!("{id}:2"), "text": "Todo 2", "status": "running"}])
        );
        let ids: Vec<String> = h
            .sink
            .events()
            .into_iter()
            .filter_map(|event| match event {
                Ev::Item { item, .. } => item["id"].as_str().map(str::to_owned),
                _ => None,
            })
            .collect();
        let unique: std::collections::HashSet<&String> = ids.iter().collect();
        assert_eq!(unique.len(), ids.len());
        let todo = h.sink.position(
            |event| matches!(event, Ev::Item { item, .. } if item["type"] == "todo_list"),
        );
        assert!(todo < h.sink.position(is_finished));
        h.shutdown().await;
    }
}

/// `JSONL turn response precedes events received during native submission`: the start answer is
/// returned before any of the turn's events reach the sink.
#[tokio::test]
async fn the_turn_answer_precedes_events_received_during_submission() {
    let h = start().await;
    let result = h.start_turn("inline-events").await;
    assert!(matches!(result, TurnStartResult::Accepted { .. }));
    assert!(h.sink.events().is_empty(), "{:?}", h.sink.events());
    assert_eq!(h.sink.finished().await, TurnOutcome::Done);
    h.shutdown().await;
}

/// `JSONL steer response precedes its settlement and the turn terminal`.
#[tokio::test]
async fn the_steer_answer_precedes_its_settlement_and_the_terminal() {
    let h = start().await;
    let turn = h.turn("hold-for-steer").await;
    h.sink.wait(|events| events.iter().any(|event| matches!(event, Ev::Item { item, .. } if item["type"] == "assistant_message"))).await;
    assert_eq!(
        h.session
            .steer(&turn, input_id("steer-jsonl", "inline-steer"))
            .await,
        SteerResult::Accepted
    );
    assert_eq!(h.sink.count(is_steer), 0);
    h.sink.wait(|events| events.iter().any(is_steer)).await;
    h.session.interrupt(&turn).await.unwrap();
    h.sink.finished().await;
    assert!(h.sink.position(is_steer) < h.sink.position(is_finished));
    assert!(h.sink.events().contains(&Ev::Steer {
        turn: turn.clone(),
        inputs: vec![InputId::new("steer-jsonl")],
        status: SteerStatus::Completed
    }));
    h.shutdown().await;
}

/// `1.x generated server password is redacted across reasoning deltas`, through the core's
/// [crate::sink::EventSink]: the session registers the password ([crate::v1::redact]) and a secret
/// split across a part and its delta never reaches the host.
#[tokio::test]
async fn the_server_password_is_redacted_across_reasoning_deltas_by_the_core_sink() {
    use crate::sink::EventSink;
    use goat2_engine_api::EngineEvent;
    use goat2_engine_sdk::event_redaction::EngineRedaction;

    let password = "synthetic-server-password";
    let fake = Fake::start().await;
    let (sink, mut events) = EventSink::with_clock(
        ThreadId::new("admission-test"),
        EngineRedaction::from_server_password(None, None),
        || NOW.to_owned(),
    );
    let server: Arc<dyn Server> = Arc::new(TestServer {
        url: fake.url.clone(),
        password: password.into(),
        external: false,
        exit: watch::channel(false).0,
        closed: Mutex::new(0),
    });
    let http = Http::new(&fake.url, Some(password)).unwrap();
    let session = Session::create(server, http, params(), sink).await.unwrap();
    let routed = |session: &Session| {
        let mut routed = session.inner.routed.subscribe();
        let pushed = fake.pushed();
        async move {
            tokio::time::timeout(WAIT, routed.wait_for(|count| *count >= pushed))
                .await
                .expect("events not routed")
                .expect("session gone");
        }
    };
    assert!(matches!(
        session.start_turn(input("hold"), settings()).await,
        TurnStartResult::Accepted { .. }
    ));
    routed(&session).await;
    let id = session.engine_ref();
    fake.push("message.updated", json!({"sessionID": id, "info": {"id": "assistant", "sessionID": id, "role": "assistant", "time": {}}}));
    fake.push("message.part.updated", json!({"sessionID": id, "part": {"id": "r", "sessionID": id, "messageID": "assistant", "type": "reasoning", "text": "synthetic-server-"}}));
    fake.push("message.part.delta", json!({"sessionID": id, "messageID": "assistant", "partID": "r", "field": "text", "delta": "password"}));
    fake.push("session.idle", json!({"sessionID": id}));
    routed(&session).await;
    let mut seen = Vec::new();
    let finished = tokio::time::timeout(WAIT, async {
        while let Some(event) = events.recv().await {
            let done = matches!(event, EngineEvent::TurnFinished { .. });
            seen.push(event);
            if done {
                return;
            }
        }
    })
    .await;
    assert!(finished.is_ok(), "no turn_finished: {seen:?}");
    let reasoning: String = seen
        .iter()
        .filter_map(|event| match event {
            EngineEvent::ContentDelta { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(reasoning, "[redacted]");
    assert!(!format!("{seen:?}").contains(password));
    session.shutdown().await;
}

#[tokio::test]
async fn usage_limit_retry_carries_explicit_reset_at_to_terminal_failure_and_ignores_naive_times() {
    let h = start().await;
    h.turn("hold").await;
    h.busy().await;
    h.send(
        "session.status",
        json!({
            "sessionID": h.engine_ref(),
            "status": {
                "type": "retry",
                "attempt": 1,
                "message": "account_rate_limit: try again at 2026-12-21T17:30:00+02:00 SECRET123"
            }
        }),
    )
    .await;
    h.send(
        "session.error",
        json!({
            "sessionID": h.engine_ref(),
            "error": {
                "name": "APIError",
                "data": {
                    "statusCode": 429,
                    "message": "free_tier_limit without timestamp SECRET123"
                }
            }
        }),
    )
    .await;
    let outcome = h.sink.finished().await;
    assert!(matches!(outcome, TurnOutcome::Failed { .. }));
    let retry_limited: Vec<Option<String>> = h
        .sink
        .events()
        .into_iter()
        .filter_map(|event| match event {
            Ev::UsageLimited { reset_at, .. } => Some(reset_at),
            _ => None,
        })
        .collect();
    assert_eq!(retry_limited, vec![Some("2026-12-21T15:30:00.000Z".into())]);
    let failure = &h.sink.items("error")[0]["failure"];
    assert_eq!(failure["class"], "usage_limit");
    assert_eq!(failure["resetAt"], "2026-12-21T15:30:00.000Z");
    assert!(!format!("{:?}", h.sink.events()).contains("SECRET123"));
    h.shutdown().await;

    // Naive local timestamp without UTC or numeric offset must not populate resetAt.
    let h2 = start().await;
    h2.turn("hold").await;
    h2.busy().await;
    h2.send(
        "session.status",
        json!({
            "sessionID": h2.engine_ref(),
            "status": {
                "type": "retry",
                "attempt": 1,
                "message": "account_rate_limit: resets at 2026-12-21T17:30:00"
            }
        }),
    )
    .await;
    h2.send(
        "session.error",
        json!({
            "sessionID": h2.engine_ref(),
            "error": {
                "name": "UnknownError",
                "data": {
                    "message": "free_tier_limit: resets at 2026-12-21 17:30:00"
                }
            }
        }),
    )
    .await;
    h2.sink.finished().await;
    let failure = &h2.sink.items("error")[0]["failure"];
    assert_eq!(failure["class"], "usage_limit");
    assert!(failure.get("resetAt").is_none());
    h2.shutdown().await;
}
