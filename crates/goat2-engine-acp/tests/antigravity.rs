use goat2_contracts::{
    AssistantMessagePhase, ChatAttachment, ChatAttachmentType, EngineConfig, EngineDriver,
    EngineRef, ModelSelection, NoticeSeverity, ProviderInstanceId, ProviderOptionSelection,
    ProviderOptionSelectionValue, RequestKind, RequestOutcome, RuntimeMode, TurnItem, TurnItemBody,
    TurnItemStatus,
};
use goat2_engine_acp::agents::antigravity::{
    Antigravity, AntigravityInstallation, AntigravityLaunch,
};
use goat2_engine_acp::agents::antigravity_auth::{
    ANTIGRAVITY_AUTH_BROWSER_MARKER, ANTIGRAVITY_AUTH_STDOUT_PREFIX,
    ANTIGRAVITY_HARNESS_FAILURE_MESSAGE, ANTIGRAVITY_SIGN_IN_REQUIRED_MESSAGE,
    AntigravityAuthConfig, AntigravityAuthMethod, AntigravityCredentialStorage, AntigravityProfile,
};
use goat2_engine_acp::{
    AcpEngineFactory, AcpFlavor, AttachmentResolver, IdleTurnSettlement, McpBridgeCommand,
    SubagentIdleWatch, TranscriptSettlementPolicy,
};
use goat2_engine_api::{
    EngineError, EngineEvent, EngineFactory, EngineHandle, EngineInput, EngineInputKind,
    Instructions, InterjectWithdrawal, LaunchSpec, McpEndpoint, ProviderTarget, RequestAnswer,
    SessionSpec, SteerResult, SteerStatus, TurnOutcome, TurnSettings, TurnStartResult,
    interject_id,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

const TEST_BRIDGE: &str = "/goat2-test/bin/goat2-acp-mcp-bridge";
const LOGIN_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth?client_id=x&response_type=code&state=s1&redirect_uri=http%3A%2F%2F127.0.0.1%3A43123%2F";
const FULL: RuntimeMode = RuntimeMode::FullAccess;
const ASK: RuntimeMode = RuntimeMode::ApprovalRequired;
const AUTO_EDIT: RuntimeMode = RuntimeMode::AutoAcceptEdits;

fn selection(model: &str, thought: Option<&str>) -> ModelSelection {
    ModelSelection {
        instance_id: "agent".into(),
        model: model.into(),
        options: thought.map(|v| {
            vec![ProviderOptionSelection {
                id: "thought_level".into(),
                value: ProviderOptionSelectionValue::Text(v.into()),
            }]
        }),
    }
}

fn low() -> ModelSelection {
    selection("gemini-test-low", None)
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

fn authored_input(id: &str, prefix: &str, authored: &str, suffix: &str) -> Vec<EngineInput> {
    let range = prefix.len()..prefix.len() + authored.len();
    vec![EngineInput {
        authored_text: Some(authored.into()),
        authored_range: Some(range.clone()),
        source_range: Some(range),
        native_skills: None,
        kind: EngineInputKind::Prompt,
        input_id: id.into(),
        text: format!("{prefix}{authored}{suffix}"),
        attachments: vec![],
    }]
}

fn factory(flavor: Antigravity) -> AcpEngineFactory {
    AcpEngineFactory::new(Arc::new(flavor))
        .with_mcp_bridge(McpBridgeCommand::new(TEST_BRIDGE, Vec::<String>::new()))
}

fn api_key_flavor(key: &str) -> Antigravity {
    Antigravity {
        auth: AntigravityAuthConfig {
            auth_method: AntigravityAuthMethod::GeminiApiKey,
            api_key: key.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn launch_flavor(exe: impl Into<PathBuf>, version: Option<&str>, profile: &Path) -> Antigravity {
    Antigravity {
        launch: Some(AntigravityLaunch {
            installation: AntigravityInstallation {
                executable_path: exe.into(),
                harness_path: None,
                version: version.map(Into::into),
                managed: false,
            },
            profile: AntigravityProfile::new(profile, "true".into()),
            runtime_temp_directory: None,
            base_env: Some(HashMap::new()),
        }),
        ..Default::default()
    }
}

fn profile_flavor(profile: &Path) -> Antigravity {
    launch_flavor(
        env!("CARGO_BIN_EXE_goat2-acp-mock-agent"),
        Some("1.5.20"),
        profile,
    )
}

fn spec(
    cwd: &Path,
    log: &Path,
    mode: RuntimeMode,
    model: &ModelSelection,
    env: &[(&str, &str)],
) -> SessionSpec {
    let mut vars: BTreeMap<String, String> = env
        .iter()
        .map(|(k, v)| ((*k).into(), (*v).into()))
        .collect();
    vars.entry("GOAT_ACP_ANTIGRAVITY".into())
        .or_insert_with(|| "1".into());
    vars.insert(
        "GOAT_ACP_REQUEST_LOG_PATH".into(),
        log.to_string_lossy().into_owned(),
    );
    SessionSpec {
        instance: Some(ProviderTarget {
            instance_id: ProviderInstanceId::new("test"),
            launch: Some(LaunchSpec {
                binary: Some(env!("CARGO_BIN_EXE_goat2-acp-mock-agent").into()),
                args: vec![],
                env: vars,
            }),
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        }),
        ..SessionSpec::new(
            "t".into(),
            EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "agent".into(),
                model_selection: model.clone(),
                runtime_mode: mode,
                cwd: cwd.to_string_lossy().into_owned(),
            },
            McpEndpoint {
                url: "http://127.0.0.1:9/mcp".into(),
                bearer_token: "fake".into(),
            },
        )
    }
}

fn set_resume(s: &mut SessionSpec, id: &str) {
    s.resume = Some(EngineRef {
        driver: EngineDriver::Antigravity,
        id: id.into(),
    });
}

fn idle_ms(after_schedule: u64, after_silence: u64) -> IdleTurnSettlement {
    IdleTurnSettlement {
        after_schedule: Duration::from_millis(after_schedule),
        after_silence: Duration::from_millis(after_silence),
    }
}

fn t_policy(delay_ms: u64, poll_ms: u64, ceiling_ms: u64) -> TranscriptSettlementPolicy {
    TranscriptSettlementPolicy {
        settle_delay: Duration::from_millis(delay_ms),
        poll_interval: Duration::from_millis(poll_ms),
        ceiling: Duration::from_millis(ceiling_ms),
    }
}

struct Run {
    handle: EngineHandle,
    log: PathBuf,
    _dir: Option<tempfile::TempDir>,
}

impl Run {
    fn log_entries(&self) -> Vec<Value> {
        read_log(&self.log)
    }

    async fn shutdown(&self) {
        self.handle.session.shutdown().await;
    }

    async fn answer_perm(&self, key: &str, outcome: RequestOutcome) {
        let reply = RequestAnswer {
            outcome,
            text: None,
            answers: None,
        };
        self.handle
            .session
            .answer_request(key, reply)
            .await
            .unwrap();
    }

    async fn steer(&self, turn_id: &str, text: &str) -> SteerResult {
        self.handle.session.steer(turn_id, input(text)).await
    }

    async fn begin(
        &mut self,
        inputs: Vec<EngineInput>,
        mode: RuntimeMode,
        model: &ModelSelection,
    ) -> String {
        match self
            .handle
            .session
            .start_turn(inputs, &TurnSettings::new(model.clone(), mode))
            .await
        {
            TurnStartResult::Accepted { turn_id } => turn_id,
            other => panic!("expected Accepted, got {other:?}"),
        }
    }

    async fn begin_low(&mut self, text: &str, mode: RuntimeMode) -> String {
        self.begin(input(text), mode, &low()).await
    }

    async fn turn(
        &mut self,
        inputs: Vec<EngineInput>,
        mode: RuntimeMode,
        model: &ModelSelection,
        answer: impl Fn(&EngineEvent) -> Option<(String, RequestAnswer)>,
    ) -> (Vec<EngineEvent>, TurnOutcome) {
        self.begin(inputs, mode, model).await;
        let mut events = Vec::new();
        let outcome = tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let ev = self.handle.events.recv().await.expect("event");
                if let Some((key, reply)) = answer(&ev) {
                    self.handle
                        .session
                        .answer_request(&key, reply)
                        .await
                        .unwrap();
                }
                let done = match &ev {
                    EngineEvent::TurnFinished { outcome, .. } => Some(outcome.clone()),
                    _ => None,
                };
                events.push(ev);
                if let Some(outcome) = done {
                    break outcome;
                }
            }
        })
        .await
        .expect("turn finishes");
        (events, outcome)
    }

    async fn say(&mut self, text: &str, mode: RuntimeMode) -> (Vec<EngineEvent>, TurnOutcome) {
        self.turn(input(text), mode, &low(), |_| None).await
    }

    async fn go(&mut self, mode: RuntimeMode) -> (Vec<EngineEvent>, TurnOutcome) {
        self.say("go", mode).await
    }

    async fn wait_until<T>(
        &mut self,
        events: &mut Vec<EngineEvent>,
        secs: u64,
        fail_on_finish: bool,
        mut pred: impl FnMut(&EngineEvent) -> Option<T>,
    ) -> T {
        tokio::time::timeout(Duration::from_secs(secs), async {
            loop {
                let ev = self.handle.events.recv().await.expect("event");
                if fail_on_finish && matches!(ev, EngineEvent::TurnFinished { .. }) {
                    panic!("unexpected premature TurnFinished: {ev:?}");
                }
                let hit = pred(&ev);
                events.push(ev);
                if let Some(val) = hit {
                    break val;
                }
            }
        })
        .await
        .expect("expected event")
    }

    async fn finish(&mut self, events: &mut Vec<EngineEvent>, secs: u64) -> TurnOutcome {
        self.wait_until(events, secs, false, |ev| match ev {
            EngineEvent::TurnFinished { outcome, .. } => Some(outcome.clone()),
            _ => None,
        })
        .await
    }

    async fn wait_text(&mut self, events: &mut Vec<EngineEvent>, needle: &str) -> String {
        self.wait_until(events, 10, true, |ev| match ev {
            EngineEvent::TextDelta { turn_id, text, .. } if text.contains(needle) => {
                Some(turn_id.clone())
            }
            _ => None,
        })
        .await
    }

    async fn wait_request(&mut self, events: &mut Vec<EngineEvent>) -> String {
        self.wait_until(events, 10, true, |ev| match ev {
            EngineEvent::RequestOpened { key, .. } => Some(key.clone()),
            _ => None,
        })
        .await
    }

    async fn assert_open_for(&mut self, events: &mut Vec<EngineEvent>, ms: u64, msg: &str) {
        let res = tokio::time::timeout(Duration::from_millis(ms), async {
            loop {
                let ev = self.handle.events.recv().await.expect("event");
                let finished = matches!(ev, EngineEvent::TurnFinished { .. });
                events.push(ev);
                if finished {
                    return;
                }
            }
        })
        .await;
        assert!(res.is_err(), "{msg}: {events:#?}");
    }

    async fn assert_quiet_for(&mut self, ms: u64, msg: &str) {
        let res = tokio::time::timeout(Duration::from_millis(ms), self.handle.events.recv()).await;
        assert!(res.is_err(), "{msg}: {res:?}");
    }

    async fn wait_exited(&mut self, secs: u64) -> String {
        self.wait_until(&mut Vec::new(), secs, false, |ev| match ev {
            EngineEvent::Exited { reason } => Some(reason.clone()),
            _ => None,
        })
        .await
    }

    async fn wait_interrupted_and_exited(&mut self, secs: u64) {
        let (mut interrupted, mut exited) = (false, false);
        self.wait_until(&mut Vec::new(), secs, false, |ev| {
            match ev {
                EngineEvent::TurnFinished { outcome, .. } => {
                    assert_eq!(*outcome, TurnOutcome::Interrupted);
                    interrupted = true;
                }
                EngineEvent::Exited { .. } => exited = true,
                _ => {}
            }
            (interrupted && exited).then_some(())
        })
        .await;
    }

    async fn wait_file_draining(&mut self, events: &mut Vec<EngineEvent>, path: &Path) {
        tokio::time::timeout(Duration::from_secs(10), async {
            while !path.exists() {
                while let Ok(ev) = self.handle.events.try_recv() {
                    events.push(ev);
                }
                // discipline-allow: test-fixed-sleep polls external child process marker file creation
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("marker file created");
    }

    async fn shutdown_and_drain(&mut self, events: &mut Vec<EngineEvent>) {
        self.shutdown().await;
        self.wait_until(events, 10, false, |ev| {
            matches!(ev, EngineEvent::Exited { .. }).then_some(())
        })
        .await;
    }
}

struct Harness {
    dir: tempfile::TempDir,
    cwd: PathBuf,
    profile: PathBuf,
    factory: AcpEngineFactory,
    log_seq: usize,
}

impl Harness {
    fn with_dir(profile_name: &str, build: impl FnOnce(&Path) -> AcpEngineFactory) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().join("work");
        let profile = dir.path().join(profile_name);
        std::fs::create_dir_all(&cwd).unwrap();
        std::fs::create_dir_all(&profile).unwrap();
        let factory = build(&profile);
        Self {
            dir,
            cwd,
            profile,
            factory,
            log_seq: 0,
        }
    }

    fn new(fac: AcpEngineFactory) -> Self {
        Self::with_dir("profile", |_| fac)
    }

    fn default_antigravity() -> Self {
        Self::new(factory(Antigravity::default()))
    }

    fn with_profile(configure: impl FnOnce(AcpEngineFactory) -> AcpEngineFactory) -> Self {
        Self::with_dir("profile", |p| configure(factory(profile_flavor(p))))
    }

    fn with_idle(sched_ms: u64, silence_ms: u64) -> Self {
        Self::new(
            factory(Antigravity::default())
                .with_idle_turn_settlement(Some(idle_ms(sched_ms, silence_ms))),
        )
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn write_jsonl(&self, path: &Path, lines: &[Value]) {
        let body = lines
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(path, body).unwrap();
    }

    fn write_script(&self, name: &str, steps: &[Value]) -> PathBuf {
        let path = self.path(name);
        self.write_jsonl(&path, steps);
        path
    }

    fn transcript_path(&self, session_id: &str) -> PathBuf {
        let logs = self.profile.join(format!(
            "antigravity-acp/brain/{session_id}/.system_generated/logs"
        ));
        std::fs::create_dir_all(&logs).unwrap();
        logs.join("transcript.jsonl")
    }

    fn write_transcript(&self, session_id: &str, steps: &[Value]) {
        let path = self.transcript_path(session_id);
        self.write_jsonl(&path, steps);
    }

    async fn try_start(
        &mut self,
        mode: RuntimeMode,
        model: &ModelSelection,
        env: &[(&str, &str)],
        configure: impl FnOnce(&mut SessionSpec),
    ) -> Result<Run, EngineError> {
        let log = self.dir.path().join(format!("log-{}.jsonl", self.log_seq));
        self.log_seq += 1;
        let mut s = spec(&self.cwd, &log, mode, model, env);
        configure(&mut s);
        let handle = self.factory.start(s).await?;
        Ok(Run {
            handle,
            log,
            _dir: None,
        })
    }

    async fn start(&mut self, mode: RuntimeMode, env: &[(&str, &str)]) -> Run {
        self.try_start(mode, &low(), env, |_| {})
            .await
            .expect("start")
    }

    async fn start_script(
        &mut self,
        mode: RuntimeMode,
        steps: &[Value],
        extra: &[(&str, &str)],
    ) -> Run {
        let script = self.write_script("script.jsonl", steps);
        let mut env = vec![("GOAT_ACP_SCRIPT", script.to_str().unwrap())];
        env.extend_from_slice(extra);
        self.start(mode, &env).await
    }
}

async fn start_with(
    flavor: Antigravity,
    mode: RuntimeMode,
    model: &ModelSelection,
    env: &[(&str, &str)],
    instructions: Option<Instructions>,
    resolver: Option<AttachmentResolver>,
) -> Result<Run, EngineError> {
    let mut fac = factory(flavor);
    if let Some(resolver) = resolver {
        fac = fac.with_attachment_resolver(resolver);
    }
    let mut h = Harness::new(fac);
    let mut run = h
        .try_start(mode, model, env, |s| s.instructions = instructions)
        .await?;
    run._dir = Some(h.dir);
    Ok(run)
}

async fn start(env: &[(&str, &str)], mode: RuntimeMode) -> Run {
    start_with(Antigravity::default(), mode, &low(), env, None, None)
        .await
        .expect("start")
}

fn j_merge(mut base: Value, extra: Value) -> Value {
    if let Some(map) = extra.as_object() {
        for (k, v) in map {
            base[k] = v.clone();
        }
    }
    base
}

fn msg(text: &str) -> Value {
    json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}}})
}

fn umsg(text: &str) -> Value {
    json!({"update": {"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": text}}})
}

fn txt_blocks(text: &str) -> Value {
    json!({"content": [{"type": "content", "content": {"type": "text", "text": text}}]})
}

fn tc(id: &str, title: &str, kind: &str, status: &str, extra: Value) -> Value {
    let base = json!({"sessionUpdate": "tool_call", "toolCallId": id, "title": title, "kind": kind, "status": status});
    json!({"update": j_merge(base, extra)})
}

fn cmd_tc(id: &str, title: &str, status: &str, cmd: &str) -> Value {
    tc(
        id,
        title,
        "execute",
        status,
        json!({"rawInput": {"CommandLine": cmd}}),
    )
}

fn bg_tc(id: &str, cmd: &str, status: &str, extra: Value) -> Value {
    let base = json!({"rawInput": {"CommandLine": cmd, "WaitMsBeforeAsync": 10000}});
    tc(
        id,
        "Run run_command",
        "execute",
        status,
        j_merge(base, extra),
    )
}

fn tu(id: &str, status: &str, extra: Value) -> Value {
    let base = json!({"sessionUpdate": "tool_call_update", "toolCallId": id, "status": status});
    json!({"update": j_merge(base, extra)})
}

fn tu_ok(id: &str, out: &str) -> Value {
    tu(
        id,
        "completed",
        json!({"rawOutput": {"exitCode": 0, "combinedOutput": out}}),
    )
}

fn sched(id: &str, secs: u64) -> Value {
    tc(
        id,
        "Run schedule",
        "other",
        "in_progress",
        json!({"rawInput": {"DurationSeconds": secs, "Prompt": "check later"}}),
    )
}

fn sub_tc(id: &str, role: &str, prompt: &str) -> Value {
    tc(
        id,
        "Run invoke_subagent",
        "other",
        "in_progress",
        json!({"rawInput": {"Role": role, "Prompt": prompt}}),
    )
}

fn wait_for(p: &Path) -> Value {
    json!({"waitFor": p.to_str().unwrap()})
}

fn append(p: &Path, lines: Value) -> Value {
    json!({"appendFile": p.to_str().unwrap(), "lines": lines})
}

fn hang() -> Value {
    json!({"hang": true})
}

fn end_turn() -> Value {
    json!({"respond": {"stopReason": "end_turn"}})
}

fn ustep(idx: u64, content: &str) -> Value {
    json!({"step_index": idx, "type": "USER_INPUT", "status": "DONE", "content": content})
}

fn pstep(idx: u64, inp: u64, cache: u64, out: u64, content: &str, calls: Value) -> Value {
    json!({"step_index": idx, "type": "PLANNER_RESPONSE", "status": "DONE", "input_tokens": inp, "cache_read_tokens": cache, "output_tokens": out, "content": content, "tool_calls": calls})
}

fn answer_text(events: &[EngineEvent]) -> String {
    events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::ItemCompleted { item, .. } => match &item.body {
                TurnItemBody::AssistantMessage { text, .. } => Some(text.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

fn completed(events: &[EngineEvent]) -> Vec<TurnItem> {
    events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::ItemCompleted { item, .. } => Some((**item).clone()),
            _ => None,
        })
        .collect()
}

fn read_log(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

fn logged(log: &[Value], method: &str) -> Vec<Value> {
    log.iter()
        .filter(|m| m["method"] == method)
        .map(|m| m["params"].clone())
        .collect()
}

fn config_writes(log: &[Value]) -> Vec<(String, Value)> {
    logged(log, "session/set_config_option")
        .into_iter()
        .map(|p| {
            (
                p["configId"].as_str().unwrap().to_owned(),
                p["value"].clone(),
            )
        })
        .collect()
}

fn answered(
    key: &str,
    outcome: RequestOutcome,
    answers: Option<Value>,
) -> Option<(String, RequestAnswer)> {
    Some((
        key.to_owned(),
        RequestAnswer {
            outcome,
            text: None,
            answers: answers.map(|a| a.as_object().unwrap().clone()),
        },
    ))
}

fn assert_link_only_in_auth_required(events: &[EngineEvent]) {
    for event in events {
        if !matches!(event, EngineEvent::AuthRequired { .. }) {
            let shown = format!("{event:?}");
            assert!(
                !shown.contains("accounts.google.com") && !shown.contains("state=s1"),
                "link leaked into {event:?}"
            );
        }
    }
}

#[tokio::test]
async fn login_link_on_stdout_or_stderr_asks_to_sign_in() {
    for (var, line) in [
        (
            "GOAT_ACP_STDOUT_LINE",
            format!("{ANTIGRAVITY_AUTH_STDOUT_PREFIX}{LOGIN_URL}"),
        ),
        (
            "GOAT_ACP_STDERR_LINE",
            format!("{ANTIGRAVITY_AUTH_BROWSER_MARKER}\"{LOGIN_URL}\""),
        ),
    ] {
        let mut run = start(&[(var, &line)], ASK).await;
        let (events, outcome) = run.go(ASK).await;
        assert_eq!(outcome, TurnOutcome::Done, "{var}");
        let mut all = Vec::new();
        while let Ok(ev) = run.handle.events.try_recv() {
            all.push(ev);
        }
        all.extend(events);
        assert!(
            all.iter().any(
                |e| matches!(e, EngineEvent::AuthRequired { url: Some(u), .. } if u == LOGIN_URL)
            ),
            "{var}: {all:?}"
        );
        assert_link_only_in_auth_required(&all);
        run.shutdown().await;
    }
}

#[tokio::test]
async fn start_errors_are_classified() {
    let profile_dir = tempfile::tempdir().unwrap();
    let bad_url =
        format!("{ANTIGRAVITY_AUTH_STDOUT_PREFIX}https://evil.example/o/oauth2/v2/auth?state=s");
    let cases = [
        (
            "invalid login link",
            Antigravity::default(),
            ("GOAT_ACP_STDOUT_LINE", bad_url.as_str()),
            None,
            "Antigravity returned an invalid Google sign-in URL.",
        ),
        (
            "no browser",
            Antigravity::default(),
            ("GOAT_ACP_ANTIGRAVITY_AUTH_ERROR", "no-browser"),
            Some(ANTIGRAVITY_SIGN_IN_REQUIRED_MESSAGE),
            "",
        ),
        (
            "session auth",
            api_key_flavor("k"),
            ("GOAT_ACP_ANTIGRAVITY_SESSION_AUTH", "always"),
            Some(ANTIGRAVITY_SIGN_IN_REQUIRED_MESSAGE),
            "",
        ),
        (
            "runtime < 1.5.1",
            launch_flavor("/opt/agy/bin/agy", None, profile_dir.path()),
            ("GOAT_ACP_AGENT_VERSION", "1.5.0"),
            Some(
                "Antigravity 1.5.0 only serves allowlisted editors, not GOAT. Update the Antigravity executable at /opt/agy/bin/agy to 1.5.1 or newer, then retry.",
            ),
            "",
        ),
    ];
    for (name, flavor, env, exact, substr) in cases {
        let err = start_with(flavor, ASK, &low(), &[env], None, None)
            .await
            .err()
            .unwrap_or_else(|| panic!("{name}: must fail"));
        if let Some(msg) = exact {
            assert_eq!(err, EngineError::StartFailed(msg.into()), "{name}");
        } else {
            assert!(err.to_string().contains(substr), "{name}: {err}");
        }
    }
}

#[tokio::test]
async fn harness_failure_on_stderr_fails_the_turn() {
    let mut run = start(&[("GOAT_ACP_ANTIGRAVITY_HARNESS_FAILURE", "pending")], ASK).await;
    let (_, outcome) = run.go(ASK).await;
    assert_eq!(
        outcome,
        TurnOutcome::Failed {
            reason: ANTIGRAVITY_HARNESS_FAILURE_MESSAGE.into()
        }
    );
    assert_eq!(
        run.wait_exited(10).await,
        ANTIGRAVITY_HARNESS_FAILURE_MESSAGE
    );
}

#[tokio::test]
async fn api_key_method_authenticates_with_its_credential() {
    let run = start_with(api_key_flavor("test-key"), ASK, &low(), &[], None, None)
        .await
        .expect("gemini-api-key succeeds");
    assert_eq!(
        logged(&run.log_entries(), "authenticate")[0]["methodId"],
        "gemini-api-key"
    );
    assert!(
        !std::fs::read_to_string(&run.log)
            .unwrap()
            .contains("test-key")
    );
    run.shutdown().await;

    let err = start_with(api_key_flavor(""), ASK, &low(), &[], None, None)
        .await
        .err()
        .unwrap();
    assert!(err.to_string().contains("Enter a Gemini API key"), "{err}");
}

#[tokio::test]
async fn runtime_modes_write_permission_modes() {
    let mut run = start(&[], FULL).await;
    run.go(AUTO_EDIT).await;
    run.go(ASK).await;
    assert_eq!(
        config_writes(&run.log_entries()),
        [
            ("mode".into(), json!("yolo")),
            ("mode".into(), json!("auto_edit")),
            ("mode".into(), json!("default"))
        ]
    );
    run.shutdown().await;
}

#[tokio::test]
async fn model_change_writes_model_then_thinking_level() {
    let mut run = start(&[("GOAT_ACP_ANTIGRAVITY_THOUGHT_LEVEL", "1")], ASK).await;
    run.turn(
        input("go"),
        ASK,
        &selection("gemini-test-high", Some("low")),
        |_| None,
    )
    .await;
    let (_, outcome) = run
        .turn(
            input("again"),
            ASK,
            &selection("gemini-test-high", Some("xhigh")),
            |_| None,
        )
        .await;
    assert_eq!(outcome, TurnOutcome::Done);
    let unavailable = run
        .handle
        .session
        .start_turn(
            input("x"),
            &TurnSettings::new(selection("gemini-unknown", None), ASK),
        )
        .await;
    assert!(
        matches!(&unavailable, TurnStartResult::Declined { reason } if reason == "Antigravity model 'gemini-unknown' is unavailable for this Google account. Select an available model."),
        "{unavailable:?}"
    );
    assert_eq!(
        config_writes(&run.log_entries()),
        [
            ("model".into(), json!("gemini-test-high")),
            ("thought_level".into(), json!("low"))
        ]
    );
    run.shutdown().await;
}

#[tokio::test]
async fn interaction_permission_is_a_question() {
    for (sub_session, expected_restart) in [(None, Some(true)), (Some("native-child"), None)] {
        let mut env = vec![("GOAT_ACP_ANTIGRAVITY_INTERACTION", "1")];
        if let Some(s) = sub_session {
            env.push(("GOAT_ACP_ANTIGRAVITY_INTERACTION_SESSION", s));
        }
        let mut run = start(&env, FULL).await;
        let (events, outcome) = run
            .turn(input("go"), FULL, &low(), |event| match event {
                EngineEvent::RequestOpened {
                    key,
                    kind,
                    item,
                    summary,
                    ..
                } => {
                    assert_eq!(*kind, RequestKind::Question);
                    let Some(TurnItemBody::UserInputRequest {
                        questions,
                        restart_message_eligible,
                        ..
                    }) = item.as_ref().map(|i| &i.body)
                    else {
                        panic!("question item");
                    };
                    assert_eq!(*restart_message_eligible, expected_restart);
                    if sub_session.is_none() {
                        assert_eq!(summary, "Which file should I edit?");
                        assert_eq!(questions[0].id, "interaction_1");
                        assert_eq!(questions[0].options[1].label, "src/b.rs");
                    }
                    answered(
                        key,
                        RequestOutcome::Answered,
                        Some(json!({"interaction_1": "src/b.rs"})),
                    )
                }
                _ => None,
            })
            .await;
        assert_eq!(outcome, TurnOutcome::Done);
        if sub_session.is_none() {
            assert!(
                answer_text(&events)
                    .contains(r#"interaction: {"outcome":"selected","optionId":"opt-b"}"#)
            );
        }
        run.shutdown().await;
    }
}

#[tokio::test]
async fn goat_mcp_tools_are_approved_in_automatic_modes() {
    let mut run = start(&[("GOAT_ACP_ANTIGRAVITY_GOAT_MCP", "1")], AUTO_EDIT).await;
    let (events, outcome) = run
        .turn(input("go"), AUTO_EDIT, &low(), |ev| {
            assert!(!matches!(ev, EngineEvent::RequestOpened { .. }), "{ev:?}");
            None
        })
        .await;
    assert_eq!(outcome, TurnOutcome::Done);
    assert!(answer_text(&events).contains(r#"goat mcp: {"outcome":"selected","optionId":"once"}"#));
    run.shutdown().await;
}

#[tokio::test]
async fn agy_cli_maps_permission_modes_onto_its_own() {
    let profile_dir = tempfile::tempdir().unwrap();
    let cli = launch_flavor("agy", Some("1.5.1"), profile_dir.path());
    let mut run = start_with(
        cli,
        RuntimeMode::Auto,
        &low(),
        &[("GOAT_ACP_INITIAL_MODE", "yolo")],
        None,
        None,
    )
    .await
    .expect("auto falls back to default on CLI");
    run.go(RuntimeMode::Auto).await;
    assert_eq!(
        config_writes(&run.log_entries()),
        [("mode".into(), json!("default"))]
    );
    run.shutdown().await;

    let err = start_with(
        Antigravity::default(),
        RuntimeMode::Auto,
        &low(),
        &[],
        None,
        None,
    )
    .await
    .err()
    .unwrap();
    assert_eq!(
        err,
        EngineError::StartFailed(
            "Invalid value \"auto\" for session config option \"mode\": expected one of default, auto_edit, yolo".into()
        )
    );
}

#[tokio::test]
async fn shell_approval_shows_the_security_warning() {
    let mut run = start(&[("GOAT_ACP_ANTIGRAVITY_SECURITY_WARNING", "1")], ASK).await;
    let (events, outcome) = run
        .turn(input("go"), ASK, &low(), |ev| match ev {
            EngineEvent::RequestOpened {
                key, kind, item, ..
            } => {
                assert_eq!(*kind, RequestKind::Approval);
                let Some(TurnItemBody::ApprovalRequest {
                    options: Some(opts),
                    ..
                }) = item.as_ref().map(|i| &i.body)
                else {
                    panic!("approval item");
                };
                let labels: Vec<_> = opts.iter().map(|o| o.label.as_str()).collect();
                assert_eq!(
                    labels,
                    ["Allow once", "Allow for this thread", "Deny", "Cancel"]
                );
                assert_eq!(
                    opts[1].warning.as_deref(),
                    Some("Allows any npm command in this conversation.")
                );
                answered(key, RequestOutcome::AcceptForSession, None)
            }
            _ => None,
        })
        .await;
    assert_eq!(outcome, TurnOutcome::Done);
    assert!(answer_text(&events).contains(r#"shell: {"outcome":"selected","optionId":"always"}"#));
    run.shutdown().await;
}

#[tokio::test]
async fn update_steps_become_the_plan() {
    let mut run = start(
        &[
            ("GOAT_ACP_ANTIGRAVITY_UPDATE_STEPS", "1"),
            ("GOAT_ACP_HANG_PROMPT_FOREVER", "1"),
        ],
        FULL,
    )
    .await;
    run.begin_low("go", FULL).await;
    let mut events = Vec::new();
    let turn_id = run.wait_text(&mut events, "").await;
    run.handle.session.interrupt(&turn_id).await.unwrap();
    run.finish(&mut events, 10).await;
    let items = completed(&events);
    let steps = items.iter().find_map(|i| match &i.body {
        TurnItemBody::TodoList { steps, .. } => {
            Some(steps.iter().map(|s| s.text.as_str()).collect::<Vec<_>>())
        }
        _ => None,
    });
    assert_eq!(steps.unwrap(), ["Read the code", "Fix it"]);
    assert!(!items.iter().any(|i| matches!(
        &i.body,
        TurnItemBody::DynamicTool { tool_name: Some(n), .. } if n == "Run update_steps"
    )));
    run.shutdown().await;
}

#[tokio::test]
async fn served_client_read_completes_its_call() {
    let dir = tempfile::tempdir().unwrap();
    let outside = dir.path().join("x");
    std::fs::write(&outside, "a\nb").unwrap();
    let mut run = start(
        &[(
            "GOAT_ACP_ANTIGRAVITY_CLIENT_READ",
            &outside.to_string_lossy(),
        )],
        FULL,
    )
    .await;
    let (events, _) = run.go(FULL).await;
    assert!(answer_text(&events).contains("is outside the session workspace"));
    assert!(
        completed(&events)
            .iter()
            .any(|i| i.status == TurnItemStatus::Failed)
    );
    run.shutdown().await;

    let attachments = tempfile::tempdir().unwrap();
    let file = attachments.path().join("notes.txt");
    std::fs::write(&file, "one\ntwo\nthree").unwrap();
    let flavor = Antigravity {
        attachments_dir: Some(attachments.path().to_path_buf()),
        ..Default::default()
    };
    let mut run = start_with(
        flavor,
        FULL,
        &low(),
        &[("GOAT_ACP_ANTIGRAVITY_CLIENT_READ", &file.to_string_lossy())],
        None,
        None,
    )
    .await
    .unwrap();
    let (events, outcome) = run.go(FULL).await;
    assert_eq!(outcome, TurnOutcome::Done);
    assert!(answer_text(&events).contains(r#"read: {"content":"two"}"#));
    assert!(
        completed(&events)
            .iter()
            .all(|i| i.status != TurnItemStatus::Failed)
    );
    let init = logged(&run.log_entries(), "initialize");
    assert_eq!(init[0]["clientCapabilities"]["fs"]["readTextFile"], true);
    assert_eq!(init[0]["clientCapabilities"]["fs"]["writeTextFile"], false);
    run.shutdown().await;
}

#[tokio::test]
async fn command_line_is_the_command() {
    let mut run = start(&[("GOAT_ACP_ANTIGRAVITY_COMMAND", "1")], FULL).await;
    let (events, _) = run.go(FULL).await;
    assert!(completed(&events).iter().any(|i| matches!(
        &i.body,
        TurnItemBody::CommandExecution { input, exit_code: Some(0), .. } if input == "cargo test"
    )));
    run.shutdown().await;
}

#[tokio::test]
async fn invoke_subagent_reports_child_progress() {
    let mut run = start(&[("GOAT_ACP_ANTIGRAVITY_SUBAGENT", "1")], FULL).await;
    let (events, _) = run.go(FULL).await;
    let updates: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::SubagentUpdate {
                subagent_id,
                status,
                title,
                progress,
                ..
            } if subagent_id == "agent-1" => {
                Some((status.clone(), title.clone(), progress.clone()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        updates,
        [
            (TurnItemStatus::Running, Some("reviewer".into()), None),
            (TurnItemStatus::Failed, Some("reviewer".into()), None)
        ]
    );
    let subagents: Vec<_> = completed(&events)
        .into_iter()
        .filter_map(|item| match item.body {
            TurnItemBody::Subagent {
                subagent_id,
                prompt,
                result,
                ..
            } if subagent_id == "agent-1" => Some((item.status, prompt, result)),
            _ => None,
        })
        .collect();
    assert_eq!(
        subagents,
        [(
            TurnItemStatus::Failed,
            "Check the diff".into(),
            Some("child crashed".into())
        )]
    );
    run.shutdown().await;
}

#[tokio::test]
async fn instructions_ride_in_session_meta() {
    let instr = Instructions {
        append_system_prompt: Some("You are GOAT.".into()),
        first_message_preamble: None,
    };
    let mut run = start_with(
        Antigravity::default(),
        ASK,
        &low(),
        &[("GOAT_ACP_ANTIGRAVITY_APPEND", "1")],
        Some(instr),
        None,
    )
    .await
    .unwrap();
    run.go(ASK).await;
    let log = run.log_entries();
    assert_eq!(
        logged(&log, "session/new")[0]["_meta"]["antigravity"]["systemPrompt"]["append"],
        "You are GOAT."
    );
    assert!(
        !logged(&log, "session/prompt")[0]
            .to_string()
            .contains("You are GOAT.")
    );
    run.shutdown().await;
}

#[tokio::test]
async fn attachments_follow_antigravitys_rules() {
    let files = tempfile::tempdir().unwrap();
    let root = files.path().to_path_buf();
    for (name, bytes) in [
        ("a.png", [1u8, 2, 3].as_slice()),
        ("notes.md", b"# notes"),
        ("doc.pdf", b"%PDF-1"),
        ("a.gif", b"GIF8"),
    ] {
        std::fs::write(root.join(name), bytes).unwrap();
    }
    let resolver: AttachmentResolver =
        Arc::new(move |_, a: &ChatAttachment| Some(root.join(&a.name)));
    let mut run = start_with(
        Antigravity::default(),
        ASK,
        &low(),
        &[],
        None,
        Some(resolver),
    )
    .await
    .unwrap();
    let att = |kind, name: &str, mime: &str| ChatAttachment {
        kind,
        id: name.into(),
        name: name.into(),
        mime_type: mime.into(),
        size_bytes: 1,
        blob: None,
        duration_ms: None,
        width: None,
        height: None,
    };
    let mut inputs = input("look");
    inputs[0].attachments = vec![
        att(ChatAttachmentType::Image, "a.png", "image/png"),
        att(ChatAttachmentType::File, "notes.md", "text/markdown"),
        att(ChatAttachmentType::File, "doc.pdf", "application/pdf"),
        att(ChatAttachmentType::Image, "a.gif", "image/gif"),
    ];
    let (_, outcome) = run.turn(inputs, ASK, &low(), |_| None).await;
    assert_eq!(outcome, TurnOutcome::Done);
    let prompt = &logged(&run.log_entries(), "session/prompt")[0]["prompt"];
    let kinds: Vec<_> = prompt
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["type"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["text", "image", "resource", "resource_link"]);
    assert_eq!(prompt[2]["resource"]["text"], "# notes");
    assert!(prompt[0]["text"].as_str().unwrap().contains("a.gif"));
    run.shutdown().await;
}

#[tokio::test]
async fn steering_by_prompt_from_1_5() {
    let mut h = Harness::default_antigravity();
    for (version, steers) in [("1.5.0", true), ("1.4.5", false)] {
        let mut run = h
            .start(
                FULL,
                &[
                    ("GOAT_ACP_AGENT_VERSION", version),
                    ("GOAT_ACP_STEERS_WITH_PROMPT", "1"),
                    ("GOAT_ACP_HANG_PROMPT_FOREVER", "1"),
                ],
            )
            .await;
        assert_eq!(
            run.handle
                .session
                .live_capabilities()
                .unwrap()
                .turns
                .supports_active_steering,
            steers,
            "{version}"
        );
        run.begin_low("start", FULL).await;
        let mut events = Vec::new();
        let turn_id = run.wait_text(&mut events, "").await;
        let steered = run.steer(&turn_id, "also this").await;
        assert_eq!(
            matches!(steered, SteerResult::Accepted),
            steers,
            "{version}: {steered:?}"
        );
        if steers {
            assert_eq!(run.finish(&mut events, 10).await, TurnOutcome::Done);
            assert!(answer_text(&events).contains("steered: also this"));
            assert!(events.iter().any(|e| matches!(
                e,
                EngineEvent::SteerUpdated { status: SteerStatus::Completed, input_ids, .. } if !input_ids.is_empty()
            )));
        }
        run.shutdown().await;
    }
}

#[tokio::test]
async fn saved_session_is_resumed_not_loaded() {
    let mut h = Harness::default_antigravity();
    let run = h
        .try_start(ASK, &low(), &[], |s| set_resume(s, "saved-1"))
        .await
        .unwrap();
    assert_eq!(run.handle.engine_ref.id, "saved-1");
    let log = run.log_entries();
    assert_eq!(logged(&log, "session/resume")[0]["sessionId"], "saved-1");
    assert!(logged(&log, "session/load").is_empty());
    run.shutdown().await;
}

#[tokio::test]
async fn run_workflow_disabled_on_1_4_2_to_1_4_5() {
    for (version, expected) in [
        ("agy_acp_server_1.4.3", json!(["run_workflow", "schedule"])),
        ("1.5.1", json!(["schedule"])),
    ] {
        let run = start(&[("GOAT_ACP_AGENT_VERSION", version)], ASK).await;
        let meta = &logged(&run.log_entries(), "session/new")[0]["_meta"];
        assert_eq!(
            meta.pointer("/antigravity/disabledTools"),
            Some(&expected),
            "{version}: {meta}"
        );
        assert_eq!(
            meta.pointer("/antigravity/eagerMcpServers"),
            Some(&json!(["goat"])),
            "{version}: {meta}"
        );
        run.shutdown().await;
    }
}

#[tokio::test]
async fn ask_question_form_shows_each_question() {
    let schema = r#"{"type":"object","properties":{"color":{"type":"string","title":"Which color?","enum":["red","blue"]}},"required":["color"]}"#;
    let mut run = start(
        &[
            ("GOAT_ACP_EMIT_ELICITATION", "1"),
            ("GOAT_ACP_ELICITATION_SCHEMA", schema),
        ],
        FULL,
    )
    .await;
    let (events, outcome) = run
        .turn(input("go"), FULL, &low(), |ev| match ev {
            EngineEvent::RequestOpened { key, item, .. } => {
                let Some(TurnItemBody::UserInputRequest { questions, .. }) =
                    item.as_ref().map(|i| &i.body)
                else {
                    panic!("question item");
                };
                assert_eq!(questions[0].header, "Question 1");
                assert_eq!(questions[0].question, "Which color?");
                answered(
                    key,
                    RequestOutcome::Answered,
                    Some(json!({"color": "blue"})),
                )
            }
            _ => None,
        })
        .await;
    assert_eq!(outcome, TurnOutcome::Done);
    assert!(answer_text(&events).contains(r#""content":{"color":"blue"}"#));
    run.shutdown().await;
}

#[tokio::test]
async fn multi_subagent_flow_routes_child_tools_and_completes_on_turn_completion() {
    let mut h = Harness::default_antigravity();
    let (a, b, c, ghost) = (
        "f35081eb-9caf-4a72-97e3-0b8a33c7f023",
        "bccf2ef6-9caf-4a72-97e3-0b8a33c7f023",
        "12345678-9abc-4def-8012-3456789abcde",
        "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee",
    );
    let steps = [
        sub_tc("call_inv_a", "codebase-researcher", "Inspect scripts"),
        sub_tc("call_inv_b", "test-runner", "Run checks"),
        sub_tc("call_inv_c", "doc-auditor", "Audit docs"),
        tc(
            &format!("{c}:call_early"),
            "rg TODO docs/",
            "execute",
            "in_progress",
            json!({}),
        ),
        tu(
            "call_inv_a",
            "completed",
            json!({"rawOutput": format!("Created the following subagent:\n{{\n  \"conversationId\": \"{a}\"\n}}")}),
        ),
        tu(
            "call_inv_b",
            "completed",
            json!({"rawOutput": {"conversationId": b.to_ascii_uppercase()}}),
        ),
        tu(
            "call_inv_c",
            "completed",
            txt_blocks(&format!(
                "Created the following subagent:\n{{\"conversationId\": \"{c}\"}}"
            )),
        ),
        cmd_tc(
            &format!("{a}:call_4300933386409000854"),
            "Running run_command",
            "in_progress",
            "ls -la .../scripts",
        ),
        tu_ok(&format!("{a}:call_4300933386409000854"), "ok\n"),
        tc(
            &format!("{b}:call_9001"),
            "cargo test -p foo",
            "execute",
            "in_progress",
            json!({}),
        ),
        tc(
            &format!("{b}:call_9002"),
            "Run update_steps",
            "other",
            "in_progress",
            json!({"rawInput": {"steps": [{"title": "Child internal step", "status": "in_progress"}]}}),
        ),
        cmd_tc(
            &format!("{ghost}:call_ghost"),
            "run_command",
            "in_progress",
            "echo ghost-should-not-bleed",
        ),
        tu_ok(&format!("{ghost}:call_ghost"), "ghost\n"),
        cmd_tc(
            "call_parent_cmd",
            "run_command",
            "pending",
            "echo parent-ok",
        ),
        tu_ok("call_parent_cmd", "parent-ok\n"),
    ];
    let mut run = h.start_script(FULL, &steps, &[]).await;
    let (events, outcome) = run.go(FULL).await;
    assert_eq!(outcome, TurnOutcome::Done);

    let started: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::ItemStarted { item, .. } => match &item.body {
                TurnItemBody::Subagent {
                    subagent_id,
                    progress,
                    ..
                } => {
                    assert!(item.completed_at.is_none());
                    Some((
                        subagent_id.as_str(),
                        item.status.clone(),
                        item.title.as_deref(),
                        progress.as_deref(),
                    ))
                }
                _ => None,
            },
            _ => None,
        })
        .collect();
    for exp in [
        (
            "call_inv_a",
            TurnItemStatus::Running,
            Some("codebase-researcher"),
            None,
        ),
        (
            "call_inv_a",
            TurnItemStatus::Running,
            Some("codebase-researcher"),
            Some("ls -la .../scripts"),
        ),
        (
            "call_inv_b",
            TurnItemStatus::Running,
            Some("test-runner"),
            Some("cargo test -p foo"),
        ),
        (
            "call_inv_c",
            TurnItemStatus::Running,
            Some("doc-auditor"),
            Some("rg TODO docs/"),
        ),
    ] {
        assert!(started.contains(&exp), "{started:?}");
    }
    assert_eq!(
        started
            .iter()
            .filter(|(id, ..)| *id == "call_inv_a")
            .count(),
        2
    );

    let finished = completed(&events);
    let cmds: Vec<_> = finished
        .iter()
        .filter_map(|i| match &i.body {
            TurnItemBody::CommandExecution { input, .. } => Some(input.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(cmds, ["echo parent-ok"]);
    assert!(!finished.iter().any(|i| matches!(
        &i.body,
        TurnItemBody::TodoList { steps, .. } if steps.iter().any(|s| s.text.contains("Child internal step"))
    )));

    let subs: Vec<_> = finished
        .iter()
        .filter_map(|i| match &i.body {
            TurnItemBody::Subagent {
                subagent_id,
                progress,
                ..
            } => Some((
                subagent_id.as_str(),
                i.status.clone(),
                progress.as_deref(),
                i.completed_at.is_some(),
            )),
            _ => None,
        })
        .collect();
    assert_eq!(
        subs,
        [
            (
                "call_inv_a",
                TurnItemStatus::Completed,
                Some("ls -la .../scripts"),
                true
            ),
            (
                "call_inv_b",
                TurnItemStatus::Completed,
                Some("Run update_steps"),
                true
            ),
            (
                "call_inv_c",
                TurnItemStatus::Completed,
                Some("rg TODO docs/"),
                true
            ),
        ]
    );
    run.shutdown().await;
}

#[tokio::test]
async fn idle_settlement_fails_with_notice_on_long_silence_and_recycles() {
    let mut h = Harness::with_idle(120, 400);
    let mut run = h
        .start_script(FULL, &[msg("Partial work."), hang()], &[])
        .await;
    let (events, outcome) = run.say("finish", FULL).await;
    let ok_msg = |s: &str| {
        s.contains("sent nothing for")
            && s.contains("restarted the agent")
            && s.contains("Send a message to continue.")
    };
    match &outcome {
        TurnOutcome::Failed { reason } => assert!(ok_msg(reason), "{reason}"),
        other => panic!("expected Failed, got {other:?}"),
    }
    assert_eq!(answer_text(&events), "Partial work.");
    assert!(completed(&events).iter().any(|i| matches!(
        &i.body,
        TurnItemBody::SystemNotice { severity: Some(NoticeSeverity::Warning), message } if ok_msg(message)
    )));
    assert!(run.handle.session.is_exited());
    assert!(run.wait_exited(10).await.contains("sent nothing for"));
}

#[tokio::test]
async fn idle_settlement_completes_after_in_progress_native_schedule_with_and_without_text() {
    for with_text in [true, false] {
        let mut h = Harness::with_idle(150, 30_000);
        let mut steps = vec![sched("sched-1", 600)];
        if with_text {
            steps.push(msg("Timer set."));
        }
        steps.push(hang());
        let mut run = h.start_script(FULL, &steps, &[]).await;
        let started = Instant::now();
        let (events, outcome) = run.say("remind me", FULL).await;
        assert_eq!(outcome, TurnOutcome::Done, "with_text={with_text}");
        if with_text {
            assert_eq!(answer_text(&events), "Timer set.");
        }
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "with_text={with_text}"
        );
        assert!(run.handle.session.is_exited());
        run.shutdown().await;
    }
}

#[tokio::test]
async fn idle_settlement_delivers_delayed_post_schedule_reply_before_settling() {
    let mut h = Harness::with_idle(400, 30_000);
    let release = h.path("release");
    let steps = [
        sched("sched-delayed", 600),
        wait_for(&release),
        msg("Delayed final reply delivered."),
        hang(),
    ];
    let mut run = h.start_script(FULL, &steps, &[]).await;
    run.begin_low("remind me and explain", FULL).await;
    let mut events = Vec::new();
    run.wait_until(&mut events, 10, true, |ev| {
        matches!(ev, EngineEvent::ItemStarted { .. }).then_some(())
    })
    .await;
    run.assert_open_for(&mut events, 120, "settled during post-schedule gap")
        .await;
    std::fs::write(&release, "go").unwrap();
    assert_eq!(run.finish(&mut events, 10).await, TurnOutcome::Done);
    assert_eq!(answer_text(&events), "Delayed final reply delivered.");
    assert!(run.handle.session.is_exited());
    run.shutdown().await;
}

#[tokio::test]
async fn idle_settlement_ignores_failed_native_schedule_tool() {
    let mut h = Harness::with_idle(60, 30_000);
    let release = h.path("release");
    let steps = [
        tc(
            "sched-fail",
            "Run schedule",
            "other",
            "in_progress",
            json!({"rawInput": {"CronExpression": "bad cron", "Prompt": "nope"}}),
        ),
        tu("sched-fail", "failed", json!({"rawOutput": "invalid cron"})),
        msg("Schedule failed, continuing."),
        wait_for(&release),
        msg(" Done normally."),
    ];
    let mut run = h.start_script(FULL, &steps, &[]).await;
    run.begin_low("bad schedule", FULL).await;
    let mut events = Vec::new();
    run.wait_text(&mut events, "Schedule failed").await;
    run.assert_open_for(&mut events, 250, "failed schedule triggered after_schedule")
        .await;
    std::fs::write(&release, "go").unwrap();
    assert_eq!(run.finish(&mut events, 10).await, TurnOutcome::Done);
    assert!(!run.handle.session.is_exited());
    run.shutdown().await;
}

#[tokio::test]
async fn idle_settlement_never_cuts_short_active_work_or_background_commands() {
    let mut h = Harness::with_idle(80, 30_000);
    let (g_tool, g_sub, g_md, g_wake, g_fin, g_kill) = (
        h.path("tool"),
        h.path("sub"),
        h.path("md"),
        h.path("wake"),
        h.path("fin"),
        h.path("kill"),
    );
    let steps = [
        cmd_tc("fg-1", "Run cargo test", "in_progress", "cargo test"),
        sched("sched-1", 600),
        wait_for(&g_tool),
        tu(
            "fg-1",
            "completed",
            json!({"rawOutput": {"exitCode": 0, "output": "ok"}}),
        ),
        sub_tc("sub-1", "reviewer", "check"),
        msg("Waiting for subagent."),
        wait_for(&g_sub),
        tu("sub-1", "failed", json!({"rawOutput": "stopped"})),
        msg("```rust\nfn main() {"),
        wait_for(&g_md),
        msg("}\n```"),
        bg_tc(
            "bg-1",
            "cargo build",
            "completed",
            json!({"rawOutput": "Command is still running in the background as task conv-1/task-9."}),
        ),
        bg_tc(
            "bg-2",
            "cargo clippy",
            "completed",
            json!({"rawOutput": "Command is still running in the background as task conv-1/task-10."}),
        ),
        msg("Builds running in background."),
        wait_for(&g_wake),
        umsg("Subagent note: unrelated user message"),
        msg("Still waiting for builds."),
        wait_for(&g_fin),
        umsg("Task id \"conv-1/task-9\" finished with result:\nCommand exited with code 0."),
        msg("One build left."),
        wait_for(&g_kill),
        tc(
            "kill-1",
            "Run manage_task",
            "other",
            "completed",
            json!({"rawInput": {"Action": "kill", "TaskId": "conv-1/task-10"}}),
        ),
        msg("All clear now."),
        hang(),
    ];
    let mut run = h.start_script(FULL, &steps, &[]).await;
    run.begin_low("work", FULL).await;
    let mut events = Vec::new();
    run.wait_until(&mut events, 10, true, |e| {
        matches!(
            e,
            EngineEvent::ItemStarted { item, .. }
                if item.id.0.contains("sched-1") || matches!(item.body, TurnItemBody::CommandExecution { .. })
        )
        .then_some(())
    })
    .await;
    run.assert_open_for(&mut events, 250, "fg tool").await;
    std::fs::write(&g_tool, "go").unwrap();

    for (needle, gate) in [
        ("Waiting for subagent.", &g_sub),
        ("```rust", &g_md),
        ("Builds running in background.", &g_wake),
        ("Still waiting for builds.", &g_fin),
        ("One build left.", &g_kill),
    ] {
        run.wait_text(&mut events, needle).await;
        run.assert_open_for(&mut events, 250, needle).await;
        std::fs::write(gate, "go").unwrap();
    }
    assert_eq!(run.finish(&mut events, 10).await, TurnOutcome::Done);
    assert!(answer_text(&events).contains("All clear now."));
    assert!(run.handle.session.is_exited());
    run.shutdown().await;
}

#[tokio::test]
async fn idle_settlement_respects_open_permissions_even_with_active_schedule() {
    let mut h = Harness::with_idle(150, 30_000);
    let steps = [
        sched("sched-1", 600),
        json!({"request": "session/request_permission", "params": {
            "sessionId": "$SESSION",
            "toolCall": {"toolCallId": "perm-1", "kind": "execute", "title": "Run echo hi", "rawInput": {"CommandLine": "echo hi"}},
            "options": [{"optionId": "allow", "kind": "allow_once", "name": "Allow"}]
        }}),
    ];
    let mut run = h.start_script(ASK, &steps, &[]).await;
    run.begin_low("ask me", ASK).await;
    let mut events = Vec::new();
    let key = run.wait_request(&mut events).await;
    run.assert_open_for(&mut events, 350, "settled while permission pending")
        .await;
    run.answer_perm(&key, RequestOutcome::Accept).await;
    assert_eq!(run.finish(&mut events, 10).await, TurnOutcome::Done);
    assert!(!run.handle.session.is_exited());
    run.shutdown().await;
}

#[tokio::test]
async fn idle_settlement_is_cancelled_when_steered_mid_window() {
    let mut h = Harness::with_idle(500, 30_000);
    let mut run = h
        .start_script(
            FULL,
            &[sched("sched-1", 600), msg("Timer set."), hang()],
            &[
                ("GOAT_ACP_AGENT_VERSION", "1.5.20"),
                ("GOAT_ACP_STEERS_WITH_PROMPT", "1"),
            ],
        )
        .await;
    run.begin_low("start", FULL).await;
    let mut events = Vec::new();
    let turn_id = run.wait_text(&mut events, "Timer set.").await;
    assert!(matches!(
        run.steer(&turn_id, "follow up").await,
        SteerResult::Accepted
    ));
    assert_eq!(run.finish(&mut events, 10).await, TurnOutcome::Done);
    assert!(answer_text(&events).contains("steered: follow up"));
    assert!(!run.handle.session.is_exited());
    run.shutdown().await;
}

#[tokio::test]
async fn wedged_antigravity_prompt_stops_fast_and_respawned_session_succeeds() {
    let mut h = Harness::default_antigravity();
    let mut run = h
        .start(
            FULL,
            &[
                ("GOAT_ACP_HANG_PROMPT_FOREVER", "1"),
                ("GOAT_ACP_IGNORE_CANCEL", "1"),
            ],
        )
        .await;
    let turn_id = run.begin_low("wedged turn", FULL).await;
    run.wait_text(&mut Vec::new(), "").await;

    let stop_started = Instant::now();
    run.handle.session.interrupt(&turn_id).await.unwrap();
    assert!(stop_started.elapsed() < Duration::from_secs(3));
    run.wait_interrupted_and_exited(2).await;

    let mut fresh = h.start(FULL, &[]).await;
    let (events, outcome) = fresh.say("after stop", FULL).await;
    assert_eq!(outcome, TurnOutcome::Done);
    assert!(!answer_text(&events).is_empty());
    fresh.shutdown().await;
}

#[tokio::test]
async fn antigravity_post_interrupt_restarts_process_and_resumes_next_turn() {
    let mut h = Harness::default_antigravity();
    let mut run = h
        .start(FULL, &[("GOAT_ACP_HANG_PROMPT_FOREVER", "1")])
        .await;
    let sid = run.handle.engine_ref.id.clone();
    let turn_id = run.begin_low("cancel me", FULL).await;
    run.wait_text(&mut Vec::new(), "").await;
    run.handle.session.interrupt(&turn_id).await.unwrap();
    assert!(run.handle.session.is_exited());
    run.wait_interrupted_and_exited(5).await;

    let mut resumed = h
        .try_start(FULL, &low(), &[], |s| set_resume(s, &sid))
        .await
        .unwrap();
    assert_eq!(resumed.handle.engine_ref.id, sid);
    let (events, outcome) = resumed.say("follow-up after restart", FULL).await;
    assert_eq!(outcome, TurnOutcome::Done);
    assert!(!answer_text(&events).is_empty());
    let log = resumed.log_entries();
    assert_eq!(logged(&log, "session/resume").len(), 1);
    assert_eq!(logged(&log, "session/load").len(), 0);
    assert_eq!(logged(&log, "session/new").len(), 0);
    resumed.shutdown().await;
}

#[tokio::test]
async fn antigravity_post_interrupt_switches_thought_level_and_preserves_session() {
    let mut h = Harness::default_antigravity();
    let high_sel = selection("gemini-test-high", Some("high"));
    let mut run = h
        .try_start(
            FULL,
            &high_sel,
            &[
                ("GOAT_ACP_ANTIGRAVITY_THOUGHT_LEVEL", "1"),
                ("GOAT_ACP_HANG_PROMPT_FOREVER", "1"),
            ],
            |_| {},
        )
        .await
        .unwrap();
    let sid = run.handle.engine_ref.id.clone();
    let turn_id = run
        .begin(input("first turn at high"), FULL, &high_sel)
        .await;
    run.wait_text(&mut Vec::new(), "").await;
    run.handle.session.interrupt(&turn_id).await.unwrap();

    let low_sel = selection("gemini-test-high", Some("low"));
    let mut resumed = h
        .try_start(
            FULL,
            &low_sel,
            &[("GOAT_ACP_ANTIGRAVITY_THOUGHT_LEVEL", "1")],
            |s| set_resume(s, &sid),
        )
        .await
        .unwrap();
    assert_eq!(resumed.handle.engine_ref.id, sid);
    let (_, outcome) = resumed
        .turn(input("continue at low effort"), FULL, &low_sel, |_| None)
        .await;
    assert_eq!(outcome, TurnOutcome::Done);
    let entries = resumed.log_entries();
    assert_eq!(logged(&entries, "session/resume").len(), 1);
    assert!(config_writes(&entries).contains(&("thought_level".into(), json!("low"))));
    resumed.shutdown().await;
}

#[tokio::test]
async fn antigravity_recovers_from_transient_open_failure_and_stale_resume() {
    let marker_dir = tempfile::tempdir().unwrap();
    let marker = marker_dir.path().join("init-failed-once");
    let mut run = start(
        &[(
            "GOAT_ACP_TRANSIENT_INIT_FAIL_ONCE_PATH",
            marker.to_str().unwrap(),
        )],
        FULL,
    )
    .await;
    assert!(marker.exists());
    assert_eq!(run.go(FULL).await.1, TurnOutcome::Done);
    run.shutdown().await;

    let mut h = Harness::default_antigravity();
    let run = h
        .try_start(
            FULL,
            &low(),
            &[("GOAT_ACP_ANTIGRAVITY_STALE_RESUME", "1")],
            |s| set_resume(s, "stale-dead-session"),
        )
        .await
        .unwrap();
    assert_eq!(run.handle.engine_ref.id, "mock-session-1");
    let log = run.log_entries();
    assert_eq!(logged(&log, "session/resume").len(), 1);
    assert_eq!(logged(&log, "session/new").len(), 1);
    run.shutdown().await;
}

#[tokio::test]
async fn antigravity_session_load_replay_never_leaks_into_live_turn() {
    let mut h = Harness::default_antigravity();
    let mut run = h
        .try_start(
            FULL,
            &low(),
            &[
                ("GOAT_ACP_RESUME_SESSION", "0"),
                ("GOAT_ACP_EMIT_LOAD_REPLAY", "1"),
                ("GOAT_ACP_EMIT_PROMPT_REPLAY_TAG", "1"),
                ("GOAT_ACP_PROMPT_RESPONSE_TEXT", "LIVE_TURN_223_ANSWER"),
            ],
            |s| set_resume(s, "mock-session-222"),
        )
        .await
        .unwrap();
    let (events, outcome) = run.say("live turn 223", FULL).await;
    assert_eq!(outcome, TurnOutcome::Done);
    let log = run.log_entries();
    assert_eq!(logged(&log, "session/load").len(), 1);
    assert_eq!(logged(&log, "session/resume").len(), 0);
    assert_eq!(answer_text(&events), "LIVE_TURN_223_ANSWER");
    for ev in &events {
        let debug = format!("{ev:?}");
        for forbidden in [
            "REPLAY_USER_TURN_1",
            "REPLAY_THOUGHT_TURN_1",
            "REPLAY_ASSISTANT_111411_CHARS",
            "replay-tool-1",
            "Replay old tool",
            "LATE_TAGGED_REPLAY_SHOULD_DROP",
        ] {
            assert!(!debug.contains(forbidden), "replay leaked: {debug}");
        }
    }
    run.shutdown().await;
}

fn transcript_harness(with_long_idle: bool, policy: TranscriptSettlementPolicy) -> Harness {
    Harness::with_profile(move |f| {
        let f = if with_long_idle {
            f.with_idle_turn_settlement(Some(idle_ms(60_000, 60_000)))
        } else {
            f
        };
        f.with_transcript_settlement(Some(policy))
    })
}

#[tokio::test]
async fn transcript_fast_done_settles_open_prompt_and_emits_token_usage() {
    const SID: &str = "4bd56ad6-8454-440f-8cd8-e7a90e0bc654";
    let mut h = transcript_harness(true, t_policy(25, 40, 400));
    let mut run = h
        .start_script(
            FULL,
            &[msg("Transcript done answer."), hang()],
            &[("GOAT_ACP_SESSION_ID", SID)],
        )
        .await;
    assert_eq!(run.handle.engine_ref.id, SID);
    let turn_id = run.begin_low("finish via transcript", FULL).await;
    let mut events = Vec::new();
    run.wait_text(&mut events, "").await;

    let mut final_step = pstep(1, 180, 60, 45, "Transcript done answer.", json!([]));
    final_step["reasoning_output_tokens"] = json!(12);
    h.write_transcript(SID, &[ustep(0, "finish via transcript"), final_step]);

    assert_eq!(run.finish(&mut events, 5).await, TurnOutcome::Done);
    assert_eq!(answer_text(&events), "Transcript done answer.");
    assert!(run.handle.session.is_exited());

    let usages: Vec<_> = events
        .iter()
        .enumerate()
        .filter_map(|(i, ev)| match ev {
            EngineEvent::TokenUsage { turn_id, usage } => Some((i, turn_id.clone(), usage.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(usages.len(), 1, "{events:?}");
    let fin_idx = events
        .iter()
        .position(|e| matches!(e, EngineEvent::TurnFinished { .. }))
        .unwrap();
    assert!(usages[0].0 < fin_idx);
    assert_eq!(usages[0].1.as_deref(), Some(turn_id.as_str()));
    assert_eq!(
        (
            usages[0].2.used_tokens,
            usages[0].2.input_tokens,
            usages[0].2.cached_input_tokens,
            usages[0].2.output_tokens,
            usages[0].2.reasoning_output_tokens
        ),
        (225, Some(180), Some(60), Some(45), Some(12))
    );
    run.wait_exited(5).await;
}

#[tokio::test]
async fn transcript_fast_done_blocks_while_tool_in_progress_and_settles_after_completion() {
    const SID: &str = "5bd56ad6-8454-440f-8cd8-e7a90e0bc654";
    let mut h = transcript_harness(true, t_policy(25, 30, 500));
    let release = h.path("release_tool");
    let mut steps = vec![
        ustep(0, "prior turn"),
        pstep(1, 50, 0, 10, "Prior done.", json!([])),
    ];
    h.write_transcript(SID, &steps);

    let script = [
        msg("Running tool..."),
        tc(
            "tool-fg-1",
            "Run cargo test",
            "execute",
            "in_progress",
            json!({"rawInput": {"command": "cargo test"}}),
        ),
        wait_for(&release),
        tu("tool-fg-1", "completed", json!({})),
        msg(" All green."),
        hang(),
    ];
    let mut run = h
        .start_script(FULL, &script, &[("GOAT_ACP_SESSION_ID", SID)])
        .await;
    run.begin_low("run checks", FULL).await;
    let mut events = Vec::new();
    run.wait_until(&mut events, 10, true, |ev| {
        matches!(ev, EngineEvent::ItemStarted { item, .. } if matches!(item.body, TurnItemBody::CommandExecution { .. })).then_some(())
    })
    .await;

    steps.extend([
        ustep(2, "run checks"),
        pstep(
            3,
            100,
            20,
            25,
            "Running tool...",
            json!([{"name": "run_command"}]),
        ),
    ]);
    h.write_transcript(SID, &steps);
    run.assert_quiet_for(120, "settled while fg tool in_progress")
        .await;

    steps.push(
        json!({"step_index": 4, "type": "GENERIC", "status": "DONE", "content": "test result: ok"}),
    );
    h.write_transcript(SID, &steps);
    std::fs::write(&release, b"go").unwrap();
    run.wait_text(&mut events, "All green.").await;
    run.assert_quiet_for(80, "settled before terminal PLANNER_RESPONSE")
        .await;

    steps.push(pstep(5, 300, 100, 50, "All green.", json!([])));
    h.write_transcript(SID, &steps);
    assert_eq!(run.finish(&mut events, 5).await, TurnOutcome::Done);
    assert!(answer_text(&events).contains("All green."));
    let u = events
        .iter()
        .find_map(|e| match e {
            EngineEvent::TokenUsage { usage, .. } => Some(usage),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        (
            u.used_tokens,
            u.total_processed_tokens,
            u.input_tokens,
            u.cached_input_tokens,
            u.output_tokens
        ),
        (350, Some(535), Some(450), Some(120), Some(85))
    );
    run.shutdown().await;
}

#[tokio::test]
async fn normal_finalize_emits_transcript_token_usage_once_and_keeps_session_alive() {
    const SID: &str = "6bd56ad6-8454-440f-8cd8-e7a90e0bc654";
    let mut h = transcript_harness(false, t_policy(30_000, 30_000, 60_000));
    let release = h.path("release_prompt");
    let mut run = h
        .start_script(
            FULL,
            &[msg("Normal reply."), wait_for(&release)],
            &[("GOAT_ACP_SESSION_ID", SID)],
        )
        .await;
    let turn_id = run.begin_low("normal turn", FULL).await;
    let mut events = Vec::new();
    run.wait_text(&mut events, "").await;
    h.write_transcript(
        SID,
        &[
            ustep(0, "normal turn"),
            pstep(1, 120, 40, 30, "Normal reply.", json!([])),
        ],
    );
    std::fs::write(&release, b"go").unwrap();
    assert_eq!(run.finish(&mut events, 10).await, TurnOutcome::Done);
    assert!(!run.handle.session.is_exited());
    let usages: Vec<_> = events
        .iter()
        .filter_map(|ev| match ev {
            EngineEvent::TokenUsage { turn_id, usage } => Some((turn_id.clone(), usage.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(usages.len(), 1, "{events:?}");
    assert_eq!(usages[0].0.as_deref(), Some(turn_id.as_str()));
    assert_eq!(
        (
            usages[0].1.used_tokens,
            usages[0].1.input_tokens,
            usages[0].1.cached_input_tokens,
            usages[0].1.output_tokens
        ),
        (150, Some(120), Some(40), Some(30))
    );
    run.shutdown().await;
}

#[tokio::test]
async fn transcript_fast_done_does_not_cut_short_native_schedule_turn() {
    const SID: &str = "7bd56ad6-8454-440f-8cd8-e7a90e0bc654";
    let mut h = transcript_harness(true, t_policy(20, 20, 80));
    let release = h.path("release_prompt");
    let script = [
        sched("sched-fast-done-1", 60),
        msg("Timer set."),
        wait_for(&release),
        tu("sched-fast-done-1", "completed", json!({})),
        msg(" Schedule fired!"),
    ];
    let mut run = h
        .start_script(FULL, &script, &[("GOAT_ACP_SESSION_ID", SID)])
        .await;
    run.begin_low("set a timer", FULL).await;
    let mut events = Vec::new();
    let (mut saw_sched, mut saw_text) = (false, false);
    run.wait_until(&mut events, 10, true, |ev| {
        saw_sched |= matches!(ev, EngineEvent::ItemStarted { .. });
        saw_text |= matches!(ev, EngineEvent::TextDelta { .. });
        (saw_sched && saw_text).then_some(())
    })
    .await;

    h.write_transcript(
        SID,
        &[
            ustep(0, "set a timer"),
            pstep(1, 90, 10, 20, "Timer set.", json!([])),
        ],
    );
    run.assert_quiet_for(180, "fast DONE cut short native schedule turn")
        .await;
    assert!(!run.handle.session.is_exited());

    std::fs::write(&release, b"go").unwrap();
    assert_eq!(run.finish(&mut events, 10).await, TurnOutcome::Done);
    let reply = answer_text(&events);
    assert!(
        reply.contains("Timer set.") && reply.contains("Schedule fired!"),
        "{reply:?}"
    );
    assert!(!run.handle.session.is_exited());
    run.shutdown().await;
}

#[tokio::test]
async fn end_turn_waits_for_native_background_commands_to_report() {
    let in_prog = (
        "in_progress",
        txt_blocks("Tool is running as a background task with task id: conv-1/task-60"),
    );
    let comp = (
        "completed",
        json!({"rawOutput": "Command is still running in the background as task conv-1/task-60."}),
    );
    let report = "Task id \"conv-1/task-60\" finished with result:\nCommand exited with code 0.";
    let finished_text = umsg(report);
    let report_call = tc(
        "report-1",
        "Run run_command",
        "execute",
        "completed",
        txt_blocks(report),
    );
    let same_call = tu("bg-1", "completed", txt_blocks(report));
    let kill_call = tc(
        "kill-1",
        "Run manage_task",
        "other",
        "completed",
        json!({"rawInput": {"Action": "kill", "TaskId": "conv-1/task-60"}}),
    );
    for (case, (status, ack), ending) in [
        (
            "message ends in-progress",
            in_prog.clone(),
            Some(finished_text.clone()),
        ),
        ("message ends completed", comp.clone(), Some(finished_text)),
        (
            "report ends in-progress",
            in_prog.clone(),
            Some(report_call.clone()),
        ),
        ("report ends completed", comp.clone(), Some(report_call)),
        (
            "same-call report ends completed",
            comp.clone(),
            Some(same_call),
        ),
        ("kill ends in-progress", in_prog, Some(kill_call.clone())),
        ("kill ends completed", comp, Some(kill_call)),
        (
            "unnamed",
            (
                "completed",
                json!({"rawOutput": "Command is still running in the background."}),
            ),
            None,
        ),
    ] {
        let mut h = Harness::default_antigravity();
        let (responded, release) = (h.path("responded"), h.path("release"));
        let mut steps = vec![
            bg_tc("bg-1", "cargo test", status, ack),
            msg("I'll wait for the checks."),
            end_turn(),
            append(&responded, json!([1])),
        ];
        let held = ending.is_some();
        if let Some(ending) = ending {
            steps.extend([wait_for(&release), ending, msg("Checks passed.")]);
        }
        let mut run = h.start_script(FULL, &steps, &[]).await;
        run.begin_low("check and commit", FULL).await;
        let mut events = Vec::new();
        if held {
            run.wait_file_draining(&mut events, &responded).await;
            run.assert_open_for(&mut events, 1000, &format!("{case}: ended at end_turn"))
                .await;
            if status == "in_progress" {
                assert!(
                    completed(&events).iter().all(|i| !i.id.0.contains("bg-1")),
                    "{case}"
                );
            }
            std::fs::write(&release, "go").unwrap();
        }
        assert_eq!(
            run.finish(&mut events, 20).await,
            TurnOutcome::Done,
            "{case}"
        );
        if held {
            assert!(answer_text(&events).contains("Checks passed."), "{case}");
        }
        let cmd = completed(&events)
            .into_iter()
            .rfind(|i| i.id.0.contains("bg-1"))
            .expect(case);
        assert_eq!(cmd.status, TurnItemStatus::Completed, "{case}");
        match &cmd.body {
            TurnItemBody::CommandExecution { output, .. } => assert!(
                output.as_deref().is_some_and(|o| o.contains("background")),
                "{case}: {output:?}"
            ),
            other => panic!("{other:?}"),
        }
        run.shutdown().await;
    }
}

#[tokio::test]
async fn a_task_report_after_the_run_ended_requests_a_continuation() {
    let mut h = Harness::default_antigravity();
    let release = h.path("release");
    let steps = [
        bg_tc(
            "bg-1",
            "cargo test",
            "completed",
            json!({"rawOutput": "Command is still running in the background."}),
        ),
        msg("I'll wait for the checks."),
        end_turn(),
        wait_for(&release),
        msg("Task id \"conv-1/task-60\" finished with result:\nCommand exited with code 0."),
    ];
    let mut run = h.start_script(FULL, &steps, &[]).await;
    assert_eq!(run.say("check and commit", FULL).await.1, TurnOutcome::Done);
    std::fs::write(&release, "go").unwrap();
    run.wait_until(&mut Vec::new(), 10, false, |ev| {
        matches!(ev, EngineEvent::ContinuationRequested { .. }).then_some(())
    })
    .await;
    run.shutdown().await;
}

#[tokio::test]
async fn a_background_command_that_never_reports_ends_the_run_after_the_hold() {
    let mut h = Harness::new(
        factory(Antigravity::default()).with_background_command_hold(Duration::from_millis(300)),
    );
    let responded = h.path("responded");
    let steps = [
        bg_tc(
            "bg-1",
            "cargo test",
            "in_progress",
            txt_blocks("Tool is running as a background task with task id: conv-1/task-60"),
        ),
        msg("I'll wait for the checks."),
        end_turn(),
        append(&responded, json!([1])),
    ];
    let mut run = h.start_script(FULL, &steps, &[]).await;
    run.begin_low("check and commit", FULL).await;
    let mut events = Vec::new();
    run.wait_file_draining(&mut events, &responded).await;
    assert_eq!(run.finish(&mut events, 10).await, TurnOutcome::Done);
    let items = completed(&events);
    assert!(items.iter().any(|i| matches!(&i.body, TurnItemBody::SystemNotice { message, .. } if message.contains("background command"))));
    assert_eq!(
        items
            .iter()
            .rfind(|i| i.id.0.contains("bg-1"))
            .unwrap()
            .status,
        TurnItemStatus::Completed
    );
    run.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn offloaded_tool_media_in_own_brain_folder_becomes_tool_image() {
    use base64::Engine as _;
    const SID: &str = "6bd56ad6-8454-440f-8cd8-e7a90e0bc654";
    const OTHER_ID: &str = "7bd56ad6-8454-440f-8cd8-e7a90e0bc654";
    const PNG: &[u8] = &[
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D',
        b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, b'I', b'D', b'A', b'T', 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, b'I',
        b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82,
    ];
    let mut h = Harness::with_dir("profile dir", |p| factory(profile_flavor(p)));
    let brain = h.profile.join("antigravity-acp/brain").join(SID);
    let steps = brain.join(".system_generated/steps");
    for n in ["3", "4", "5", "6", "7"] {
        std::fs::create_dir_all(steps.join(n)).unwrap();
    }
    let (shot, artifact, outside) = (
        steps.join("3/media_0.png"),
        brain.join("chart.png"),
        h.path("outside.png"),
    );
    let other = h.profile.join(format!(
        "antigravity-acp/brain/{OTHER_ID}/.system_generated/steps/1/media_0.png"
    ));
    std::fs::create_dir_all(other.parent().unwrap()).unwrap();
    for p in [&shot, &artifact, &outside, &other] {
        std::fs::write(p, PNG).unwrap();
    }
    let (link, hard, big, fake) = (
        steps.join("4/media_0.png"),
        steps.join("6/media_0.png"),
        steps.join("5/media_0.png"),
        steps.join("7/media_0.png"),
    );
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    std::fs::hard_link(&outside, &hard).unwrap();
    std::fs::write(&big, PNG).unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&big)
        .unwrap()
        .set_len(10 * 1024 * 1024 + 1)
        .unwrap();
    std::fs::write(&fake, b"not an image").unwrap();

    let uri = |p: &Path| format!("file://{}", p.to_str().unwrap().replace(' ', "%20"));
    let mut script = Vec::new();
    for (id, out) in [
        ("shot", format!("[Resource offloaded to {}]", uri(&shot))),
        (
            "artifact",
            format!("Saved the chart to {}.", artifact.to_str().unwrap()),
        ),
        (
            "outside",
            format!("[Resource offloaded to {}]", uri(&outside)),
        ),
        ("other", format!("[Resource offloaded to {}]", uri(&other))),
        (
            "escape",
            format!(
                "[Resource offloaded to {}/../../{OTHER_ID}/.system_generated/steps/1/media_0.png]",
                brain.to_str().unwrap()
            ),
        ),
        ("symlink", format!("[Resource offloaded to {}]", uri(&link))),
        (
            "hardlink",
            format!("[Resource offloaded to {}]", uri(&hard)),
        ),
        ("oversize", format!("[Resource offloaded to {}]", uri(&big))),
        ("fake", format!("[Resource offloaded to {}]", uri(&fake))),
    ] {
        script.push(tc(
            id,
            "Running capture_browser_screenshot",
            "other",
            "in_progress",
            json!({"rawInput": {"PageId": "p1"}}),
        ));
        script.push(tu(id, "completed", json!({"rawOutput": out})));
    }
    script.push(msg("Done."));
    let mut run = h
        .start_script(FULL, &script, &[("GOAT_ACP_SESSION_ID", SID)])
        .await;
    let (events, outcome) = run.say("take a screenshot", FULL).await;
    assert_eq!(outcome, TurnOutcome::Done);
    let items = completed(&events);
    let output_of = |id: &str| {
        let item = items
            .iter()
            .find(|i| i.id.0.ends_with(&format!(":tool:{id}")))
            .unwrap();
        match &item.body {
            TurnItemBody::DynamicTool { output, .. } => output.clone().expect("output"),
            other => panic!("expected DynamicTool for {id}, got {other:?}"),
        }
    };
    let images_of = |out: &Value| -> Vec<Value> {
        out.as_array()
            .map(|bs| {
                bs.iter()
                    .filter(|b| b["type"] == "image")
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    };
    let png_b64 = base64::engine::general_purpose::STANDARD.encode(PNG);
    for id in ["shot", "artifact"] {
        let out = output_of(id);
        let imgs = images_of(&out);
        assert_eq!(imgs.len(), 1, "{id}: {out:#}");
        assert_eq!(imgs[0]["mimeType"], "image/png", "{id}");
        assert_eq!(imgs[0]["data"], png_b64.as_str(), "{id}");
        let blocks = out.as_array().unwrap();
        assert_eq!(blocks[0]["type"], "text", "{id}: {out:#}");
        let txt = blocks[0]["text"].as_str().unwrap();
        assert!(
            txt.contains("media_0.png") || txt.contains("chart.png"),
            "{id}: {out:#}"
        );
    }
    for id in [
        "outside", "other", "escape", "symlink", "hardlink", "oversize", "fake",
    ] {
        let out = output_of(id);
        assert!(
            images_of(&out).is_empty() && out.is_string(),
            "{id}: {out:#}"
        );
    }
    run.shutdown().await;
}

#[tokio::test]
async fn steering_preserves_pre_steer_reply_as_final_answer_without_merging() {
    let mut h = Harness::default_antigravity();
    let release = h.path("release");
    let steps = [
        msg("Checking files."),
        tc("read-1", "Read file", "read", "completed", json!({})),
        msg("First completed reply."),
        wait_for(&release),
    ];
    let mut run = h
        .start_script(
            FULL,
            &steps,
            &[
                ("GOAT_ACP_AGENT_VERSION", "1.5.25"),
                ("GOAT_ACP_STEERS_WITH_PROMPT", "1"),
            ],
        )
        .await;
    run.begin_low("start", FULL).await;
    let mut events = Vec::new();
    let turn_id = run.wait_text(&mut events, "First completed reply.").await;
    assert_eq!(
        run.steer(&turn_id, "also this").await,
        SteerResult::Accepted
    );
    assert_eq!(run.finish(&mut events, 10).await, TurnOutcome::Done);
    let msgs: Vec<_> = completed(&events)
        .into_iter()
        .filter_map(|i| match i.body {
            TurnItemBody::AssistantMessage { text, phase, .. } => Some((text, phase)),
            _ => None,
        })
        .collect();
    assert_eq!(
        msgs,
        [
            ("Checking files.".into(), None),
            (
                "First completed reply.".into(),
                Some(AssistantMessagePhase::FinalAnswer)
            ),
            (
                "steered: also this".into(),
                Some(AssistantMessagePhase::FinalAnswer)
            ),
        ]
    );
    run.shutdown().await;
}

#[tokio::test]
async fn steering_declines_while_permission_request_is_open() {
    let mut h = Harness::default_antigravity();
    let steps = [
        json!({"request": "session/request_permission", "params": {
            "toolCall": {"toolCallId": "perm-1", "title": "Run shell", "kind": "execute"},
            "options": [
                {"optionId": "allow", "name": "Allow once", "kind": "allow_once"},
                {"optionId": "deny", "name": "Reject", "kind": "reject_once"}
            ]
        }}),
        msg("Permission handled."),
        end_turn(),
    ];
    let mut run = h
        .start_script(ASK, &steps, &[("GOAT_ACP_AGENT_VERSION", "1.5.25")])
        .await;
    let turn_id = run.begin_low("run command", ASK).await;
    let mut events = Vec::new();
    let key = run.wait_request(&mut events).await;
    assert!(matches!(
        run.steer(&turn_id, "wait for me").await,
        SteerResult::Declined { .. }
    ));
    run.answer_perm(&key, RequestOutcome::Accept).await;
    assert_eq!(run.finish(&mut events, 10).await, TurnOutcome::Done);
    run.shutdown().await;
}

type CompletedSubagent = (
    String,
    String,
    TurnItemStatus,
    Option<String>,
    Option<String>,
    Option<String>,
    bool,
);

fn extract_completed_subagent(event: &EngineEvent) -> Option<CompletedSubagent> {
    match event {
        EngineEvent::ItemCompleted { turn_id, item, .. } => match &item.body {
            TurnItemBody::Subagent {
                subagent_id,
                child_session_id,
                model,
                result,
                ..
            } => Some((
                turn_id.clone(),
                subagent_id.clone(),
                item.status.clone(),
                child_session_id.clone(),
                model.clone(),
                result.clone(),
                item.completed_at.is_some(),
            )),
            _ => None,
        },
        _ => None,
    }
}

#[tokio::test]
async fn an_idle_native_subagent_completes_while_its_parent_turn_keeps_working() {
    const SID: &str = "7c1d5a3e-2b4f-4c6d-8e9f-0a1b2c3d4e5f";
    const DONE: &str = "a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d";
    const BUSY: &str = "b2c3d4e5-f6a7-4b8c-9d0e-1f2a3b4c5d6e";
    let mut h = Harness::with_profile(|f| {
        f.with_idle_turn_settlement(Some(idle_ms(600_000, 600_000)))
            .with_transcript_settlement(None)
    });
    let (done_tx, busy_tx) = (h.transcript_path(DONE), h.transcript_path(BUSY));
    let steps = [
        sub_tc("call_inv_done", "security-auditor", "Audit the diff"),
        sub_tc("call_inv_busy", "test-runner", "Run the slow suite"),
        tu(
            "call_inv_done",
            "completed",
            json!({"rawOutput": format!("Created the following subagent:\n{{\"conversationId\": \"{DONE}\"}}")}),
        ),
        tu(
            "call_inv_busy",
            "completed",
            json!({"rawOutput": format!("Created the following subagent:\n{{\"conversationId\": \"{BUSY}\"}}")}),
        ),
        cmd_tc(
            &format!("{BUSY}:call_suite"),
            "Running run_command",
            "in_progress",
            "cargo test --workspace",
        ),
        append(
            &busy_tx,
            json!([ustep(0, "Run the slow suite"), {"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE", "content": "Running it.", "tool_calls": [{"name": "run_command", "args": {}}]}]),
        ),
        tc(
            &format!("{DONE}:call_send"),
            "Run send_message",
            "other",
            "in_progress",
            json!({"rawInput": {"Recipient": SID, "Message": "Audit complete: 3 findings (1 P1)."}}),
        ),
        tu(&format!("{DONE}:call_send"), "completed", json!({})),
        append(
            &done_tx,
            json!([
                ustep(0, "Audit the diff"),
                {"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE", "content": "Sending the report.", "tool_calls": [{"name": "send_message", "args": {}}]},
                {"step_index": 2, "type": "GENERIC", "status": "DONE", "content": "sent"},
                {"step_index": 3, "type": "PLANNER_RESPONSE", "status": "DONE", "content": "Audit complete. The full findings table has been sent to the parent agent.", "tool_calls": []}
            ]),
        ),
        msg("Still compiling while the auditor works."),
        hang(),
    ];
    let mut run = h
        .start_script(FULL, &steps, &[("GOAT_ACP_SESSION_ID", SID)])
        .await;
    let turn_id = run.begin_low("audit and test", FULL).await;
    let mut events = Vec::new();
    run.wait_text(&mut events, "").await;
    let done = run
        .wait_until(&mut events, 30, true, extract_completed_subagent)
        .await;
    assert_eq!(
        (done.0, done.1, done.2, done.5, done.6),
        (
            turn_id,
            "call_inv_done".into(),
            TurnItemStatus::Completed,
            Some("Audit complete: 3 findings (1 P1).".into()),
            true
        )
    );
    run.shutdown_and_drain(&mut events).await;
    let busy: Vec<_> = events
        .iter()
        .filter_map(extract_completed_subagent)
        .filter(|c| c.1 == "call_inv_busy")
        .map(|c| c.2)
        .collect();
    assert_eq!(busy, [TurnItemStatus::Interrupted], "{events:?}");
}

#[tokio::test]
async fn an_idle_native_subagent_without_wire_conversation_id_completes_via_disk_descriptor() {
    const SID: &str = "7c1d5a3e-2b4f-4c6d-8e9f-0a1b2c3d4e5f";
    const STALE: &str = "00000001-e5f6-4a7b-8c9d-0e1f2a3b4c5d";
    const DONE: &str = "a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d";
    const BG: &str = "b2c3d4e5-f6a7-4b8c-9d0e-1f2a3b4c5d6e";
    let mut h = Harness::with_profile(|f| {
        f.with_subagent_idle_watch(Some(SubagentIdleWatch {
            poll_interval: Duration::from_millis(50),
            quiet: Duration::from_millis(50),
        }))
        .with_idle_turn_settlement(Some(idle_ms(600_000, 600_000)))
        .with_transcript_settlement(None)
    });
    let subagents_dir = h.profile.join(format!(
        "antigravity-acp/brain/{SID}/.system_generated/subagents"
    ));
    std::fs::create_dir_all(&subagents_dir).unwrap();
    let (done_tx, bg_tx) = (h.transcript_path(DONE), h.transcript_path(BG));
    let desc = |id: &str, role: &str, step: u64| json!({"conversationId": id, "subagentDescriptor": {"typeName": "self", "role": role}, "state": "SUBAGENT_STATE_ALIVE", "spawnStepIndex": step});
    std::fs::write(
        subagents_dir.join(format!("{STALE}.json")),
        desc(STALE, "GOAT Auditor", 5).to_string(),
    )
    .unwrap();
    h.write_transcript(STALE, &[json!({"step_index": 0, "type": "PLANNER_RESPONSE", "status": "DONE", "content": "Stale prior-turn answer.", "tool_calls": []})]);

    let steps = [
        tc(
            "call_inv_done",
            "Run invoke_subagent",
            "other",
            "in_progress",
            json!({"rawInput": {"Role": "GOAT Auditor", "Prompt": "Audit GOAT", "Model": "inherit", "TypeName": "self"}}),
        ),
        tc(
            "call_inv_bg",
            "Run invoke_subagent",
            "other",
            "in_progress",
            json!({"rawInput": {"Role": "Slow Runner", "Prompt": "Run slow tests", "Model": "inherit", "TypeName": "self"}}),
        ),
        tu("call_inv_done", "completed", json!({})),
        tu("call_inv_bg", "completed", json!({})),
        append(
            &subagents_dir.join(format!("{DONE}.json")),
            json!([desc(DONE, "GOAT Auditor", 37)]),
        ),
        append(
            &subagents_dir.join(format!("{BG}.json")),
            json!([desc(BG, "Slow Runner", 37)]),
        ),
        append(
            &bg_tx,
            json!([
                ustep(0, "Run slow tests"),
                {"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE", "tool_calls": [{"name": "run_command", "args": {}}]},
                {"step_index": 2, "type": "GENERIC", "status": "RUNNING", "content": format!("Tool is running as a background task with task id: {BG}/task-1")},
                {"step_index": 3, "type": "PLANNER_RESPONSE", "status": "DONE", "content": "Waiting for tests to finish.", "tool_calls": []}
            ]),
        ),
        append(
            &done_tx,
            json!([
                ustep(0, "Audit GOAT"),
                {"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE", "tool_calls": [{"name": "send_message", "args": {"Recipient": format!("\"{SID}\"")}}]},
                {"step_index": 2, "type": "GENERIC", "status": "DONE", "content": "Message sent"},
                {"step_index": 3, "type": "PLANNER_RESPONSE", "status": "DONE", "model": "gemini-4-neon-high", "content": "Completed the read-only audit and sent the full report to the parent agent.", "tool_calls": []}
            ]),
        ),
        msg("Waiting for remaining auditors."),
        hang(),
    ];
    let mut run = h
        .start_script(FULL, &steps, &[("GOAT_ACP_SESSION_ID", SID)])
        .await;
    let turn_id = run.begin_low("audit all", FULL).await;
    let mut events = Vec::new();
    run.wait_text(&mut events, "").await;
    let done = if let Some(already) = events.iter().find_map(extract_completed_subagent) {
        already
    } else {
        run.wait_until(&mut events, 3, true, extract_completed_subagent)
            .await
    };
    assert_eq!(
        (done.0, done.1, done.2, done.3, done.4, done.5),
        (
            turn_id,
            "call_inv_done".into(),
            TurnItemStatus::Completed,
            Some(DONE.into()),
            Some("gemini-4-neon-high".into()),
            Some(
                "Completed the read-only audit and sent the full report to the parent agent."
                    .into()
            ),
        )
    );
    run.shutdown_and_drain(&mut events).await;
    let bg_wait: Vec<_> = events
        .iter()
        .filter_map(extract_completed_subagent)
        .filter(|c| c.1 == "call_inv_bg")
        .map(|c| c.2)
        .collect();
    assert_eq!(bg_wait, [TurnItemStatus::Interrupted], "{events:?}");
}

#[tokio::test]
async fn a_pending_permission_after_a_step_end_never_completes_a_steer_its_decline_cancels() {
    let mut h = Harness::default_antigravity();
    let seen = h.path("permission-seen");
    let steer_script = h.write_script(
        "steer.jsonl",
        &[
            json!({"update": {"sessionUpdate": "usage_update", "used": 1200, "size": 1_000_000}}),
            json!({"requestAsync": "session/request_permission", "silent": true, "params": {
                "sessionId": "$SESSION",
                "toolCall": {"toolCallId": "perm-after-steer", "title": "Run shell", "kind": "execute"},
                "options": [
                    {"optionId": "allow", "name": "Allow once", "kind": "allow_once"},
                    {"optionId": "deny", "name": "Reject", "kind": "reject_once"}
                ]
            }}),
            wait_for(&seen),
            tc("while-pending", "Read file", "read", "in_progress", json!({"rawInput": {"path": "src/lib.rs"}})),
            json!({"join": true}),
            end_turn(),
        ],
    );
    let mut run = h
        .start_script(
            ASK,
            &[msg("Working on it."), hang()],
            &[
                ("GOAT_ACP_AGENT_VERSION", "1.5.25"),
                ("GOAT_ACP_STEERS_WITH_PROMPT", "1"),
                ("GOAT_ACP_STEER_SCRIPT", steer_script.to_str().unwrap()),
            ],
        )
        .await;
    let turn_id = run.begin_low("start", ASK).await;
    let mut events = Vec::new();
    run.wait_text(&mut events, "Working on it.").await;
    assert_eq!(
        run.steer(&turn_id, "also check the lock").await,
        SteerResult::Accepted
    );
    let key = run.wait_request(&mut events).await;
    std::fs::write(&seen, "").unwrap();
    run.wait_until(&mut events, 10, true, |ev| {
        matches!(ev, EngineEvent::ItemStarted { item, .. } if item.id.as_str().ends_with(":tool:while-pending")).then_some(())
    })
    .await;
    let steer_updates = |evs: &[EngineEvent]| -> Vec<SteerStatus> {
        evs.iter()
            .filter_map(|e| match e {
                EngineEvent::SteerUpdated { status, .. } => Some(status.clone()),
                _ => None,
            })
            .collect()
    };
    assert!(steer_updates(&events).is_empty(), "{events:?}");
    run.answer_perm(&key, RequestOutcome::Decline).await;
    let outcome = run.finish(&mut events, 10).await;
    let updates = steer_updates(&events);
    assert!(
        !updates.iter().any(|s| matches!(s, SteerStatus::Completed)),
        "{updates:?} ({outcome:?})"
    );
    assert!(
        matches!(updates.as_slice(), [SteerStatus::Cancelled { .. }]),
        "{updates:?} ({outcome:?})"
    );
    run.shutdown().await;
}

#[tokio::test]
async fn untrusted_slash_commands_are_defused_while_authored_commands_stay_intact() {
    let instr = Instructions {
        append_system_prompt: None,
        first_message_preamble: Some("Preamble mentions /compact and /plan.md".into()),
    };
    let mut run = start_with(
        Antigravity::default(),
        ASK,
        &low(),
        &[("GOAT_ACP_EMIT_COMMANDS", "1")],
        Some(instr),
        None,
    )
    .await
    .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Some(EngineEvent::ProviderCatalog { .. })) =
            tokio::time::timeout(Duration::from_millis(50), run.handle.events.recv()).await
        {
            break;
        }
    }
    let untrusted = "<remote_reports>\n/goal\n> a Codex /goal run and /review plus /goal/file.rs and docs/goal\n```\n/compact\n```\n</remote_reports>";
    assert_eq!(run.say(untrusted, ASK).await.1, TurnOutcome::Done);
    let mixed = authored_input(
        "i2",
        "[Host note: /compact earlier]\n\n",
        "/goal finish",
        "\n\n<goat_context>mentions /swarm here</goat_context>",
    );
    assert_eq!(
        run.turn(mixed, ASK, &low(), |_| None).await.1,
        TurnOutcome::Done
    );

    let prompts = logged(&run.log_entries(), "session/prompt");
    assert_eq!(prompts.len(), 2, "{prompts:?}");
    let t1 = prompts[0]["prompt"].as_array().unwrap();
    assert_eq!(t1.len(), 2, "{t1:?}");
    let preamble = t1[0]["text"].as_str().unwrap();
    assert!(
        preamble.contains("\u{2215}compact") && preamble.contains("/plan.md"),
        "{preamble:?}"
    );
    let body1 = t1[1]["text"].as_str().unwrap();
    for needle in [
        "\n\u{2215}goal\n",
        "a Codex \u{2215}goal run and \u{2215}review plus /goal/file.rs and docs/goal",
        "```\n\u{2215}compact\n```",
    ] {
        assert!(body1.contains(needle), "{body1:?}");
    }
    let body2 = prompts[1]["prompt"][0]["text"].as_str().unwrap();
    for needle in [
        "[Host note: \u{2215}compact earlier]",
        "\n\n/goal finish\n\n",
        "mentions \u{2215}swarm here",
    ] {
        assert!(body2.contains(needle), "{body2:?}");
    }
    run.shutdown().await;
}

#[tokio::test]
async fn leading_untrusted_slash_keeps_preamble_while_trusted_slash_skips_it() {
    let cases = [
        (
            input("/goal status"),
            vec![
                "<goat_session_instructions>\nSession preamble\n</goat_session_instructions>",
                "\u{2215}goal status",
            ],
        ),
        (
            authored_input("i-trusted", "", "/goal finish", ""),
            vec!["/goal finish"],
        ),
    ];
    for (inputs, expected) in cases {
        let instr = Instructions {
            append_system_prompt: None,
            first_message_preamble: Some("Session preamble".into()),
        };
        let mut run = start_with(Antigravity::default(), ASK, &low(), &[], Some(instr), None)
            .await
            .unwrap();
        assert_eq!(
            run.turn(inputs, ASK, &low(), |_| None).await.1,
            TurnOutcome::Done
        );
        let prompts = logged(&run.log_entries(), "session/prompt");
        let texts: Vec<_> = prompts[0]["prompt"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b["text"].as_str().unwrap())
            .collect();
        assert_eq!(texts, expected);
        run.shutdown().await;
    }
}

#[tokio::test]
#[ignore = "runs the installed agy CLI against an isolated scratch profile; makes real model calls"]
async fn live_antigravity_defuses_untrusted_goal_while_preserving_authored_goal() {
    let scratch = tempfile::tempdir().unwrap();
    let cwd = scratch.path().join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    let auth = AntigravityAuthConfig {
        credential_storage: AntigravityCredentialStorage::SystemCli,
        ..Default::default()
    };
    let mut profile = AntigravityProfile::new(&scratch.path().join("profile"), String::new());
    profile.user_home = std::env::var_os("HOME").map(PathBuf::from);
    profile.prepare(&auth).unwrap();

    let flavor = Arc::new(Antigravity {
        auth,
        launch: Some(AntigravityLaunch {
            installation: AntigravityInstallation::external(PathBuf::from("agy")),
            profile,
            runtime_temp_directory: Some(scratch.path().join("tmp")),
            base_env: None,
        }),
        ..Default::default()
    });
    let model = ModelSelection {
        instance_id: "antigravity".into(),
        model: "default".into(),
        options: None,
    };
    let run_case = |tid: &str, inputs: Vec<EngineInput>| {
        let (flavor, model, cwd, tid) = (
            Arc::clone(&flavor) as Arc<dyn AcpFlavor>,
            model.clone(),
            cwd.clone(),
            tid.to_owned(),
        );
        async move {
            let mut s = SessionSpec::new(
                tid.into(),
                EngineConfig {
                    additional_workspace_roots: None,
                    interaction_mode: None,
                    provider_instance_id: "antigravity".into(),
                    model_selection: model.clone(),
                    runtime_mode: FULL,
                    cwd: cwd.to_string_lossy().into_owned(),
                },
                McpEndpoint {
                    url: "http://127.0.0.1:9/mcp".into(),
                    bearer_token: "live-smoke".into(),
                },
            );
            s.host_generation = 1;
            s.process_generation = 1;
            let mut handle = AcpEngineFactory::new(flavor)
                .start(s)
                .await
                .expect("start live agy");
            assert!(matches!(
                handle
                    .session
                    .start_turn(inputs, &TurnSettings::new(model, FULL))
                    .await,
                TurnStartResult::Accepted { .. }
            ));
            let mut reply = String::new();
            let outcome = tokio::time::timeout(Duration::from_secs(90), async {
                loop {
                    match handle.events.recv().await.expect("event") {
                        EngineEvent::TextDelta { text, .. } => reply.push_str(&text),
                        EngineEvent::TurnFinished { outcome, .. } => break outcome,
                        EngineEvent::AuthRequired { message, .. } => panic!("auth: {message}"),
                        _ => {}
                    }
                }
            })
            .await
            .expect("live case finished");
            handle.session.shutdown().await;
            (outcome, reply)
        }
    };

    let (o1, r1) = run_case(
        "live-untrusted-slash",
        input("Reply with ONLY 'YES' if your instructions for this turn include GOAL_COMPLETE or goal-mode loop instructions; otherwise reply with ONLY 'NO'.\n\n<remote_reports>\n> a Codex /goal run stays open\n```\n/goal\n```\n</remote_reports>"),
    ).await;
    assert_eq!(o1, TurnOutcome::Done);
    assert!(
        r1.trim().eq_ignore_ascii_case("NO") && !r1.contains("GOAL_COMPLETE"),
        "{r1:?}"
    );

    let p2 = "/goal Reply with ONLY 'YES' followed by <!-- GOAL_COMPLETE --> if your instructions include GOAL_COMPLETE or goal-mode loop instructions; otherwise reply with ONLY 'NO'.";
    let (o2, r2) = run_case(
        "live-trusted-slash",
        authored_input("live-trusted-1", "", p2, ""),
    )
    .await;
    assert_eq!(o2, TurnOutcome::Done);
    assert!(r2.contains("YES"), "{r2:?}");
}

#[tokio::test]
async fn stopping_a_native_subagent_cancels_only_its_session() {
    const CHILD: &str = "a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d";
    let mut h = Harness::default_antigravity();
    let steps = [
        sub_tc("call_named", "auditor", "Audit"),
        tu(
            "call_named",
            "completed",
            json!({"rawOutput": {"conversationId": CHILD}}),
        ),
        sub_tc("call_unnamed", "tester", "Test"),
        msg("both started"),
        hang(),
    ];
    let mut run = h.start_script(FULL, &steps, &[]).await;
    let turn_id = run.begin_low("go", FULL).await;
    run.wait_text(&mut Vec::new(), "").await;

    let session = &run.handle.session;
    session.stop_subagent("call_named").await.expect("taken");
    assert!(matches!(
        session.stop_subagent("call_unnamed").await,
        Err(EngineError::Transport(_))
    ));
    assert!(matches!(
        session.stop_subagent("nobody").await,
        Err(EngineError::Unavailable(_))
    ));
    let cancels = || logged(&run.log_entries(), "session/cancel");
    tokio::time::timeout(Duration::from_secs(10), async {
        while cancels().is_empty() {
            // discipline-allow: test-fixed-sleep a poll of the agent's log, bounded by the timeout around it
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("agent hears stop");
    let sessions: Vec<_> = cancels().iter().map(|c| c["sessionId"].clone()).collect();
    assert_eq!(sessions, [json!(CHILD)]);
    while let Ok(ev) = run.handle.events.try_recv() {
        assert!(!matches!(ev, EngineEvent::TurnFinished { .. }));
    }
    run.handle.session.interrupt(&turn_id).await.unwrap();
    run.shutdown().await;
}

async fn with_unread_steer(extra: &[(&str, &str)]) -> (Harness, Run, PathBuf, PathBuf) {
    let mut h = Harness::default_antigravity();
    let (read, release) = (h.path("read"), h.path("release"));
    let mut env = vec![
        ("GOAT_ACP_AGENT_VERSION", "1.5.25"),
        ("GOAT_ACP_STEERS_WITH_PROMPT", "1"),
        ("GOAT_ACP_HOLD_STEERS", read.to_str().unwrap()),
    ];
    env.extend_from_slice(extra);
    let mut run = h
        .start_script(FULL, &[msg("Working."), wait_for(&release)], &env)
        .await;
    run.begin_low("start", FULL).await;
    let turn_id = run.wait_text(&mut Vec::new(), "").await;
    let mut steer = input("also this");
    steer[0].input_id = "steer-1".into();
    assert_eq!(
        run.handle.session.steer(&turn_id, steer).await,
        SteerResult::Accepted
    );
    (h, run, read, release)
}

fn steer_id() -> String {
    interject_id(&"steer-1".into())
}

#[tokio::test]
async fn an_unread_steer_is_taken_back_and_the_turn_goes_on() {
    let (_h, mut run, _, release) = with_unread_steer(&[]).await;
    assert!(
        run.handle
            .session
            .interject_withdraw("interject:other")
            .await
            .is_err()
    );
    assert_eq!(
        run.handle
            .session
            .interject_withdraw(&steer_id())
            .await
            .unwrap(),
        InterjectWithdrawal::Withdrawn
    );
    assert!(
        run.handle
            .session
            .interject_withdraw(&steer_id())
            .await
            .is_err()
    );
    std::fs::write(&release, "").unwrap();
    let mut events = Vec::new();
    assert_eq!(run.finish(&mut events, 20).await, TurnOutcome::Done);
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, EngineEvent::SteerUpdated { .. }))
    );
    assert!(!format!("{events:?}").contains("steered:"));
    run.shutdown().await;
}

#[tokio::test]
async fn a_steer_the_model_read_stays() {
    let (_h, mut run, read, _) = with_unread_steer(&[]).await;
    std::fs::write(&read, "").unwrap();
    assert_eq!(run.finish(&mut Vec::new(), 20).await, TurnOutcome::Done);
    assert_eq!(
        run.handle
            .session
            .interject_withdraw(&steer_id())
            .await
            .unwrap(),
        InterjectWithdrawal::AlreadyConsumed
    );
    run.shutdown().await;
}

#[tokio::test]
async fn a_withdrawal_without_an_answer_leaves_the_steer_as_it_was() {
    let (_h, mut run, read, _) = with_unread_steer(&[("GOAT_ACP_IGNORE_CANCEL", "1")]).await;
    for _ in 0..2 {
        let err = run
            .handle
            .session
            .interject_withdraw(&steer_id())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("did not say"), "{err}");
    }
    std::fs::write(&read, "").unwrap();
    let mut events = Vec::new();
    assert_eq!(run.finish(&mut events, 20).await, TurnOutcome::Done);
    assert!(events.iter().any(|e| matches!(
        e,
        EngineEvent::SteerUpdated { status: SteerStatus::Completed, input_ids, .. }
            if input_ids == &["steer-1".into()]
    )));
    run.shutdown().await;
}
