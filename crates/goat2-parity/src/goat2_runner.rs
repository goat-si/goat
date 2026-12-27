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
                expected_pool_owner: None,
                model_override: None,
                quoted_message: None,
            },
            // A thread's first send starts it, as v1's first message does.
            None => {
                let decl = decl(alias)?;
                ClientFrame::StartThread {
                    additional_workspace_roots: None,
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
                additional_workspace_roots: None,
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
            expected_run_id: None,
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
pub mod drive;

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
mod terminal_tests;
