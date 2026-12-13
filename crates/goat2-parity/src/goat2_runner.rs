//! Pure scenario-to-host translation and replay preparation for the GOAT 2 runner.
use std::collections::BTreeMap;

use goat2_contracts::{
    card::ThreadKind as HostKind,
    ids::{InputId, RequestId, ThreadId},
    log::{InputMode, RequestOutcome},
    model::{ModelSelection, RuntimeMode as HostMode},
    subscribe::ClientFrame,
};
use serde_json::Value;

use crate::scenario::{RuntimeMode, SendMode, Step, ThreadDecl, ThreadKind};
use crate::trace::{RequestEnd, TerminalRefusal};

/// Replace placeholders in JSON frame values only, retaining all other record metadata.
pub fn materialize_transcript(bytes: &[u8], workspace: &str) -> Result<Vec<u8>, String> {
    fn replace(value: &mut Value, workspace: &str) {
        match value {
            Value::String(s) => *s = s.replace("<workspace>", workspace),
            Value::Array(values) => values.iter_mut().for_each(|v| replace(v, workspace)),
            Value::Object(values) => values.values_mut().for_each(|v| replace(v, workspace)),
            _ => {}
        }
    }
    crate::transcript::parse(bytes).map_err(|e| e.to_string())?;
    let text = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for line in text.lines() {
        let mut record: Value = serde_json::from_str(line).map_err(|e| e.to_string())?;
        if let Some(frame) = record.get_mut("frame") {
            replace(frame, workspace);
        }
        serde_json::to_writer(&mut out, &record).map_err(|e| e.to_string())?;
        out.push(b'\n');
    }
    Ok(out)
}

fn host_kind(kind: &ThreadKind) -> HostKind {
    match kind {
        ThreadKind::User => HostKind::User,
        ThreadKind::Bot => HostKind::Bot,
        ThreadKind::Worker => HostKind::Worker,
    }
}

fn host_mode(mode: &RuntimeMode) -> HostMode {
    match mode {
        RuntimeMode::ApprovalRequired => HostMode::ApprovalRequired,
        RuntimeMode::AutoAcceptEdits => HostMode::AutoAcceptEdits,
        RuntimeMode::Auto => HostMode::Auto,
        RuntimeMode::FullAccess => HostMode::FullAccess,
    }
}

fn host_outcome(outcome: &RequestEnd) -> Result<RequestOutcome, String> {
    serde_json::to_value(outcome)
        .and_then(serde_json::from_value)
        .map_err(|e| format!("request outcome: {e}"))
}

/// What a step needs from the run so far to become a host command.
pub struct StepContext<'a> {
    pub decls: &'a BTreeMap<String, ThreadDecl>,
    /// Host ids by scenario alias: started threads, and the made-up ids of absent ones.
    pub threads: &'a BTreeMap<String, ThreadId>,
    /// Accepted inputs by their scenario alias (the client request id).
    pub inputs: &'a BTreeMap<String, InputId>,
    /// Each thread's requests by alias, in open order (`q1` is the first).
    pub requests: &'a BTreeMap<String, Vec<RequestId>>,
    pub workspace: &'a str,
    /// The recording's model, for threads that do not inherit one.
    pub model: &'a str,
    /// The provider instance of the recording's engine (`codex`, or the ACP flavor's).
    pub instance: &'a str,
}

/// Translate a command step using IDs previously observed in the host log.
/// Await and unsupported control steps are handled by the driver, not this function.
pub fn command_for_step(step: &Step, ctx: &StepContext<'_>) -> Result<Option<ClientFrame>, String> {
    let thread = |alias: &str| {
        ctx.threads
            .get(alias)
            .cloned()
            .ok_or_else(|| format!("thread {alias} has not started"))
    };
    let input_id = |alias: &str| {
        ctx.inputs
            .get(alias)
            .cloned()
            .ok_or_else(|| format!("input {alias} has not been accepted"))
    };
    let decl = |alias: &str| {
        ctx.decls
            .get(alias)
            .ok_or_else(|| format!("unknown thread {alias}"))
    };
    let selection = |model: &str| ModelSelection {
        instance_id: ctx.instance.into(),
        model: model.into(),
        options: None,
    };
    let frame = match step {
        Step::Send {
            id,
            thread: alias,
            input,
            text,
            mode,
            ..
        } => match ctx.threads.get(alias) {
            Some(thread_id) => ClientFrame::SendInput {
                machine: None,
                req_id: id.clone(),
                client_request_id: input.clone(),
                thread_id: thread_id.clone(),
                text: text.clone(),
                mode: match mode {
                    SendMode::Start | SendMode::Queue => InputMode::Followup,
                    SendMode::Steer => InputMode::Steer,
                    SendMode::Interrupt => InputMode::Interrupt,
                },
                attachments: None,
                workspace_strategy: None,
                context_records: None,
                model_override: None,
            },
            // A thread's first send starts it, as v1's first message does.
            None => {
                let decl = decl(alias)?;
                ClientFrame::StartThread {
                    interaction_mode: None,
                    attachments: None,
                    machine: None,
                    req_id: id.clone(),
                    client_request_id: input.clone(),
                    kind: host_kind(&decl.kind),
                    title: None,
                    bot_id: None,
                    parent: decl.parent.as_deref().map(thread).transpose()?,
                    side_chat_of: None,
                    model_selection: Some(selection(ctx.model)),
                    runtime_mode: Some(HostMode::FullAccess),
                    cwd: Some(ctx.workspace.into()),
                    text: Some(text.clone()),
                    mode: None,
                    workspace_strategy: None,
                    project_id: None,
                    context_records: None,
                }
            }
        },
        Step::Start {
            id,
            thread: alias,
            kind,
            side_chat_of,
            input,
            text,
            model,
            runtime_mode,
        } => {
            if ctx.threads.contains_key(alias) {
                return Err(format!("thread {alias} has already started"));
            }
            let side = side_chat_of.as_deref().map(thread).transpose()?;
            // A side chat sends no engine settings: the host copies the main thread's.
            ClientFrame::StartThread {
                interaction_mode: None,
                attachments: None,
                machine: None,
                req_id: id.clone(),
                client_request_id: input.clone().unwrap_or_else(|| id.clone()),
                kind: host_kind(kind),
                title: None,
                bot_id: None,
                parent: decl(alias)?.parent.as_deref().map(thread).transpose()?,
                model_selection: match (model, &side) {
                    (Some(model), _) => Some(selection(model)),
                    (None, Some(_)) => None,
                    (None, None) => Some(selection(ctx.model)),
                },
                runtime_mode: match (runtime_mode, &side) {
                    (Some(mode), _) => Some(host_mode(mode)),
                    (None, Some(_)) => None,
                    (None, None) => Some(HostMode::FullAccess),
                },
                cwd: side.is_none().then(|| ctx.workspace.into()),
                side_chat_of: side,
                text: text.clone(),
                mode: None,
                workspace_strategy: None,
                project_id: None,
                context_records: None,
            }
        }
        Step::Archive {
            id,
            thread: alias,
            archived,
        } => ClientFrame::ArchiveThread {
            req_id: id.clone(),
            client_request_id: id.clone(),
            thread_id: thread(alias)?,
            archived: *archived,
            machine: None,
        },
        Step::Resolve {
            id,
            thread: alias,
            request,
            outcome,
            text,
            answers,
        } => {
            let n: usize = request
                .strip_prefix('q')
                .and_then(|n| n.parse().ok())
                .ok_or_else(|| format!("invalid request alias {request}"))?;
            let request_id = ctx
                .requests
                .get(alias)
                .and_then(|r| r.get(n.checked_sub(1)?))
                .cloned()
                .ok_or_else(|| format!("request {request} of {alias} has not opened"))?;
            ClientFrame::ResolveRequest {
                machine: None,
                req_id: id.clone(),
                client_request_id: id.clone(),
                thread_id: thread(alias)?,
                request_id,
                outcome: host_outcome(outcome)?,
                text: text.clone(),
                answers: answers.clone(),
                option_id: None,
            }
        }
        Step::Interrupt {
            id, thread: alias, ..
        } => ClientFrame::StopThread {
            machine: None,
            req_id: id.clone(),
            client_request_id: id.clone(),
            thread_id: thread(alias)?,
        },
        Step::QueueEdit {
            id,
            thread: alias,
            input,
            text,
        } => ClientFrame::EditQueued {
            machine: None,
            req_id: id.clone(),
            client_request_id: id.clone(),
            thread_id: thread(alias)?,
            input_id: input_id(input)?,
            text: text.clone(),
            expected_queue_revision: None,
        },
        Step::QueueCancel {
            id,
            thread: alias,
            input,
        } => ClientFrame::CancelQueued {
            machine: None,
            req_id: id.clone(),
            client_request_id: id.clone(),
            thread_id: thread(alias)?,
            input_id: input_id(input)?,
            expected_queue_revision: None,
        },
        Step::QueuePromote {
            id,
            thread: alias,
            input,
        } => ClientFrame::PromoteToSteer {
            machine: None,
            req_id: id.clone(),
            client_request_id: id.clone(),
            thread_id: thread(alias)?,
            input_id: input_id(input)?,
        },
        Step::QueueReorder {
            id,
            thread: alias,
            order,
        } => ClientFrame::ReorderQueued {
            machine: None,
            req_id: id.clone(),
            client_request_id: id.clone(),
            thread_id: thread(alias)?,
            input_ids: order
                .iter()
                .map(|s| input_id(s))
                .collect::<Result<_, _>>()?,
            expected_queue_revision: None,
        },
        Step::Await { .. } => return Ok(None),
        Step::RemoteWorkerStart { .. }
        | Step::RemoteWorkerStop { .. }
        | Step::Mcp { .. }
        | Step::AwaitCall { .. }
        | Step::RestartHost { .. }
        | Step::AdvanceClock { .. }
        | Step::ReleaseGate { .. }
        | Step::TerminalInput { .. }
        | Step::TerminalResize { .. }
        | Step::TerminalSubscribe { .. }
        | Step::TerminalOpen { .. } => {
            return Err("step is not supported by the GOAT 2 runner".into());
        }
    };
    Ok(Some(frame))
}

/// A terminal step as the frame the runner sends: its JSON (with any `malformed` field already
/// replaced), its `type`, and the ids a reply carries (`reqId` of an open, `subId` of a
/// subscribe).
#[derive(Debug, Clone, PartialEq)]
pub struct TerminalFrame {
    pub value: Value,
    pub frame_type: String,
    pub req_id: Option<String>,
    pub sub_id: Option<String>,
}

/// Translate a terminal step (None for any other step). `threads` maps started aliases to host ids;
/// an open's `cwd` is resolved under `workspace`.
pub fn terminal_frame(
    step: &Step,
    threads: &BTreeMap<String, ThreadId>,
    workspace: &str,
) -> Result<Option<TerminalFrame>, String> {
    let (frame, malformed) = match step {
        Step::TerminalInput {
            terminal,
            data,
            repeat,
            malformed,
            ..
        } => (
            ClientFrame::TerminalInput {
                terminal_id: terminal.clone(),
                data: data.repeat(repeat.unwrap_or(1) as usize),
                thread_id: None,
                machine: None,
            },
            malformed,
        ),
        Step::TerminalResize {
            terminal,
            cols,
            rows,
            malformed,
            ..
        } => (
            ClientFrame::TerminalResize {
                terminal_id: terminal.clone(),
                cols: *cols,
                rows: *rows,
                thread_id: None,
                machine: None,
            },
            malformed,
        ),
        Step::TerminalSubscribe {
            id,
            terminal,
            cols,
            rows,
            malformed,
            ..
        } => (
            ClientFrame::SubscribeTerminal {
                sub_id: format!("term:{id}"),
                terminal_id: terminal.clone(),
                after: None,
                cols: *cols,
                rows: *rows,
                thread_id: None,
                machine: None,
                resize_notifications: None,
            },
            malformed,
        ),
        Step::TerminalOpen {
            id,
            thread,
            cols,
            rows,
            cwd,
            malformed,
        } => (
            ClientFrame::TerminalOpen {
                req_id: format!("term:{id}"),
                client_request_id: id.clone(),
                thread_id: threads
                    .get(thread)
                    .cloned()
                    .ok_or_else(|| format!("thread {thread} has not started"))?,
                cwd: cwd
                    .as_ref()
                    .map(|c| format!("{}/{c}", workspace.trim_end_matches('/'))),
                shell: None,
                cols: *cols,
                rows: *rows,
                machine: None,
            },
            malformed,
        ),
        _ => return Ok(None),
    };
    let mut value = serde_json::to_value(&frame).map_err(|e| e.to_string())?;
    for (field, bad) in malformed.iter().flatten() {
        let slot = value
            .get_mut(field)
            .ok_or_else(|| format!("the frame has no field {field}"))?;
        *slot = bad.clone();
    }
    let text = |key: &str| value[key].as_str().map(str::to_owned);
    Ok(Some(TerminalFrame {
        frame_type: text("type").unwrap_or_default(),
        req_id: text("reqId"),
        sub_id: text("subId"),
        value,
    }))
}

/// What a host reply to a terminal frame says, and the terminal it names. The host's texts are its
/// own constants (`goat2-host` terminal/ws.rs `input_problem`, `grid_problem`, terminal/service.rs
/// `TerminalError`, `check_cwd`; ws/mod.rs `bad_frame_message`); any other reply is `other`.
pub fn terminal_refusal(frame: &TerminalFrame, reply: &Value) -> (TerminalRefusal, Option<String>) {
    let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    match reply["type"].as_str() {
        Some("error") => {
            if reply["subId"].is_string() && reply["subId"].as_str() != frame.sub_id.as_deref() {
                return (TerminalRefusal::Other, None);
            }
            let message = text(&reply["message"]);
            match reply["code"].as_str() {
                // A frame the host could not read: the reply names only its type, never a field.
                Some("bad_frame")
                    if message == format!("not a valid {} frame", frame.frame_type) =>
                {
                    (TerminalRefusal::BadFrame, None)
                }
                Some("terminal_error") => {
                    let Some((named, rest)) = message.split_once(": ") else {
                        return (TerminalRefusal::Other, None);
                    };
                    let code = match rest {
                        "terminal input is empty" => TerminalRefusal::InputEmpty,
                        "terminal input is longer than 65536 characters; send it in parts" => {
                            TerminalRefusal::InputTooLong
                        }
                        "cols and rows must be at least 1"
                        | "cols must be at most 1000 and rows at most 500" => {
                            TerminalRefusal::GridOutOfRange
                        }
                        _ if rest == format!("terminal {named} is not attached") => {
                            TerminalRefusal::UnknownTerminal
                        }
                        _ => TerminalRefusal::Other,
                    };
                    (code, Some(named.to_owned()))
                }
                _ => (TerminalRefusal::Other, None),
            }
        }
        Some("command_result")
            if reply["ok"] == false && reply["reqId"].as_str() == frame.req_id.as_deref() =>
        {
            let message = text(&reply["error"]["message"]);
            let code = match reply["error"]["reason"].as_str() {
                Some("invalid_request")
                    if message == "cols and rows must be at least 1"
                        || message == "cols must be at most 1000 and rows at most 500" =>
                {
                    TerminalRefusal::GridOutOfRange
                }
                Some("invalid_request")
                    if message.starts_with("Terminal folder does not exist: ") =>
                {
                    TerminalRefusal::CwdNotFound
                }
                _ => TerminalRefusal::Other,
            };
            (code, None)
        }
        _ => (TerminalRefusal::Other, None),
    }
}

/// Drives one scenario through a real goat2-host process with the fake codex (see README).
pub mod drive {
    use super::{
        StepContext, command_for_step, materialize_transcript, terminal_frame, terminal_refusal,
    };
    use crate::{
        goat2_map::{AliasMap, alias_stamps},
        scenario::{
            AutoSettleAfter, AwaitCond, Engine, HostStop, LoadedScenario, SendMode, Step, step_id,
            terminal_step,
        },
        trace::{ObservedEvent, ObservedTrace, Outcome, StreamReport, TerminalRefusal, TraceEvent},
    };
    use goat2_contracts::{
        ParsedLine,
        ids::{InputId, RequestId, ThreadId},
        log::{LogEvent, RunOutcome},
        subscribe::ClientFrame,
    };
    use serde_json::Value;
    use std::{
        collections::{BTreeMap, BTreeSet},
        io::{BufRead, BufReader, Read, Write},
        net::TcpStream,
        path::{Path, PathBuf},
        process::{Child, Command, Stdio},
        time::{Duration, Instant},
    };
    use tungstenite::{Message, WebSocket, stream::MaybeTlsStream};

    const STEP_TIMEOUT: Duration = Duration::from_secs(60);
    /// The MCP bridge program an ACP session is told about (never run by the replay agent).
    const ACP_BRIDGE: &str = "goat2-acp-mcp-bridge";
    /// How long a host gets to stop by itself after its stdin closes (restart_host `clean`).
    const CLEAN_STOP: Duration = Duration::from_secs(10);
    /// How long the host must stay silent before the runner counts it as done (after a restart
    /// and at the end of a run).
    const QUIET: Duration = Duration::from_millis(800);
    /// The host answers a refused terminal frame at once; this only bounds a missing answer.
    const TERMINAL_REPLY: Duration = Duration::from_secs(10);
    /// After a terminal frame's first reply, how long a second reply to it is waited for.
    const TERMINAL_SETTLE: Duration = Duration::from_millis(300);

    /// A position in the host's global card order: (host generation, cardSeq). Every append
    /// changes its thread's card, and `cardSeq` orders card changes across threads, so a log
    /// line is placed at the first card change that folded it.
    type Key = (u64, u64);
    const END: Key = (u64::MAX, u64::MAX);

    /// What the runner saw, in arrival order.
    enum Seen {
        /// A log line by its per-thread sequence.
        Line {
            thread: ThreadId,
            seq: u64,
            text: String,
        },
        /// A refused command: `input` set for a send (input.refused), otherwise command.refused.
        /// `after` is the thread's latest line when the refusal arrived (none for a thread the
        /// host never created).
        Refused {
            thread: String,
            after: Option<u64>,
            key: Key,
            input: Option<String>,
            command: String,
            code: String,
        },
        /// The runner restarted the host, after the thread's latest line before it.
        Restarted {
            thread: ThreadId,
            after: u64,
            key: Key,
        },
        /// A host reply to a terminal step (terminal.refused), after the thread's latest line.
        Terminal {
            thread: String,
            after: Option<u64>,
            key: Key,
            step: String,
            code: TerminalRefusal,
            terminal: Option<String>,
        },
        /// The thread's card changed its needs-you counts once it had folded line `applied`.
        Needs {
            thread: ThreadId,
            applied: u64,
            key: Key,
            asks: u32,
            resends: u32,
        },
    }

    #[derive(Default)]
    struct Fold {
        /// Runs in start order: (run id, finished outcome).
        runs: Vec<(String, Option<RunOutcome>)>,
        accepted_runs: Vec<String>,
        inputs: BTreeMap<String, InputId>,
        /// Inputs accepted but not yet in a started run.
        waiting: Vec<InputId>,
        /// Requests in open order.
        requests: Vec<RequestId>,
        /// Reasons of failed runs, for the outcome when no engine session started.
        failures: Vec<String>,
    }
    impl Fold {
        fn apply(&mut self, event: &LogEvent) {
            match event {
                LogEvent::InputAccepted(e) => {
                    self.inputs
                        .insert(e.client_request_id.clone(), e.input_id.clone());
                    self.waiting.push(e.input_id.clone());
                }
                LogEvent::InputChanged(e) if e.cancelled == Some(true) => {
                    self.waiting.retain(|i| i != &e.input_id)
                }
                LogEvent::InputDelivered(e) => self.waiting.retain(|i| i != &e.input_id),
                LogEvent::RunStarted(e) => {
                    self.waiting.retain(|i| !e.input_ids.contains(i));
                    if !self.runs.iter().any(|(id, _)| id == e.run_id.as_str()) {
                        self.runs.push((e.run_id.to_string(), None));
                    }
                }
                LogEvent::RunAccepted(e) => self.accepted_runs.push(e.run_id.to_string()),
                LogEvent::RunFinished(e) => {
                    if e.outcome == RunOutcome::Failed {
                        self.failures
                            .push(e.reason.clone().unwrap_or_else(|| "run failed".into()));
                    }
                    if let Some(run) = self.runs.iter_mut().find(|(id, _)| id == e.run_id.as_str())
                    {
                        run.1 = Some(e.outcome.clone());
                    }
                }
                LogEvent::RequestOpened(e) if !self.requests.contains(&e.request_id) => {
                    self.requests.push(e.request_id.clone())
                }
                _ => {}
            }
        }
        fn run(&self, alias: &str) -> Option<&(String, Option<RunOutcome>)> {
            let n: usize = alias.strip_prefix('r')?.parse().ok()?;
            self.runs.get(n.checked_sub(1)?)
        }
        fn idle(&self) -> bool {
            !self.runs.is_empty()
                && self.runs.iter().all(|(_, o)| o.is_some())
                && self.waiting.is_empty()
        }
        fn holds(&self, cond: &AwaitCond) -> bool {
            match cond {
                AwaitCond::Idle => self.idle(),
                AwaitCond::Steerable { run } => self
                    .run(run)
                    .is_some_and(|(id, o)| o.is_none() && self.accepted_runs.contains(id)),
                // "running" is the run's own engine turn running (README), i.e. run.accepted.
                AwaitCond::RunStatus { run, status } => {
                    self.run(run)
                        .is_some_and(|(id, o)| match (status.as_str(), o) {
                            ("running", None) => self.accepted_runs.contains(id),
                            (status, o) => matches!(
                                (status, o),
                                ("completed", Some(RunOutcome::Completed))
                                    | ("interrupted", Some(RunOutcome::Interrupted))
                                    | ("failed", Some(RunOutcome::Failed))
                            ),
                        })
                }
            }
        }
    }

    struct Host {
        child: Child,
        ws: WebSocket<MaybeTlsStream<TcpStream>>,
        /// `127.0.0.1:<port>` of the host's server, for `/health`.
        addr: String,
    }
    impl Host {
        /// Waits until the host's startup recovery has finished (`/health` startup phase
        /// `operational`). The server answers before `Host::start` ends, and that start creates
        /// the main GOAT bot's home thread on a fresh data dir; a card subscription sent before
        /// it ends can catch up without that thread and see it appear later, as if a step had
        /// made it.
        fn wait_operational(&self, deadline: Instant) -> Result<(), String> {
            let mut last = String::from("no answer");
            while Instant::now() < deadline {
                match self.startup_phase() {
                    Ok(phase) if phase["phase"] == "operational" => return Ok(()),
                    Ok(phase) if phase["phase"] == "failed" => {
                        return Err(format!("the host's startup recovery failed: {phase}"));
                    }
                    Ok(phase) => last = phase.to_string(),
                    Err(err) => last = err,
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(format!(
                "the host never finished its startup recovery (last /health startup: {last})"
            ))
        }
        fn startup_phase(&self) -> Result<Value, String> {
            let mut stream = TcpStream::connect(&self.addr).map_err(|e| e.to_string())?;
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .map_err(|e| e.to_string())?;
            write!(
                stream,
                "GET /health HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
                self.addr
            )
            .map_err(|e| e.to_string())?;
            let mut response = String::new();
            stream
                .read_to_string(&mut response)
                .map_err(|e| e.to_string())?;
            let body = response
                .split_once("\r\n\r\n")
                .map(|(_, body)| body)
                .ok_or("a /health answer without a body")?;
            let health: Value = serde_json::from_str(body.trim())
                .map_err(|e| format!("/health body {body:?}: {e}"))?;
            Ok(health["startup"].clone())
        }
    }
    impl Drop for Host {
        fn drop(&mut self) {
            let _ = self.ws.close(None);
            drop(self.child.stdin.take());
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                if matches!(self.child.try_wait(), Ok(Some(_))) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    #[derive(Default)]
    struct Session {
        /// None only while the host restarts.
        host: Option<Host>,
        folds: BTreeMap<ThreadId, Fold>,
        seen: Vec<Seen>,
        lines: BTreeSet<(ThreadId, u64)>,
        results: BTreeMap<String, Value>,
        /// `error` frames since the last terminal step was sent.
        errors: Vec<Value>,
        /// Host ids by scenario alias (started threads and absent ones).
        threads: BTreeMap<String, ThreadId>,
        latest: BTreeMap<ThreadId, u64>,
        /// Per thread, in arrival order: (appliedSeq, key) of each card change.
        cards: BTreeMap<ThreadId, Vec<(u64, Key)>>,
        needs: BTreeMap<ThreadId, (u32, u32)>,
        /// Threads the host had before the scenario's first step (the GOAT bot's home thread).
        preexisting: BTreeSet<ThreadId>,
        cards_caught_up: bool,
        generation: u64,
        max_key: Key,
        last_change: Option<Instant>,
        /// Wall-clock start (ms) of each host, in order, for a settle's [SettledAt] place.
        host_starts: Vec<i64>,
        /// Threads whose subscription to the current host has caught up.
        caught_up: BTreeSet<ThreadId>,
    }
    impl Session {
        fn ws(&mut self) -> &mut WebSocket<MaybeTlsStream<TcpStream>> {
            &mut self.host.as_mut().expect("host is running").ws
        }
        fn send(&mut self, frame: &ClientFrame) -> Result<(), String> {
            self.send_value(&serde_json::to_value(frame).map_err(|e| e.to_string())?)
        }
        /// A frame as JSON, so a terminal step can send fields its type cannot hold.
        fn send_value(&mut self, frame: &Value) -> Result<(), String> {
            let text = serde_json::to_string(frame).map_err(|e| e.to_string())?;
            self.ws()
                .send(Message::text(text))
                .map_err(|e| e.to_string())
        }
        fn fold(&self, alias: &str) -> Option<&Fold> {
            self.folds.get(self.threads.get(alias)?)
        }
        /// A refused start must leave no thread behind: a card of a thread the scenario cannot
        /// name (no started or absent alias, not a thread the host had before the first step)
        /// is an error.
        fn stray_threads(&self) -> Option<String> {
            let named: BTreeSet<&ThreadId> = self.threads.values().collect();
            let strays: Vec<String> = self
                .needs
                .keys()
                .filter(|id| !named.contains(id) && !self.preexisting.contains(*id))
                .map(ToString::to_string)
                .collect();
            (!strays.is_empty()).then(|| {
                format!(
                    "the host has threads the scenario does not name: {}",
                    strays.join(", ")
                )
            })
        }
        fn inputs(&self) -> BTreeMap<String, InputId> {
            self.folds.values().flat_map(|f| f.inputs.clone()).collect()
        }
        fn subscribe(&mut self, alias: &str) -> Result<(), String> {
            let thread_id = self.threads[alias].clone();
            self.folds.entry(thread_id.clone()).or_default();
            // Test only (tests/goat2_runner.rs): a subscription answered late, as a loaded host
            // answers it, so the end-of-run wait is tested against lines that come after QUIET.
            if let Some(ms) = std::env::var("GOAT2_PARITY_SUBSCRIBE_DELAY_MS")
                .ok()
                .and_then(|v| v.parse::<u64>().ok())
            {
                std::thread::sleep(Duration::from_millis(ms));
            }
            self.send(&ClientFrame::SubscribeThread {
                sub_id: format!("t:{alias}"),
                thread_id,
                machine: None,
                after: None,
                compact_window: None,
                max_turns: None,
                max_bytes: None,
                accept_batches: None,
                include_inherited: None,
                fold_settled_turns: None,
            })
        }
        /// Read frames until pred holds or the deadline passes.
        fn pump(&mut self, deadline: Instant, mut pred: impl FnMut(&Self) -> bool) -> bool {
            loop {
                if pred(self) {
                    return true;
                }
                if Instant::now() >= deadline {
                    return false;
                }
                match self.ws().read() {
                    Ok(Message::Text(text)) => self.frame(text.as_str()),
                    Ok(_) => {}
                    Err(tungstenite::Error::Io(e))
                        if matches!(
                            e.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) => {}
                    Err(_) => return pred(self),
                }
            }
        }
        fn frame(&mut self, text: &str) {
            let Ok(frame) = serde_json::from_str::<Value>(text) else {
                return;
            };
            if std::env::var_os("GOAT2_PARITY_TRACE_FRAMES").is_some() {
                eprintln!("host frame: {}", text.chars().take(400).collect::<String>());
            }
            let thread = || ThreadId::from(frame["threadId"].as_str().unwrap_or_default());
            match frame["type"].as_str() {
                Some("thread_event") => self.line(thread(), &frame["line"]),
                // Subscribing replays from the latest checkpoint; read the lines before it.
                Some("thread_caught_up") => {
                    self.caught_up.insert(thread());
                    if let Some(seq) = frame["cursor"]["seq"].as_u64() {
                        let thread_id = thread();
                        let _ = self.send(&ClientFrame::ReadPage {
                            req_id: format!("page:{thread_id}"),
                            thread_id,
                            machine: None,
                            before: seq + 1,
                            limit: 500,
                            include_inherited: None,
                            inherited_cursor: None,
                        });
                    }
                }
                Some("page") => {
                    let thread_id = thread();
                    for line in frame["lines"].as_array().into_iter().flatten() {
                        self.line(thread_id.clone(), line);
                    }
                }
                Some("card_changed") => self.card(&frame["card"]),
                Some("cards_caught_up") => self.cards_caught_up = true,
                Some("command_result") => {
                    if let Some(id) = frame["reqId"].as_str() {
                        self.results.insert(id.to_owned(), frame.clone());
                    }
                }
                Some("error") => self.errors.push(frame.clone()),
                _ => {}
            }
        }
        fn card(&mut self, card: &Value) {
            let (Some(id), Some(applied), Some(card_seq)) = (
                card["id"].as_str(),
                card["appliedSeq"].as_u64(),
                card["cardSeq"].as_u64(),
            ) else {
                return;
            };
            let thread = ThreadId::from(id);
            if !self.cards_caught_up && self.generation == 0 {
                self.preexisting.insert(thread.clone());
            }
            let key = (self.generation, card_seq);
            self.max_key = self.max_key.max(key);
            self.last_change = Some(Instant::now());
            self.cards
                .entry(thread.clone())
                .or_default()
                .push((applied, key));
            let counts = (
                card["openAsks"].as_u64().unwrap_or(0) as u32,
                card["openResends"].as_u64().unwrap_or(0) as u32,
            );
            let before = self.needs.insert(thread.clone(), counts);
            if before.unwrap_or((0, 0)) != counts {
                self.seen.push(Seen::Needs {
                    thread,
                    applied,
                    key,
                    asks: counts.0,
                    resends: counts.1,
                });
            }
        }
        fn line(&mut self, thread: ThreadId, line: &Value) {
            let Some(seq) = line["seq"].as_u64() else {
                return;
            };
            if !self.lines.insert((thread.clone(), seq)) {
                return;
            }
            let latest = self.latest.entry(thread.clone()).or_default();
            *latest = (*latest).max(seq);
            self.last_change = Some(Instant::now());
            let text = line.to_string();
            if let Ok(ParsedLine::Known(parsed)) = goat2_contracts::parse_log_line(&text) {
                self.folds
                    .entry(thread.clone())
                    .or_default()
                    .apply(&parsed.event);
            }
            self.seen.push(Seen::Line { thread, seq, text });
        }
        fn command(&mut self, req_id: &str, frame: &ClientFrame) -> Result<Value, String> {
            self.send(frame)?;
            let deadline = Instant::now() + STEP_TIMEOUT;
            if !self.pump(deadline, |s| s.results.contains_key(req_id)) {
                return Err(format!("no command_result for {req_id}"));
            }
            Ok(self.results[req_id].clone())
        }
        /// The key of a thread's line: the first card change that folded it.
        fn line_key(&self, thread: &ThreadId, seq: u64) -> Key {
            self.cards
                .get(thread)
                .and_then(|c| c.iter().find(|(applied, _)| *applied >= seq))
                .map_or(END, |(_, key)| *key)
        }
    }

    fn sibling(name: &str) -> PathBuf {
        let exe = std::env::current_exe().unwrap_or_default();
        let dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
        // Test binaries live in target/<profile>/deps; the bins one level up.
        let direct = dir.join(name);
        if direct.is_file() {
            direct
        } else {
            dir.parent().map(|p| p.join(name)).unwrap_or(direct)
        }
    }

    fn token() -> String {
        use std::hash::{BuildHasher, Hasher};
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos(),
        );
        h.write_u32(std::process::id());
        format!("{:016x}{:08x}", h.finish(), std::process::id())
    }

    /// Removes inherited GOAT 2 host-runtime and Electron Node-mode variables from a spawned
    /// test `goat2-host` so self-hosted runs inside GOAT 2 never inherit the live host's data
    /// directory, owner id, port, or bundled helper paths.
    pub fn scrub_inherited_host_env(command: &mut Command) {
        const KEYS: &[&str] = &[
            "GOAT2_HOST_TOKEN",
            "GOAT2_PASSKEY_BRIDGE_TOKEN",
            "GOAT2_PASSKEY_BRIDGE_SOCKET",
            "GOAT2_PASSKEY_HELPER",
            "GOAT2_DATA_DIR",
            "GOAT2_HOST_PORT",
            "GOAT2_HOST_OWNER",
            "GOAT2_APP_OWNER_ID",
            "GOAT2_SERVICE_UNIT",
            "GOAT2_SHELL_ENV",
            "GOAT2_ENGINE_HELPER_ENTRY",
            "GOAT2_ENGINE_HELPER_NODE",
            "GOAT2_ENGINE_HELPER_RUN_AS_NODE",
            "GOAT2_FORGE_HELPER_ENTRY",
            "GOAT2_FORGE_HELPER_NODE",
            "GOAT2_FORGE_HELPER_RUN_AS_NODE",
            "GOAT2_SPEECH_ENGINE_DIR",
            "GOAT2_CUA_HELPER",
            "GOAT2_CUA_DRIVER",
            "ELECTRON_RUN_AS_NODE",
        ];
        for key in KEYS {
            command.env_remove(key);
        }
        for (name, _) in std::env::vars_os() {
            let text = name.to_string_lossy();
            let upper = text.to_ascii_uppercase();
            if upper.starts_with("GOAT_")
                || upper.starts_with("T3CODE_")
                || upper.starts_with("T3_ACP_MCP_")
                || KEYS.contains(&upper.as_str())
            {
                command.env_remove(&name);
            }
        }
    }

    /// The environment that keeps a parity host away from this machine's terminal core: the
    /// core socket and its state dir are in the run's folder, and the `hc` program that would
    /// start a core is the run's sentinel (crates/goat2-host/src/terminal/paths.rs). No core
    /// listens on the socket, so any core call starts `hc` (terminal/service.rs `client`), and
    /// the sentinel records it ([install_core_sentinel], [core_contact]).
    pub fn terminal_isolation(base: &Path) -> Vec<(&'static str, PathBuf)> {
        vec![
            ("HC_SOCKET", base.join("hc/core.sock")),
            ("HC_SESSION", PathBuf::from("goat2-parity")),
            ("XDG_STATE_HOME", base.join("hc/state")),
            ("GOAT2_HC_BIN", base.join(CORE_SENTINEL)),
        ]
    }

    /// The `hc` stand-in of a run, and the file it appends its arguments to when a host runs it.
    const CORE_SENTINEL: &str = "hc/sentinel-hc";
    const CORE_CONTACTED: &str = "hc/core-contacted";

    /// Writes the run's `hc` stand-in: it records that it ran (one line of arguments per run) beside
    /// itself and fails, so the host gets no core and the run can tell the core was asked for.
    /// The stand-in is a `/bin/sh` script, so only Unix can run it; elsewhere it is written but not
    /// marked executable.
    pub fn install_core_sentinel(base: &Path) -> Result<(), String> {
        let path = base.join(CORE_SENTINEL);
        std::fs::write(
            &path,
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$(dirname \"$0\")/core-contacted\"\nexit 1\n",
        )
        .map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// Why the run fails if a host has asked for a terminal core: no scenario step opens a
    /// terminal, so every refused frame must be answered before the core. `after` is the last
    /// step sent (None: before the first).
    pub fn core_contact(base: &Path, after: Option<&str>) -> Option<String> {
        let calls = std::fs::read_to_string(base.join(CORE_CONTACTED)).ok()?;
        let calls: Vec<&str> = calls.lines().collect();
        let when = after.map_or_else(|| "before the first step".to_owned(), str::to_owned);
        Some(format!(
            "{when}: the host contacted the terminal core (hc run {} time(s): {:?}); no step opens a terminal",
            calls.len(),
            calls
        ))
    }

    /// Wall clock in milliseconds since the epoch.
    fn wall_ms() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as i64)
    }

    /// Stop a host the way an app leaving does: close the socket and its stdin, then wait for
    /// it to exit by itself. A host that does not, or exits with a failure, fails the run.
    fn stop_cleanly(host: &mut Host) -> Result<(), String> {
        let _ = host.ws.close(None);
        let _ = host.ws.flush();
        drop(host.child.stdin.take());
        let deadline = Instant::now() + CLEAN_STOP;
        loop {
            match host.child.try_wait() {
                Ok(Some(status)) if status.success() => return Ok(()),
                Ok(Some(status)) => return Err(format!("the host stopped with {status}")),
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(50))
                }
                Ok(None) => {
                    return Err(format!(
                        "the host did not stop within {} s of its stdin closing",
                        CLEAN_STOP.as_secs()
                    ));
                }
                Err(e) => return Err(format!("waiting for the host: {e}")),
            }
        }
    }

    /// The `pi` provider instance with the replay CLI as its binary, in the host's
    /// `provider-instances.json` (kept as is when a restarted host finds it).
    fn write_pi_instance(data_dir: &Path, binary: &Path) -> Result<(), String> {
        let path = data_dir.join("provider-instances.json");
        if path.is_file() {
            return Ok(());
        }
        std::fs::create_dir_all(data_dir).map_err(|e| e.to_string())?;
        let instances = serde_json::json!([{
            "instanceId": "pi",
            "driver": "pi",
            "enabled": true,
            "config": {"binaryPath": binary.to_string_lossy()},
        }]);
        std::fs::write(&path, instances.to_string()).map_err(|e| e.to_string())
    }

    fn start_host(
        base: &Path,
        transcript: Option<&Path>,
        engine: &Engine,
        auto_settle_after: Option<&AutoSettleAfter>,
    ) -> Result<Host, String> {
        let acp = match engine {
            Engine::Acp { flavor } => Some(*flavor),
            Engine::Codex | Engine::Claude | Engine::Pi => None,
        };
        let claude = matches!(engine, Engine::Claude);
        let pi = matches!(engine, Engine::Pi);
        let host_bin = std::env::var_os("GOAT2_HOST_BIN")
            .map(PathBuf::from)
            .unwrap_or_else(|| sibling("goat2-host"));
        let fake = std::env::var_os("GOAT2_PARITY_FAKE_BIN")
            .map(PathBuf::from)
            .unwrap_or_else(|| sibling("goat2-parity-fake-codex"));
        let fake_acp = std::env::var_os("GOAT2_PARITY_FAKE_ACP_BIN")
            .map(PathBuf::from)
            .unwrap_or_else(|| sibling("goat2-parity-fake-acp"));
        let fake_claude = std::env::var_os("GOAT2_PARITY_FAKE_CLAUDE_BIN")
            .map(PathBuf::from)
            .unwrap_or_else(|| sibling("goat2-parity-fake-claude"));
        // The fake codex always answers title jobs; the other replay programs only their own
        // provider's recording.
        let mut needed = vec![
            ("goat2-host", &host_bin),
            ("goat2-parity-fake-codex", &fake),
        ];
        if acp.is_some() {
            needed.push(("goat2-parity-fake-acp", &fake_acp));
        }
        if claude {
            needed.push(("goat2-parity-fake-claude", &fake_claude));
        }
        let fake_pi = std::env::var_os("GOAT2_PARITY_FAKE_PI_BIN")
            .map(PathBuf::from)
            .unwrap_or_else(|| sibling("goat2-parity-fake-pi"));
        if pi {
            needed.push(("goat2-parity-fake-pi", &fake_pi));
            // Pi has no program variable: its instance's binaryPath names the replay CLI
            // (goat2-host-engines providers settings BINARY_PATH), written before the host opens
            // its provider instances.
            write_pi_instance(&base.join("data"), &fake_pi)?;
        }
        for (what, path) in needed {
            if !path.is_file() {
                return Err(format!(
                    "{what} not found at {} (build the workspace first)",
                    path.display()
                ));
            }
        }
        let token = token();
        let stderr = std::fs::File::options()
            .create(true)
            .append(true)
            .open(base.join("host.stderr"))
            .map_err(|e| e.to_string())?;
        let mut command = Command::new(&host_bin);
        scrub_inherited_host_env(&mut command);
        command
            .env("GOAT2_DATA_DIR", base.join("data"))
            .env("GOAT2_HOST_PORT", "0")
            .env("GOAT2_HOST_TOKEN", &token)
            .env("GOAT2_ENGINE", "codex")
            .env("GOAT2_CODEX_BIN", &fake)
            .env("GOAT2_PARITY_FAKE_DIR", base.join("fake"))
            .env("GOAT2_PARITY_FAKE_HOLD", "1")
            .envs(terminal_isolation(base));
        // Absent: the host's own default (7 days), whatever this process's environment says.
        match auto_settle_after {
            Some(after) => command.env("GOAT2_AUTO_SETTLE_AFTER_SECS", after.env_value()),
            None => command.env_remove("GOAT2_AUTO_SETTLE_AFTER_SECS"),
        };
        // Without a recording no engine turn may start; a fake that is started anyway fails.
        // An ACP recording goes to the replay agent, which the host runs as that flavor's
        // program; the fake codex then has none (it still answers title jobs).
        let none = base.join("no-recording.ndjson");
        let (codex_transcript, acp_transcript) = match engine {
            Engine::Codex => (transcript.map_or(none.clone(), Path::to_path_buf), none),
            Engine::Acp { .. } | Engine::Claude | Engine::Pi => {
                (none.clone(), transcript.map_or(none, Path::to_path_buf))
            }
        };
        command
            .env("GOAT2_PARITY_FAKE_TRANSCRIPT", codex_transcript)
            .env("GOAT2_PARITY_ACP_TRANSCRIPT", acp_transcript)
            .env("GOAT2_PARITY_ACP_DIR", base.join("acp"));
        // The recording's flavor runs the replay agent, never a real CLI found on PATH. GOAT
        // hands an agent without HTTP MCP its stdio MCP bridge (goat2-engine-acp mcp.rs
        // `mcp_servers_for`), as the app does from beside goat2-host: the replay agent never runs
        // it, so the path only has to be stable for a recording to name it.
        if let Some(flavor) = acp {
            command
                .env(flavor.bin_env(), &fake_acp)
                .env("GOAT2_PARITY_ACP_FLAVOR", flavor.instance_id())
                .env("GOAT2_ACP_MCP_BRIDGE", base.join("acp").join(ACP_BRIDGE));
        }
        // A Claude recording: the replay CLI is the host's Claude program (GOAT2_CLAUDE_BIN).
        if claude {
            command.env("GOAT2_CLAUDE_BIN", &fake_claude);
        }
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(stderr);
        // Only the spawn runs under the host's spawn lock (goat2_engine_api::spawn_guard).
        let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn())
            .map_err(|e| format!("spawn {}: {e}", host_bin.display()))?;
        let mut line = String::new();
        BufReader::new(child.stdout.take().ok_or("no host stdout")?)
            .read_line(&mut line)
            .map_err(|e| e.to_string())?;
        let ready: Value = serde_json::from_str(line.trim())
            .map_err(|e| format!("host ready line {line:?}: {e}"))?;
        let url = ready["wsUrl"].as_str().ok_or("ready line has no wsUrl")?;
        let addr = url
            .split_once("://")
            .and_then(|(_, rest)| rest.split('/').next())
            .filter(|addr| !addr.is_empty())
            .ok_or_else(|| format!("ready line wsUrl {url:?} has no address"))?
            .to_owned();
        let (ws, _) =
            tungstenite::connect(format!("{url}?token={token}")).map_err(|e| e.to_string())?;
        if let MaybeTlsStream::Plain(stream) = ws.get_ref() {
            stream
                .set_read_timeout(Some(Duration::from_millis(100)))
                .map_err(|e| e.to_string())?;
        }
        Ok(Host { child, ws, addr })
    }

    /// Every claim the recording needs (crate::fake_codex::claim_count) must have reported and
    /// consumed its significant requests; a recorded thread GOAT 2 never opened is a mismatch.
    fn fake_reports(dir: &Path, expected: usize) -> StreamReport {
        let mut report = StreamReport {
            consumed_all: false,
            outbound_checked: 0,
            outbound_mismatches: Vec::new(),
        };
        let mut found = false;
        let mut all = true;
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !(name.starts_with("report-") && name.ends_with(".json")) {
                continue;
            }
            let Ok(r) = std::fs::read(entry.path())
                .map_err(|_| ())
                .and_then(|b| serde_json::from_slice::<Value>(&b).map_err(|_| ()))
            else {
                report
                    .outbound_mismatches
                    .push(format!("unreadable fake report {name}"));
                all = false;
                continue;
            };
            found = true;
            all &= r["significantConsumed"] == r["significantTotal"];
            report.outbound_checked += r["outboundChecked"].as_u64().unwrap_or(0) as u32;
            for m in r["mismatches"].as_array().into_iter().flatten() {
                report
                    .outbound_mismatches
                    .push(format!("{name}: {}", m.as_str().unwrap_or_default()));
            }
        }
        if !found {
            report
                .outbound_mismatches
                .push("the fake engine never started (no session reached the engine)".into());
        } else {
            for claim in 0..expected {
                if !dir.join(format!("report-{claim}.json")).is_file() {
                    report.outbound_mismatches.push(format!(
                        "recorded thread session {claim} was never opened by GOAT 2"
                    ));
                }
            }
            if dir.join(format!("report-{expected}.json")).is_file() {
                report
                    .outbound_mismatches
                    .push("more engine sessions than the recording has".into());
            }
        }
        report.consumed_all = found && all && report.outbound_mismatches.is_empty();
        report
    }

    fn trace(
        scenario: &LoadedScenario,
        outcome: Outcome,
        events: Vec<TraceEvent>,
        streams: BTreeMap<String, StreamReport>,
        incomplete: bool,
    ) -> ObservedTrace {
        ObservedTrace {
            v: 1,
            target: "goat2".into(),
            scenario: scenario.scenario.name.clone(),
            outcome,
            events: events
                .into_iter()
                .enumerate()
                .map(|(i, event)| ObservedEvent {
                    seq: i as u64 + 1,
                    event,
                })
                .collect(),
            streams,
            incomplete,
        }
    }

    /// Why this runner cannot drive the scenario, if it cannot.
    pub fn unsupported(scenario: &LoadedScenario) -> Option<String> {
        let s = &scenario.scenario;
        if s.streams.len() > 1 {
            return Some("the GOAT 2 runner replays one recording per scenario so far".into());
        }
        s.steps.iter().find_map(|step| match step {
            Step::Mcp { .. } | Step::AwaitCall { .. } => {
                Some("MCP steps through the GOAT 2 host are not driven yet".to_owned())
            }
            Step::AdvanceClock { .. } | Step::ReleaseGate { .. } => {
                Some("v1 replay clock/gate steps have no GOAT 2 counterpart".to_owned())
            }
            _ => None,
        })
    }

    pub fn run(scenario_dir: &Path) -> Result<ObservedTrace, String> {
        run_for(scenario_dir, None)
    }

    /// [run], or with `provider` the scenario's provider variant
    /// ([LoadedScenario::load_for_provider]): the same steps and expectation, answered by that
    /// provider's recording.
    pub fn run_for(scenario_dir: &Path, provider: Option<&str>) -> Result<ObservedTrace, String> {
        let scenario = match provider {
            Some(provider) => LoadedScenario::load_for_provider(scenario_dir, provider)?,
            None => LoadedScenario::load(scenario_dir)?,
        };
        if let Some(reason) = unsupported(&scenario) {
            return Ok(trace(
                &scenario,
                Outcome::Unsupported { reason },
                Vec::new(),
                BTreeMap::new(),
                false,
            ));
        }
        let base = std::env::temp_dir().join(format!(
            "goat2-parity-goat2-{}-{}",
            std::process::id(),
            token()
        ));
        std::fs::create_dir_all(base.join("workspace")).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(base.join("fake")).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(base.join("acp")).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(base.join("hc/state")).map_err(|e| e.to_string())?;
        install_core_sentinel(&base)?;
        let result = run_in(&scenario, &base);
        // Diagnosis: keep the data dir, host stderr and fake reports of this run.
        if std::env::var_os("GOAT2_PARITY_KEEP_DIR").is_some() {
            eprintln!("kept {}", base.display());
        } else {
            let _ = std::fs::remove_dir_all(&base);
        }
        result
    }

    fn run_in(scenario: &LoadedScenario, base: &Path) -> Result<ObservedTrace, String> {
        let workspace = base.join("workspace");
        let workspace_text = workspace.to_string_lossy().into_owned();
        let stream = scenario.scenario.streams.iter().next();
        let engine = stream.map_or(Engine::Codex, |(_, s)| s.engine.clone());
        let mut model = "gpt-5.4".to_owned();
        let mut transcript = None;
        if let Some((_, stream)) = stream {
            let bytes =
                std::fs::read(scenario.dir.join(&stream.transcript)).map_err(|e| e.to_string())?;
            let path = base.join("transcript.ndjson");
            std::fs::write(&path, materialize_transcript(&bytes, &workspace_text)?)
                .map_err(|e| e.to_string())?;
            if let Some(recorded) = crate::transcript::parse(&bytes).ok().and_then(|records| {
                records.into_iter().find_map(|r| match r {
                    crate::transcript::Record::Start { metadata, .. } => {
                        metadata?.get("model")?.as_str().map(str::to_owned)
                    }
                    _ => None,
                })
            }) {
                model = recorded;
            }
            transcript = Some(path);
        }
        let decls = &scenario.scenario.threads;
        let mut aliases: BTreeMap<String, AliasMap> = decls
            .keys()
            .map(|alias| (alias.clone(), AliasMap::default()))
            .collect();
        let mut failure: Option<String> = None;
        // (thread alias, input alias) of every input the host took, in step order.
        let mut taken: Vec<(String, String)> = Vec::new();
        let first_start = wall_ms();
        let mut session = Session {
            host: Some(start_host(base, transcript.as_deref(), &engine, None)?),
            host_starts: vec![first_start],
            ..Session::default()
        };
        // The cards seen before the first cards_caught_up are the host's own (preexisting):
        // subscribe only once its start has made them.
        session
            .host
            .as_ref()
            .expect("host is running")
            .wait_operational(Instant::now() + STEP_TIMEOUT)?;
        session.send(&ClientFrame::SubscribeCards {
            include_remote: None,
            sub_id: "cards".into(),
            after: None,
            options: None,
        })?;
        if !session.pump(Instant::now() + STEP_TIMEOUT, |s| s.cards_caught_up) {
            return Err("the host never sent cards_caught_up".into());
        }
        // An absent thread gets an id the host never made.
        for (alias, decl) in decls {
            if decl.absent {
                session.threads.insert(
                    alias.clone(),
                    ThreadId::from(format!("parity-absent-{alias}")),
                );
            }
        }
        let mut released: u64 = 0;
        let release = |n: u64| {
            let tmp = base.join("fake/.release.tmp");
            let _ = std::fs::write(&tmp, n.to_string());
            let _ = std::fs::rename(&tmp, base.join("fake/release"));
        };
        let started = |s: &Session| -> Vec<(String, ThreadId)> {
            s.threads
                .iter()
                .filter(|(alias, _)| !decls[*alias].absent)
                .map(|(a, t)| (a.clone(), t.clone()))
                .collect()
        };
        let mut previous: Option<&str> = None;
        for step in &scenario.scenario.steps {
            // A host that asked for a terminal core fails the run at the step it answered.
            if let Some(contact) = core_contact(base, previous) {
                failure = Some(contact);
                break;
            }
            previous = Some(step_id(step));
            if let Step::RestartHost {
                id,
                stop,
                pause_ms,
                auto_settle_after_secs,
            } = step
            {
                if let Some(mut host) = session.host.take() {
                    if stop.as_ref() == Some(&HostStop::Clean) {
                        if let Err(e) = stop_cleanly(&mut host) {
                            failure = Some(format!("{id}: {e}"));
                            // Back in place, so the end of the run reads it (its Drop kills it).
                            session.host = Some(host);
                            break;
                        }
                    } else {
                        // A crash, as v1's restart scenarios model it (snapshot before
                        // teardown): kill the host without letting it settle anything.
                        let _ = host.child.kill();
                        let _ = host.child.wait();
                    }
                }
                // Time passes while no host runs (a quiet period longer than a quiet time).
                std::thread::sleep(Duration::from_millis(pause_ms.unwrap_or(0)));
                let key = session.max_key;
                for (_, thread) in started(&session) {
                    let after = session.latest.get(&thread).copied().unwrap_or(0);
                    session.seen.push(Seen::Restarted { thread, after, key });
                }
                session.generation += 1;
                session.host_starts.push(wall_ms());
                session.host = Some(start_host(
                    base,
                    transcript.as_deref(),
                    &engine,
                    auto_settle_after_secs.as_ref(),
                )?);
                session.cards_caught_up = false;
                session.caught_up.clear();
                session.send(&ClientFrame::SubscribeCards {
                    include_remote: None,
                    sub_id: "cards".into(),
                    after: None,
                    options: None,
                })?;
                if !session.pump(Instant::now() + STEP_TIMEOUT, |s| s.cards_caught_up) {
                    failure = Some(format!(
                        "{id}: the restarted host never sent cards_caught_up"
                    ));
                    break;
                }
                for (alias, _) in started(&session) {
                    session.subscribe(&alias)?;
                }
                // Let the new host's start work land before the next step (the auto-settle
                // sweep writes at start): every thread caught up, then quiet for a moment.
                let threads: Vec<ThreadId> =
                    started(&session).into_iter().map(|(_, t)| t).collect();
                if !session.pump(Instant::now() + STEP_TIMEOUT, |s| {
                    threads.iter().all(|t| s.caught_up.contains(t))
                }) {
                    failure = Some(format!("{id}: a thread subscription never caught up"));
                    break;
                }
                session.last_change = Some(Instant::now());
                session.pump(Instant::now() + STEP_TIMEOUT, |s| {
                    s.last_change.is_some_and(|t| t.elapsed() > QUIET)
                });
                continue;
            }
            if let Step::Await {
                id, thread, until, ..
            } = step
            {
                let cond = until.clone();
                // A wait for a run to end lets the fake finish one more turn.
                let ends = match &cond {
                    AwaitCond::Idle => true,
                    AwaitCond::RunStatus { status, .. } => status != "running",
                    AwaitCond::Steerable { .. } => false,
                };
                if ends {
                    released += 1;
                    release(released);
                }
                if !session.pump(Instant::now() + STEP_TIMEOUT, |s| {
                    s.fold(thread).is_some_and(|f| f.holds(&cond))
                }) {
                    failure = Some(format!("timed out at {id}"));
                    break;
                }
                continue;
            }
            // A terminal frame: every reply to it is one terminal.refused; none is recorded when
            // the host stays silent (the comparison then misses the refusal).
            if let Some((step_id, step_thread, _)) = terminal_step(step) {
                let frame = match terminal_frame(step, &session.threads, &workspace_text) {
                    Ok(Some(frame)) => frame,
                    Ok(None) => unreachable!("a terminal step"),
                    Err(e) => {
                        failure = Some(format!("{step_id}: {e}"));
                        break;
                    }
                };
                session.errors.clear();
                session.send_value(&frame.value)?;
                let req_id = frame.req_id.clone();
                let replied = |s: &Session| {
                    !s.errors.is_empty()
                        || req_id.as_ref().is_some_and(|r| s.results.contains_key(r))
                };
                if session.pump(Instant::now() + TERMINAL_REPLY, replied) {
                    session.pump(Instant::now() + TERMINAL_SETTLE, |_| false);
                } else {
                    eprintln!(
                        "{step_id}: the host did not answer the {} frame",
                        frame.frame_type
                    );
                }
                let mut replies = std::mem::take(&mut session.errors);
                replies.extend(req_id.as_ref().and_then(|r| session.results.remove(r)));
                let after = session
                    .threads
                    .get(step_thread)
                    .and_then(|t| session.latest.get(t).copied());
                for reply in replies {
                    let (code, terminal) = terminal_refusal(&frame, &reply);
                    if code == TerminalRefusal::Other {
                        // Host replies never repeat terminal input, so the reply is safe to show.
                        eprintln!("{step_id}: unrecognised host reply {reply}");
                    }
                    session.seen.push(Seen::Terminal {
                        thread: step_thread.clone(),
                        after,
                        key: session.max_key,
                        step: step_id.clone(),
                        code,
                        terminal,
                    });
                }
                continue;
            }
            // A queue command names an input the host may not have logged yet.
            let named: Vec<String> = match step {
                Step::QueueEdit { input, .. }
                | Step::QueueCancel { input, .. }
                | Step::QueuePromote { input, .. } => vec![input.clone()],
                Step::QueueReorder { order, .. } => order.clone(),
                _ => Vec::new(),
            };
            if !named.is_empty()
                && !session.pump(Instant::now() + STEP_TIMEOUT, |s| {
                    let inputs = s.inputs();
                    named.iter().all(|a| inputs.contains_key(a))
                })
            {
                failure = Some(format!("inputs {named:?} were never accepted"));
                break;
            }
            // A resolve waits for its request to open.
            if let Step::Resolve {
                id,
                thread,
                request,
                ..
            } = step
            {
                let n: usize = request[1..].parse().unwrap_or(usize::MAX);
                if !session.pump(Instant::now() + STEP_TIMEOUT, |s| {
                    s.fold(thread).is_some_and(|f| f.requests.len() >= n)
                }) {
                    failure = Some(format!("{id}: request {request} never opened"));
                    break;
                }
            }
            let inputs = session.inputs();
            let requests: BTreeMap<String, Vec<RequestId>> = session
                .threads
                .keys()
                .filter_map(|a| Some((a.clone(), session.fold(a)?.requests.clone())))
                .collect();
            let frame = match command_for_step(
                step,
                &StepContext {
                    decls,
                    threads: &session.threads,
                    inputs: &inputs,
                    requests: &requests,
                    workspace: &workspace_text,
                    model: &model,
                    instance: engine.instance_id(),
                },
            ) {
                Ok(Some(frame)) => frame,
                Ok(None) => continue,
                Err(e) => {
                    failure = Some(e);
                    break;
                }
            };
            match step {
                Step::Send {
                    thread,
                    input,
                    mode,
                    ..
                } => aliases
                    .get_mut(thread)
                    .expect("declared")
                    .register_request_mode(input.clone(), input.clone(), mode.clone()),
                Step::Start {
                    thread,
                    input: Some(input),
                    ..
                } => aliases
                    .get_mut(thread)
                    .expect("declared")
                    .register_request_mode(input.clone(), input.clone(), SendMode::Start),
                _ => {}
            }
            let req_id = match &frame {
                ClientFrame::SendInput { req_id, .. }
                | ClientFrame::StartThread { req_id, .. }
                | ClientFrame::StopThread { req_id, .. }
                | ClientFrame::EditQueued { req_id, .. }
                | ClientFrame::CancelQueued { req_id, .. }
                | ClientFrame::PromoteToSteer { req_id, .. }
                | ClientFrame::ReorderQueued { req_id, .. }
                | ClientFrame::ArchiveThread { req_id, .. }
                | ClientFrame::ResolveRequest { req_id, .. } => req_id.clone(),
                _ => unreachable!("command_for_step returns commands only"),
            };
            let result = match session.command(&req_id, &frame) {
                Ok(r) => r,
                Err(e) => {
                    failure = Some(e);
                    break;
                }
            };
            let (step_id, step_thread) = match step {
                Step::Send { id, thread, .. }
                | Step::Start { id, thread, .. }
                | Step::Archive { id, thread, .. }
                | Step::Resolve { id, thread, .. }
                | Step::Interrupt { id, thread, .. }
                | Step::QueueEdit { id, thread, .. }
                | Step::QueueCancel { id, thread, .. }
                | Step::QueuePromote { id, thread, .. }
                | Step::QueueReorder { id, thread, .. } => (id.clone(), thread.clone()),
                _ => unreachable!("only commands reach the host"),
            };
            if result["ok"] != true {
                let code = result["error"]["reason"]
                    .as_str()
                    .unwrap_or("error")
                    .to_owned();
                let after = session
                    .threads
                    .get(&step_thread)
                    .and_then(|t| session.latest.get(t).copied());
                let key = session.max_key;
                let refused = |input| Seen::Refused {
                    thread: step_thread.clone(),
                    after,
                    key,
                    input,
                    command: step_id.clone(),
                    code: code.clone(),
                };
                match step {
                    Step::Send { input, .. } if session.threads.contains_key(&step_thread) => {
                        session.seen.push(refused(Some(input.clone())))
                    }
                    Step::Start { .. } | Step::Archive { .. } | Step::Resolve { .. } => {
                        session.seen.push(refused(None))
                    }
                    _ => {
                        failure = Some(format!("{req_id} refused: {}", result["error"]));
                        break;
                    }
                }
                continue;
            }
            // An input the host took: the end of the run waits for its input.accepted line.
            match step {
                Step::Send { thread, input, .. }
                | Step::Start {
                    thread,
                    input: Some(input),
                    ..
                } => taken.push((thread.clone(), input.clone())),
                _ => {}
            }
            if let ClientFrame::StartThread { .. } = frame {
                let Some(id) = result["value"]["threadId"].as_str() else {
                    failure = Some("start_thread returned no threadId".into());
                    break;
                };
                session.threads.insert(step_thread.clone(), id.into());
                session.subscribe(&step_thread)?;
            }
        }
        release(u64::MAX);
        // Let the host finish: every input it took seen on its thread (a command's answer can
        // come before the thread's lines, and on a loaded machine by more than QUIET: without this
        // the quiet test passed with no thread holding an input yet, and the run ended with no
        // events), every thread that took input idle, and quiet for a moment; or give up after
        // the step timeout.
        session.pump(Instant::now() + STEP_TIMEOUT, |s| {
            taken
                .iter()
                .all(|(thread, input)| s.fold(thread).is_some_and(|f| f.inputs.contains_key(input)))
                && s.folds
                    .values()
                    .filter(|f| !f.inputs.is_empty())
                    .all(Fold::idle)
                && s.last_change.is_some_and(|t| t.elapsed() > QUIET)
        });
        if let Some(contact) = core_contact(base, previous) {
            failure.get_or_insert(contact);
        }
        if let Some(strays) = session.stray_threads() {
            failure.get_or_insert(strays);
        }
        let failures: Vec<String> = session
            .folds
            .values()
            .flat_map(|f| f.failures.clone())
            .collect();
        let by_id: BTreeMap<ThreadId, String> = session
            .threads
            .iter()
            .map(|(alias, id)| (id.clone(), alias.clone()))
            .collect();
        for map in aliases.values_mut() {
            map.register_workspace(workspace_text.clone());
            for (id, alias) in &by_id {
                map.register_thread(id.to_string(), alias.clone());
            }
            for start in &session.host_starts {
                map.register_host_start(*start);
            }
        }
        // Each thread's evidence in its own order (log seq; a card change, refusal or restart
        // after the line it followed), then merged across threads by card order.
        let mut per_thread: BTreeMap<String, Vec<(u64, u8, Key, Seen)>> = BTreeMap::new();
        let mut order: Vec<String> = Vec::new();
        let seen = std::mem::take(&mut session.seen);
        for item in seen {
            let (alias, position, rank, key) = match &item {
                Seen::Line { thread, seq, .. } => (
                    by_id.get(thread).cloned(),
                    *seq,
                    0,
                    session.line_key(thread, *seq),
                ),
                Seen::Needs {
                    thread,
                    applied,
                    key,
                    ..
                } => (by_id.get(thread).cloned(), *applied, 1, *key),
                Seen::Refused {
                    thread, after, key, ..
                } => (Some(thread.clone()), after.unwrap_or(0), 2, *key),
                Seen::Restarted { thread, after, key } => {
                    (by_id.get(thread).cloned(), *after, 2, *key)
                }
                Seen::Terminal {
                    thread, after, key, ..
                } => (Some(thread.clone()), after.unwrap_or(0), 2, *key),
            };
            // Cards of threads the scenario does not name are not its evidence.
            let Some(alias) = alias else { continue };
            if !order.contains(&alias) {
                order.push(alias.clone());
            }
            per_thread
                .entry(alias)
                .or_default()
                .push((position, rank, key, item));
        }
        drop(session);
        let stream_report =
            transcript.as_ref().map(|path| match &engine {
                Engine::Acp { .. } => {
                    crate::fake_acp::claim_count(path).map(|n| fake_reports(&base.join("acp"), n))
                }
                Engine::Claude | Engine::Pi => crate::fake_claude::claim_count(path)
                    .map(|n| fake_reports(&base.join("acp"), n)),
                Engine::Codex => crate::fake_codex::claim_count(path)
                    .map(|n| fake_reports(&base.join("fake"), n)),
            });
        let mut merged: Vec<(Key, usize, usize, Vec<TraceEvent>)> = Vec::new();
        let mut incomplete = false;
        for (alias, mut items) in per_thread {
            items.sort_by_key(|(position, rank, _, _)| (*position, *rank));
            let rank = order.iter().position(|a| a == &alias).unwrap_or(usize::MAX);
            let map = aliases.get_mut(&alias).expect("declared");
            let mut floor: Key = (0, 0);
            for (i, (_, _, key, item)) in items.into_iter().enumerate() {
                floor = floor.max(key);
                let events = match item {
                    Seen::Line { text, .. } => match map.map_line(&alias, &text, &mut incomplete) {
                        Ok(mapped) => mapped,
                        Err(e) => {
                            failure.get_or_insert(format!("mapping: {e}"));
                            Vec::new()
                        }
                    },
                    Seen::Needs { asks, resends, .. } => vec![TraceEvent::NeedsCount {
                        thread: alias.clone(),
                        asks,
                        resends,
                    }],
                    Seen::Refused {
                        input: Some(input),
                        code,
                        ..
                    } => vec![TraceEvent::InputRefused {
                        thread: alias.clone(),
                        input,
                        code,
                    }],
                    Seen::Refused {
                        input: None,
                        command,
                        code,
                        ..
                    } => vec![TraceEvent::CommandRefused {
                        thread: alias.clone(),
                        command,
                        code,
                    }],
                    Seen::Restarted { .. } => vec![TraceEvent::HostRestarted {
                        thread: alias.clone(),
                    }],
                    Seen::Terminal {
                        step,
                        code,
                        terminal,
                        ..
                    } => vec![TraceEvent::TerminalRefused {
                        thread: alias.clone(),
                        step,
                        code,
                        terminal,
                    }],
                };
                merged.push((floor, rank, i, events));
            }
        }
        merged.sort_by_key(|(key, rank, i, _)| (*key, *rank, *i));
        let mut events: Vec<TraceEvent> = merged.into_iter().flat_map(|m| m.3).collect();
        alias_stamps(&mut events);
        let host_err = std::fs::read_to_string(base.join("host.stderr")).unwrap_or_default();
        let mut streams = BTreeMap::new();
        if let (Some((name, _)), Some(report)) = (stream, stream_report) {
            let report = report?;
            if failure.is_none()
                && report
                    .outbound_mismatches
                    .iter()
                    .any(|m| m.contains("never started"))
            {
                let refusal: Vec<&str> = host_err
                    .lines()
                    .filter(|l| l.contains("ERROR") || l.contains("WARN") || l.contains("refus"))
                    .collect();
                let said = if failures.is_empty() {
                    refusal.join(" | ")
                } else {
                    failures.join(" | ")
                };
                failure = Some(format!("no engine session started: {said}"));
            }
            streams.insert(name.clone(), report);
        }
        let outcome = match failure {
            Some(reason) => Outcome::Error { reason },
            None => Outcome::Ok,
        };
        Ok(trace(scenario, outcome, events, streams, incomplete))
    }

    /// Process entry point: --scenario DIR --out FILE.
    pub fn main_with_args(args: &[String]) -> Result<(), String> {
        let value = |flag: &str| {
            args.iter()
                .position(|a| a == flag)
                .and_then(|i| args.get(i + 1))
                .cloned()
                .ok_or(format!("expected {flag}"))
        };
        let dir = PathBuf::from(value("--scenario")?);
        let out = PathBuf::from(value("--out")?);
        let provider = value("--provider").ok();
        let trace = run_for(&dir, provider.as_deref())?;
        let tmp = out.with_extension(format!("{}.tmp", std::process::id()));
        std::fs::write(
            &tmp,
            serde_json::to_vec_pretty(&trace).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &out).map_err(|e| e.to_string())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// r13: a recorded thread session GOAT 2 never opened leaves the stream unconsumed.
        #[test]
        fn a_missing_claim_report_is_a_mismatch() {
            let dir =
                std::env::temp_dir().join(format!("goat2-parity-reports-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
            dir.join("report-0.json"),
            r#"{"consumed":3,"significantTotal":2,"significantConsumed":2,"outboundChecked":5,"mismatches":[],"synthesized":[]}"#,
        )
        .unwrap();
            let one = fake_reports(&dir, 1);
            let two = fake_reports(&dir, 2);
            let _ = std::fs::remove_dir_all(&dir);
            assert!(one.consumed_all, "{one:?}");
            assert!(!two.consumed_all);
            assert!(
                two.outbound_mismatches
                    .iter()
                    .any(|m| m.contains("session 1 was never opened"))
            );
        }

        /// Every host the runner starts points the terminal core's socket, state and program
        /// into the run's folder, so nothing reaches this machine's own core.
        #[test]
        fn hosts_get_an_isolated_terminal_core() {
            let base = Path::new("/scratch/run");
            let env: BTreeMap<_, _> = terminal_isolation(base).into_iter().collect();
            for name in ["HC_SOCKET", "XDG_STATE_HOME", "GOAT2_HC_BIN"] {
                assert!(env[name].starts_with(base), "{name}: {:?}", env[name]);
            }
            assert_eq!(env["HC_SESSION"], PathBuf::from("goat2-parity"));
        }

        /// The run's `hc` stand-in fails like a missing core and leaves a mark the run reads back,
        /// naming the step it followed; without a run of it there is no mark.
        #[cfg(unix)]
        #[test]
        fn the_hc_sentinel_records_a_core_contact() {
            let base = std::env::temp_dir().join(format!("goat2-parity-sentinel-{}", token()));
            std::fs::create_dir_all(base.join("hc")).unwrap();
            install_core_sentinel(&base).unwrap();
            assert_eq!(core_contact(&base, Some("open_wide")), None);
            let env: BTreeMap<_, _> = terminal_isolation(&base).into_iter().collect();
            let status = std::process::Command::new(&env["GOAT2_HC_BIN"])
                .args(["server", "start"])
                .status()
                .unwrap();
            let contact = core_contact(&base, Some("open_wide"));
            let _ = std::fs::remove_dir_all(&base);
            assert_eq!(status.code(), Some(1));
            let contact = contact.expect("a contact");
            assert!(contact.starts_with("open_wide: "), "{contact}");
            assert!(contact.contains("server start"), "{contact}");
        }

        /// A card of a thread the scenario never named (a start the host refused but still made,
        /// say) fails the run; the host's own threads from before the first step and the
        /// scenario's started threads do not.
        #[test]
        fn a_thread_the_scenario_cannot_name_is_an_error() {
            let card = |id: &str, seq: u64| serde_json::json!({"id": id, "appliedSeq": 1, "cardSeq": seq, "openAsks": 0, "openResends": 0});
            let mut session = Session::default();
            session.card(&card("bot-home", 1));
            session.cards_caught_up = true;
            session
                .threads
                .insert("main".into(), ThreadId::from("thr-main"));
            session
                .threads
                .insert("gone".into(), ThreadId::from("parity-absent-gone"));
            session.card(&card("thr-main", 2));
            assert_eq!(session.stray_threads(), None);
            session.card(&card("thr-refused", 3));
            let failure = session
                .stray_threads()
                .expect("a stray thread fails the run");
            assert!(failure.contains("thr-refused"), "{failure}");
            assert!(
                !failure.contains("bot-home") && !failure.contains("thr-main"),
                "{failure}"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scenario::LoadedScenario;
    use serde_json::json;

    #[test]
    fn materializes_nested_frames_without_touching_metadata() {
        let source = b"{\"type\":\"transcript_start\",\"provider\":\"codex\",\"protocol\":\"p\",\"version\":\"1\",\"scenario\":\"s\",\"metadata\":{\"description\":\"<workspace>\"}}\n{\"type\":\"expect_outbound\",\"frame\":{\"a\":[\"<workspace>/x\",{\"b\":\"<workspace>\"}]}}\n{\"type\":\"runtime_exit\",\"status\":\"success\"}\n";
        let result = materialize_transcript(source, "/tmp/a\"b").unwrap();
        let lines: Vec<Value> = std::str::from_utf8(&result)
            .unwrap()
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect();
        assert_eq!(lines[0]["metadata"]["description"], "<workspace>");
        assert_eq!(
            lines[1]["frame"],
            json!({"a":["/tmp/a\"b/x",{"b":"/tmp/a\"b"}]})
        );
        crate::transcript::parse(&result).unwrap();
    }

    fn decls() -> BTreeMap<String, ThreadDecl> {
        serde_json::from_value(json!({
            "t": {"kind": "user", "stream": "codex"},
            "m": {"kind": "user"},
            "w": {"kind": "worker", "parent": "m"},
            "gone": {"kind": "user", "absent": true}
        }))
        .unwrap()
    }

    fn frame(
        step: &Step,
        threads: &BTreeMap<String, ThreadId>,
        inputs: &BTreeMap<String, InputId>,
        requests: &BTreeMap<String, Vec<RequestId>>,
    ) -> Result<Value, String> {
        let decls = decls();
        let ctx = StepContext {
            decls: &decls,
            threads,
            inputs,
            requests,
            workspace: "/work",
            model: "model",
            instance: "codex",
        };
        command_for_step(step, &ctx).map(|f| serde_json::to_value(f.unwrap()).unwrap())
    }

    #[allow(clippy::type_complexity)]
    fn empties() -> (
        BTreeMap<String, ThreadId>,
        BTreeMap<String, InputId>,
        BTreeMap<String, Vec<RequestId>>,
    ) {
        Default::default()
    }

    fn step(value: Value) -> Step {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn translates_start_followup_and_queue_actions() {
        let (nt, ni, nr) = empties();
        let send = step(
            json!({"do": "send", "id": "s", "thread": "t", "input": "i", "text": "hi", "mode": "queue"}),
        );
        let wire = frame(&send, &nt, &ni, &nr).unwrap();
        assert_eq!(wire["type"], "start_thread");
        assert_eq!(wire["clientRequestId"], "i");
        assert_eq!(
            wire["modelSelection"],
            json!({"instanceId":"codex", "model":"model"})
        );
        assert_eq!(wire["runtimeMode"], "full-access");
        let threads = BTreeMap::from([("t".to_owned(), ThreadId::from("thread"))]);
        let followup = frame(&send, &threads, &ni, &nr).unwrap();
        assert_eq!(followup["mode"], "followup");
        assert_eq!(followup["threadId"], "thread");
        let edit = step(
            json!({"do": "queue_edit", "id": "e", "thread": "t", "input": "i", "text": "new"}),
        );
        assert!(frame(&edit, &threads, &ni, &nr).is_err());
        let inputs = BTreeMap::from([("i".into(), InputId::from("host-input"))]);
        let wire = frame(&edit, &threads, &inputs, &nr).unwrap();
        assert_eq!(wire["inputId"], "host-input");
        assert_eq!(wire["text"], "new");
    }

    /// A side chat sends no engine settings (the host copies the main thread's); its main thread
    /// is the started thread's id, and an absent alias is the made-up id the runner gives it.
    #[test]
    fn translates_side_chat_starts() {
        let (nt, ni, nr) = empties();
        let threads = BTreeMap::from([
            ("m".to_owned(), ThreadId::from("main-id")),
            ("gone".to_owned(), ThreadId::from("parity-absent-gone")),
        ]);
        let side = step(
            json!({"do": "start", "id": "s1", "thread": "t", "kind": "user", "sideChatOf": "m"}),
        );
        let wire = frame(&side, &threads, &ni, &nr).unwrap();
        assert_eq!(wire["type"], "start_thread");
        assert_eq!(wire["sideChatOf"], "main-id");
        assert_eq!(wire["clientRequestId"], "s1");
        for field in ["modelSelection", "runtimeMode", "cwd", "text"] {
            assert!(wire.get(field).is_none(), "{field}: {wire}");
        }
        let missing = step(
            json!({"do": "start", "id": "s2", "thread": "t", "kind": "user", "sideChatOf": "gone"}),
        );
        assert_eq!(
            frame(&missing, &threads, &ni, &nr).unwrap()["sideChatOf"],
            "parity-absent-gone"
        );
        let worker = step(
            json!({"do": "start", "id": "s3", "thread": "w", "kind": "worker", "sideChatOf": "m"}),
        );
        let wire = frame(&worker, &threads, &ni, &nr).unwrap();
        assert_eq!(
            (wire["kind"].as_str(), wire["parent"].as_str()),
            (Some("worker"), Some("main-id"))
        );
        let plain = step(
            json!({"do": "start", "id": "s4", "thread": "m", "kind": "user", "input": "i", "text": "go", "runtimeMode": "approval-required"}),
        );
        assert!(
            frame(&plain, &threads, &ni, &nr)
                .unwrap_err()
                .contains("already started")
        );
        let wire = frame(&plain, &nt, &ni, &nr).unwrap();
        assert_eq!(wire["runtimeMode"], "approval-required");
        assert_eq!(wire["modelSelection"]["model"], "model");
        assert_eq!(
            (
                wire["clientRequestId"].as_str(),
                wire["text"].as_str(),
                wire["cwd"].as_str()
            ),
            (Some("i"), Some("go"), Some("/work"))
        );
        let unstarted = step(
            json!({"do": "start", "id": "s5", "thread": "t", "kind": "user", "sideChatOf": "m"}),
        );
        assert!(
            frame(&unstarted, &nt, &ni, &nr)
                .unwrap_err()
                .contains("has not started")
        );
    }

    #[test]
    fn translates_archive_and_resolve() {
        let (_nt, ni, nr) = empties();
        let threads = BTreeMap::from([("t".to_owned(), ThreadId::from("thread"))]);
        let archive = step(json!({"do": "archive", "id": "a", "thread": "t", "archived": false}));
        let wire = frame(&archive, &threads, &ni, &nr).unwrap();
        assert_eq!(
            (wire["type"].as_str(), wire["archived"].as_bool()),
            (Some("archive_thread"), Some(false))
        );
        let resolve = step(
            json!({"do": "resolve", "id": "r", "thread": "t", "request": "q2", "outcome": "accept"}),
        );
        let one = BTreeMap::from([("t".to_owned(), vec![RequestId::from("first")])]);
        assert!(
            frame(&resolve, &threads, &ni, &one)
                .unwrap_err()
                .contains("has not opened")
        );
        let two = BTreeMap::from([(
            "t".to_owned(),
            vec![RequestId::from("first"), RequestId::from("second")],
        )]);
        let wire = frame(&resolve, &threads, &ni, &two).unwrap();
        assert_eq!(wire["type"], "resolve_request");
        assert_eq!(wire["requestId"], "second");
        assert_eq!(wire["outcome"], "accept");
        let answered = step(
            json!({"do": "resolve", "id": "r", "thread": "t", "request": "q1", "outcome": "acceptForSession"}),
        );
        assert_eq!(
            frame(&answered, &threads, &ni, &two).unwrap()["outcome"],
            "acceptForSession"
        );
    }

    /// Scenario steps that the loader refuses before any target runs.
    #[test]
    fn invalid_start_archive_and_resolve_steps_are_refused() {
        let base = || {
            json!({
                "v": 1, "name": "x", "summary": "x", "spec": [], "v1Refs": ["a.ts:1"], "streams": {},
                "threads": {"m": {"kind": "user"}, "s": {"kind": "user"}, "gone": {"kind": "user", "absent": true}},
                "steps": [],
                "expect": {"complete": true, "exhaustive": ["command.refused", "thread.archived"], "threads": {}, "happensBefore": []},
                "targets": {"goat2": {"status": "supported"}}
            })
        };
        let load = |json: Value| {
            let dir = std::env::temp_dir().join(format!(
                "goat2-parity-steps-{}-{}",
                std::process::id(),
                json.to_string().len()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("scenario.json"), json.to_string()).unwrap();
            let result = LoadedScenario::load(&dir).map(|_| ());
            let _ = std::fs::remove_dir_all(&dir);
            result
        };
        let ok = {
            let mut s = base();
            s["steps"] = json!([
                {"do": "start", "id": "a", "thread": "m", "kind": "user"},
                {"do": "start", "id": "b", "thread": "s", "kind": "user", "sideChatOf": "gone"},
                {"do": "archive", "id": "c", "thread": "m", "archived": true}
            ]);
            s["expect"]["threads"] = json!({"s": [{"id": "e1", "kind": "command.refused", "thread": "s", "command": "b", "code": "thread_not_found"}], "m": [{"id": "e2", "kind": "thread.archived", "thread": "m", "archived": true, "stamp": "a1"}]});
            s
        };
        load(ok.clone()).unwrap();
        type Change = Box<dyn Fn(&mut Value)>;
        let cases: Vec<(&str, Change)> = vec![
            (
                "kind differs",
                Box::new(|s| s["steps"][0]["kind"] = json!("worker")),
            ),
            (
                "started twice",
                Box::new(|s| {
                    s["steps"][2] = json!({"do": "start", "id": "c", "thread": "m", "kind": "user"})
                }),
            ),
            (
                "unknown sideChatOf",
                Box::new(|s| s["steps"][1]["sideChatOf"] = json!("nobody")),
            ),
            (
                "input and text",
                Box::new(|s| s["steps"][0]["text"] = json!("hi")),
            ),
            (
                "has no stream",
                Box::new(|s| {
                    s["steps"][0]["text"] = json!("hi");
                    s["steps"][0]["input"] = json!("i1");
                }),
            ),
            (
                "absent thread",
                Box::new(|s| s["steps"][2]["thread"] = json!("gone")),
            ),
            (
                "request must be",
                Box::new(
                    |s| s["steps"][2] = json!({"do": "resolve", "id": "c", "thread": "m", "request": "r1", "outcome": "accept"}),
                ),
            ),
            (
                "unknown command step",
                Box::new(|s| s["expect"]["threads"]["s"][0]["command"] = json!("zz")),
            ),
            (
                "stamp",
                Box::new(|s| s["expect"]["threads"]["m"][0]["archived"] = json!(false)),
            ),
            (
                "unknown expected thread",
                Box::new(|s| {
                    s["expect"]["threads"]["gone"] = s["expect"]["threads"]["s"].clone();
                    s["expect"]["threads"]["gone"][0]["thread"] = json!("gone");
                    s["expect"]["threads"]["gone"][0]["id"] = json!("e9");
                }),
            ),
            (
                "unknown field",
                Box::new(|s| s["steps"][2]["extra"] = json!(1)),
            ),
            (
                "absent thread gone has no stream or parent",
                Box::new(|s| s["threads"]["gone"]["parent"] = json!("m")),
            ),
            (
                "send c: thread m has no stream",
                Box::new(
                    |s| s["steps"][2] = json!({"do": "send", "id": "c", "thread": "m", "input": "i1", "text": "hi", "mode": "start"}),
                ),
            ),
            (
                "unknown thread in e3",
                Box::new(|s| {
                    s["expect"]["exhaustive"] =
                        json!(["command.refused", "thread.archived", "thread.created"]);
                    s["expect"]["threads"]["m"] = json!([{"id": "e3", "kind": "thread.created", "thread": "m", "threadKind": "user", "sideChatOf": "nobody"}]);
                }),
            ),
            (
                "unknown thread in e3",
                Box::new(|s| {
                    s["expect"]["exhaustive"] =
                        json!(["command.refused", "thread.archived", "thread.created"]);
                    s["expect"]["threads"]["m"] = json!([{"id": "e3", "kind": "thread.created", "thread": "m", "threadKind": "worker", "parent": "nobody"}]);
                }),
            ),
            (
                "invalid request alias r1",
                Box::new(|s| {
                    s["expect"]["exhaustive"] =
                        json!(["command.refused", "thread.archived", "request.opened"]);
                    s["expect"]["threads"]["m"] = json!([{"id": "e3", "kind": "request.opened", "thread": "m", "request": "r1", "requestKind": "approval"}]);
                }),
            ),
        ];
        for (want, change) in cases {
            let mut s = ok.clone();
            change(&mut s);
            let err = load(s).expect_err(want);
            assert!(err.contains(want), "{want}: {err}");
        }
    }
}

#[cfg(test)]
mod terminal_tests {
    use super::*;
    use serde_json::json;

    fn step(value: Value) -> Step {
        serde_json::from_value(value).unwrap()
    }
    fn frame(value: Value) -> TerminalFrame {
        let threads = BTreeMap::from([("main".to_owned(), ThreadId::from("thr-main"))]);
        terminal_frame(&step(value), &threads, "/work/")
            .unwrap()
            .unwrap()
    }

    #[test]
    fn terminal_steps_become_frames_with_malformed_fields_replaced() {
        let input = frame(
            json!({"do": "terminal_input", "id": "a", "thread": "main", "terminal": "t1", "data": "\u{1F600}", "repeat": 3}),
        );
        assert_eq!(
            input.value,
            json!({"type": "terminal_input", "terminalId": "t1", "data": "\u{1F600}\u{1F600}\u{1F600}"})
        );
        assert_eq!((input.req_id, input.sub_id), (None, None));
        let resize = frame(
            json!({"do": "terminal_resize", "id": "b", "thread": "main", "terminal": "t1", "cols": 80, "rows": 24, "malformed": {"cols": "80"}}),
        );
        assert_eq!(
            resize.value,
            json!({"type": "terminal_resize", "terminalId": "t1", "cols": "80", "rows": 24})
        );
        let subscribe = frame(
            json!({"do": "terminal_subscribe", "id": "c", "thread": "main", "terminal": "t1", "cols": 0, "rows": 24}),
        );
        assert_eq!(subscribe.sub_id.as_deref(), Some("term:c"));
        assert_eq!(subscribe.value["type"], "subscribe_terminal");
        let open = frame(
            json!({"do": "terminal_open", "id": "d", "thread": "main", "cols": 1000, "rows": 500, "cwd": "missing"}),
        );
        assert_eq!(open.req_id.as_deref(), Some("term:d"));
        assert_eq!(open.value["clientRequestId"], "d");
        assert_eq!(open.value["threadId"], "thr-main");
        assert_eq!(open.value["cwd"], "/work/missing");
        // An open's thread must have started; other steps are not terminal frames.
        let unstarted = step(
            json!({"do": "terminal_open", "id": "d", "thread": "other", "cols": 1, "rows": 1}),
        );
        assert!(terminal_frame(&unstarted, &BTreeMap::new(), "/w").is_err());
        let archive = step(json!({"do": "archive", "id": "x", "thread": "main", "archived": true}));
        assert_eq!(terminal_frame(&archive, &BTreeMap::new(), "/w"), Ok(None));
    }

    #[test]
    fn host_replies_map_to_refusals_and_anything_else_is_other() {
        let input = frame(
            json!({"do": "terminal_input", "id": "a", "thread": "main", "terminal": "t1", "data": "x"}),
        );
        let err =
            |code: &str, message: &str| json!({"type": "error", "code": code, "message": message});
        let cases = [
            (
                err("terminal_error", "t1: terminal input is empty"),
                TerminalRefusal::InputEmpty,
                Some("t1"),
            ),
            (
                err(
                    "terminal_error",
                    "t1: terminal input is longer than 65536 characters; send it in parts",
                ),
                TerminalRefusal::InputTooLong,
                Some("t1"),
            ),
            (
                err("terminal_error", "t1: cols and rows must be at least 1"),
                TerminalRefusal::GridOutOfRange,
                Some("t1"),
            ),
            (
                err(
                    "terminal_error",
                    "t1: cols must be at most 1000 and rows at most 500",
                ),
                TerminalRefusal::GridOutOfRange,
                Some("t1"),
            ),
            (
                err("terminal_error", "t1: terminal t1 is not attached"),
                TerminalRefusal::UnknownTerminal,
                Some("t1"),
            ),
            // The name in the message is what the trace carries, so a wrong one fails the comparison.
            (
                err("terminal_error", "t2: terminal input is empty"),
                TerminalRefusal::InputEmpty,
                Some("t2"),
            ),
            (
                err("terminal_error", "t1: terminal t2 is not attached"),
                TerminalRefusal::Other,
                Some("t1"),
            ),
            (
                err("terminal_error", "t1: input dropped"),
                TerminalRefusal::Other,
                Some("t1"),
            ),
            (
                err("terminal_error", "no terminal named"),
                TerminalRefusal::Other,
                None,
            ),
            (
                err("bad_frame", "not a valid terminal_input frame"),
                TerminalRefusal::BadFrame,
                None,
            ),
            (
                err("bad_frame", "not a valid terminal_resize frame"),
                TerminalRefusal::Other,
                None,
            ),
            (
                err("not_available", "t1: terminals are not available"),
                TerminalRefusal::Other,
                None,
            ),
        ];
        for (reply, code, terminal) in cases {
            assert_eq!(
                terminal_refusal(&input, &reply),
                (code, terminal.map(str::to_owned)),
                "{reply}"
            );
        }
        let subscribe = frame(
            json!({"do": "terminal_subscribe", "id": "c", "thread": "main", "terminal": "t1", "cols": 0, "rows": 1}),
        );
        let sub_err = |sub: &str| json!({"type": "error", "subId": sub, "code": "terminal_error", "message": "t1: cols and rows must be at least 1"});
        assert_eq!(
            terminal_refusal(&subscribe, &sub_err("term:c")).0,
            TerminalRefusal::GridOutOfRange
        );
        assert_eq!(
            terminal_refusal(&subscribe, &sub_err("term:other")).0,
            TerminalRefusal::Other
        );
        let open = frame(
            json!({"do": "terminal_open", "id": "d", "thread": "main", "cols": 1, "rows": 1}),
        );
        let result = |req: &str, ok: bool, reason: &str, message: &str| json!({"type": "command_result", "reqId": req, "ok": ok, "error": {"reason": reason, "message": message}});
        let open_cases = [
            (
                result(
                    "term:d",
                    false,
                    "invalid_request",
                    "cols and rows must be at least 1",
                ),
                TerminalRefusal::GridOutOfRange,
            ),
            (
                result(
                    "term:d",
                    false,
                    "invalid_request",
                    "Terminal folder does not exist: /w/m. Restore the folder at this path before retrying.",
                ),
                TerminalRefusal::CwdNotFound,
            ),
            (
                result(
                    "term:d",
                    false,
                    "not_available",
                    "the terminal core is not running",
                ),
                TerminalRefusal::Other,
            ),
            (
                result("term:d", false, "thread_not_found", "thread not found"),
                TerminalRefusal::Other,
            ),
            (
                result(
                    "term:e",
                    false,
                    "invalid_request",
                    "cols and rows must be at least 1",
                ),
                TerminalRefusal::Other,
            ),
            (
                json!({"type": "command_result", "reqId": "term:d", "ok": true}),
                TerminalRefusal::Other,
            ),
        ];
        for (reply, code) in open_cases {
            assert_eq!(terminal_refusal(&open, &reply), (code, None), "{reply}");
        }
    }
}
