use std::collections::{BTreeMap, BTreeSet};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::trace::{ExpectedEvent, RequestEnd, TraceKind};

/// GOAT paths whose call puts a message into a thread; the input is aliased by the call id.
pub const INPUT_CREATING_PATHS: &[&str] = &["task.create", "thread.send"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Scenario {
    #[schemars(range(min = 1, max = 1))]
    #[serde(deserialize_with = "crate::trace::version_one")]
    pub v: u32,
    pub name: String,
    pub summary: String,
    pub spec: Vec<String>,
    pub v1_refs: Vec<String>,
    pub streams: BTreeMap<String, Stream>,
    pub threads: BTreeMap<String, ThreadDecl>,
    pub steps: Vec<Step>,
    pub expect: Expect,
    pub targets: BTreeMap<String, TargetSupport>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Stream {
    pub engine: Engine,
    pub transcript: String,
    pub provenance: Provenance,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Provenance {
    pub source: String,
    pub commit: String,
    pub source_sha256: String,
    pub sha256: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transform: Option<String>,
    /// Set for a session recorded by this crate's v1 runner (not lifted from a v1 fixture):
    /// `source` then names the recording driver in this crate and `sourceSha256` equals `sha256`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recorded: Option<Recording>,
    /// Set for an ACP session written by hand for GOAT 2 while no recording of the provider
    /// exists (recording needs a person with the signed-in CLI): `source` then names the
    /// transcript itself in this crate, `sourceSha256` equals `sha256`, and no v1 target may
    /// claim support for the scenario.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authored: Option<Authored>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Authored {
    /// Writing date, `YYYY-MM-DD`.
    pub date: String,
    /// Code whose wire behaviour the frames follow (`path:line`), at least one.
    pub follows: Vec<String>,
    /// Why the session is written by hand and what would replace it.
    pub reason: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Recording {
    /// Engine binary and version that produced the frames, e.g. `codex-cli 0.167.0`.
    pub engine: String,
    pub model: String,
    /// Recording date, `YYYY-MM-DD`.
    pub date: String,
    /// What was scrubbed from the frames before committing.
    pub scrubbed: String,
}
/// The engine a stream's recording answers for: `"codex"` (Codex app-server frames, replayed by
/// crate::fake_codex) or `{"acp": {"flavor": ...}}` (ACP logical frames, replayed by
/// crate::fake_acp as that provider's agent).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Engine {
    Codex,
    Acp {
        flavor: AcpFlavor,
    },
    /// Claude Code over its stream-json stdio protocol, replayed by crate::fake_claude as the
    /// program `GOAT2_CLAUDE_BIN` names.
    Claude,
    /// Pi over its `--mode rpc` JSON lines, replayed by crate::fake_claude (Pi dialect) as the
    /// binary the runner configures for the `pi` provider instance.
    Pi,
}
/// GOAT 2's built-in ACP providers the runner can stand in for (goat2-host-engines
/// engine/acp/builtin.rs: the program comes from `GOAT2_<FLAVOR>_BIN`, and the replay agent learns
/// which flavor it plays from `GOAT2_PARITY_ACP_FLAVOR` to accept that flavor's launch arguments).
/// Registry agents follow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AcpFlavor {
    Fx,
    Antigravity,
    Grok,
    /// Cursor's native driver (goat2-engine-cursor) runs `cursor-agent acp` through GOAT's
    /// shared ACP driver; its program comes from `GOAT2_CURSOR_BIN`.
    Cursor,
}
impl AcpFlavor {
    /// The provider instance id (and driver) GOAT 2 registers for it.
    pub fn instance_id(self) -> &'static str {
        match self {
            Self::Fx => "fx",
            Self::Antigravity => "antigravity",
            Self::Grok => "grok",
            Self::Cursor => "cursor",
        }
    }
    /// The host variable naming its program.
    pub fn bin_env(self) -> &'static str {
        match self {
            Self::Fx => "GOAT2_FX_BIN",
            Self::Antigravity => "GOAT2_ANTIGRAVITY_BIN",
            Self::Grok => "GOAT2_GROK_BIN",
            Self::Cursor => "GOAT2_CURSOR_BIN",
        }
    }
}
impl Engine {
    /// The provider instance a thread on this engine starts with.
    pub fn instance_id(&self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Acp { flavor } => flavor.instance_id(),
            Self::Claude => "claudeAgent",
            Self::Pi => "pi",
        }
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ThreadDecl {
    pub kind: ThreadKind,
    /// The recording that answers this thread's engine turns. Absent for a thread that never
    /// runs one (a side chat that is only created and archived, a start the host refuses).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// The alias names no thread: the runner hands the host an id it never created (a side
    /// chat of a missing main thread). No step may target it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub absent: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ThreadKind {
    User,
    Bot,
    Worker,
}
/// A thread's runtime mode, with GOAT 2's literals (v1 runtime modes carry the same names).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum RuntimeMode {
    ApprovalRequired,
    AutoAcceptEdits,
    Auto,
    FullAccess,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SendMode {
    Start,
    Steer,
    Queue,
    Interrupt,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "until", rename_all = "snake_case", deny_unknown_fields)]
pub enum AwaitCond {
    RunStatus { run: String, status: String },
    Idle,
    Steerable { run: String },
}
/// How `restart_host` stops the host: `crash` (default) kills it without letting it settle
/// anything, as v1's restart scenarios model it; `clean` closes its stdin, so it stops itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HostStop {
    Crash,
    Clean,
}
/// The restarted host's auto-settle quiet time (GOAT 2 `GOAT2_AUTO_SETTLE_AFTER_SECS`): a
/// positive whole number of seconds, or `"off"`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutoSettleAfter {
    Secs(std::num::NonZeroU64),
    Off,
}
impl AutoSettleAfter {
    /// The value of the host's environment setting.
    pub fn env_value(&self) -> String {
        match self {
            Self::Secs(secs) => secs.to_string(),
            Self::Off => "off".into(),
        }
    }
}
impl Serialize for AutoSettleAfter {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Secs(secs) => s.serialize_u64(secs.get()),
            Self::Off => s.serialize_str("off"),
        }
    }
}
impl<'de> Deserialize<'de> for AutoSettleAfter {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        match Value::deserialize(d)? {
            Value::String(s) if s == "off" => Ok(Self::Off),
            Value::Number(n) => n
                .as_u64()
                .and_then(std::num::NonZeroU64::new)
                .map(Self::Secs)
                .ok_or(()),
            _ => Err(()),
        }
        .map_err(|()| {
            serde::de::Error::custom(
                "autoSettleAfterSecs: expected a positive whole number of seconds or \"off\"",
            )
        })
    }
}
impl JsonSchema for AutoSettleAfter {
    fn schema_name() -> String {
        "AutoSettleAfter".into()
    }
    fn json_schema(g: &mut schemars::r#gen::SchemaGenerator) -> schemars::schema::Schema {
        #[derive(JsonSchema)]
        #[allow(dead_code)]
        enum AutoSettleOff {
            #[serde(rename = "off")]
            Off,
        }
        #[derive(JsonSchema)]
        #[serde(untagged)]
        #[allow(dead_code)]
        enum Raw {
            Secs(std::num::NonZeroU64),
            Off(AutoSettleOff),
        }
        Raw::json_schema(g)
    }
}
/// Longest `pauseMs` of a `restart_host`, so scenarios stay quick to run.
pub const RESTART_PAUSE_MAX_MS: u64 = 60_000;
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

/// Largest generated `terminal_input` data, in UTF-16 units, so scenarios stay small to run.
pub const TERMINAL_DATA_MAX_UTF16: usize = 1 << 20;

/// Checks a terminal step on its own; the thread and expectation checks are in [LoadedScenario::load].
fn check_terminal_step(step: &Step) -> Result<(), String> {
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
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Expect {
    pub complete: bool,
    pub exhaustive: BTreeSet<TraceKind>,
    pub threads: BTreeMap<String, Vec<ExpectedEvent>>,
    pub happens_before: Vec<(String, String)>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TargetSupport {
    pub status: SupportStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expect: Option<Expect>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decision: Option<String>,
    /// Steps this target cannot express, by step id, each with the reason. Only the v1 thread
    /// driver reads it (scenarios without streams), and only worker and bot starts may be listed.
    /// The runner skips them, so its expectation holds nothing they would cause, and the run
    /// result line names them.
    #[serde(
        default,
        rename = "unsupportedSteps",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub unsupported_steps: BTreeMap<String, String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SupportStatus {
    Supported,
    Unsupported,
    Pending,
}

/// The provider variants of a scenario: provider name -> the stream that stands in for the
/// scenario's own ([LoadedScenario::load_for_provider]).
pub const PROVIDERS_FILE: &str = "providers.json";

/// A scenario loaded from disk, with replay streams validated against their provenance.
#[derive(Debug)]
pub struct LoadedScenario {
    pub dir: std::path::PathBuf,
    pub scenario: Scenario,
    pub outbound_counts: BTreeMap<String, usize>,
    /// Per stream, how many of its expected frames come after a `process_may_stop` point: GOAT
    /// may stop the agent before sending them (none for most streams).
    pub outbound_may_skip: BTreeMap<String, usize>,
}
impl LoadedScenario {
    pub fn load(dir: &std::path::Path) -> Result<Self, String> {
        let data = std::fs::read(dir.join("scenario.json")).map_err(|e| e.to_string())?;
        let scenario: Scenario = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
        Self::validate(dir, scenario)
    }

    /// The scenario replayed against another provider: `providers.json` beside `scenario.json`
    /// maps a provider name to the stream (engine, transcript, provenance) that answers the
    /// scenario's engine turns in its place. The scenario's one stream is swapped for that one
    /// (named after the provider), so the steps and the host-level expectation stay the same. A
    /// provider variant replays a session written for GOAT 2, which v1 never ran: its v1 target is
    /// unsupported.
    pub fn load_for_provider(dir: &std::path::Path, provider: &str) -> Result<Self, String> {
        let data = std::fs::read(dir.join("scenario.json")).map_err(|e| e.to_string())?;
        let mut scenario: Scenario = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
        let variants = std::fs::read(dir.join(PROVIDERS_FILE))
            .map_err(|e| format!("{PROVIDERS_FILE}: {e}"))?;
        let mut variants: BTreeMap<String, Stream> =
            serde_json::from_slice(&variants).map_err(|e| format!("{PROVIDERS_FILE}: {e}"))?;
        let stream = variants
            .remove(provider)
            .ok_or_else(|| format!("{PROVIDERS_FILE} has no stream for provider {provider}"))?;
        let mut names = scenario.streams.keys();
        let (Some(base), None) = (names.next().cloned(), names.next()) else {
            return Err("a provider variant swaps the scenario's only stream".into());
        };
        for thread in scenario.threads.values_mut() {
            if thread.stream.as_deref() == Some(base.as_str()) {
                thread.stream = Some(provider.to_owned());
            }
        }
        scenario.streams = BTreeMap::from([(provider.to_owned(), stream)]);
        scenario.targets.insert(
            "v1".into(),
            serde_json::from_value(serde_json::json!({
                "status": "unsupported",
                "reason": format!("provider variant {provider}: a session written for GOAT 2"),
            }))
            .map_err(|e| e.to_string())?,
        );
        Self::validate(dir, scenario)
    }

    fn validate(dir: &std::path::Path, scenario: Scenario) -> Result<Self, String> {
        use crate::transcript;
        if scenario.v != 1 {
            return Err("scenario version must be 1".into());
        }
        if scenario.v1_refs.is_empty() {
            return Err("v1Refs must cite at least one v1 source".into());
        }
        let root = dir.canonicalize().map_err(|e| e.to_string())?;
        let mut outbound_counts = BTreeMap::new();
        let mut outbound_may_skip = BTreeMap::new();
        for (name, stream) in &scenario.streams {
            let path = root
                .join(&stream.transcript)
                .canonicalize()
                .map_err(|e| e.to_string())?;
            if !path.starts_with(root.join("transcripts")) {
                return Err(format!("transcript escapes transcripts/: {name}"));
            }
            let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
            transcript::verify_hash(&bytes, &stream.provenance.sha256)
                .map_err(|e| e.to_string())?;
            if stream.provenance.transform.is_none()
                && stream.provenance.sha256 != stream.provenance.source_sha256
            {
                return Err(format!("untransformed source hash differs: {name}"));
            }
            if let Some(authored) = &stream.provenance.authored {
                if stream.provenance.transform.is_some() || stream.provenance.recorded.is_some() {
                    return Err(format!(
                        "a written session is neither a transform nor a recording: {name}"
                    ));
                }
                if matches!(stream.engine, Engine::Codex) {
                    return Err(format!(
                        "Codex sessions are recorded, never written by hand: {name}"
                    ));
                }
                let own = format!(
                    "crates/goat2-parity/scenarios/{}/{}",
                    root.file_name().unwrap_or_default().to_string_lossy(),
                    stream.transcript
                );
                if stream.provenance.source != own {
                    return Err(format!("a written session names itself ({own}): {name}"));
                }
                if authored.follows.is_empty()
                    || authored.follows.iter().any(|f| f.trim().is_empty())
                    || authored.reason.trim().is_empty()
                {
                    return Err(format!(
                        "a written session cites what it follows and why: {name}"
                    ));
                }
                if scenario
                    .targets
                    .get("v1")
                    .is_some_and(|t| t.status == SupportStatus::Supported)
                {
                    return Err(format!(
                        "v1 cannot be supported on a session written for GOAT 2: {name}"
                    ));
                }
            } else if stream.provenance.recorded.is_some() {
                if stream.provenance.transform.is_some() {
                    return Err(format!("a recording is not a transform: {name}"));
                }
                if !stream
                    .provenance
                    .source
                    .starts_with("crates/goat2-parity/v1-runner/")
                {
                    return Err(format!("a recording names its v1-runner driver: {name}"));
                }
            } else if let Some(v1) = std::env::var_os("GOAT_V1_ROOT") {
                let source_root = std::path::PathBuf::from(v1)
                    .canonicalize()
                    .map_err(|e| e.to_string())?;
                let source = source_root
                    .join(&stream.provenance.source)
                    .canonicalize()
                    .map_err(|e| e.to_string())?;
                if !source.starts_with(&source_root) {
                    return Err("source escapes v1 root".into());
                }
                transcript::verify_hash(
                    &std::fs::read(source).map_err(|e| e.to_string())?,
                    &stream.provenance.source_sha256,
                )
                .map_err(|e| e.to_string())?;
            }
            let records = transcript::parse(&bytes).map_err(|e| e.to_string())?;
            match stream.engine {
                Engine::Acp { .. } => {
                    crate::fake_acp::sessions(&bytes).map_err(|e| format!("{name}: {e}"))?;
                }
                Engine::Claude | Engine::Pi => {
                    crate::fake_claude::sessions(&bytes).map_err(|e| format!("{name}: {e}"))?;
                }
                Engine::Codex => {}
            }
            outbound_counts.insert(name.clone(), transcript::outbound_count(&records));
            outbound_may_skip.insert(
                name.clone(),
                transcript::outbound_after_stop_points(&records),
            );
        }
        for (name, thread) in &scenario.threads {
            if thread
                .stream
                .as_ref()
                .is_some_and(|s| !scenario.streams.contains_key(s))
            {
                return Err(format!("unknown stream for {name}"));
            }
            if thread.absent && (thread.stream.is_some() || thread.parent.is_some()) {
                return Err(format!("absent thread {name} has no stream or parent"));
            }
            if thread
                .parent
                .as_ref()
                .is_some_and(|p| !scenario.threads.contains_key(p))
            {
                return Err(format!("unknown parent for {name}"));
            }
        }
        let mut ids = BTreeSet::new();
        let mut calls = BTreeSet::new();
        let mut all_calls = BTreeSet::new();
        let mut inputs = BTreeSet::new();
        let mut started = BTreeSet::new();
        let mut remote_started = BTreeSet::new();
        for step in &scenario.steps {
            let (id, thread) = match step {
                Step::RemoteWorkerStart { id, thread, .. } => {
                    if !remote_started.insert(thread) {
                        return Err(format!("remote worker {thread} started twice"));
                    }
                    (id, Some(thread))
                }
                Step::RemoteWorkerStop { id, thread } => {
                    if !remote_started.contains(thread) {
                        return Err(format!("remote worker {thread} not started"));
                    }
                    (id, Some(thread))
                }
                Step::Send {
                    id, thread, input, ..
                } => {
                    if !inputs.insert(input) {
                        return Err(format!("duplicate input {input}"));
                    }
                    if scenario
                        .threads
                        .get(thread)
                        .is_some_and(|t| t.stream.is_none())
                    {
                        return Err(format!("send {id}: thread {thread} has no stream"));
                    }
                    (id, Some(thread))
                }
                Step::Start {
                    id,
                    thread,
                    kind,
                    side_chat_of,
                    input,
                    text,
                    ..
                } => {
                    let decl = scenario
                        .threads
                        .get(thread)
                        .ok_or_else(|| format!("unknown thread for step {id}"))?;
                    if !started.insert(thread) {
                        return Err(format!("thread {thread} is started twice"));
                    }
                    if &decl.kind != kind {
                        return Err(format!("start {id}: kind differs from thread {thread}"));
                    }
                    if side_chat_of
                        .as_ref()
                        .is_some_and(|s| !scenario.threads.contains_key(s))
                    {
                        return Err(format!("start {id}: unknown sideChatOf"));
                    }
                    if input.is_some() != text.is_some() {
                        return Err(format!("start {id}: input and text go together"));
                    }
                    if let Some(input) = input
                        && !inputs.insert(input)
                    {
                        return Err(format!("duplicate input {input}"));
                    }
                    if text.is_some() && decl.stream.is_none() {
                        return Err(format!("start {id}: thread {thread} has no stream"));
                    }
                    (id, Some(thread))
                }
                Step::Archive { id, thread, .. } => (id, Some(thread)),
                Step::Resolve {
                    id,
                    thread,
                    request,
                    ..
                } => {
                    if !request_alias(request) {
                        return Err(format!("resolve {id}: request must be q1, q2, ..."));
                    }
                    (id, Some(thread))
                }
                Step::QueueEdit {
                    id, thread, input, ..
                }
                | Step::QueueCancel { id, thread, input }
                | Step::QueuePromote { id, thread, input } => {
                    if !inputs.contains(input) {
                        return Err(format!("unknown input {input}"));
                    }
                    (id, Some(thread))
                }
                Step::QueueReorder { id, thread, order } => {
                    if order.iter().any(|i| !inputs.contains(i)) {
                        return Err("unknown queue input".into());
                    }
                    (id, Some(thread))
                }
                Step::Await { id, thread, .. } | Step::Interrupt { id, thread, .. } => {
                    (id, Some(thread))
                }
                Step::Mcp {
                    id,
                    caller,
                    path,
                    call,
                    wait,
                    ..
                } => {
                    if !all_calls.insert(call) {
                        return Err(format!("duplicate call {call}"));
                    }
                    if !*wait {
                        calls.insert(call);
                    }
                    // A call that puts a message in a thread names that input after itself.
                    if INPUT_CREATING_PATHS.contains(&path.as_str()) && !inputs.insert(call) {
                        return Err(format!("duplicate input {call}"));
                    }
                    (id, Some(caller))
                }
                Step::AwaitCall { id, call, .. } => {
                    if !calls.contains(call) {
                        return Err(format!("unknown async call {call}"));
                    }
                    (id, None)
                }
                Step::RestartHost {
                    id,
                    stop,
                    pause_ms,
                    auto_settle_after_secs,
                } => {
                    if pause_ms.is_some_and(|ms| ms > RESTART_PAUSE_MAX_MS) {
                        return Err(format!(
                            "restart {id}: pauseMs is longer than {RESTART_PAUSE_MAX_MS}"
                        ));
                    }
                    // The v1 runner restarts its runtime without these (no wall-clock pause,
                    // no settlement service), so a v1 run would silently drop them.
                    let host_settings =
                        stop.is_some() || pause_ms.is_some() || auto_settle_after_secs.is_some();
                    if host_settings
                        && scenario
                            .targets
                            .get("v1")
                            .is_some_and(|t| t.status == SupportStatus::Supported)
                    {
                        return Err(format!(
                            "restart {id}: stop, pauseMs and autoSettleAfterSecs are GOAT 2 host settings the v1 runner does not apply"
                        ));
                    }
                    (id, None)
                }
                Step::AdvanceClock { id, .. } | Step::ReleaseGate { id, .. } => (id, None),
                Step::TerminalInput { id, thread, .. }
                | Step::TerminalResize { id, thread, .. }
                | Step::TerminalSubscribe { id, thread, .. }
                | Step::TerminalOpen { id, thread, .. } => {
                    check_terminal_step(step)?;
                    // GOAT 2's terminal_open needs the thread's card, so its thread runs first.
                    if scenario.threads.contains_key(thread) && !started.contains(thread) {
                        return Err(format!(
                            "{id}: thread {thread} is not started by an earlier step"
                        ));
                    }
                    (id, Some(thread))
                }
            };
            if !ids.insert(id) {
                return Err(format!("duplicate step id {id}"));
            }
            if thread.is_some_and(|t| !scenario.threads.contains_key(t)) {
                return Err(format!("unknown thread for step {id}"));
            }
            if thread.is_some_and(|t| scenario.threads[t].absent) {
                return Err(format!("step {id} targets an absent thread"));
            }
        }
        if scenario.steps.iter().any(|s| {
            matches!(
                s,
                Step::RemoteWorkerStart { .. } | Step::RemoteWorkerStop { .. }
            )
        }) && (!scenario.streams.is_empty()
            || scenario.threads.len() != 1
            || scenario.steps.iter().any(|s| {
                !matches!(
                    s,
                    Step::RemoteWorkerStart { .. } | Step::RemoteWorkerStop { .. }
                )
            }))
        {
            return Err(
                "remote worker scenarios need one thread, no streams, and only remote worker steps"
                    .into(),
            );
        }
        // The v1 terminal driver takes start and terminal steps only, without a recording.
        if scenario.steps.iter().any(|s| terminal_step(s).is_some()) {
            if !scenario.streams.is_empty() {
                return Err("terminal steps need a scenario without streams".into());
            }
            if let Some(other) = scenario
                .steps
                .iter()
                .find(|s| terminal_step(s).is_none() && !matches!(s, Step::Start { .. }))
            {
                return Err(format!(
                    "terminal steps go with start steps only, not {}",
                    step_id(other)
                ));
            }
        }
        for (name, target) in &scenario.targets {
            if target.status != SupportStatus::Supported
                && target.reason.as_deref().is_none_or(|s| s.trim().is_empty())
            {
                return Err(format!("{name} needs reason"));
            }
            if target.expect.is_some()
                && target
                    .decision
                    .as_deref()
                    .is_none_or(|s| s.trim().is_empty())
            {
                return Err(format!("{name} override needs decision"));
            }
            if !target.unsupported_steps.is_empty() && name != "v1" {
                return Err(format!(
                    "{name}: unsupportedSteps is read only by the v1 runner"
                ));
            }
            // Only the v1 thread driver reads unsupportedSteps; the replay and MCP drivers
            // (scenarios with streams) would run every step anyway.
            if !target.unsupported_steps.is_empty() && !scenario.streams.is_empty() {
                return Err(format!(
                    "{name}: unsupportedSteps needs a scenario without streams (only the thread driver reads it)"
                ));
            }
            for (step, reason) in &target.unsupported_steps {
                if !ids.contains(step) {
                    return Err(format!("{name}: unknown unsupported step {step}"));
                }
                if reason.trim().is_empty() {
                    return Err(format!("{name}: unsupported step {step} needs a reason"));
                }
                // v1 has no command for a worker or bot start; every other step is one v1 can
                // drive (or refuse), so skipping it would hide v1's behaviour.
                let skippable = scenario.steps.iter().any(|s| {
                    matches!(s, Step::Start { id, kind: ThreadKind::Worker | ThreadKind::Bot, .. } if id == step)
                });
                if !skippable {
                    return Err(format!(
                        "{name}: unsupported step {step} is not a worker or bot start"
                    ));
                }
                let expect = target.expect.as_ref().unwrap_or(&scenario.expect);
                if expect.threads.values().flatten().any(|e| {
                    matches!(&e.event, crate::trace::TraceEvent::CommandRefused { command, .. } if command == step)
                }) {
                    return Err(format!(
                        "{name}: expectation names unsupported step {step}"
                    ));
                }
            }
        }
        validate_expectations(&scenario, &inputs, &all_calls, &ids)?;
        Ok(Self {
            dir: root,
            scenario,
            outbound_counts,
            outbound_may_skip,
        })
    }
}

/// `q1`, `q2`, ...: a request alias in open order.
fn request_alias(s: &str) -> bool {
    s.strip_prefix('q')
        .is_some_and(|n| !n.starts_with('0') && n.parse::<u32>().is_ok_and(|n| n > 0))
}

fn validate_expectations(
    s: &Scenario,
    inputs: &BTreeSet<&String>,
    calls: &BTreeSet<&String>,
    steps: &BTreeSet<&String>,
) -> Result<(), String> {
    for expect in
        std::iter::once(&s.expect).chain(s.targets.values().filter_map(|t| t.expect.as_ref()))
    {
        let mut ids = BTreeSet::new();
        for (thread, events) in &expect.threads {
            if s.threads.get(thread).is_none_or(|t| t.absent) {
                return Err(format!("unknown expected thread {thread}"));
            }
            for e in events {
                if !ids.insert(e.id.clone()) {
                    return Err(format!("duplicate expected id {}", e.id));
                }
                if crate::compare::thread(&e.event) != thread
                    || !expect.exhaustive.contains(&crate::compare::kind(&e.event))
                {
                    return Err(format!("invalid expected event {}", e.id));
                }
                use crate::trace::TraceEvent::*;
                let input_refs: Vec<&String> = match &e.event {
                    InputAccepted { input, .. }
                    | InputRefused { input, .. }
                    | QueueChanged { input, .. }
                    | SteerApplied { input, .. } => vec![input],
                    RunStarted { inputs, .. } => inputs.iter().collect(),
                    _ => vec![],
                };
                for input in input_refs {
                    if !inputs.contains(input)
                        && !input.split_once('#').is_some_and(|(child, n)| {
                            s.threads.contains_key(child) && n.parse::<u32>().is_ok_and(|n| n > 0)
                        })
                    {
                        return Err(format!("unknown input {input}"));
                    }
                }
                match &e.event {
                    ChildStarted { child, .. }
                    | ChildReported { child, .. }
                    | ParentWoken { child, .. }
                        if !s.threads.contains_key(child) =>
                    {
                        return Err(format!("unknown child {child}"));
                    }
                    ToolResult { call, .. } if !calls.contains(call) => {
                        return Err(format!("unknown call {call}"));
                    }
                    ThreadCreated {
                        side_chat_of,
                        parent,
                        ..
                    } if side_chat_of
                        .iter()
                        .chain(parent)
                        .any(|t| !s.threads.contains_key(t)) =>
                    {
                        return Err(format!("unknown thread in {}", e.id));
                    }
                    CommandRefused { command, .. } if !steps.contains(command) => {
                        return Err(format!("unknown command step {command}"));
                    }
                    TerminalRefused {
                        step,
                        code,
                        terminal,
                        ..
                    } => {
                        let Some((_, step_thread, step_terminal)) = s
                            .steps
                            .iter()
                            .filter_map(terminal_step)
                            .find(|t| t.0 == step)
                        else {
                            return Err(format!("{}: {step} is not a terminal step", e.id));
                        };
                        if step_thread != thread {
                            return Err(format!("{}: {step} runs in thread {step_thread}", e.id));
                        }
                        if *code == crate::trace::TerminalRefusal::Other {
                            return Err(format!("{}: an expectation names its refusal", e.id));
                        }
                        if terminal.is_some() && terminal.as_ref() != step_terminal {
                            return Err(format!(
                                "{}: terminal differs from the one {step} names",
                                e.id
                            ));
                        }
                    }
                    RequestOpened { request, .. } | RequestResolved { request, .. }
                        if !request_alias(request) =>
                    {
                        return Err(format!("invalid request alias {request}"));
                    }
                    ThreadState {
                        settled,
                        settled_at,
                        ..
                    } => {
                        if *settled != settled_at.is_some() {
                            return Err(format!(
                                "{}: a settled thread has a settledAt, an unsettled one none",
                                e.id
                            ));
                        }
                        if *settled_at == Some(crate::trace::SettledAt::Unknown) {
                            return Err(format!("{}: an expectation names its settledAt", e.id));
                        }
                    }
                    ThreadArchived {
                        archived, stamp, ..
                    } if *archived != stamp.is_some() => {
                        return Err(format!(
                            "{}: an archive has a stamp, an unarchive none",
                            e.id
                        ));
                    }
                    QueueChanged {
                        op: crate::trace::QueueOp::Reordered,
                        position: None,
                        ..
                    } => return Err("reordered event requires position".into()),
                    _ => {}
                }
            }
        }
        let mut edges = std::collections::BTreeMap::<String, Vec<String>>::new();
        for (a, b) in &expect.happens_before {
            if !ids.contains(a) || !ids.contains(b) {
                return Err("unknown happensBefore id".into());
            }
            edges.entry(a.clone()).or_default().push(b.clone());
        }
        fn visit(
            n: &str,
            edges: &std::collections::BTreeMap<String, Vec<String>>,
            active: &mut BTreeSet<String>,
            done: &mut BTreeSet<String>,
        ) -> bool {
            if active.contains(n) {
                return false;
            }
            if done.contains(n) {
                return true;
            }
            active.insert(n.to_owned());
            if let Some(next) = edges.get(n) {
                for x in next {
                    if !visit(x, edges, active, done) {
                        return false;
                    }
                }
            }
            active.remove(n);
            done.insert(n.to_owned());
            true
        }
        let mut active = BTreeSet::new();
        let mut done = BTreeSet::new();
        for id in &ids {
            if !visit(id, &edges, &mut active, &mut done) {
                return Err("cyclic happensBefore".into());
            }
        }
    }
    Ok(())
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
