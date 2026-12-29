#![cfg(unix)]

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    EngineConfig, EngineDriver, EngineRef, ModelSelection, ProviderInstanceId, RequestKind,
    RequestOutcome, RuntimeMode, ThreadId, TurnItemBody, TurnItemStatus,
};
use goat2_engine_acp::flavor::{AgentEnv, PromptError, PromptOutcomeCheck, SubagentUpdate};
use goat2_engine_acp::items::ToolState;
use goat2_engine_acp::{AcpEngineFactory, AcpFlavor, LaunchCommand, McpBridgeCommand};
use goat2_engine_api::{
    AccountErrorCode, EngineError, EngineEvent, EngineFactory, EngineHandle, EngineInput,
    EngineInputKind, Instructions, McpEndpoint, SessionSpec, TurnOutcome, TurnSettings,
    TurnStartResult,
};
use serde_json::{Value, json};

#[path = "support/scripted_agent.rs"]
mod sa;
#[path = "support/script.rs"]
mod script;

const AGENT_NAME: &str = "agent-named-by-itself";

#[derive(Default)]
struct TestFlavor {
    program: Option<PathBuf>,
    env: Vec<(String, String)>,
    hidden_failure: Option<String>,
    reads_sign_in: bool,
    reads_failures: bool,
}

struct Reported(String);
impl PromptOutcomeCheck for Reported {
    fn check(self: Box<Self>, _: &Value) -> Option<String> {
        Some(self.0)
    }
}

impl AcpFlavor for TestFlavor {
    fn driver(&self) -> &str {
        "acpRegistry"
    }
    fn engine_driver(&self) -> EngineDriver {
        EngineDriver::AcpRegistry {
            agent_id: "mock".into(),
        }
    }
    fn launch(&self, _: &SessionSpec) -> Result<LaunchCommand, EngineError> {
        let prog = self.program.clone().unwrap_or_else(|| sa::MOCK.into());
        let mut cmd = LaunchCommand::new(prog, [""; 0]);
        cmd.env = self.env.clone();
        Ok(cmd)
    }
    fn extract_subagent(&self, tool: &ToolState) -> Option<SubagentUpdate> {
        let child = tool.raw_input.as_ref()?.get("child")?.as_str()?.to_owned();
        let status = if tool.status.as_deref() == Some("completed") {
            TurnItemStatus::Completed
        } else {
            TurnItemStatus::Running
        };
        Some(SubagentUpdate {
            native_task_id: tool.tool_call_id.clone(),
            child_session_id: Some(child),
            prompt: "look around".into(),
            title: Some("scout".into()),
            model: None,
            status,
            result: None,
        })
    }
    fn watch_prompt_outcome(&self, _: &str, _: &AgentEnv) -> Option<Box<dyn PromptOutcomeCheck>> {
        Some(Box::new(Reported(self.hidden_failure.clone()?)))
    }
    fn is_prompt_auth_error(&self, err: &PromptError) -> Option<String> {
        let hit = self.reads_sign_in && err.message.contains("please sign in");
        hit.then(|| "Sign in to Mock to continue.".into())
    }
    fn reads_account_failures(&self) -> bool {
        self.reads_failures
    }
}

fn sel() -> ModelSelection {
    ModelSelection {
        instance_id: ProviderInstanceId::new("mock"),
        model: "mock-default".into(),
        options: None,
    }
}
fn spec(cwd: &Path, mode: RuntimeMode, roots: &[&Path]) -> SessionSpec {
    let mut cfg = EngineConfig::new(sel(), mode, cwd.display().to_string());
    let extra: Vec<_> = roots.iter().map(|r| r.display().to_string()).collect();
    cfg.additional_workspace_roots = (!extra.is_empty()).then_some(extra);
    let mcp = McpEndpoint {
        url: "http://127.0.0.1:9/mcp".into(),
        bearer_token: "test-token".into(),
    };
    SessionSpec::new(ThreadId::new("thread-1"), cfg, mcp)
}
async fn try_start(flavor: TestFlavor, s: SessionSpec) -> Result<EngineHandle, EngineError> {
    let bridge = McpBridgeCommand::new("/goat2-test/bin/goat2-acp-mcp-bridge", [""; 0]);
    AcpEngineFactory::new(Arc::new(flavor))
        .with_mcp_bridge(bridge)
        .start(s)
        .await
}
async fn send(h: &EngineHandle, text: &str, mode: RuntimeMode) {
    let input = EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: EngineInputKind::Prompt,
        input_id: "in-1".into(),
        text: text.into(),
        attachments: vec![],
    };
    let ts = TurnSettings::new(sel(), mode);
    let res = h.session.start_turn(vec![input], &ts).await;
    assert!(matches!(res, TurnStartResult::Accepted { .. }), "{res:?}");
}
fn write_steps(dir: &Path, steps: &[Value]) -> PathBuf {
    let p = dir.join("steps.jsonl");
    let body: Vec<_> = steps.iter().map(Value::to_string).collect();
    fs::write(&p, body.join("\n")).unwrap();
    p
}
fn lines(path: &Path) -> Vec<Value> {
    let raw = fs::read_to_string(path).unwrap_or_default();
    raw.lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}
async fn wait_for_line(path: &Path) -> Value {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(line) = lines(path).pop() {
                return line;
            }
            // discipline-allow: test-fixed-sleep bounded poll for the agent's log line, not a fixed wait
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("answer logged")
}
fn mkdirs<const N: usize>(root: &Path, names: [&str; N]) -> [PathBuf; N] {
    names.map(|n| {
        let p = root.join(n);
        fs::create_dir(&p).unwrap();
        p
    })
}
fn err(code: i64, msg: &str) -> Value {
    json!({"code": code, "message": msg})
}
fn err_data(code: i64, msg: &str, data: Value) -> Value {
    json!({"code": code, "message": msg, "data": data})
}

struct Sigs {
    auth: Vec<String>,
    limits: Vec<(String, Option<String>)>,
    codes: Vec<Option<AccountErrorCode>>,
}
impl Sigs {
    fn from(ev: &[EngineEvent]) -> Self {
        let mut s = Self {
            auth: vec![],
            limits: vec![],
            codes: vec![],
        };
        for e in ev {
            match e {
                EngineEvent::AuthRequired { message, .. } => s.auth.push(message.clone()),
                EngineEvent::UsageLimited {
                    message, reset_at, ..
                } => {
                    s.limits.push((message.clone(), reset_at.clone()));
                }
                EngineEvent::AccountSignal { signal } => s.codes.push(signal.code),
                _ => {}
            }
        }
        s
    }
    fn is_empty(&self) -> bool {
        self.auth.is_empty() && self.limits.is_empty() && self.codes.is_empty()
    }
}

fn logging_agent(dir: &Path, caps: &str) -> (PathBuf, PathBuf) {
    let (log, prog) = (dir.join("requests.jsonl"), dir.join("agent"));
    let load = if caps.contains("resume") {
        "false"
    } else {
        "true"
    };
    let body = format!(
        "#!/bin/sh\nwhile IFS= read -r l; do printf '%s\\n' \"$l\" >> '{log}'; id=$(printf '%s' \"$l\" | sed -n 's/.*\"id\":\\([^,}}]*\\).*/\\1/p'); case \"$l\" in *'\"initialize\"'*) a='{{\"protocolVersion\":1,\"agentCapabilities\":{{\"loadSession\":{load},\"sessionCapabilities\":{caps}}}}}';; *'\"session/new\"'*) a='{{\"sessionId\":\"s-1\",\"modes\":{{\"currentModeId\":\"ask\",\"availableModes\":[{{\"id\":\"ask\",\"name\":\"Ask\"}}]}}}}';; *) a='{{}}';; esac; printf '{{\"jsonrpc\":\"2.0\",\"id\":%s,\"result\":%s}}\\n' \"$id\" \"$a\"; done\n",
        log = log.display(),
    );
    script::write_script(&prog, &body);
    (prog, log)
}

async fn open_logged(
    dir: &Path,
    prog: &Path,
    roots: &[&Path],
    resume: bool,
) -> Result<EngineHandle, EngineError> {
    let mut s = spec(dir, RuntimeMode::FullAccess, roots);
    let driver = EngineDriver::AcpRegistry {
        agent_id: "mock".into(),
    };
    s.resume = resume.then(|| EngineRef {
        driver,
        id: "s-0".into(),
    });
    let f = TestFlavor {
        program: Some(prog.to_path_buf()),
        ..Default::default()
    };
    try_start(f, s).await
}

#[tokio::test]
async fn additional_folders_are_sent_on_new_load_and_resume() {
    for (method, caps, resume) in [
        ("session/new", r#"{"additionalDirectories":{}}"#, false),
        ("session/load", r#"{"additionalDirectories":{}}"#, true),
        (
            "session/resume",
            r#"{"additionalDirectories":{},"resume":{}}"#,
            true,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let [extra] = mkdirs(dir.path(), ["extra"]);
        let (prog, log) = logging_agent(dir.path(), caps);
        let h = open_logged(dir.path(), &prog, &[&extra], resume)
            .await
            .expect("start");
        h.session.shutdown().await;
        let opened = lines(&log)
            .into_iter()
            .find(|l| l["method"] == method)
            .expect(method);
        let want = json!([extra.display().to_string()]);
        assert_eq!(opened["params"]["additionalDirectories"], want, "{method}");
    }
}

#[tokio::test]
async fn additional_folders_are_refused_when_the_agent_does_not_take_them() {
    for caps in ["{}", r#"{"additionalDirectories":null}"#] {
        let dir = tempfile::tempdir().unwrap();
        let [extra] = mkdirs(dir.path(), ["extra"]);
        let (prog, log) = logging_agent(dir.path(), caps);
        let res = open_logged(dir.path(), &prog, &[&extra], false).await;
        let msg = res.expect_err("refuse").to_string();
        assert!(msg.contains("additional workspace folders"), "{msg}");
        assert!(!lines(&log).iter().any(|l| l["method"] == "session/new"));

        open_logged(dir.path(), &prog, &[], false)
            .await
            .expect("start")
            .session
            .shutdown()
            .await;
        let opened = lines(&log)
            .into_iter()
            .find(|l| l["method"] == "session/new")
            .unwrap();
        assert!(opened["params"].get("additionalDirectories").is_none());
    }
}

fn edit_perm(id: &str, path: &Path) -> Value {
    json!({"request": sa::PERMISSION, "params": {
        "sessionId": "$SESSION",
        "toolCall": {"toolCallId": id, "title": id, "kind": "edit", "locations": [{"path": path.display().to_string()}]},
        "options": [{"optionId": "yes", "name": "Allow", "kind": "allow_once"}, {"optionId": "no", "name": "Reject", "kind": "reject_once"}]
    }})
}

async fn start_auto_accept(
    root: &Path,
    cwd: &Path,
    roots: &[&Path],
    steps: &[Value],
) -> EngineHandle {
    let wrapper = root.join("agent");
    let body = format!(
        "#!/bin/sh\n'{}' | while IFS= read -r l; do printf '%s\\n' \"$l\" | sed 's/\"sessionCapabilities\":{{/\"sessionCapabilities\":{{\"additionalDirectories\":{{}}/'; done\n",
        sa::MOCK
    );
    script::write_script(&wrapper, &body);
    let script = write_steps(root, steps).display().to_string();
    let f = TestFlavor {
        program: Some(wrapper),
        env: vec![("GOAT_ACP_SCRIPT".into(), script)],
        ..Default::default()
    };
    let h = try_start(f, spec(cwd, RuntimeMode::AutoAcceptEdits, roots))
        .await
        .expect("start");
    send(&h, "go", RuntimeMode::AutoAcceptEdits).await;
    h
}

#[tokio::test]
async fn auto_accept_edits_covers_additional_folders_but_not_links_out_of_them() {
    let dir = tempfile::tempdir().unwrap();
    let [cwd, extra, outside] = mkdirs(dir.path(), ["cwd", "extra", "outside"]);
    let link = dir.path().join("link");
    symlink(&extra, &link).unwrap();
    symlink(&outside, extra.join("escape")).unwrap();
    let steps = [
        edit_perm("in", &extra.join("a.rs")),
        edit_perm("out", &extra.join("escape/b.rs")),
    ];
    let mut h = start_auto_accept(dir.path(), &cwd, &[&link], &steps).await;
    let mut asked = Vec::new();
    loop {
        match sa::next(&mut h).await {
            EngineEvent::RequestOpened { key, item, .. } => {
                asked.push(item);
                let ans = sa::answer(RequestOutcome::Decline);
                h.session.answer_request(&key, ans).await.unwrap();
            }
            EngineEvent::TurnFinished { .. } => break,
            _ => {}
        }
    }
    h.session.shutdown().await;
    assert!(
        asked.len() == 1 && format!("{asked:?}").contains("escape"),
        "{asked:?}"
    );
}

#[tokio::test]
async fn auto_accept_edits_ends_for_a_folder_replaced_by_a_link() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let [cwd, extra, outside] = mkdirs(&root, ["cwd", "extra", "outside"]);
    let go = root.join("go");
    let steps = [
        edit_perm("before", &extra.join("a.rs")),
        json!({"waitFor": go.display().to_string()}),
        edit_perm("after", &extra.join("a.rs")),
    ];
    let mut h = start_auto_accept(&root, &cwd, &[&extra], &steps).await;
    sa::until(&mut h, |e| match e {
        EngineEvent::TextDelta { text, .. } if text.contains("\"yes\"") => Some(()),
        EngineEvent::RequestOpened { .. } => panic!("edit inside granted folder asked"),
        _ => None,
    })
    .await;
    fs::remove_dir(&extra).unwrap();
    symlink(&outside, &extra).unwrap();
    fs::write(&go, "").unwrap();
    sa::until(&mut h, |e| match e {
        EngineEvent::RequestOpened { .. } => Some(()),
        EngineEvent::TurnFinished { .. } => panic!("edit through replaced link did not ask"),
        _ => None,
    })
    .await;
    h.session.shutdown().await;
}

async fn ask_between_turns(dir: &Path, from: &str, subagent_ends: bool) -> (EngineHandle, PathBuf) {
    let (answer, go) = (dir.join("answer.jsonl"), dir.join("go"));
    let mut req = sa::command_request("c-1", "make test");
    req["sessionId"] = json!(from);
    let mut steps = vec![json!({"update": {
        "sessionUpdate": "tool_call", "toolCallId": "task-1", "title": "Task", "kind": "other",
        "status": "in_progress", "rawInput": {"child": "child-1"}
    }})];
    if subagent_ends {
        steps.push(json!({"update": {"sessionUpdate": "tool_call_update", "toolCallId": "task-1", "status": "completed"}}));
    }
    steps.extend([
        json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Started it."}}}),
        json!({"respond": {"stopReason": "end_turn"}}),
        json!({"waitFor": go.display().to_string()}),
        json!({"request": sa::PERMISSION, "silent": true, "log": answer.display().to_string(), "params": req}),
    ]);
    let env = vec![(
        "GOAT_ACP_SCRIPT".into(),
        write_steps(dir, &steps).display().to_string(),
    )];
    let f = TestFlavor {
        env,
        ..Default::default()
    };
    let mut h = try_start(f, spec(dir, RuntimeMode::ApprovalRequired, &[]))
        .await
        .expect("start");
    send(&h, "go", RuntimeMode::ApprovalRequired).await;
    assert_eq!(sa::rest(&mut h).await.1, TurnOutcome::Done);
    fs::write(&go, "").unwrap();
    (h, answer)
}

#[tokio::test]
async fn a_background_subagent_asks_the_person_between_turns() {
    for (outcome, opt) in [
        (RequestOutcome::Accept, "yes"),
        (RequestOutcome::Decline, "no"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (mut h, answer) = ask_between_turns(dir.path(), "child-1", false).await;
        let key = sa::until(&mut h, |e| match e {
            EngineEvent::SessionRequestOpened {
                key,
                kind,
                summary,
                item,
                ..
            } => {
                assert!(
                    *kind == RequestKind::Approval && summary.contains("make test"),
                    "{summary}"
                );
                let item = item.as_ref().expect("card");
                assert_eq!(item.status, TurnItemStatus::Waiting);
                let TurnItemBody::ApprovalRequest { options, .. } = &item.body else {
                    panic!("ApprovalRequest");
                };
                assert!(options.as_ref().is_some_and(|o| !o.is_empty()));
                Some(key.clone())
            }
            EngineEvent::RequestOpened { .. } => panic!("unexpected turn-scoped request"),
            _ => None,
        })
        .await;
        assert!(lines(&answer).is_empty() && h.session.has_pending_background_work());
        h.session
            .answer_request(&key, sa::answer(outcome))
            .await
            .unwrap();
        let logged = wait_for_line(&answer).await.to_string();
        assert!(
            logged.contains(&format!("\"optionId\":\"{opt}\"")),
            "{logged}"
        );
        h.session.shutdown().await;
    }
}

#[tokio::test]
async fn other_requests_between_turns_are_still_cancelled() {
    for (from, ends) in [("$SESSION", false), ("stranger", false), ("child-1", true)] {
        let dir = tempfile::tempdir().unwrap();
        let (mut h, answer) = ask_between_turns(dir.path(), from, ends).await;
        let logged = wait_for_line(&answer).await.to_string();
        assert!(logged.contains("cancelled"), "{from}: {logged}");
        h.session.shutdown().await;
        while let Ok(e) = h.events.try_recv() {
            assert!(
                !matches!(e, EngineEvent::SessionRequestOpened { .. }),
                "{from}: {e:?}"
            );
        }
    }
}

async fn prompts(messages: &[&str], mut env: Vec<(String, String)>) -> Vec<Vec<String>> {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.jsonl");
    env.push((
        "GOAT_ACP_REQUEST_LOG_PATH".into(),
        log.display().to_string(),
    ));
    let mut s = spec(dir.path(), RuntimeMode::FullAccess, &[]);
    s.instructions = Some(Instructions {
        append_system_prompt: None,
        first_message_preamble: Some("BRIEF".into()),
    });
    let mut h = try_start(
        TestFlavor {
            env,
            ..Default::default()
        },
        s,
    )
    .await
    .expect("start");
    for m in messages {
        send(&h, m, RuntimeMode::FullAccess).await;
        sa::rest(&mut h).await;
    }
    h.session.shutdown().await;
    let mut out = Vec::new();
    for l in lines(&log)
        .into_iter()
        .filter(|l| l["method"] == "session/prompt")
    {
        let blocks = l["params"]["prompt"].as_array().unwrap();
        out.push(
            blocks
                .iter()
                .map(|b| b["text"].as_str().unwrap_or_default().to_owned())
                .collect(),
        );
    }
    out
}

#[tokio::test]
async fn a_leading_path_is_a_message_and_gets_the_instructions() {
    let sec = "<goat_session_instructions>\nBRIEF\n</goat_session_instructions>";
    for m in [
        "/Users/sam/project/src/lib.rs fails to build",
        "/etc/hosts",
        "/ is full",
        "/2 of the tests fail",
        "/lib.rs: what is in it?",
        "//comment",
        " /review is what I ran",
    ] {
        assert_eq!(
            prompts(&[m], vec![]).await,
            [vec![sec.to_owned(), m.to_owned()]]
        );
    }
    for cmd in ["/review", "/plugin:cmd arg", "/goal\nship it", "/a_b-c"] {
        let got = prompts(&[cmd, "hello"], vec![]).await;
        assert_eq!(
            got,
            [
                vec![cmd.to_owned()],
                vec![sec.to_owned(), "hello".to_owned()]
            ]
        );
    }
}

#[tokio::test]
async fn a_picked_tagged_skill_is_sent_as_the_agents_command() {
    let dir = tempfile::tempdir().unwrap();
    let cmd = json!({"update": {"sessionUpdate": "available_commands_update", "availableCommands": [
        {"name": "deploy", "description": "Ship it (project skill)"},
        {"name": "$native", "description": "Own spelling"},
        {"name": "review", "description": "Review"}
    ]}});
    let script = write_steps(dir.path(), &[cmd]).display().to_string();
    let msgs = [
        "hello",
        "$deploy now",
        "$native x",
        "$review x",
        "$deployment x",
    ];
    let sent = prompts(&msgs, vec![("GOAT_ACP_SCRIPT".into(), script)]).await;
    let texts: Vec<&str> = sent.iter().map(|p| p.last().unwrap().as_str()).collect();
    assert_eq!(
        texts,
        [
            "hello",
            "/deploy now",
            "$native x",
            "$review x",
            "$deployment x"
        ]
    );
}

async fn run_turn(flavor: TestFlavor) -> (Vec<EngineEvent>, TurnOutcome) {
    let dir = tempfile::tempdir().unwrap();
    let s = spec(dir.path(), RuntimeMode::FullAccess, &[]);
    let mut h = try_start(flavor, s).await.expect("start");
    send(&h, "go", RuntimeMode::FullAccess).await;
    let res = sa::rest(&mut h).await;
    h.session.shutdown().await;
    res
}
async fn run_hidden(
    text: &str,
    reads_sign_in: bool,
    named: bool,
) -> (Vec<EngineEvent>, TurnOutcome) {
    let env = if named {
        vec![("GOAT_ACP_AGENT_NAME".into(), AGENT_NAME.into())]
    } else {
        Vec::new()
    };
    let f = TestFlavor {
        hidden_failure: Some(text.into()),
        reads_sign_in,
        env,
        ..Default::default()
    };
    run_turn(f).await
}
async fn prompt_error(mut flavor: TestFlavor, error: Value) -> (Vec<EngineEvent>, TurnOutcome) {
    let dir = tempfile::tempdir().unwrap();
    let script = write_steps(dir.path(), &[json!({"error": error})])
        .display()
        .to_string();
    flavor.env = vec![
        ("GOAT_ACP_AGENT_NAME".into(), AGENT_NAME.into()),
        ("GOAT_ACP_SCRIPT".into(), script),
    ];
    run_turn(flavor).await
}

#[tokio::test]
async fn hidden_failures_classify_account_signals_and_redact_secrets() {
    let (ev, out) = run_hidden(
        "Quota exceeded, resets at 2030-01-02T03:04:05Z.",
        false,
        true,
    )
    .await;
    let sig = Sigs::from(&ev);
    assert!(!format!("{ev:?}").contains(AGENT_NAME) && matches!(out, TurnOutcome::Failed { .. }));
    assert!(sig.limits.len() == 1 && sig.limits[0].1.as_deref() == Some("2030-01-02T03:04:05Z"));
    assert!(sig.codes.len() == 1 && sig.codes[0].is_some(), "{ev:?}");

    for (text, reads_sign_in) in [("please sign in again", true), ("Not logged in.", false)] {
        let (ev, out) = run_hidden(text, reads_sign_in, true).await;
        assert!(
            !format!("{ev:?}").contains(AGENT_NAME) && matches!(out, TurnOutcome::Failed { .. })
        );
        assert_eq!(Sigs::from(&ev).auth.len(), 1, "{text}: {ev:?}");
    }

    let (ev, out) = run_hidden(
        "The model stopped, key test-token was refused.",
        false,
        false,
    )
    .await;
    let shown = format!("{out:?} {ev:?}");
    assert!(shown.contains("The model stopped, key [redacted]") && !shown.contains("test-token"));

    for text in [
        "The model stopped early.",
        "tool web_fetch failed: HTTP 401 Unauthorized",
    ] {
        let (ev, out) = run_hidden(text, false, false).await;
        assert_eq!(
            out,
            TurnOutcome::Failed {
                reason: text.into()
            }
        );
        assert!(Sigs::from(&ev).is_empty(), "{text}: {ev:?}");
    }
}

#[tokio::test]
async fn a_prompt_refused_for_the_sign_in_asks_for_it() {
    let cases = [
        err(-32000, "Authentication required"),
        err(-32000, "Authentication required: invalid_grant"),
        err(401, "The request was refused"),
        err(-32603, "Not logged in. Run the login command."),
        err(-32603, "Not logged in. Verify your account."),
        err(401, "Unauthorized: check your plan limit"),
        err(-32603, "Could not refresh the session: invalid_grant"),
        err_data(
            -32603,
            "Not logged in.",
            json!({"hint": "Sign in with the CLI tool"}),
        ),
    ];
    for e in cases {
        let msg = e["message"].as_str().unwrap();
        let (ev, out) = prompt_error(TestFlavor::default(), e.clone()).await;
        let sig = Sigs::from(&ev);
        assert_eq!(
            sig.auth,
            ["Sign in to the agent to continue."],
            "{e}: {ev:?}"
        );
        assert!(sig.limits.is_empty() && sig.codes.len() == 1, "{e}: {ev:?}");
        assert!(!format!("{ev:?}").contains(AGENT_NAME), "{ev:?}");
        assert!(
            matches!(out, TurnOutcome::Failed { ref reason } if reason.contains(msg)),
            "{out:?}"
        );
    }
}

#[tokio::test]
async fn a_prompt_refused_for_the_quota_reports_the_usage_limit() {
    let reset = "2030-01-02T03:04:05Z";
    let cases = [
        (err(429, "slow down"), None),
        (
            err_data(
                -32603,
                "Internal error",
                json!({"details": format!("429 Too Many Requests, resets at {reset}")}),
            ),
            Some(reset),
        ),
        (
            err_data(
                -32603,
                "You exceeded your quota",
                json!({"reason": "QUOTA_EXHAUSTED"}),
            ),
            None,
        ),
        (err(-32000, "Rate limit exceeded"), None),
    ];
    for (e, reset_at) in cases {
        let (ev, out) = prompt_error(TestFlavor::default(), e.clone()).await;
        let sig = Sigs::from(&ev);
        assert_eq!(sig.limits.len(), 1, "{e}: {ev:?}");
        assert!(
            sig.limits[0].0.starts_with("ACP agent usage limit reached"),
            "{e}"
        );
        assert_eq!(sig.limits[0].1.as_deref(), reset_at, "{e}");
        assert!(sig.auth.is_empty() && sig.codes.len() == 1, "{e}: {ev:?}");
        assert!(matches!(out, TurnOutcome::Failed { .. }), "{out:?}");
    }
}

#[tokio::test]
async fn other_prompt_errors_say_nothing_about_the_account() {
    let cases = [
        err(-32603, "The model stopped early."),
        err(-32603, "tool web_fetch failed: HTTP 429 Too Many Requests"),
        err(-32603, "MCP server github: invalid_grant"),
        err_data(
            -32603,
            "Internal error",
            json!({"details": "the search tool answered: quota exceeded"}),
        ),
        err_data(
            -32603,
            "Internal error",
            json!({"error": {"cause": "the search tool answered: HTTP 429 Too Many Requests"}}),
        ),
    ];
    for e in cases {
        let (ev, out) = prompt_error(TestFlavor::default(), e.clone()).await;
        assert!(Sigs::from(&ev).is_empty(), "{e}: {ev:?}");
        assert!(matches!(out, TurnOutcome::Failed { .. }), "{out:?}");
    }
    let bare_401 = err_data(
        -32603,
        "Internal error",
        json!({"response": {"status": 401}}),
    );
    assert!(
        Sigs::from(&prompt_error(TestFlavor::default(), bare_401).await.0)
            .auth
            .is_empty()
    );

    let sig = Sigs::from(
        &run_hidden("MCP server github: invalid_grant", false, false)
            .await
            .0,
    );
    assert!(sig.auth.is_empty() && sig.codes.is_empty());
}

#[tokio::test]
async fn a_flavor_that_reads_its_failures_has_the_last_word() {
    let f = || TestFlavor {
        reads_failures: true,
        ..Default::default()
    };
    for (code, msg) in [
        (-32000, "Authentication required"),
        (429, "Quota exceeded"),
        (-32603, "Not logged in"),
    ] {
        let sig = Sigs::from(&prompt_error(f(), err(code, msg)).await.0);
        assert!(sig.auth.is_empty() && sig.limits.is_empty(), "{msg}");
    }
    let hidden = TestFlavor {
        hidden_failure: Some("Quota exceeded".into()),
        ..f()
    };
    assert!(Sigs::from(&run_turn(hidden).await.0).limits.is_empty());
}

#[test]
fn grok_and_antigravity_read_their_own_failures() {
    use goat2_engine_acp::agents::{antigravity::Antigravity, grok::Grok};
    assert!(Antigravity::default().reads_account_failures());
    assert!(Grok::default().reads_account_failures());
    assert!(!TestFlavor::default().reads_account_failures());
}
