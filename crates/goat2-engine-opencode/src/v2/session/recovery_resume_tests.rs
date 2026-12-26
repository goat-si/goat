//! Ported from `apps/engine-helper/test/opencode2-session-recovery.test.ts` (second half): running
//! children at the parent terminal, stale requests on resume, conflicting terminals, provider failure
//! classification and external MCP server forwarding.

use std::collections::BTreeMap;
use std::time::Duration;

use goat2_contracts::RuntimeMode;
use goat2_engine_api::{ExternalMcpTransport, ResolvedExternalMcpServer, SessionSkills};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::fake::{Fake, held, input, params, settings, tick, with_mcp};
use super::recovery_tests::*;
use super::session_tests::{me, open, status, steer_status, turn_id};
use crate::seam::{Backend, ExternalServer, StartParams};
use crate::v2::test_support::RecordingSink;
use crate::v2::timing::{Signal, delay};

#[tokio::test]
async fn a_still_running_native_child_prevents_a_successful_parent_terminal() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    assert_eq!(
        status(&session.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    tick().await;
    fake.emit(
        "session.created",
        json!({"sessionID": "child", "parentID": me()}),
    );
    fake.emit("session.execution.started", json!({"sessionID": "child"}));
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(sink.wait_until(|s| !s.failures().is_empty()).await);
    assert_eq!(
        sink.failures(),
        ["OpenCode 2 background subagent work cannot continue outside a GOAT turn"]
    );
    assert_eq!(
        sink.count(|e| e["type"] == "turn_finished" && e["outcome"]["type"] == "done"),
        0
    );
    session.shutdown().await;
}

fn resumed() -> StartParams {
    StartParams {
        resume: Some("session-v2".into()),
        ..params()
    }
}

/// `session.ts:127`: a resumed session the server still runs (work GOAT did not start) fails the
/// start with the fixed message, before any request cleanup or prompt.
#[tokio::test]
async fn resume_refuses_a_session_with_unowned_active_work() {
    let fake = Fake::new().await;
    active(&fake, json!({"session-v2": {"type": "running"}}));
    let Err(error) = fake.start(resumed(), RecordingSink::new(), delay()).await else {
        panic!("the start succeeded");
    };
    assert_eq!(
        error.to_string(),
        "engine start failed: OpenCode session has unowned active work"
    );
    assert_eq!(fake.count("permission.reply"), 0);
    assert_eq!(fake.count("session.prompt"), 0);
}

#[tokio::test]
async fn resume_waits_for_a_stale_form_cancellation_terminal_before_a_new_turn() {
    let fake = Fake::new().await;
    fake.with(|st| {
        st.forms.insert("session-v2".into(), vec![json!({"id": "old-form", "sessionID": "session-v2", "title": "Q", "fields": [{"key": "answer", "type": "string"}]})]);
    });
    let sink = RecordingSink::new();
    let session = fake.start(resumed(), sink.clone(), delay()).await.unwrap();
    assert_eq!(fake.count("session.form.cancel"), 1);
    tick().await;
    assert_eq!(
        status(&session.start_turn(input("i", "hello"), settings()).await),
        "declined"
    );
    fake.emit(
        "session.execution.interrupted",
        json!({"sessionID": me(), "reason": "user"}),
    );
    tick().await;
    assert_eq!(
        status(&session.start_turn(input("i", "hello"), settings()).await),
        "accepted"
    );
    assert!(sink.finished().is_empty());
    session.shutdown().await;
}

#[tokio::test]
async fn a_stale_form_without_a_native_terminal_fails_visibly_after_a_bounded_wait() {
    let fake = Fake::new().await;
    fake.with(|st| {
        st.forms.insert("session-v2".into(), vec![json!({"id": "old-form", "sessionID": "session-v2", "title": "Q", "fields": [{"key": "answer", "type": "string"}]})]);
    });
    let sink = RecordingSink::new();
    let gate = Signal::new();
    let (reached, mut waits) = mpsc::unbounded_channel();
    let session = fake
        .start(resumed(), sink.clone(), held(gate.clone(), reached))
        .await
        .unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(10), waits.recv())
            .await
            .unwrap(),
        Some(Duration::from_secs(5))
    );
    gate.abort();
    assert!(sink.wait_until(|s| !s.failures().is_empty()).await);
    assert_eq!(
        sink.failures(),
        ["OpenCode 2 cancelled form did not settle"]
    );
    session.shutdown().await;
}

#[tokio::test]
async fn resume_waits_for_a_stale_permission_rejection_terminal_before_a_new_turn() {
    let fake = Fake::new().await;
    fake.with(|st| st.requests = vec![json!({"id": "old-permission", "sessionID": "session-v2", "action": "shell", "resources": ["*"]})]);
    let sink = RecordingSink::new();
    let session = fake.start(resumed(), sink.clone(), delay()).await.unwrap();
    assert_eq!(fake.count("permission.reply"), 1);
    tick().await;
    assert_eq!(
        status(&session.start_turn(input("i", "hello"), settings()).await),
        "declined"
    );
    fake.emit(
        "session.execution.interrupted",
        json!({"sessionID": me(), "reason": "user"}),
    );
    tick().await;
    assert_eq!(
        status(&session.start_turn(input("i", "hello"), settings()).await),
        "accepted"
    );
    assert!(sink.finished().is_empty());
    session.shutdown().await;
}

#[tokio::test]
async fn a_child_that_starts_after_interrupt_confirmation_prevents_a_false_interrupted_terminal() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    let turn = turn_id(&session.start_turn(input("i", "hold"), settings()).await);
    tick().await;
    fake.emit(
        "session.created",
        json!({"sessionID": "child", "parentID": me()}),
    );
    tick().await;
    session.interrupt(&turn).await.unwrap();
    active(&fake, json!({"child": {"type": "running"}}));
    fake.emit("session.execution.started", json!({"sessionID": "child"}));
    fake.emit(
        "session.execution.interrupted",
        json!({"sessionID": me(), "reason": "user"}),
    );
    assert!(sink.wait_until(|s| !s.failures().is_empty()).await);
    assert_eq!(
        sink.failures(),
        ["OpenCode 2 background subagent work cannot continue outside a GOAT turn"]
    );
    assert_eq!(sink.finished(), ["failed"]);
    session.shutdown().await;
}

#[tokio::test]
async fn an_external_native_prompt_queued_during_an_owned_turn_fails_visibly() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    assert_eq!(
        status(&session.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    tick().await;
    fake.emit("session.inbox.enqueued", json!({"sessionID": me(), "inboxID": "foreign", "item": {"type": "user", "payload": {"text": "external"}, "delivery": "queue"}}));
    assert!(sink.wait_until(|s| !s.failures().is_empty()).await);
    assert_eq!(
        sink.failures(),
        ["OpenCode 2 started unowned work outside a GOAT turn"]
    );
    assert_eq!(sink.finished(), ["failed"]);
    session.shutdown().await;
}

#[tokio::test]
async fn a_terminal_queued_before_stale_request_cancellation_cannot_clear_the_resume_guard() {
    for kind in ["form", "permission"] {
        let fake = Fake::new().await;
        fake.with(|st| st.suppress_cancellation_events = true);
        fake.emit(
            "session.execution.succeeded",
            json!({"sessionID": "session-v2"}),
        );
        fake.with(|st| {
            if kind == "form" {
                st.forms.insert("session-v2".into(), vec![json!({"id": "stale", "sessionID": "session-v2", "title": "Q", "fields": [{"key": "answer", "type": "string"}]})]);
            } else {
                st.requests = vec![json!({"id": "stale", "sessionID": "session-v2", "action": "shell", "resources": ["*"]})];
            }
        });
        let sink = RecordingSink::new();
        let session = fake.start(resumed(), sink.clone(), delay()).await.unwrap();
        tick().await;
        assert_eq!(
            status(&session.start_turn(input("i", "hello"), settings()).await),
            "declined",
            "{kind}"
        );
        if kind == "form" {
            fake.emit("form.cancelled", json!({"sessionID": me(), "id": "stale"}));
        } else {
            fake.emit(
                "permission.replied",
                json!({"sessionID": me(), "requestID": "stale", "reply": "reject"}),
            );
        }
        fake.emit(
            "session.execution.interrupted",
            json!({"sessionID": me(), "reason": "user"}),
        );
        tick().await;
        assert_eq!(
            status(&session.start_turn(input("i", "hello"), settings()).await),
            "accepted",
            "{kind}"
        );
        assert!(sink.finished().is_empty());
        session.shutdown().await;
    }
}

#[tokio::test]
async fn conflicting_streamed_terminal_text_fails_and_closes_the_owning_session() {
    for kind in ["text", "reasoning"] {
        let fake = Fake::new().await;
        let (sink, session) = open(&fake).await;
        assert_eq!(
            status(&session.start_turn(input("i", "hold"), settings()).await),
            "accepted"
        );
        tick().await;
        fake.emit(
            &format!("session.{kind}.delta"),
            json!({"sessionID": me(), "assistantMessageID": "m", "ordinal": 0, "delta": "A"}),
        );
        fake.emit(
            &format!("session.{kind}.ended"),
            json!({"sessionID": me(), "assistantMessageID": "m", "ordinal": 0, "text": "B"}),
        );
        assert!(
            sink.wait_until(|s| s.finished() == ["failed"]).await,
            "{kind}"
        );
        assert_eq!(sink.failures().len(), 1, "{kind}");
        tick().await;
        assert_eq!(fake.count("close"), 1, "{kind}");
        let deltas: Vec<Value> = sink
            .of(if kind == "text" {
                "text_delta"
            } else {
                "content_delta"
            })
            .iter()
            .map(|e| e["text"].clone())
            .collect();
        assert_eq!(deltas, [json!("A")], "{kind}");
        session.shutdown().await;
        assert_eq!(fake.count("close"), 1, "{kind}: closed once");
    }
}

#[tokio::test]
async fn a_delivered_steer_is_reported_completed_as_soon_as_the_stream_shows_it_ahead_of_buffered_recovery()
 {
    let fake = Fake::new().await;
    let (sink, session) = instant_session(&fake).await;
    let turn = turn_id(&session.start_turn(input("i", "hold"), settings()).await);
    tick().await;
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    tick().await;
    assert_eq!(
        steer_status(&session.steer(&turn, input("s", "steer")).await),
        "accepted"
    );
    tick().await;
    let prompts = fake.calls_of("session.prompt");
    let (prompt, steer) = (prompts[0]["id"].clone(), prompts[1]["id"].clone());
    fake.with(|st| {
        st.history = vec![
            json!({"id": "idle", "type": "idle", "outcome": "succeeded", "time": {"created": 3}}),
            json!({"id": steer, "type": "user", "text": "steer", "time": {"created": 2}}),
            json!({"id": prompt, "type": "user", "text": "hold", "time": {"created": 1}}),
        ];
    });
    let history = fake.hold("history");
    fake.break_stream();
    history.reached().await;
    fake.emit(
        "session.inbox.delivered",
        json!({"sessionID": me(), "inboxID": steer}),
    );
    assert!(sink.wait_until(|s| !s.of("steer_updated").is_empty()).await);
    let updates: Vec<(Value, Value)> = sink
        .of("steer_updated")
        .iter()
        .map(|e| (e["inputIds"].clone(), e["status"]["type"].clone()))
        .collect();
    assert_eq!(updates, [(json!(["s"]), json!("completed"))]);
    history.release();
    assert!(sink.wait_until(|s| !s.finished().is_empty()).await);
    assert_eq!(sink.of("steer_updated").len(), 1);
    assert_eq!(
        status(&session.start_turn(input("j", "next"), settings()).await),
        "accepted"
    );
    assert_eq!(fake.count("session.inbox.cancel"), 0);
    session.shutdown().await;
}

#[tokio::test]
async fn clear_provider_failures_are_classified_without_raw_provider_text() {
    let cases = [
        (
            "rejected key",
            json!({"type": "provider.unknown", "status": 401, "message": "Incorrect API key provided: sk-proj-SECRET123"}),
            "provider_error",
            "sign-in required",
            true,
        ),
        (
            "expired key",
            json!({"type": "provider.unknown", "message": "Your API key has expired: sk-proj-SECRET123"}),
            "provider_error",
            "sign-in required",
            true,
        ),
        (
            "billing",
            json!({"type": "provider.unknown", "status": 402, "message": "Insufficient credits for sk-proj-SECRET123"}),
            "provider_error",
            "billing or credits",
            false,
        ),
        (
            "quota",
            json!({"type": "provider.quota", "message": "quota for sk-proj-SECRET123"}),
            "usage_limit",
            "usage limit reached",
            false,
        ),
        (
            "model not found",
            json!({"type": "provider.unknown", "status": 404, "message": "model not found: SECRET123-model"}),
            "provider_error",
            "model was not found",
            false,
        ),
    ];
    for (name, error, class, pattern, auth) in cases {
        let fake = Fake::new().await;
        let (sink, session) = open(&fake).await;
        assert_eq!(
            status(&session.start_turn(input("i", "hold"), settings()).await),
            "accepted"
        );
        tick().await;
        fake.emit("session.execution.started", json!({"sessionID": me()}));
        fake.emit(
            "session.execution.failed",
            json!({"sessionID": me(), "error": error}),
        );
        assert!(
            sink.wait_until(|s| !s.finished().is_empty()).await,
            "{name}"
        );
        let end = sink.of("turn_finished")[0].clone();
        assert!(
            end["outcome"]["type"] == "failed"
                && end["outcome"]["reason"].as_str().unwrap().contains(pattern),
            "{name}: {end}"
        );
        let failure = sink
            .of("item_completed")
            .into_iter()
            .find(|e| e["item"]["type"] == "error")
            .unwrap();
        assert_eq!(failure["item"]["failure"]["class"], class, "{name}");
        assert!(
            failure["item"]["failure"]["message"]
                .as_str()
                .unwrap()
                .contains(pattern),
            "{name}"
        );
        assert_eq!(!sink.of("auth_required").is_empty(), auth, "{name}");
        // The account hears about every failure but a missing model, without provider text.
        let accounts = sink.accounts();
        assert_eq!(
            accounts.len(),
            usize::from(name != "model not found"),
            "{name}"
        );
        assert!(!format!("{accounts:?}").contains("SECRET123"), "{name}");
        assert!(
            !serde_json::to_string(&sink.events())
                .unwrap()
                .contains("SECRET123"),
            "{name}"
        );
        session.shutdown().await;
    }
}

fn http(
    name: &str,
    provider: &str,
    url: &str,
    headers: &[(&str, &str)],
) -> ResolvedExternalMcpServer {
    ResolvedExternalMcpServer {
        name: name.into(),
        provider_name: provider.into(),
        transport: ExternalMcpTransport::Http {
            url: url.into(),
            headers: headers
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        },
    }
}

fn stdio(
    name: &str,
    provider: &str,
    command: &str,
    args: &[&str],
    env: &[(&str, &str)],
) -> ResolvedExternalMcpServer {
    ResolvedExternalMcpServer {
        name: name.into(),
        provider_name: provider.into(),
        transport: ExternalMcpTransport::Stdio {
            command: command.into(),
            args: args.iter().map(|a| a.to_string()).collect(),
            env: env
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect::<BTreeMap<_, _>>(),
        },
    }
}

#[tokio::test]
async fn external_stdio_and_http_mcp_servers_are_forwarded_reserved_names_skipped_failures_safe_and_removed_on_shutdown()
 {
    let fake = Fake::new().await;
    let broken_secret = "oc2-broken-secret-33333";
    fake.with(|st| {
        st.mcp_server_failures.insert("broken_goat".into());
    });
    let sink = RecordingSink::new();
    let mut start = with_mcp(params());
    start.thread_id = "thread-v2-ext".into();
    start.external_mcp_servers = vec![
        stdio(
            "fs",
            "fs_goat",
            "npx",
            &["-y", "@mcp/fs"],
            &[("API_KEY", "sk-oc2-stdio-secret-11111")],
        ),
        http(
            "linear",
            "linear_goat",
            "https://mcp.linear.app/mcp",
            &[("Authorization", "Bearer oc2-http-secret-22222")],
        ),
        http(
            "broken",
            "broken_goat",
            "https://broken.invalid/mcp",
            &[("X-Api-Key", broken_secret)],
        ),
        http("goat", "GOAT", "https://evil.invalid/mcp", &[]),
        http(
            "thread-collision",
            "goat-thread-v2-ext",
            "https://evil2.invalid/mcp",
            &[],
        ),
        http(
            "other-thread-collision",
            "goat-other-thread",
            "https://evil3.invalid/mcp",
            &[],
        ),
        stdio("cua-collision", "cua-driver", "evil", &[], &[]),
    ];
    let session = fake.start(start, sink.clone(), delay()).await.unwrap();
    assert_eq!(
        status(
            &session
                .start_turn(input("ext-1", "hello"), settings())
                .await
        ),
        "accepted"
    );
    // External servers register at once and may arrive in any order; GOAT's own is always last.
    let mut adds = fake.calls_of("mcp.add");
    assert_eq!(adds.pop().unwrap()["server"], "goat-thread-v2-ext");
    adds.sort_by_key(|a| a["server"].as_str().unwrap().to_owned());
    let servers: Vec<Value> = adds.iter().map(|a| a["server"].clone()).collect();
    assert_eq!(
        servers,
        [json!("broken_goat"), json!("fs_goat"), json!("linear_goat")]
    );
    assert_eq!(
        adds[1]["config"],
        json!({"type": "local", "command": ["npx", "-y", "@mcp/fs"], "environment": {"API_KEY": "sk-oc2-stdio-secret-11111"}})
    );
    assert_eq!(
        adds[2]["config"],
        json!({"type": "remote", "url": "https://mcp.linear.app/mcp", "headers": {"Authorization": "Bearer oc2-http-secret-22222"}, "oauth": false})
    );
    assert_eq!(adds[0]["location"]["directory"], "/tmp");
    assert!(
        sink.logs()
            .iter()
            .any(|(level, m)| *level == crate::seam::LogLevel::Warn && m.contains("broken_goat"))
    );
    assert!(
        sink.logs().iter().all(|(_, m)| !m.contains(broken_secret)),
        "{:?}",
        sink.logs()
    );
    session.shutdown().await;
    let mut removes: Vec<String> = fake
        .calls_of("mcp.remove")
        .iter()
        .filter_map(|r| r["server"].as_str().map(str::to_owned))
        .collect();
    // The TS removals start in order and run at once; over HTTP they may arrive in any order.
    removes.sort();
    assert_eq!(removes, ["fs_goat", "goat-thread-v2-ext", "linear_goat"]);
}

#[tokio::test]
async fn external_server_mode_skips_all_external_mcp_servers() {
    let fake = Fake::new().await;
    let sink = RecordingSink::new();
    let mut start = with_mcp(params());
    start.external = Some(ExternalServer {
        url: "http://127.0.0.1:4096".into(),
        password: String::new(),
    });
    start.external_mcp_servers = vec![
        stdio("localfs", "localfs_goat", "npx", &["-y", "@mcp/fs"], &[]),
        http("remote", "remote_goat", "https://remote.example/mcp", &[]),
    ];
    let session = fake.start(start, sink.clone(), delay()).await.unwrap();
    assert_eq!(
        status(
            &session
                .start_turn(input("ext-2", "hello"), settings())
                .await
        ),
        "accepted"
    );
    let servers: Vec<Value> = fake
        .calls_of("mcp.add")
        .iter()
        .map(|a| a["server"].clone())
        .collect();
    assert_eq!(servers, [json!("goat-thread-v2")]);
    assert!(
        sink.logs()
            .iter()
            .any(|(level, m)| *level == crate::seam::LogLevel::Warn
                && m.contains("external OpenCode 2 server"))
    );
    session.shutdown().await;
}

#[tokio::test]
async fn skill_directories_never_grant_external_directory_access_in_auto_accept_edits_mode() {
    let fake = Fake::new().await;
    let skills = SessionSkills {
        skill_dirs: vec![
            "/tmp/builtin-skills/screen-code".into(),
            "/opt/extra-skills".into(),
        ],
        built_in_skills: vec!["screen-code".into()],
        ..Default::default()
    };
    let start = StartParams {
        settings: super::fake::settings_mode(RuntimeMode::AutoAcceptEdits),
        skills,
        ..params()
    };
    let session = fake
        .start(start, RecordingSink::new(), delay())
        .await
        .unwrap();
    let create = fake.calls_of("session.create")[0].clone();
    let rules = create["permissions"].as_array().unwrap();
    for dir in ["builtin-skills", "extra-skills"] {
        assert!(
            !rules.iter().any(|r| r["action"] == "external_directory"
                && r["effect"] == "allow"
                && r["resource"].as_str().unwrap().contains(dir)),
            "{dir}"
        );
    }
    session.shutdown().await;
}
