use goat2_contracts::{
    EngineConfig, EngineDriver, EngineRef, EngineTurnRef, ModelSelection, NativeRefStrength,
    ProviderInstanceId, RuntimeMode, ThreadId, TurnItemBody, TurnItemStatus,
};
use goat2_engine_acp::agents::antigravity::{
    Antigravity, AntigravityInstallation, AntigravityLaunch,
};
use goat2_engine_acp::agents::antigravity_auth::AntigravityProfile;
use goat2_engine_acp::{
    AcpEngineFactory, IdleTurnSettlement, McpBridgeCommand, SubagentIdleWatch,
    TranscriptSettlementPolicy,
};
use goat2_engine_api::{
    AccountErrorCode, EngineError, EngineEvent, EngineFactory, EngineHandle, EngineInput,
    EngineInputKind, LaunchSpec, McpEndpoint, NativeForkSpec, ProviderTarget, SessionSpec,
    SteerResult, TurnOutcome, TurnSettings, TurnStartResult,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

#[path = "support/scripted_agent.rs"]
mod sa;

const SESSION_ID: &str = "5d2c7b1a-3e4f-4a6b-9c8d-1e2f3a4b5c6d";
const CHILD: &str = "c3d4e5f6-a7b8-4c9d-8e0f-2a3b4c5d6e7f";
const QUOTA_NOTICE: &str = "⚠ Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 2h53m16s.";

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}
fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}
fn low() -> ModelSelection {
    ModelSelection {
        instance_id: "agent".into(),
        model: "gemini-test-low".into(),
        options: None,
    }
}
fn input(text: &str) -> Vec<EngineInput> {
    vec![EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: EngineInputKind::Prompt,
        input_id: "i".into(),
        text: text.into(),
        attachments: vec![],
    }]
}
fn factory(flavor: Antigravity) -> AcpEngineFactory {
    let bridge = McpBridgeCommand::new("/goat2-test/bin/goat2-acp-mcp-bridge", [""; 0]);
    AcpEngineFactory::new(Arc::new(flavor)).with_mcp_bridge(bridge)
}

struct Env {
    dir: tempfile::TempDir,
    cwd: PathBuf,
    log: PathBuf,
}

impl Env {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().join("w");
        fs::create_dir_all(&cwd).unwrap();
        let log = dir.path().join("log.jsonl");
        Self { dir, cwd, log }
    }
    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }
    fn cfg(&self) -> EngineConfig {
        let cwd = self.cwd.display().to_string();
        EngineConfig::new(low(), RuntimeMode::FullAccess, cwd)
    }
    fn target(&self, log: &Path, env: &[(&str, &str)]) -> ProviderTarget {
        let mut vars: BTreeMap<String, String> = env
            .iter()
            .map(|(k, v)| ((*k).into(), (*v).into()))
            .collect();
        vars.insert("GOAT_ACP_ANTIGRAVITY".into(), "1".into());
        vars.insert(
            "GOAT_ACP_REQUEST_LOG_PATH".into(),
            log.display().to_string(),
        );
        let launch = LaunchSpec {
            binary: Some(sa::MOCK.into()),
            args: vec![],
            env: vars,
        };
        ProviderTarget {
            instance_id: ProviderInstanceId::new("test"),
            launch: Some(launch),
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        }
    }
    async fn start_raw(
        &self,
        f: &AcpEngineFactory,
        log: &Path,
        extra: &[(&str, &str)],
        steps: &[Value],
        resume: Option<&str>,
    ) -> EngineHandle {
        let script = self.path("script.jsonl");
        let body: Vec<_> = steps.iter().map(ToString::to_string).collect();
        fs::write(&script, body.join("\n")).unwrap();
        let mut env = extra.to_vec();
        env.push(("GOAT_ACP_SCRIPT", script.to_str().unwrap()));
        let mcp = McpEndpoint {
            url: "http://127.0.0.1:9/mcp".into(),
            bearer_token: "fake".into(),
        };
        let mut s = SessionSpec::new("t".into(), self.cfg(), mcp);
        s.instance = Some(self.target(log, &env));
        let d = EngineDriver::Antigravity;
        s.resume = resume.map(|id| EngineRef {
            driver: d,
            id: id.into(),
        });
        f.start(s).await.expect("start")
    }
    async fn start(
        &self,
        f: &AcpEngineFactory,
        env: &[(&str, &str)],
        steps: &[Value],
    ) -> EngineHandle {
        self.start_raw(f, &self.log, env, steps, None).await
    }
    async fn run(
        &self,
        f: &AcpEngineFactory,
        env: &[(&str, &str)],
        steps: &[Value],
        prompt: &str,
    ) -> (EngineHandle, String, Vec<EngineEvent>, TurnOutcome) {
        let mut h = self.start(f, env, steps).await;
        let tid = accepted(&h, prompt).await;
        let (ev, out) = sa::rest(&mut h).await;
        (h, tid, ev, out)
    }
    fn fork_spec(&self, ver: &str, known: Option<&str>, turn: Option<&str>) -> NativeForkSpec {
        let mut vars = vec![
            ("GOAT_ACP_SESSION_FORK", "1"),
            ("GOAT_ACP_AGENT_VERSION", ver),
        ];
        if let Some(k) = known {
            vars.push(("GOAT_ACP_FORK_KNOWN_MESSAGES", k));
        }
        let d = EngineDriver::Antigravity;
        let source = EngineRef {
            driver: d.clone(),
            id: SESSION_ID.into(),
        };
        let source_turn = turn.map(|id| EngineTurnRef {
            driver: d,
            id: id.into(),
        });
        NativeForkSpec {
            request_id: "fork-1".into(),
            source,
            source_turn,
            target_thread_id: ThreadId::new("goat-fork-target"),
            target_engine: self.cfg(),
            target_instance: self.target(&self.log, &vars),
        }
    }
    fn forks(&self) -> Vec<Value> {
        let raw = fs::read_to_string(&self.log).unwrap_or_default();
        raw.lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter(|m| m["method"] == "session/fork")
            .map(|m| m["params"].clone())
            .collect()
    }
}

async fn accepted(h: &EngineHandle, text: &str) -> String {
    let ts = TurnSettings::new(low(), RuntimeMode::FullAccess);
    match h.session.start_turn(input(text), &ts).await {
        TurnStartResult::Accepted { turn_id } => turn_id,
        other => panic!("expected accepted turn: {other:?}"),
    }
}

async fn recv_until(
    h: &mut EngineHandle,
    out: &mut Vec<EngineEvent>,
    within: Duration,
    closed: bool,
    mut pred: impl FnMut(&EngineEvent) -> bool,
) -> bool {
    tokio::time::timeout(within, async {
        while let Some(e) = h.events.recv().await {
            let hit = pred(&e);
            out.push(e);
            if hit {
                return true;
            }
        }
        closed
    })
    .await
    .unwrap_or(false)
}

async fn poll_until(within: Duration, step_ms: u64, what: &str, mut cond: impl FnMut() -> bool) {
    tokio::time::timeout(within, async {
        while !cond() {
            // discipline-allow: test-fixed-sleep poll step of a wait bounded by the timeout above
            tokio::time::sleep(ms(step_ms)).await;
        }
    })
    .await
    .expect(what);
}

fn assert_failed(out: &TurnOutcome, needle: &str) {
    assert!(
        matches!(out, TurnOutcome::Failed { reason } if reason.contains(needle)),
        "{out:?}"
    );
}
fn assert_unsupported(res: Result<EngineRef, EngineError>) {
    assert!(matches!(res, Err(EngineError::Unsupported(_))), "{res:?}");
}
fn usage_limits(ev: &[EngineEvent]) -> Vec<(&str, Option<&str>)> {
    ev.iter()
        .filter_map(|e| match e {
            EngineEvent::UsageLimited {
                message, reset_at, ..
            } => Some((message.as_str(), reset_at.as_deref())),
            _ => None,
        })
        .collect()
}

fn bg_cmd(ack: &str) -> Value {
    json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "bg-1", "title": "Run run_command",
        "kind": "execute", "status": "completed",
        "rawInput": {"CommandLine": "cargo test", "WaitMsBeforeAsync": 10000}, "rawOutput": ack}})
}
fn msg(text: &str) -> Value {
    json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}}})
}
fn said(id: &str, text: &str) -> Value {
    json!({"update": {"sessionUpdate": "agent_message_chunk", "messageId": id, "content": {"type": "text", "text": text}}})
}
fn end_turn() -> Value {
    json!({"respond": {"stopReason": "end_turn"}})
}

#[tokio::test]
async fn a_background_command_that_outlives_its_run_keeps_the_agent_process() {
    let env = Env::new();
    let f = factory(Antigravity::default()).with_background_command_hold(secs(3));
    let steps = [
        bg_cmd("Command is still running in the background."),
        msg("Started the checks."),
        end_turn(),
    ];
    let (h, _, _, out) = env.run(&f, &[], &steps, "run the checks").await;
    assert_eq!(out, TurnOutcome::Done);
    assert!(h.session.has_pending_background_work());
    poll_until(secs(15), 50, "hold expired", || {
        !h.session.has_pending_background_work()
    })
    .await;
    h.session.shutdown().await;
}

#[tokio::test]
async fn a_follow_up_ends_a_run_held_only_for_its_background_command() {
    let env = Env::new();
    let (responded, release) = (env.path("responded"), env.path("release"));
    let f = factory(Antigravity::default());
    let steps = [
        bg_cmd("Command is still running in the background as task conv-1/task-60."),
        msg("I'll wait for the checks."),
        end_turn(),
        json!({"appendFile": responded.to_str().unwrap(), "lines": [1]}),
        json!({"waitFor": release.to_str().unwrap()}),
        json!({"update": {"sessionUpdate": "user_message_chunk", "content": {"type": "text",
            "text": "Task id \"conv-1/task-60\" finished with result:\nCommand exited with code 0."}}}),
    ];
    let mut h = env.start(&f, &[], &steps).await;
    let tid = accepted(&h, "check and commit").await;
    let mut ev = Vec::new();
    poll_until(secs(10), 10, "marker written", || {
        while let Ok(e) = h.events.try_recv() {
            ev.push(e);
        }
        responded.exists()
    })
    .await;
    let early = recv_until(&mut h, &mut ev, ms(500), false, |e| {
        matches!(e, EngineEvent::TurnFinished { .. })
    })
    .await;
    assert!(!early, "run must stay held for background command");

    let steered = h.session.steer(&tid, input("also update the docs")).await;
    assert!(
        matches!(steered, SteerResult::Declined { .. }),
        "{steered:?}"
    );
    let (more, out) = sa::rest(&mut h).await;
    ev.extend(more);
    assert_eq!(out, TurnOutcome::Done);
    let notices = sa::notices(&ev);
    assert!(
        notices
            .iter()
            .any(|n| n.contains("background command") && n.contains("still running")),
        "{ev:#?}"
    );
    assert!(h.session.has_pending_background_work());

    fs::write(&release, "go").unwrap();
    poll_until(secs(10), 20, "report clears work", || {
        !h.session.has_pending_background_work()
    })
    .await;
    h.session.shutdown().await;
}

#[tokio::test]
async fn a_stopped_subagent_with_a_cut_off_record_releases_its_parent() {
    let env = Env::new();
    let profile = env.path("profile");
    let brain = |id: &str| {
        profile
            .join("antigravity-acp/brain")
            .join(id)
            .join(".system_generated")
    };
    let child_log = brain(CHILD).join("logs/transcript.jsonl");
    let root_log = brain(SESSION_ID).join("logs/transcript.jsonl");
    for p in [&child_log, &root_log] {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
    }
    fs::write(
        &child_log,
        concat!(
            "{\"step_index\":0,\"type\":\"USER_INPUT\",\"status\":\"DONE\",\"content\":\"Audit the diff\"}\n",
            "{\"step_index\":1,\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"content\":\"Reading files.\",\"tool_calls\":[{\"name\":\"view_file\",\"args\":{}}]}\n",
            "{\"step_index\":2,\"type\":\"GENERIC\",\"status\":\"ERR"
        ),
    )
    .unwrap();
    let inst = AntigravityInstallation {
        executable_path: sa::MOCK.into(),
        harness_path: None,
        version: Some("1.5.28".into()),
        managed: false,
    };
    let launch = AntigravityLaunch {
        installation: inst,
        profile: AntigravityProfile::new(&profile, "true".into()),
        runtime_temp_directory: None,
        base_env: Some(Default::default()),
    };
    let idle = IdleTurnSettlement {
        after_schedule: secs(600),
        after_silence: secs(600),
    };
    let transcript = TranscriptSettlementPolicy {
        settle_delay: ms(50),
        poll_interval: ms(100),
        ceiling: secs(10),
    };
    let sub_watch = SubagentIdleWatch {
        poll_interval: ms(100),
        quiet: ms(50),
    };
    let f = factory(Antigravity {
        launch: Some(launch),
        ..Default::default()
    })
    .with_idle_turn_settlement(Some(idle))
    .with_transcript_settlement(Some(transcript))
    .with_subagent_idle_watch(Some(sub_watch));
    let steps = [
        json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "call_inv", "title": "Run invoke_subagent", "kind": "other", "status": "in_progress",
            "rawInput": {"Role": "auditor", "Prompt": "Audit the diff"}}}),
        json!({"update": {"sessionUpdate": "tool_call_update", "toolCallId": "call_inv", "status": "completed",
            "rawOutput": format!("Created the following subagent:\n{{\"conversationId\": \"{CHILD}\"}}")}}),
        json!({"appendFile": root_log.to_str().unwrap(), "lines": [
            {"step_index": 0, "type": "USER_INPUT", "status": "DONE", "content": "audit"},
            {"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE", "content": "Stopped the auditor; done.", "tool_calls": []}
        ]}),
        msg("Stopped the auditor; done."),
        json!({"hang": true}),
    ];
    let mut h = env
        .start(&f, &[("GOAT_ACP_SESSION_ID", SESSION_ID)], &steps)
        .await;
    accepted(&h, "audit").await;
    let mut ev = Vec::new();
    let got_text = recv_until(&mut h, &mut ev, secs(10), false, |e| {
        matches!(e, EngineEvent::TextDelta { .. })
    })
    .await;
    assert!(got_text);

    let sub_status = |e: &EngineEvent| match e {
        EngineEvent::ItemCompleted { item, .. }
            if matches!(item.body, TurnItemBody::Subagent { .. }) =>
        {
            Some(item.status.clone())
        }
        _ => None,
    };
    let ended = recv_until(&mut h, &mut ev, ms(1500), false, |e| {
        matches!(e, EngineEvent::TurnFinished { .. }) || sub_status(e).is_some()
    })
    .await;
    assert!(
        !ended && !ev.iter().any(|e| sub_status(e).is_some()),
        "{ev:#?}"
    );

    let records = brain(SESSION_ID).join("subagents");
    fs::create_dir_all(&records).unwrap();
    let staged = records.join("staged.tmp");
    let killed = json!({"conversationId": CHILD, "state": "SUBAGENT_STATE_KILLED", "subagentDescriptor": {"role": "auditor"}});
    fs::write(&staged, killed.to_string()).unwrap();
    fs::rename(&staged, records.join(format!("{CHILD}.json"))).unwrap();

    let (more, out) = sa::rest(&mut h).await;
    ev.extend(more);
    assert_eq!(out, TurnOutcome::Done);
    assert_eq!(
        ev.iter().find_map(sub_status),
        Some(TurnItemStatus::Cancelled),
        "{ev:#?}"
    );
    h.session.shutdown().await;
}

async fn forkable_turn(env: &Env, ver: &str) -> (AcpEngineFactory, String) {
    let f = factory(Antigravity::default());
    let vars = [
        ("GOAT_ACP_SESSION_ID", SESSION_ID),
        ("GOAT_ACP_SESSION_FORK", "1"),
        ("GOAT_ACP_AGENT_VERSION", ver),
        ("GOAT_ACP_FORK_KNOWN_MESSAGES", "step-2"),
    ];
    let steps = [
        json!({"update": {"sessionUpdate": "agent_thought_chunk", "messageId": "step-1", "content": {"type": "text", "text": "Thinking."}}}),
        said("step-2", "Done."),
        end_turn(),
    ];
    let (h, tid, _, out) = env.run(&f, &vars, &steps, "answer").await;
    assert_eq!(out, TurnOutcome::Done);
    h.session.shutdown().await;
    (f, tid)
}

#[tokio::test]
async fn a_turn_forks_at_its_last_step_message() {
    let env = Env::new();
    let (f, tid) = forkable_turn(&env, "1.5.28").await;
    let caps = f.capabilities();
    assert!(
        caps.threads.can_fork_thread && caps.threads.can_fork_from_turn,
        "{caps:?}"
    );
    assert_eq!(caps.identity.native_turn_ids, NativeRefStrength::Strong);
    let fork = |known, turn| f.fork(env.fork_spec("1.5.28", Some(known), turn));

    let forked = fork("step-2", Some(&tid)).await.expect("fork");
    assert_eq!(forked.id, format!("fork-of-{SESSION_ID}"));
    let sent = env.forks();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0]["sessionId"], SESSION_ID);
    assert_eq!(
        sent[0].pointer("/_meta/jetbrains/air/fork/messageId"),
        Some(&json!("step-2"))
    );

    assert_unsupported(fork("step-2", Some("turn-not-seen")).await);
    assert_eq!(env.forks().len(), 1, "unknown turn writes no fork");

    assert_unsupported(fork("another-step", Some(&tid)).await);
    assert_eq!(env.forks().len(), 2);

    let whole = fork("step-2", None).await.expect("whole fork");
    assert_eq!(whole.id, format!("fork-of-{SESSION_ID}"));
    let sent = env.forks();
    assert!(
        sent.len() == 3 && sent[2].pointer("/_meta/jetbrains/air/fork").is_none(),
        "{sent:?}"
    );
}

#[tokio::test]
async fn an_older_agent_forks_whole_sessions_only() {
    let env = Env::new();
    let (f, tid) = forkable_turn(&env, "1.5.27").await;
    let caps = f.capabilities();
    assert!(caps.threads.can_fork_thread && !caps.threads.can_fork_from_turn);
    assert_unsupported(f.fork(env.fork_spec("1.5.27", None, Some(&tid))).await);
    assert!(env.forks().is_empty());
}

#[tokio::test]
async fn corrupted_thinking_signature_retires_session_and_opens_fresh_session_on_next_start() {
    let env = Env::new();
    let f = factory(Antigravity::default());
    let err = json!({"error": {"code": -32603, "message": "Invalid thought signature in conversation history (thinking signature mismatch)"}});
    let sid = [("GOAT_ACP_SESSION_ID", SESSION_ID)];
    let (mut h, _, mut ev, out) = env.run(&f, &sid, &[err], "continue").await;
    assert_failed(&out, "corrupted thinking signature");
    let exited = recv_until(&mut h, &mut ev, secs(10), false, |e| {
        matches!(e, EngineEvent::Exited { .. })
    })
    .await;
    assert!(exited);

    // Retired SESSION_ID must skip session/resume and open a fresh session/new.
    let log2 = env.path("log2.jsonl");
    let fresh = [("GOAT_ACP_SESSION_ID", "fresh-session-2")];
    let h2 = env
        .start_raw(&f, &log2, &fresh, &[end_turn()], Some(SESSION_ID))
        .await;
    assert_eq!(h2.engine_ref.id, "fresh-session-2");
    let raw = fs::read_to_string(&log2).unwrap_or_default();
    assert!(
        raw.contains("\"session/new\"")
            && !raw.contains("\"session/resume\"")
            && !raw.contains("\"session/load\""),
        "{raw}"
    );
    h2.session.shutdown().await;
}

#[tokio::test]
async fn quota_exhausted_emits_usage_limited_without_restarting_process() {
    let env = Env::new();
    let f = factory(Antigravity::default());
    let ts = "2026-12-13T08:00:00Z";
    let err = json!({"error": {"code": -32603, "message": "RESOURCE_EXHAUSTED: model quota reached",
        "data": {"details": [{"quotaResetTimeStamp": ts}]}}});
    let sid = [("GOAT_ACP_SESSION_ID", SESSION_ID)];
    let (mut h, _, mut ev, out) = env.run(&f, &sid, &[err], "run").await;
    assert_failed(&out, ts);
    let limits = usage_limits(&ev);
    assert!(
        matches!(limits.as_slice(), [(m, Some(t))] if m.contains("quota") && *t == ts),
        "{ev:#?}"
    );
    let exited = recv_until(&mut h, &mut ev, ms(250), true, |e| {
        matches!(e, EngineEvent::Exited { .. })
    })
    .await;
    assert!(!exited, "quota error must not terminate process");
    h.session.shutdown().await;
}

async fn ended_normally(updates: &[Value]) -> (TurnOutcome, Vec<EngineEvent>) {
    let env = Env::new();
    let mut steps = updates.to_vec();
    steps.push(end_turn());
    let f = factory(Antigravity::default());
    let sid = [("GOAT_ACP_SESSION_ID", SESSION_ID)];
    let (h, _, ev, out) = env.run(&f, &sid, &steps, "run").await;
    h.session.shutdown().await;
    (out, ev)
}

#[tokio::test]
async fn a_quota_notice_as_the_answer_is_a_usage_limit_with_its_reset() {
    let tool = json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "call_1", "title": "ls", "kind": "execute", "status": "completed"}});
    let step = |s: &str| vec![said("step-1", &format!("\n{s}\n"))];
    let cases = [
        step(QUOTA_NOTICE),
        vec![
            said("step-1", "I will look at the files."),
            tool,
            said(
                "step-2",
                "\n⚠ Individual quota reached. Please upgrade your ",
            ),
            said(
                "step-2",
                "subscription to increase your limits. Resets in 2h53m16s.\n",
            ),
        ],
        vec![
            said("step-1", "I will look at the files."),
            said("step-2", &format!("\n{QUOTA_NOTICE}\n")),
        ],
        step("⚠ Third-party quota reached. Resets in 2h53m16s."),
        step("⚠ 5-hour usage limit reached. Resets in 2h53m16s."),
        step(
            "⚠ agent executor error: generating and executing: Error 429, Message: Individual quota reached. Resets in 2h53m16s., Status: RESOURCE_EXHAUSTED, Details: []",
        ),
    ];
    let wait = 1000 * (2 * 3600 + 53 * 60 + 16);
    for updates in cases {
        let earliest = goat2_engine_api::now_ms() + wait;
        let (out, ev) = ended_normally(&updates).await;
        let latest = goat2_engine_api::now_ms() + wait;
        assert_failed(&out, "quota");
        // Host drops UsageLimited emitted after TurnFinished.
        let pos = |p: fn(&EngineEvent) -> bool| ev.iter().position(p);
        let lim_at = pos(|e| matches!(e, EngineEvent::UsageLimited { .. }));
        let end_at = pos(|e| matches!(e, EngineEvent::TurnFinished { .. }));
        assert!(lim_at < end_at, "{ev:#?}");
        let limits = usage_limits(&ev);
        let [(_, Some(reset_at))] = limits.as_slice() else {
            panic!("one limit: {ev:#?}");
        };
        let reset_ms = goat2_engine_api::parse_rfc3339_ms(reset_at).unwrap();
        assert!((earliest..=latest).contains(&reset_ms), "{reset_at}");
        let sigs: Vec<_> = ev
            .iter()
            .filter_map(|e| match e {
                EngineEvent::AccountSignal { signal } => Some((signal.code, signal.reset_at_ms)),
                _ => None,
            })
            .collect();
        assert_eq!(sigs, [(Some(AccountErrorCode::UsageLimit), Some(reset_ms))]);
    }
}

#[tokio::test]
async fn an_answer_that_quotes_the_quota_notice_stays_completed() {
    for text in [
        format!("The log ends with this line:\n\n{QUOTA_NOTICE}"),
        format!("{QUOTA_NOTICE}\n\nThat is the message agy shows when the quota ends."),
        format!("`{QUOTA_NOTICE}`"),
        "Individual quota reached. is the text to search for.".into(),
        QUOTA_NOTICE.into(),
        "⚠ agent executor error: Error 429, Message: Quota reached., Status: RESOURCE_EXHAUSTED"
            .into(),
        "\n⚠ Agent execution terminated due to error.\n".into(),
    ] {
        let (out, ev) = ended_normally(&[said("step-1", &text)]).await;
        assert_eq!(out, TurnOutcome::Done, "{text}");
        let has_sig = ev.iter().any(|e| {
            matches!(
                e,
                EngineEvent::UsageLimited { .. } | EngineEvent::AccountSignal { .. }
            )
        });
        assert!(!has_sig, "{text}: {ev:#?}");
    }
}
