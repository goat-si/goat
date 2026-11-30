use crate::scenario::{RuntimeMode, SendMode, ThreadKind};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

macro_rules! string_enum {
    ($name:ident { $($variant:ident),+ $(,)? }) => {
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
        #[serde(rename_all = "snake_case")]
        pub enum $name { $($variant),+ }
    };
}
string_enum!(Origin {
    User,
    Child,
    System,
    Agent
});
string_enum!(QueueOp {
    Enqueued,
    Edited,
    Promoted,
    Cancelled,
    Reordered,
    Held,
    Released
});
string_enum!(RunEnd {
    Done,
    Failed,
    Interrupted,
    Cancelled,
    Unknown
});
string_enum!(WakeState {
    Queued,
    Started,
    Steered,
    Cancelled
});
string_enum!(ToolStatus {
    Ok,
    Error,
    NeedsHuman
});
// A request kind as the host logs it (GOAT 2 `RequestKind`; v1 runtime request kinds map onto
// approval and question).
string_enum!(RequestKind {
    Approval,
    Question,
    Signin,
    Resend,
    Decision,
    Secret,
    UsageLimit
});
// Why a terminal frame was refused before it reached the terminal core, in product-neutral words
// (GOAT 2 error frames and command results, v1 RPC payload decode and terminal manager errors).
// `other` is a refusal the runner could not name; an expectation never holds it.
string_enum!(TerminalRefusal {
    InputEmpty,
    InputTooLong,
    GridOutOfRange,
    BadFrame,
    UnknownTerminal,
    CwdNotFound,
    Other
});
// A thread's explicit settle choice (GOAT 2 card and v1 thread `settledOverride`): `none` is null.
string_enum!(SettleOverride {
    Settled,
    Active,
    None
});
/// Where a thread's `settledAt` lies, so a trace never holds a clock time. `lastActivity`: the
/// thread's last activity in its own log (the latest user input accepted, run started or run
/// finished; v1's inactivity time, the start of the quiet period). Otherwise against the start
/// of the host that wrote the settle: `beforeHostStart` or `sinceHostStart`. `unknown`: the
/// runner knows no host start for the line; an expectation never holds it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SettledAt {
    LastActivity,
    BeforeHostStart,
    SinceHostStart,
    Unknown,
}
/// How a request ended, with the host's literals (v1 `ProviderApprovalDecision` for approvals).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum RequestEnd {
    Accept,
    AcceptForSession,
    AcceptAlways,
    Decline,
    Cancel,
    Answered,
    Decided,
    Resend,
    Dropped,
    Expired,
}
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
pub enum TraceKind {
    #[serde(rename = "remote.launched")]
    RemoteLaunched,
    #[serde(rename = "remote.binding")]
    RemoteBinding,
    #[serde(rename = "remote.interrupted")]
    RemoteInterrupted,
    #[serde(rename = "ledger.event")]
    LedgerEvent,
    #[serde(rename = "input.accepted")]
    InputAccepted,
    #[serde(rename = "input.refused")]
    InputRefused,
    #[serde(rename = "queue.changed")]
    QueueChanged,
    #[serde(rename = "run.started")]
    RunStarted,
    #[serde(rename = "steer.applied")]
    SteerApplied,
    #[serde(rename = "run.finished")]
    RunFinished,
    #[serde(rename = "child.started")]
    ChildStarted,
    #[serde(rename = "child.reported")]
    ChildReported,
    #[serde(rename = "parent.woken")]
    ParentWoken,
    #[serde(rename = "tool.result")]
    ToolResult,
    #[serde(rename = "host.restarted")]
    HostRestarted,
    #[serde(rename = "thread.created")]
    ThreadCreated,
    #[serde(rename = "thread.archived")]
    ThreadArchived,
    #[serde(rename = "command.refused")]
    CommandRefused,
    #[serde(rename = "request.opened")]
    RequestOpened,
    #[serde(rename = "request.resolved")]
    RequestResolved,
    #[serde(rename = "needs.count")]
    NeedsCount,
    #[serde(rename = "terminal.refused")]
    TerminalRefused,
    #[serde(rename = "thread.state")]
    ThreadState,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum TraceEvent {
    #[serde(rename = "remote.launched")]
    RemoteLaunched { thread: String, machine: String },
    #[serde(rename = "remote.binding")]
    RemoteBinding {
        thread: String,
        threads: u32,
        matched: bool,
    },
    #[serde(rename = "remote.interrupted")]
    RemoteInterrupted { thread: String, cascade: bool },
    #[serde(rename = "ledger.event")]
    LedgerEvent { thread: String, event: String },
    #[serde(rename = "input.accepted")]
    InputAccepted {
        thread: String,
        input: String,
        from: Origin,
        mode: SendMode,
        #[serde(skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
    #[serde(rename = "input.refused")]
    InputRefused {
        thread: String,
        input: String,
        code: String,
    },
    #[serde(rename = "queue.changed")]
    QueueChanged {
        thread: String,
        input: String,
        op: QueueOp,
        #[serde(skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        position: Option<u32>,
    },
    #[serde(rename = "run.started")]
    RunStarted {
        thread: String,
        run: String,
        inputs: Vec<String>,
    },
    #[serde(rename = "steer.applied")]
    SteerApplied {
        thread: String,
        run: String,
        input: String,
    },
    #[serde(rename = "run.finished")]
    RunFinished {
        thread: String,
        run: String,
        status: RunEnd,
        #[serde(skip_serializing_if = "Option::is_none")]
        cause: Option<String>,
    },
    #[serde(rename = "child.started")]
    ChildStarted { thread: String, child: String },
    #[serde(rename = "child.reported")]
    ChildReported {
        thread: String,
        child: String,
        status: String,
    },
    #[serde(rename = "parent.woken")]
    ParentWoken {
        thread: String,
        child: String,
        wake: String,
        state: WakeState,
        #[serde(skip_serializing_if = "Option::is_none")]
        run: Option<String>,
    },
    #[serde(rename = "tool.result")]
    ToolResult {
        thread: String,
        call: String,
        path: String,
        status: ToolStatus,
        #[serde(skip_serializing_if = "Option::is_none")]
        code: Option<String>,
    },
    #[serde(rename = "host.restarted")]
    HostRestarted { thread: String },
    /// A thread came into being. `sideChatOf` and `parent` name scenario threads; `model` and
    /// `runtimeMode` are the engine settings it was created with (a side chat's inherited ones),
    /// `provider` the provider instance its engine runs on and `cwd` its working folder (the
    /// run's workspace written `<workspace>`, so no expectation holds a machine path).
    #[serde(rename = "thread.created")]
    ThreadCreated {
        thread: String,
        #[serde(rename = "threadKind")]
        thread_kind: ThreadKind,
        #[serde(rename = "sideChatOf", skip_serializing_if = "Option::is_none")]
        side_chat_of: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        parent: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(rename = "runtimeMode", skip_serializing_if = "Option::is_none")]
        runtime_mode: Option<RuntimeMode>,
        #[serde(skip_serializing_if = "Option::is_none")]
        provider: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
    },
    /// A thread was archived or unarchived. `stamp` aliases the archive time (`a1`, `a2`, ... in
    /// first-seen order across all threads), so threads archived together share one stamp.
    #[serde(rename = "thread.archived")]
    ThreadArchived {
        thread: String,
        archived: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        stamp: Option<String>,
    },
    /// A command step (named by its step id) was refused with a stable error code. A refused
    /// send is `input.refused`.
    #[serde(rename = "command.refused")]
    CommandRefused {
        thread: String,
        command: String,
        code: String,
    },
    /// A request needing a person opened; `request` is `q1`, `q2`, ... per thread in open order.
    #[serde(rename = "request.opened")]
    RequestOpened {
        thread: String,
        request: String,
        #[serde(rename = "requestKind")]
        request_kind: RequestKind,
    },
    #[serde(rename = "request.resolved")]
    RequestResolved {
        thread: String,
        request: String,
        outcome: RequestEnd,
    },
    /// The thread's needs-you counts changed (GOAT 2 card `openAsks` / `openResends`).
    #[serde(rename = "needs.count")]
    NeedsCount {
        thread: String,
        asks: u32,
        resends: u32,
    },
    /// A terminal frame (named by its step id) was refused. `terminal` is the terminal the refusal
    /// names: GOAT 2 error frames start with it, a v1 RPC failure answers the call that named it.
    /// Open refusals name none (GOAT 2's terminal_open has no terminal yet).
    #[serde(rename = "terminal.refused")]
    TerminalRefused {
        thread: String,
        step: String,
        code: TerminalRefusal,
        #[serde(skip_serializing_if = "Option::is_none")]
        terminal: Option<String>,
    },
    /// The thread's settle state changed (GOAT 2 `thread.changed` with `settledOverride` or
    /// `settledAt`): `settled` when it has a `settledAt`, `override` its explicit choice and
    /// `settledAt` where that time lies (absent when not settled).
    #[serde(rename = "thread.state")]
    ThreadState {
        thread: String,
        settled: bool,
        #[serde(rename = "override")]
        settled_override: SettleOverride,
        #[serde(rename = "settledAt", skip_serializing_if = "Option::is_none")]
        settled_at: Option<SettledAt>,
    },
}
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ExpectedEvent {
    pub id: String,
    #[serde(flatten)]
    pub event: TraceEvent,
}
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ObservedEvent {
    pub seq: u64,
    #[serde(flatten)]
    pub event: TraceEvent,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "outcome", rename_all = "snake_case", deny_unknown_fields)]
pub enum Outcome {
    Ok,
    Unsupported { reason: String },
    Error { reason: String },
    Incomplete { reason: String },
    PendingExpectation { reason: String },
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct StreamReport {
    pub consumed_all: bool,
    pub outbound_checked: u32,
    pub outbound_mismatches: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ObservedTrace {
    #[schemars(range(min = 1, max = 1))]
    #[serde(deserialize_with = "version_one")]
    pub v: u32,
    pub target: String,
    pub scenario: String,
    pub outcome: Outcome,
    pub events: Vec<ObservedEvent>,
    pub streams: BTreeMap<String, StreamReport>,
    pub incomplete: bool,
}

impl<'de> Deserialize<'de> for ExpectedEvent {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let mut value = serde_json::Map::<String, serde_json::Value>::deserialize(deserializer)?;
        let id = value
            .remove("id")
            .ok_or_else(|| D::Error::missing_field("id"))?;
        Ok(Self {
            id: serde_json::from_value(id).map_err(D::Error::custom)?,
            event: serde_json::from_value(value.into()).map_err(D::Error::custom)?,
        })
    }
}
impl<'de> Deserialize<'de> for ObservedEvent {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let mut value = serde_json::Map::<String, serde_json::Value>::deserialize(deserializer)?;
        let seq = value
            .remove("seq")
            .ok_or_else(|| D::Error::missing_field("seq"))?;
        Ok(Self {
            seq: serde_json::from_value(seq).map_err(D::Error::custom)?,
            event: serde_json::from_value(value.into()).map_err(D::Error::custom)?,
        })
    }
}

pub fn version_one<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    let v = u32::deserialize(d)?;
    if v == 1 {
        Ok(v)
    } else {
        Err(serde::de::Error::custom("version must be 1"))
    }
}

fn event_schema(
    generator: &mut schemars::r#gen::SchemaGenerator,
    field: &str,
) -> schemars::schema::Schema {
    use schemars::schema::{InstanceType, Schema, SchemaObject, SingleOrVec};
    let mut schema = TraceEvent::json_schema(generator);
    if let Schema::Object(ref mut obj) = schema
        && let Some(sub) = &mut obj.subschemas
        && let Some(variants) = &mut sub.one_of
    {
        for variant in variants {
            if let Schema::Object(SchemaObject {
                object: Some(object),
                ..
            }) = variant
            {
                let field_type = if field == "id" {
                    InstanceType::String
                } else {
                    InstanceType::Integer
                };
                object.properties.insert(
                    field.into(),
                    Schema::Object(SchemaObject {
                        instance_type: Some(SingleOrVec::Single(Box::new(field_type))),
                        ..Default::default()
                    }),
                );
                object.required.insert(field.into());
            }
        }
    }
    schema
}
impl JsonSchema for ExpectedEvent {
    fn schema_name() -> String {
        "ExpectedEvent".into()
    }
    fn json_schema(g: &mut schemars::r#gen::SchemaGenerator) -> schemars::schema::Schema {
        event_schema(g, "id")
    }
}
impl JsonSchema for ObservedEvent {
    fn schema_name() -> String {
        "ObservedEvent".into()
    }
    fn json_schema(g: &mut schemars::r#gen::SchemaGenerator) -> schemars::schema::Schema {
        event_schema(g, "seq")
    }
}
