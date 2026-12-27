//! Ported from `apps/engine-helper/test/opencode2-policy-and-shutdown.test.ts` (the OpenCode 2 parts;
//! the 1.x case belongs to the OpenCode 1 slice) and `withdraw-memory.test.ts` (OpenCode 2 parts).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use goat2_contracts::{RequestOutcome, RuntimeMode};
use goat2_engine_api::{ExternalMcpTransport, Instructions, ResolvedExternalMcpServer};
use serde_json::{Value, json};

use super::fake::{Fake, input, params, settings, settings_mode, tick, with_mcp};
use super::session_tests::{answer, me, status};
use crate::seam::{Backend, StartParams};
use crate::v2::test_support::RecordingSink;
use crate::v2::timing::{Cancelled, Delay, Signal, delay};

const MEMORY: &str = "GOAT rules\n<goat_memory>Prefers Rust</goat_memory>";

fn plain() -> Instructions {
    Instructions {
        append_system_prompt: Some("GOAT rules".into()),
        first_message_preamble: None,
    }
}

fn with_memory() -> StartParams {
    StartParams {
        instructions: Some(Instructions {
            append_system_prompt: Some(MEMORY.into()),
            first_message_preamble: None,
        }),
        ..params()
    }
}

fn subagent_deny() -> Value {
    json!({"action": "subagent", "resource": "*", "effect": "deny"})
}

fn last_rule(call: &Value) -> Value {
    call["permissions"]
        .as_array()
        .and_then(|rules| rules.last())
        .cloned()
        .unwrap_or(Value::Null)
}

#[tokio::test]
async fn subagent_deny_holds_on_create_set_config_grant_update_and_resume_when_the_limit_is_zero() {
    let fake = Fake::new().await;
    let sink = RecordingSink::new();
    let limited = StartParams {
        native_subagent_limit: Some(0),
        ..params()
    };
    let session = fake
        .start(limited.clone(), sink.clone(), delay())
        .await
        .unwrap();
    assert_eq!(
        last_rule(&fake.calls_of("session.create")[0]),
        subagent_deny()
    );
    session
        .set_config(settings_mode(RuntimeMode::ApprovalRequired))
        .await
        .unwrap();
    assert_eq!(
        last_rule(fake.calls_of("session.update").last().unwrap()),
        subagent_deny()
    );
    fake.emit("permission.asked", json!({"id": "perm-shell", "sessionID": me(), "action": "shell", "resources": ["*"], "save": ["src/*"]}));
    assert!(
        sink.wait_until(|s| !s.of("session_request_opened").is_empty())
            .await
    );
    session
        .answer_request("perm-shell", answer(RequestOutcome::AcceptForSession))
        .await
        .unwrap();
    let grant = fake.calls_of("session.update").last().cloned().unwrap();
    assert_eq!(last_rule(&grant), subagent_deny());
    assert!(
        grant["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["resource"] == "src/*" && r["effect"] == "allow")
    );
    session.shutdown().await;

    let resume_fake = Fake::new().await;
    let resumed = resume_fake
        .start(
            StartParams {
                resume: Some("session-v2".into()),
                ..limited
            },
            RecordingSink::new(),
            delay(),
        )
        .await
        .unwrap();
    assert_eq!(
        last_rule(&resume_fake.calls_of("session.update")[0]),
        subagent_deny()
    );
    resumed.shutdown().await;

    for limit in [None, Some(2)] {
        let allowed_fake = Fake::new().await;
        let allowed = allowed_fake
            .start(
                StartParams {
                    native_subagent_limit: limit,
                    ..params()
                },
                RecordingSink::new(),
                delay(),
            )
            .await
            .unwrap();
        let create = allowed_fake.calls_of("session.create")[0].clone();
        assert!(
            !create["permissions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["action"] == "subagent" && r["effect"] == "deny"),
            "{limit:?}"
        );
        allowed.shutdown().await;
    }
}

#[tokio::test]
async fn shutdown_bounds_hanging_interrupt_and_mcp_removals_so_close_runs_within_the_grace() {
    let fake = Fake::new().await;
    let sink = RecordingSink::new();
    let external = |name: &str, provider: &str| ResolvedExternalMcpServer {
        name: name.into(),
        provider_name: provider.into(),
        transport: ExternalMcpTransport::Http {
            url: format!("https://{name}.invalid/mcp"),
            headers: BTreeMap::new(),
        },
    };
    let start = StartParams {
        external_mcp_servers: vec![external("ext1", "ext1_goat"), external("ext2", "ext2_goat")],
        ..with_mcp(params())
    };
    let session = fake.start(start, sink.clone(), delay()).await.unwrap();
    assert_eq!(
        status(&session.start_turn(input("i1", "hold"), settings()).await),
        "accepted"
    );
    tick().await;
    assert_eq!(fake.count("mcp.add"), 3);
    let before = fake.count("session.interrupt") + fake.count("mcp.remove");
    fake.with(|st| st.hang_pre_close = true);
    let started = Instant::now();
    session.shutdown().await;
    let elapsed = started.elapsed();
    assert!(fake.count("close") >= 1, "close must still run");
    assert!(
        elapsed < Duration::from_millis(2_800),
        "shutdown took {elapsed:?}"
    );
    assert_eq!(
        fake.count("session.interrupt") + fake.count("mcp.remove") - before,
        4,
        "interrupt, the GOAT removal and both external removals all ran"
    );
    assert!(
        sink.logs()
            .iter()
            .any(|(_, m)| m == "OpenCode 2 pre-close shutdown cleanup timed out")
    );
}

#[tokio::test]
async fn never_caches_grants_for_action_mcp_when_the_tracked_tool_is_a_non_cacheable_goat_tool() {
    let fake = Fake::new().await;
    let sink = RecordingSink::new();
    let start = StartParams {
        thread_id: "thread-w10".into(),
        settings: settings_mode(RuntimeMode::ApprovalRequired),
        ..with_mcp(params())
    };
    let session = fake.start(start, sink.clone(), delay()).await.unwrap();
    assert_eq!(
        status(
            &session
                .start_turn(
                    input("i1", "run tool"),
                    settings_mode(RuntimeMode::ApprovalRequired)
                )
                .await
        ),
        "accepted"
    );
    tick().await;
    let goat = "goat-thread-w10";
    let cases = [
        (
            1,
            format!("{goat}_goat_call"),
            RequestOutcome::AcceptForSession,
        ),
        (
            2,
            format!("{goat}_goat_screen_run"),
            RequestOutcome::AcceptAlways,
        ),
        (
            3,
            "goat.goat_run".to_owned(),
            RequestOutcome::AcceptForSession,
        ),
        (
            4,
            "goat/goat_code_run".to_owned(),
            RequestOutcome::AcceptAlways,
        ),
    ];
    for (index, tool, outcome) in cases {
        let tool_id = format!("tool-{index}");
        let perm = format!("perm-{index}");
        fake.emit(
            "session.tool.input.started",
            json!({"sessionID": me(), "assistantMessageID": "m1", "id": tool_id, "name": tool}),
        );
        fake.emit("permission.asked", json!({"id": perm, "sessionID": me(), "action": "mcp", "resources": ["*"], "save": ["*"], "source": {"type": "tool", "id": tool_id, "messageID": "m1"}}));
        assert!(
            sink.wait_until(|s| s
                .count(|e| e["type"] == "request_opened" && e["key"] == perm.as_str())
                == 1)
                .await
        );
        let before = fake.count("session.update");
        session
            .answer_request(&perm, answer(outcome))
            .await
            .unwrap();
        assert_eq!(
            fake.count("session.update"),
            before,
            "{tool} must never persist a session grant"
        );
        let reply = fake.calls_of("permission.reply").last().cloned().unwrap();
        assert_eq!(
            (reply["requestID"].clone(), reply["decision"].clone()),
            (json!(perm), json!("once"))
        );
    }
    session.shutdown().await;
}

fn entry_puts(fake: &Fake) -> Vec<Value> {
    fake.calls_of("session.instructions.entry.put")
}

#[tokio::test]
async fn withdraw_memory_rewrites_the_goat_entry_with_the_replacement_or_clears_it() {
    let fake = Fake::new().await;
    let session = fake
        .start(with_memory(), RecordingSink::new(), delay())
        .await
        .unwrap();
    let at_start = entry_puts(&fake).len();
    session.withdraw_memory(Some(plain())).await.unwrap();
    assert_eq!(
        entry_puts(&fake)[at_start..],
        [json!({"sessionID": me(), "key": "goat", "value": "GOAT rules"})]
    );
    session.withdraw_memory(None).await.unwrap();
    assert_eq!(
        entry_puts(&fake).last().unwrap(),
        &json!({"sessionID": me(), "key": "goat", "value": ""})
    );
    let before_turn = entry_puts(&fake).len();
    assert_eq!(
        status(&session.start_turn(input("i", "hello"), settings()).await),
        "accepted"
    );
    assert!(
        entry_puts(&fake)[before_turn..]
            .iter()
            .all(|put| !put["value"].as_str().unwrap().contains("goat_memory"))
    );
    session.shutdown().await;
}

#[tokio::test]
async fn the_goat_entry_is_written_when_a_session_starts_or_resumes_memory_free_without_memory() {
    let resume = |instructions: Option<Instructions>| StartParams {
        resume: Some("native-1".into()),
        instructions,
        ..params()
    };
    for (start, value) in [
        (
            StartParams {
                instructions: None,
                ..params()
            },
            "",
        ),
        (resume(None), ""),
        (resume(Some(plain())), "GOAT rules"),
        (with_memory(), MEMORY),
    ] {
        let fake = Fake::new().await;
        let resumed = start.resume.clone();
        let session = fake
            .start(start, RecordingSink::new(), delay())
            .await
            .unwrap();
        let id = resumed.unwrap_or_else(|| me().to_owned());
        assert_eq!(
            entry_puts(&fake),
            [json!({"sessionID": id, "key": "goat", "value": value})]
        );
        session.shutdown().await;
    }
}

/// Makes the fake server fail one way.
type Failure = Box<dyn Fn(&Fake)>;

/// Ways a server without the instructions entry endpoint answers.
fn missing_endpoint() -> Vec<(&'static str, Failure)> {
    vec![
        (
            "a 404 page that is not JSON",
            Box::new(|fake: &Fake| fake.with(|st| st.instructions_missing = true)),
        ),
        (
            "an undeclared 405",
            Box::new(|fake: &Fake| fake.with(|st| st.instructions_error = Some((405, json!({}))))),
        ),
        (
            "an undeclared 501",
            Box::new(|fake: &Fake| fake.with(|st| st.instructions_error = Some((501, json!({}))))),
        ),
        (
            "a JSON 404 without an OpenCode error tag",
            Box::new(|fake: &Fake| {
                fake.with(|st| st.instructions_error = Some((404, json!({"message": "Not Found"}))))
            }),
        ),
    ]
}

#[tokio::test]
async fn a_session_without_instructions_starts_on_a_server_without_the_instructions_entry_endpoint()
{
    for (what, fail) in missing_endpoint() {
        for start in [
            StartParams {
                instructions: None,
                ..params()
            },
            StartParams {
                resume: Some("native-1".into()),
                instructions: None,
                ..params()
            },
        ] {
            let fake = Fake::new().await;
            fail(&fake);
            let session = fake
                .start(start, RecordingSink::new(), delay())
                .await
                .unwrap_or_else(|error| panic!("{what}: the start failed: {error}"));
            session.shutdown().await;
        }
    }
}

#[tokio::test]
async fn the_start_still_fails_closed_with_instructions_or_another_write_failure() {
    let mut cases: Vec<(String, StartParams, Failure)> = Vec::new();
    for (what, fail) in missing_endpoint() {
        cases.push((format!("memory, {what}"), with_memory(), fail));
    }
    for (what, fail) in missing_endpoint() {
        cases.push((
            format!("memory-free instructions, {what}"),
            StartParams {
                instructions: Some(plain()),
                ..params()
            },
            fail,
        ));
    }
    cases.push((
        "no instructions, a server failure".into(),
        StartParams {
            instructions: None,
            ..params()
        },
        Box::new(|fake: &Fake| fake.with(|st| st.instructions_error = Some((500, json!({}))))),
    ));
    cases.push((
        "no instructions, a tagged OpenCode error".into(),
        StartParams {
            instructions: None,
            ..params()
        },
        Box::new(|fake: &Fake| {
            fake.with(|st| {
                st.instructions_error = Some((
                    404,
                    json!({"_tag": "SessionNotFoundError", "message": "session not found"}),
                ))
            })
        }),
    ));
    for (what, start, fail) in cases {
        let fake = Fake::new().await;
        fail(&fake);
        let error = fake
            .start(start, RecordingSink::new(), delay())
            .await
            .err()
            .unwrap_or_else(|| panic!("{what}: started"));
        assert!(
            matches!(&error, goat2_engine_api::EngineError::StartFailed(m) if m == "OpenCode 2 could not write GOAT's instructions"),
            "{what}: {error}"
        );
        assert!(fake.count("close") >= 1, "{what}");
    }
}

#[tokio::test]
async fn the_replacement_is_written_after_an_entry_write_already_in_flight() {
    let fake = Fake::new().await;
    let session = Arc::new(
        fake.start(with_memory(), RecordingSink::new(), delay())
            .await
            .unwrap(),
    );
    let at_start = entry_puts(&fake).len();
    let held = fake.hold("instructions");
    let turn = tokio::spawn({
        let session = session.clone();
        async move { session.start_turn(input("i", "hello"), settings()).await }
    });
    held.reached().await;
    let withdrawn = tokio::spawn({
        let session = session.clone();
        async move { session.withdraw_memory(Some(plain())).await }
    });
    tick().await;
    assert_eq!(
        entry_puts(&fake).len(),
        at_start + 1,
        "the withdrawal waits for the write in flight"
    );
    held.release();
    withdrawn.await.unwrap().unwrap();
    assert_eq!(status(&turn.await.unwrap()), "accepted");
    let values: Vec<Value> = entry_puts(&fake)
        .iter()
        .map(|put| put["value"].clone())
        .collect();
    assert_eq!(
        values[values.len() - 2..],
        [json!(MEMORY), json!("GOAT rules")],
        "the replacement lands last"
    );
    session.shutdown().await;
}

/// The waits a [listed] timer saw, each with the gate that ends it.
pub(super) type Waits = Arc<Mutex<Vec<(Duration, Signal)>>>;

/// A timer whose waits are listed and resolved by the test.
pub(super) fn listed() -> (Delay, Waits) {
    let waits: Waits = Arc::default();
    let recorded = waits.clone();
    let timer: Delay = Arc::new(move |duration, signal: Signal| {
        let gate = Signal::new();
        recorded.lock().unwrap().push((duration, gate.clone()));
        Box::pin(async move {
            tokio::select! {
                _ = gate.cancelled() => Ok(()),
                _ = signal.cancelled() => Err(Cancelled),
            }
        })
    });
    (timer, waits)
}

#[tokio::test]
async fn the_entry_write_is_bounded_at_10_seconds_and_answers_an_error() {
    let fake = Fake::new().await;
    let (timer, waits) = listed();
    let session = Arc::new(
        fake.start(with_memory(), RecordingSink::new(), timer)
            .await
            .unwrap(),
    );
    let held = fake.hold("instructions");
    let withdrawn = tokio::spawn({
        let session = session.clone();
        async move { session.withdraw_memory(Some(plain())).await }
    });
    held.reached().await;
    let bound = waits
        .lock()
        .unwrap()
        .iter()
        .find(|(d, _)| *d == Duration::from_secs(10))
        .map(|(_, gate)| gate.clone());
    bound.expect("bounded at 10 s").abort();
    let error = withdrawn.await.unwrap().unwrap_err();
    assert!(
        matches!(&error, goat2_engine_api::EngineError::Transport(m) if m == "OpenCode 2 did not replace GOAT's instructions within 10 s"),
        "{error}"
    );
    held.release();
    session.shutdown().await;
}

/// The last matching rule wins, as in the server.
#[cfg(unix)]
fn opens(call: &Value, folder: &str) -> String {
    let asked = format!("{folder}/*");
    let rules = call["permissions"].as_array().unwrap();
    let last = rules.iter().rfind(|rule| {
        let resource = rule["resource"].as_str().unwrap();
        let starts = resource.strip_suffix("**");
        ["external_directory", "*"].contains(&rule["action"].as_str().unwrap())
            && (resource == "*" || starts.is_some_and(|start| asked.starts_with(start)))
    });
    last.unwrap()["effect"].as_str().unwrap().to_owned()
}

#[cfg(unix)]
#[tokio::test]
async fn the_folders_of_a_thread_stay_open_on_create_in_every_mode_and_on_resume() {
    let fake = Fake::new().await;
    let start = StartParams {
        settings: settings_mode(RuntimeMode::ApprovalRequired),
        additional_workspace_roots: vec!["/work/extra".into()],
        ..params()
    };
    let session = fake
        .start(start.clone(), RecordingSink::new(), delay())
        .await
        .unwrap();
    for mode in [
        RuntimeMode::Auto,
        RuntimeMode::FullAccess,
        RuntimeMode::ApprovalRequired,
    ] {
        session.set_config(settings_mode(mode)).await.unwrap();
    }
    session.shutdown().await;
    let resumed = StartParams {
        resume: Some(me().into()),
        additional_workspace_roots: vec!["/work/new".into()],
        ..start
    };
    let session = fake
        .start(resumed, RecordingSink::new(), delay())
        .await
        .unwrap();
    session.shutdown().await;
    let created = &fake.calls_of("session.create")[0];
    let updates = fake.calls_of("session.update");
    let (last, live) = updates.split_last().unwrap();
    assert_eq!(live.len(), 3);
    for call in live.iter().chain([created]) {
        assert_eq!(opens(call, "/work/extra"), "allow", "{call}");
        assert_eq!(opens(call, "/work/extra/deep"), "allow", "{call}");
    }
    assert_eq!(opens(created, "/work/other"), "ask");
    assert_eq!(opens(&live[2], "/work/other"), "ask");
    assert_eq!(opens(last, "/work/new"), "allow");
    assert_eq!(opens(last, "/work/extra"), "ask");
}
