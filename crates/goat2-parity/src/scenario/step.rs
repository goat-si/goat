use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::types::{AutoSettleAfter, AwaitCond, HostStop, RuntimeMode, SendMode, ThreadKind};
use crate::trace::RequestEnd;

/// Longest `pauseMs` of a `restart_host`, so scenarios stay quick to run.
pub const RESTART_PAUSE_MAX_MS: u64 = 60_000;

/// Largest generated `terminal_input` data, in UTF-16 units, so scenarios stay small to run.
pub const TERMINAL_DATA_MAX_UTF16: usize = 1 << 20;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Step {
    RemoteWorkerStart {
        id: String,
        thread: String,
        #[serde(rename = "lostAnswer")]
        lost_answer: bool,
    },
    RemoteWorkerStop {
        id: String,
        thread: String,
    },
    Send {
        id: String,
        thread: String,
        input: String,
        text: String,
        mode: SendMode,
        #[serde(skip_serializing_if = "Option::is_none")]
        run: Option<String>,
    },
    Await {
        id: String,
        thread: String,
        #[serde(flatten)]
        until: AwaitCond,
    },
    Interrupt {
        id: String,
        thread: String,
        run: String,
    },
    QueueEdit {
        id: String,
        thread: String,
        input: String,
        text: String,
    },
    QueueReorder {
        id: String,
        thread: String,
        order: Vec<String>,
    },
    QueueCancel {
        id: String,
        thread: String,
        input: String,
    },
    QueuePromote {
        id: String,
        thread: String,
        input: String,
    },
    Mcp {
        id: String,
        caller: String,
        path: String,
        args: Value,
        call: String,
        wait: bool,
    },
    AwaitCall {
        id: String,
        call: String,
        #[serde(rename = "timeoutMs")]
        timeout_ms: u64,
    },
    /// Stop the host (`stop`, default crash), wait `pauseMs` of wall-clock time, then start it
    /// again on the same data dir, with `autoSettleAfterSecs` as its auto-settle quiet time
    /// (absent: the host's default). Only the GOAT 2 runner applies `stop`, `pauseMs` and
    /// `autoSettleAfterSecs`.
    RestartHost {
        id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        stop: Option<HostStop>,
        #[serde(rename = "pauseMs", skip_serializing_if = "Option::is_none")]
        pause_ms: Option<u64>,
        #[serde(
            rename = "autoSettleAfterSecs",
            skip_serializing_if = "Option::is_none"
        )]
        auto_settle_after_secs: Option<AutoSettleAfter>,
    },
    AdvanceClock {
        id: String,
        ms: u64,
    },
    ReleaseGate {
        id: String,
        label: String,
    },
    /// Start a declared thread: `kind` repeats its declared kind, `sideChatOf` names its main
    /// thread, `text` (with its `input` alias) is its first message. `model` and `runtimeMode`
    /// default to the recording's model and full access, or for a side chat to the main thread's.
    Start {
        id: String,
        thread: String,
        kind: ThreadKind,
        #[serde(rename = "sideChatOf", skip_serializing_if = "Option::is_none")]
        side_chat_of: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        input: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(rename = "runtimeMode", skip_serializing_if = "Option::is_none")]
        runtime_mode: Option<RuntimeMode>,
    },
    /// Archive (`archived: true`) or unarchive a thread.
    Archive {
        id: String,
        thread: String,
        archived: bool,
    },
    /// Resolve the thread's open request `request` (`q1`, `q2`, ... in open order), waiting
    /// for it to open first.
    Resolve {
        id: String,
        thread: String,
        request: String,
        outcome: RequestEnd,
        #[serde(skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        answers: Option<serde_json::Map<String, Value>>,
    },
    /// `terminal_input` for `terminal` (a core id such as `t1` this run never opened): `data`
    /// repeated `repeat` times (default once). `malformed` replaces wire fields of the frame with
    /// values their type cannot hold (here only `data`).
    TerminalInput {
        id: String,
        thread: String,
        terminal: String,
        data: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        repeat: Option<u32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        malformed: Option<BTreeMap<String, Value>>,
    },
    /// `terminal_resize` (`malformed` may replace `cols` or `rows`).
    TerminalResize {
        id: String,
        thread: String,
        terminal: String,
        cols: u16,
        rows: u16,
        #[serde(skip_serializing_if = "Option::is_none")]
        malformed: Option<BTreeMap<String, Value>>,
    },
    /// `subscribe_terminal` (v1 `terminal.attach`).
    TerminalSubscribe {
        id: String,
        thread: String,
        terminal: String,
        cols: u16,
        rows: u16,
        #[serde(skip_serializing_if = "Option::is_none")]
        malformed: Option<BTreeMap<String, Value>>,
    },
    /// `terminal_open` in the thread. `cwd` is a relative path under the run's workspace that no
    /// runner creates (absent: the thread's folder).
    TerminalOpen {
        id: String,
        thread: String,
        cols: u16,
        rows: u16,
        #[serde(skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        malformed: Option<BTreeMap<String, Value>>,
    },
}

/// A terminal step's id, thread and terminal (none for an open).
pub fn terminal_step(step: &Step) -> Option<(&String, &String, Option<&String>)> {
    match step {
        Step::TerminalInput {
            id,
            thread,
            terminal,
            ..
        }
        | Step::TerminalResize {
            id,
            thread,
            terminal,
            ..
        }
        | Step::TerminalSubscribe {
            id,
            thread,
            terminal,
            ..
        } => Some((id, thread, Some(terminal))),
        Step::TerminalOpen { id, thread, .. } => Some((id, thread, None)),
        _ => None,
    }
}

/// Every step's id.
pub fn step_id(step: &Step) -> &str {
    match step {
        Step::RemoteWorkerStart { id, .. }
        | Step::RemoteWorkerStop { id, .. }
        | Step::Send { id, .. }
        | Step::Await { id, .. }
        | Step::Interrupt { id, .. }
        | Step::QueueEdit { id, .. }
        | Step::QueueReorder { id, .. }
        | Step::QueueCancel { id, .. }
        | Step::QueuePromote { id, .. }
        | Step::Mcp { id, .. }
        | Step::AwaitCall { id, .. }
        | Step::RestartHost { id, .. }
        | Step::AdvanceClock { id, .. }
        | Step::ReleaseGate { id, .. }
        | Step::Start { id, .. }
        | Step::Archive { id, .. }
        | Step::Resolve { id, .. }
        | Step::TerminalInput { id, .. }
        | Step::TerminalResize { id, .. }
        | Step::TerminalSubscribe { id, .. }
        | Step::TerminalOpen { id, .. } => id,
    }
}

/// Checks a terminal step on its own; the thread and expectation checks are in
/// [super::LoadedScenario::load].
pub(super) fn check_terminal_step(step: &Step) -> Result<(), String> {
    let (id, _, terminal) = terminal_step(step).expect("a terminal step");
    // A core id (herdr-core `t7`), which v1's client-chosen ids also accept: the step tests the
    // frame checks, not id rules.
    if let Some(terminal) = terminal
        && !terminal.strip_prefix('t').is_some_and(|n| {
            n.starts_with(|c: char| matches!(c, '1'..='9'))
                && n.len() <= 9
                && n.bytes().all(|b| b.is_ascii_digit())
        })
    {
        return Err(format!("{id}: terminal must be a core id such as t1"));
    }
    let (malformed, fields): (&Option<BTreeMap<String, Value>>, &[&str]) = match step {
        Step::TerminalInput {
            data,
            repeat,
            malformed,
            ..
        } => {
            let repeat = repeat.unwrap_or(1);
            if repeat == 0 {
                return Err(format!("{id}: repeat must be at least 1"));
            }
            if data.encode_utf16().count().saturating_mul(repeat as usize) > TERMINAL_DATA_MAX_UTF16
            {
                return Err(format!(
                    "{id}: data is longer than {TERMINAL_DATA_MAX_UTF16} UTF-16 units"
                ));
            }
            (malformed, &["data"])
        }
        Step::TerminalResize { malformed, .. } | Step::TerminalSubscribe { malformed, .. } => {
            (malformed, &["cols", "rows"])
        }
        Step::TerminalOpen { malformed, cwd, .. } => {
            if let Some(cwd) = cwd {
                let path = std::path::Path::new(cwd);
                if cwd.is_empty()
                    || !path
                        .components()
                        .all(|c| matches!(c, std::path::Component::Normal(_)))
                {
                    return Err(format!(
                        "{id}: cwd must be a relative path under the run's workspace"
                    ));
                }
            }
            (malformed, &["cols", "rows"])
        }
        _ => unreachable!("a terminal step"),
    };
    for (field, value) in malformed.iter().flatten() {
        if !fields.contains(&field.as_str()) {
            return Err(format!("{id}: malformed names unknown field {field}"));
        }
        // Malformed means a value the field's type cannot hold, so both products refuse the frame
        // as such and not on a bound: a size is then no number or a fraction (an integer outside
        // u16 is a bound to v1 and a decode failure to GOAT 2).
        let holds = match field.as_str() {
            "data" => value.is_string(),
            _ => value.as_f64().is_some_and(|n| n.fract() == 0.0),
        };
        if holds {
            return Err(format!(
                "{id}: malformed {field} is a value the field can hold"
            ));
        }
    }
    Ok(())
}

#[derive(Deserialize, JsonSchema)]
#[serde(tag = "do", rename_all = "snake_case")]
enum StepRaw {
    RemoteWorkerStart {
        id: String,
        thread: String,
        #[serde(rename = "lostAnswer")]
        lost_answer: bool,
    },
    RemoteWorkerStop {
        id: String,
        thread: String,
    },
    Send {
        id: String,
        thread: String,
        input: String,
        text: String,
        mode: SendMode,
        run: Option<String>,
    },
    Await {
        id: String,
        thread: String,
        #[serde(flatten)]
        until: AwaitCond,
    },
    Interrupt {
        id: String,
        thread: String,
        run: String,
    },
    QueueEdit {
        id: String,
        thread: String,
        input: String,
        text: String,
    },
    QueueReorder {
        id: String,
        thread: String,
        order: Vec<String>,
    },
    QueueCancel {
        id: String,
        thread: String,
        input: String,
    },
    QueuePromote {
        id: String,
        thread: String,
        input: String,
    },
    Mcp {
        id: String,
        caller: String,
        path: String,
        args: Value,
        call: String,
        wait: bool,
    },
    AwaitCall {
        id: String,
        call: String,
        #[serde(rename = "timeoutMs")]
        timeout_ms: u64,
    },
    RestartHost {
        id: String,
        stop: Option<HostStop>,
        #[serde(rename = "pauseMs")]
        #[schemars(range(max = 60_000))]
        pause_ms: Option<u64>,
        #[serde(rename = "autoSettleAfterSecs")]
        auto_settle_after_secs: Option<AutoSettleAfter>,
    },
    AdvanceClock {
        id: String,
        ms: u64,
    },
    ReleaseGate {
        id: String,
        label: String,
    },
    Start {
        id: String,
        thread: String,
        kind: ThreadKind,
        #[serde(rename = "sideChatOf")]
        side_chat_of: Option<String>,
        input: Option<String>,
        text: Option<String>,
        model: Option<String>,
        #[serde(rename = "runtimeMode")]
        runtime_mode: Option<RuntimeMode>,
    },
    Archive {
        id: String,
        thread: String,
        archived: bool,
    },
    Resolve {
        id: String,
        thread: String,
        request: String,
        outcome: RequestEnd,
        text: Option<String>,
        answers: Option<serde_json::Map<String, Value>>,
    },
    TerminalInput {
        id: String,
        thread: String,
        terminal: String,
        data: String,
        repeat: Option<u32>,
        malformed: Option<BTreeMap<String, Value>>,
    },
    TerminalResize {
        id: String,
        thread: String,
        terminal: String,
        cols: u16,
        rows: u16,
        malformed: Option<BTreeMap<String, Value>>,
    },
    TerminalSubscribe {
        id: String,
        thread: String,
        terminal: String,
        cols: u16,
        rows: u16,
        malformed: Option<BTreeMap<String, Value>>,
    },
    TerminalOpen {
        id: String,
        thread: String,
        cols: u16,
        rows: u16,
        cwd: Option<String>,
        malformed: Option<BTreeMap<String, Value>>,
    },
}

impl<'de> Deserialize<'de> for Step {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let value = Value::deserialize(d)?;
        let object = value
            .as_object()
            .ok_or_else(|| D::Error::custom("step must be an object"))?;
        let tag = object
            .get("do")
            .and_then(Value::as_str)
            .ok_or_else(|| D::Error::custom("missing do"))?;
        let allowed: &[&str] = match tag {
            "remote_worker_start" => &["id", "thread", "lostAnswer"],
            "remote_worker_stop" => &["id", "thread"],
            "send" => &["id", "thread", "input", "text", "mode", "run"],
            "await" => &["id", "thread", "until", "run", "status"],
            "interrupt" => &["id", "thread", "run"],
            "queue_edit" => &["id", "thread", "input", "text"],
            "queue_reorder" => &["id", "thread", "order"],
            "queue_cancel" => &["id", "thread", "input"],
            "queue_promote" => &["id", "thread", "input"],
            "mcp" => &["id", "caller", "path", "args", "call", "wait"],
            "await_call" => &["id", "call", "timeoutMs"],
            "restart_host" => &["id", "stop", "pauseMs", "autoSettleAfterSecs"],
            "advance_clock" => &["id", "ms"],
            "release_gate" => &["id", "label"],
            "start" => &[
                "id",
                "thread",
                "kind",
                "sideChatOf",
                "input",
                "text",
                "model",
                "runtimeMode",
            ],
            "archive" => &["id", "thread", "archived"],
            "resolve" => &["id", "thread", "request", "outcome", "text", "answers"],
            "terminal_input" => &["id", "thread", "terminal", "data", "repeat", "malformed"],
            "terminal_resize" | "terminal_subscribe" => {
                &["id", "thread", "terminal", "cols", "rows", "malformed"]
            }
            "terminal_open" => &["id", "thread", "cols", "rows", "cwd", "malformed"],
            _ => return Err(D::Error::custom("unknown step")),
        };
        for key in object.keys() {
            if key != "do" && !allowed.contains(&key.as_str()) {
                return Err(D::Error::custom(format!("unknown field {key}")));
            }
        }
        let raw: StepRaw = serde_json::from_value(value).map_err(D::Error::custom)?;
        Ok(match raw {
            StepRaw::Send {
                id,
                thread,
                input,
                text,
                mode,
                run,
            } => Step::Send {
                id,
                thread,
                input,
                text,
                mode,
                run,
            },
            StepRaw::RemoteWorkerStart {
                id,
                thread,
                lost_answer,
            } => Step::RemoteWorkerStart {
                id,
                thread,
                lost_answer,
            },
            StepRaw::RemoteWorkerStop { id, thread } => Step::RemoteWorkerStop { id, thread },
            StepRaw::Await { id, thread, until } => Step::Await { id, thread, until },
            StepRaw::Interrupt { id, thread, run } => Step::Interrupt { id, thread, run },
            StepRaw::QueueEdit {
                id,
                thread,
                input,
                text,
            } => Step::QueueEdit {
                id,
                thread,
                input,
                text,
            },
            StepRaw::QueueReorder { id, thread, order } => Step::QueueReorder { id, thread, order },
            StepRaw::QueueCancel { id, thread, input } => Step::QueueCancel { id, thread, input },
            StepRaw::QueuePromote { id, thread, input } => Step::QueuePromote { id, thread, input },
            StepRaw::Mcp {
                id,
                caller,
                path,
                args,
                call,
                wait,
            } => Step::Mcp {
                id,
                caller,
                path,
                args,
                call,
                wait,
            },
            StepRaw::AwaitCall {
                id,
                call,
                timeout_ms,
            } => Step::AwaitCall {
                id,
                call,
                timeout_ms,
            },
            StepRaw::RestartHost {
                id,
                stop,
                pause_ms,
                auto_settle_after_secs,
            } => Step::RestartHost {
                id,
                stop,
                pause_ms,
                auto_settle_after_secs,
            },
            StepRaw::AdvanceClock { id, ms } => Step::AdvanceClock { id, ms },
            StepRaw::ReleaseGate { id, label } => Step::ReleaseGate { id, label },
            StepRaw::Start {
                id,
                thread,
                kind,
                side_chat_of,
                input,
                text,
                model,
                runtime_mode,
            } => Step::Start {
                id,
                thread,
                kind,
                side_chat_of,
                input,
                text,
                model,
                runtime_mode,
            },
            StepRaw::Archive {
                id,
                thread,
                archived,
            } => Step::Archive {
                id,
                thread,
                archived,
            },
            StepRaw::Resolve {
                id,
                thread,
                request,
                outcome,
                text,
                answers,
            } => Step::Resolve {
                id,
                thread,
                request,
                outcome,
                text,
                answers,
            },
            StepRaw::TerminalInput {
                id,
                thread,
                terminal,
                data,
                repeat,
                malformed,
            } => Step::TerminalInput {
                id,
                thread,
                terminal,
                data,
                repeat,
                malformed,
            },
            StepRaw::TerminalResize {
                id,
                thread,
                terminal,
                cols,
                rows,
                malformed,
            } => Step::TerminalResize {
                id,
                thread,
                terminal,
                cols,
                rows,
                malformed,
            },
            StepRaw::TerminalSubscribe {
                id,
                thread,
                terminal,
                cols,
                rows,
                malformed,
            } => Step::TerminalSubscribe {
                id,
                thread,
                terminal,
                cols,
                rows,
                malformed,
            },
            StepRaw::TerminalOpen {
                id,
                thread,
                cols,
                rows,
                cwd,
                malformed,
            } => Step::TerminalOpen {
                id,
                thread,
                cols,
                rows,
                cwd,
                malformed,
            },
        })
    }
}

impl JsonSchema for Step {
    fn schema_name() -> String {
        "Step".into()
    }
    fn json_schema(g: &mut schemars::r#gen::SchemaGenerator) -> schemars::schema::Schema {
        use schemars::schema::Schema;
        let mut schema = StepRaw::json_schema(g);
        if let Schema::Object(obj) = &mut schema
            && let Some(sub) = &mut obj.subschemas
            && let Some(variants) = &mut sub.one_of
        {
            for variant in variants {
                if let Schema::Object(variant) = variant {
                    if let Some(sub) = &mut variant.subschemas
                        && let Some(conditions) = &mut sub.one_of
                    {
                        if let Some(base) = &variant.object {
                            for condition in conditions {
                                if let Schema::Object(c) = condition
                                    && let Some(fields) = &mut c.object
                                {
                                    fields.properties.extend(base.properties.clone());
                                    fields.required.extend(base.required.clone());
                                }
                            }
                        }
                    } else if let Some(fields) = &mut variant.object {
                        fields.additional_properties = Some(Box::new(Schema::Bool(false)));
                    }
                }
            }
        }
        schema
    }
}
