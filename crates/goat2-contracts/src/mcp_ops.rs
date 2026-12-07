//! MCP types lifted from GOAT v1 at 916b5ccc1b2.
use crate::project::text_type;
use crate::{KeyedClientRequestId, McpHost, ProjectId, ProjectText, ThreadId};
use schemars::JsonSchema;
use serde::de;
use serde::{Deserialize, Deserializer, Serialize};
use std::sync::LazyLock;
use ts_rs::TS;

/// MCP `thread.start`. The host inherits the parent's instance; the model is the parent's on
/// that instance, otherwise the first listed model (or `model_unavailable`). Options inherit
/// only when both instance and model match; supplied ids replace inherited ids and [] clears.
/// The child cannot exceed the parent's runtime mode; absent inherits. Refusals include
/// `provider_unavailable`, `model_unavailable`, `invalid_params`, and `model_provider`.
/// `continueFrom` names this thread's latest finished review round in that child. E2's host
/// must enforce this contextual rule and refuse another model, isolation, runtimeMode or remote
/// host for a continuation. It must also refuse findings for a task whose role is not review (v1 agentSurface/entries/task.ts:4-36).
/// v1: orchestratorMcp.ts:96-172 and OrchestratorMcpService.ts:796-923 @916b5ccc1b2.
#[derive(Debug, Clone, PartialEq, Eq, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[schemars(extend("not" = {"required":["model","target"],"properties":{"model":{"type":"string"},"target":{"type":"object","required":["model"],"properties":{"model":{"type":"string"}}}}}))]
pub struct ThreadStartMcpInput {
    /// Optional per-spawn ceiling; it can only narrow the caller's capabilities.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::bot::BotSessionCapabilities")]
    pub capabilities: Option<crate::bot::BotSessionCapabilities>,
    /// At most 65536 UTF-8 bytes. JSON Schema counts characters and cannot express this byte bound.
    #[schemars(length(min = 1, max = 65536), regex(pattern = r"\S"))]
    pub task: String,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub title: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub cwd: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub target: Option<ThreadStartMcpTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable, as = "Option<crate::RuntimeModeKnown>")]
    #[schemars(with = "Option<crate::RuntimeModeKnown>")]
    pub runtime_mode: Option<crate::RuntimeMode>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ChildInteractionMode")]
    pub interaction_mode: Option<ChildInteractionMode>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ThreadStartMcpRole")]
    pub role: Option<ThreadStartMcpRole>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProjectText")]
    pub continue_from: Option<ProjectText>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ThreadStartMcpIsolation")]
    pub isolation: Option<ThreadStartMcpIsolation>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub mode: Option<crate::StartMode>,
    #[serde(default)]
    #[ts(optional = nullable)]
    /// Safe wire integer; the host clamps waits above 60000 ms to 60000 ms.
    #[schemars(range(max = 9007199254740991_u64))]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub client_request_id: Option<String>,
    /// Absent selects this host.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::subscribe::closed_optional_machine_ref"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::subscribe::ClosedMachineRef")]
    pub machine: Option<crate::MachineRef>,
    /// What this work is for ([crate::BotWorkKind]); only a bot's thread (its session thread, or
    /// a thread that carries a kind) may set it. The host records it on the new thread's card as `botWorkKind`. Absent: the
    /// host records GOAT 1's rule for a bot (a worktree outside Scratch is coding, anything else
    /// general) and nothing for other callers. Null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::BotWorkKindKnown")]
    pub bot_work_kind: Option<crate::BotWorkKindKnown>,
    /// Absolute paths of files on this machine (images or any file) to attach to the task's first
    /// message, at most 8. The host sends only files inside the calling thread's workspace, its
    /// thread folder and its scratch folder, never through a link, never secret-like files
    /// (docs/design/agent-attachments.md). Null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(length(min = 1, max = 8))]
    pub attachments: Option<Vec<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ThreadStartMcpRole {
    Implementation,
    Research,
    Review,
    Design,
    Test,
    General,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ThreadStartMcpIsolation {
    Shared,
    Worktree,
}
/// The host reports whether the new review round continued the earlier conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReviewConversation {
    Continued,
    Recovered,
    Rewound,
    NotStarted,
    Unverified,
    Compacted,
}
impl<'de> Deserialize<'de> for ReviewConversation {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value =
            String::deserialize(d).map_err(|_| de::Error::custom("invalid review contract"))?;
        match value.as_str() {
            "continued" => Ok(Self::Continued),
            "recovered" => Ok(Self::Recovered),
            "rewound" => Ok(Self::Rewound),
            "not_started" => Ok(Self::NotStarted),
            "unverified" => Ok(Self::Unverified),
            "compacted" => Ok(Self::Compacted),
            _ => Err(de::Error::custom("invalid review contract")),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReviewRoundMcp {
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<ProjectText>")]
    pub continued_from: Option<ProjectText>,
    pub conversation: ReviewConversation,
}

/// The host accepts only these target fields; v1 also has driverKind and remote host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadStartMcpTarget {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub provider_instance_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub model: Option<String>,
    /// Sorted by trimmed ID. Duplicate normalized IDs are refused by serde; JSON Schema
    /// cannot express normalized uniqueness for lists or maps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub options: Option<ThreadStartMcpOptions>,
}

impl<'de> Deserialize<'de> for ThreadStartMcpTarget {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Raw {
            #[serde(default)]
            provider_instance_id: Option<String>,
            /// Read as an alias of providerInstanceId (the thread.launch modelSelection
            /// spelling); both at once must name the same instance.
            #[serde(default)]
            instance_id: Option<String>,
            #[serde(default)]
            model: Option<String>,
            #[serde(default)]
            options: Option<ThreadStartMcpOptions>,
        }
        let r = Raw::deserialize(d).map_err(|_| de::Error::custom("invalid thread start input"))?;
        let provider_instance_id = match (r.provider_instance_id, r.instance_id) {
            (Some(a), Some(b)) if a != b => {
                return Err(de::Error::custom("invalid thread start input"));
            }
            (Some(a), _) => Some(a),
            (None, b) => b,
        };
        Ok(Self {
            provider_instance_id,
            model: r.model,
            options: r.options,
        })
    }
}

/// Both list and map normalize to selections in ascending id order. Duplicate IDs after trimming
/// are refused by serde on read and write; JSON Schema cannot express that normalized uniqueness
/// in either form. The schema checks nonblank IDs and string values.
#[derive(Debug, Clone, PartialEq, Eq, TS)]
#[ts(type = "Array<{ id: string; value: string | boolean }> | Record<string, string | boolean>")]
pub enum ThreadStartMcpOptions {
    List(Vec<crate::ProviderOptionSelection>),
    Map(std::collections::BTreeMap<String, crate::ProviderOptionSelectionValue>),
}
impl JsonSchema for ThreadStartMcpOptions {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "ThreadStartMcpOptions".into()
    }
    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "description": "Serde sorts selections and rejects duplicate IDs after trimming; JSON Schema cannot express normalized-ID uniqueness.",
            "anyOf": [
                {"type":"array", "items":{"type":"object", "required":["id","value"], "properties":{
                    "id":{"type":"string","minLength":1,"pattern":r"\S"},
                    "value":{"anyOf":[{"type":"string","minLength":1,"pattern":r"\S"},{"type":"boolean"}]}
                }}},
                {"type":"object", "propertyNames":{"type":"string","minLength":1,"pattern":r"\S"},
                 "additionalProperties":{"anyOf":[{"type":"string","minLength":1,"pattern":r"\S"},{"type":"boolean"}]}}
            ]
        })
    }
}
impl ThreadStartMcpOptions {
    fn selections(&self) -> Vec<crate::ProviderOptionSelection> {
        match self {
            Self::List(v) => v.clone(),
            Self::Map(v) => v
                .iter()
                .map(|(id, value)| crate::ProviderOptionSelection {
                    id: id.clone(),
                    value: value.clone(),
                })
                .collect(),
        }
    }
    fn normalized(&self) -> Option<Vec<crate::ProviderOptionSelection>> {
        let mut ids = std::collections::BTreeSet::new();
        let mut selections = self.selections();
        for selection in &mut selections {
            selection.id = selection
                .id
                .trim_matches(crate::serde_util::is_ecmascript_whitespace)
                .to_owned();
            if selection.id.is_empty() || !ids.insert(selection.id.clone()) {
                return None;
            }
            if let crate::ProviderOptionSelectionValue::Text(value) = &mut selection.value {
                *value = value
                    .trim_matches(crate::serde_util::is_ecmascript_whitespace)
                    .to_owned();
                if value.is_empty() {
                    return None;
                }
            }
        }
        selections.sort_by(|a, b| a.id.cmp(&b.id));
        Some(selections)
    }
}
impl Serialize for ThreadStartMcpOptions {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.normalized()
            .ok_or_else(|| serde::ser::Error::custom("invalid thread start input"))?
            .serialize(s)
    }
}
impl<'de> Deserialize<'de> for ThreadStartMcpOptions {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            List(Vec<crate::ProviderOptionSelection>),
            Map(std::collections::BTreeMap<String, crate::ProviderOptionSelectionValue>),
        }
        let options = match Raw::deserialize(d)
            .map_err(|_| de::Error::custom("invalid thread start input"))?
        {
            Raw::List(v) => Self::List(v),
            Raw::Map(v) => Self::Map(v),
        };
        Ok(Self::List(options.normalized().ok_or_else(|| {
            de::Error::custom("invalid thread start input")
        })?))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ThreadStartRaw {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    capabilities: Option<crate::bot::BotSessionCapabilities>,
    task: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    target: Option<ThreadStartMcpTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    runtime_mode: Option<crate::RuntimeModeKnown>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    interaction_mode: Option<ChildInteractionMode>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    role: Option<ThreadStartMcpRole>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    continue_from: Option<ProjectText>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    isolation: Option<ThreadStartMcpIsolation>,
    #[serde(default)]
    mode: Option<crate::StartMode>,
    #[serde(default)]
    timeout_ms: Option<u64>,
    #[serde(default)]
    client_request_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::subscribe::closed_optional_machine_ref"
    )]
    machine: Option<crate::MachineRef>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    bot_work_kind: Option<crate::BotWorkKindKnown>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    attachments: Option<Vec<String>>,
}
impl ThreadStartRaw {
    fn valid(&self) -> bool {
        !self.task.trim().is_empty()
            && self.task.len() <= crate::limits::BLOB_THRESHOLD_BYTES
            && self
                .timeout_ms
                .is_none_or(|n| n <= crate::limits::MAX_SAFE_WIRE_INTEGER)
            && !(self.model.is_some() && self.target.as_ref().is_some_and(|t| t.model.is_some()))
            && self.attachments.as_ref().is_none_or(|a| {
                (1..=8).contains(&a.len())
                    && a.iter().all(|p| !p.trim().is_empty() && p.len() <= 4096)
            })
    }
}
impl<'de> Deserialize<'de> for ThreadStartMcpInput {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let r = ThreadStartRaw::deserialize(d)
            .map_err(|_| de::Error::custom("invalid thread start input"))?;
        if !r.valid() {
            return Err(de::Error::custom("invalid thread start input"));
        }
        Ok(Self {
            capabilities: r.capabilities,
            task: r.task,
            title: r.title,
            cwd: r.cwd,
            model: r.model,
            target: r.target,
            runtime_mode: r.runtime_mode.map(Into::into),
            interaction_mode: r.interaction_mode,
            role: r.role,
            continue_from: r.continue_from,
            isolation: r.isolation,
            mode: r.mode,
            timeout_ms: r.timeout_ms,
            client_request_id: r.client_request_id,
            machine: r.machine,
            bot_work_kind: r.bot_work_kind,
            attachments: r.attachments,
        })
    }
}
impl Serialize for ThreadStartMcpInput {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let runtime_mode = self
            .runtime_mode
            .as_ref()
            .map(|v| Option::<crate::RuntimeModeKnown>::from(v.clone()).ok_or(()))
            .transpose()
            .map_err(|_| serde::ser::Error::custom("invalid thread start input"))?;
        let r = ThreadStartRaw {
            capabilities: self.capabilities,
            task: self.task.clone(),
            title: self.title.clone(),
            cwd: self.cwd.clone(),
            model: self.model.clone(),
            target: self.target.clone(),
            runtime_mode,
            interaction_mode: self.interaction_mode,
            role: self.role,
            continue_from: self.continue_from.clone(),
            isolation: self.isolation,
            mode: self.mode,
            timeout_ms: self.timeout_ms,
            client_request_id: self.client_request_id.clone(),
            machine: self.machine.clone(),
            bot_work_kind: self.bot_work_kind,
            attachments: self.attachments.clone(),
        };
        if !r.valid() {
            return Err(serde::ser::Error::custom("invalid thread start input"));
        }
        r.serialize(s)
    }
}

/// Start metadata. Existing-child retries can omit provider and mode metadata; new starts include
/// it when available. The host omits `options` when no options exist; null is invalid.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadStartMcpStarted {
    pub child_thread_id: String,
    pub title: String,
    pub link: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub provider_instance_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub model: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    /// The host omits this field when no options exist; null is invalid.
    #[ts(optional)]
    #[schemars(with = "Vec<crate::ProviderOptionSelection>")]
    pub options: Option<Vec<crate::ProviderOptionSelection>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::RuntimeMode")]
    pub runtime_mode: Option<crate::RuntimeMode>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::StartMode")]
    pub mode: Option<crate::StartMode>,
}
/// A terminal child outcome returned by a wait.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadStartMcpOutcome {
    pub child_thread_id: crate::ThreadId,
    pub child_run_id: Option<crate::RunId>,
    pub status: crate::ChildResultStatus,
    pub summary: String,
    pub cursor: crate::ThreadCursor,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadStartMcpResult {
    pub started: ThreadStartMcpStarted,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ReviewRoundMcp")]
    pub review_round: Option<ReviewRoundMcp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub next: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub released: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub result: Option<ThreadStartMcpOutcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub wait_timed_out: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub deduplicated: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub completed_steps: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub wait: Option<ThreadStartMcpWait>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadStartMcpResultRaw {
    started: ThreadStartMcpStarted,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    review_round: Option<ReviewRoundMcp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    next: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    released: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    result: Option<ThreadStartMcpOutcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    wait_timed_out: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    deduplicated: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    completed_steps: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    wait: Option<ThreadStartMcpWait>,
}
impl<'de> Deserialize<'de> for ThreadStartMcpResult {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let r = ThreadStartMcpResultRaw::deserialize(d)
            .map_err(|_| de::Error::custom("invalid thread start result"))?;
        Ok(Self {
            started: r.started,
            review_round: r.review_round,
            next: r.next,
            released: r.released,
            result: r.result,
            wait_timed_out: r.wait_timed_out,
            deduplicated: r.deduplicated,
            completed_steps: r.completed_steps,
            wait: r.wait,
        })
    }
}

/// Wait response nested inside an existing-child retry at host 00f00e6f8.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "released",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ThreadStartMcpWait {
    Idle {
        #[serde(deserialize_with = "crate::serde_util::required_nullable")]
        #[schemars(with = "crate::serde_util::Nullable<ThreadStartMcpWaitCard>")]
        card: Option<ThreadStartMcpWaitCard>,
    },
    Completed {
        result: ThreadStartMcpOutcome,
    },
    Cancelled {
        child_thread_id: crate::ThreadId,
    },
    Timeout {
        child_thread_id: crate::ThreadId,
        wait_timed_out: TrueLiteral,
        next: String,
    },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadStartMcpWaitCard {
    pub thread_id: crate::ThreadId,
    pub title: String,
    pub status: crate::ThreadStatus,
    pub last_excerpt: String,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<crate::NeedsYou>")]
    pub needs_you: Option<crate::NeedsYou>,
    pub updated_at: String,
    pub link: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::ThreadFence")]
    pub fenced: Option<crate::ThreadFence>,
}
// thread.launch is the v1 project toolkit shape, @916b5ccc1b2 tools.ts:130-240.
text_type! { LaunchTitle { max: None, raw_max: false, pattern: None } }
text_type! { LaunchAttachmentId { max: Some(128), raw_max: false, pattern: Some(r"^[A-Za-z0-9_-]+$") } }
text_type! { LaunchAttachmentName { max: Some(255), raw_max: false, pattern: None } }
text_type! { LaunchMimeType { max: Some(100), raw_max: false, pattern: None } }
text_type! { LaunchReferenceKey { max: Some(512), raw_max: false, pattern: Some(r"^[a-z0-9.-]+/[a-z0-9._/-]+$") } }
text_type! { LaunchReferencePath { max: Some(1024), raw_max: false, pattern: None } }
text_type! { LaunchCheckout { max: Some(4096), raw_max: false, pattern: None } }
macro_rules! launch_hex_type {
    ($name:ident, $pattern:literal, $length:expr) => {
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
        #[serde(transparent)]
        pub struct $name(#[schemars(regex(pattern = $pattern))] String);
        impl $name {
            pub fn parse(s: &str) -> Option<Self> {
                (($length)(s.len())
                    && s.bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
                .then(|| Self(s.to_owned()))
            }
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let s = String::deserialize(d)
                    .map_err(|_| de::Error::custom("invalid launch value"))?;
                Self::parse(&s).ok_or_else(|| de::Error::custom("invalid launch value"))
            }
        }
    };
}
launch_hex_type!(LaunchOid, r"^(?:[a-f0-9]{40}|[a-f0-9]{64})$", |n| n == 40
    || n == 64);
text_type! { LaunchCorrelationId { max: Some(128), raw_max: false, pattern: None } }
text_type! { LaunchOriginLabel { max: Some(120), raw_max: false, pattern: None } }
launch_hex_type!(LaunchReadKeyHash, r"^[a-f0-9]{64}$", |n| n == 64);
text_type! { LaunchNotes { max: Some(18001), raw_max: false, pattern: None } }
text_type! { LaunchOwnerKey { max: Some(256), raw_max: false, pattern: None } }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LaunchReference {
    pub mode: LaunchReferenceMode,
    pub repository_key: LaunchReferenceKey,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "LaunchCheckout")]
    pub checkout: Option<LaunchCheckout>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "LaunchOid")]
    pub revision: Option<LaunchOid>,
    #[schemars(length(min = 1, max = 8))]
    pub files: Vec<LaunchReferencePath>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_nullable_host"
    )]
    #[ts(optional = nullable)]
    pub host: Option<Option<McpHost>>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LaunchReferenceMode {
    Snapshot,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum LaunchGoatclawRole {
    Supervisor,
    DomainManager,
    MergeManager,
    IssueSweeper,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LaunchMemoryCeiling {
    None,
    Read,
    ReadWrite,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LaunchInteractionMode {
    Default,
    Plan,
}
/// Child launch mode; `inherit` has the same meaning as omission.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ChildInteractionMode {
    Inherit,
    Default,
    Plan,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
pub enum LaunchCapability {
    #[serde(rename = "threads.launch")]
    ThreadsLaunch,
    #[serde(rename = "threads.remote")]
    ThreadsRemote,
    #[serde(rename = "worktree.create")]
    WorktreeCreate,
    #[serde(rename = "pr.open")]
    PrOpen,
    #[serde(rename = "pr.merge")]
    PrMerge,
    #[serde(rename = "hub.manage")]
    HubManage,
    #[serde(rename = "cloud.launch")]
    CloudLaunch,
    #[serde(rename = "boat.start")]
    BoatStart,
    #[serde(rename = "settings.write")]
    SettingsWrite,
    #[serde(rename = "goals.apply")]
    GoalsApply,
    #[serde(rename = "providers.manage")]
    ProvidersManage,
    #[serde(rename = "workspace.write")]
    WorkspaceWrite,
    #[serde(rename = "terminal.operate")]
    TerminalOperate,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LaunchPermissionProfile {
    pub id: ProjectText,
    pub runtime_mode_ceiling: crate::RuntimeModeKnown,
    pub capabilities: Vec<LaunchCapability>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<ProjectText>")]
    pub hosts: Option<Vec<ProjectText>>,
    pub max_lanes: SafeInteger,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "SafeInteger", range(min = 1))]
    pub max_turns: Option<SafeInteger>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "SafeInteger", range(min = 1))]
    pub max_wall_clock_ms: Option<SafeInteger>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum LaunchAttachment {
    Image {
        id: LaunchAttachmentId,
        name: LaunchAttachmentName,
        mime_type: LaunchMimeType,
        #[schemars(range(max = 10485760))]
        size_bytes: u64,
    },
    File {
        id: LaunchAttachmentId,
        name: LaunchAttachmentName,
        mime_type: LaunchMimeType,
        #[schemars(range(min = 1, max = 52428800))]
        size_bytes: u64,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "LaunchPastedText")]
        source: Option<LaunchPastedText>,
    },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(tag = "_tag")]
pub enum LaunchPastedText {
    #[serde(rename = "pasted-text")]
    PastedText,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LaunchNotifyTarget {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProjectText")]
    pub name: Option<ProjectText>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProjectText")]
    pub url: Option<ProjectText>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProjectText")]
    pub secret_ref: Option<ProjectText>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LaunchReportBinding {
    pub correlation_id: LaunchCorrelationId,
    pub origin_label: LaunchOriginLabel,
    pub origin_thread_id: ProjectText,
    pub read_key_hash: LaunchReadKeyHash,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub relay_send: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub relay_capabilities: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "TrueLiteral")]
    pub bot_attention: Option<TrueLiteral>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LaunchPlacement {
    pub owner_key: LaunchOwnerKey,
    #[schemars(range(max = 2147483647))]
    pub attempt: u32,
    pub issued_at: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LaunchLineageKind {
    Launch,
    Promotion,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LaunchLineageVia {
    ThreadLaunch,
    CreateThreads,
    SshThreadLaunch,
    DelegateTask,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LaunchWorkKind {
    Coding,
    Chore,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LaunchLineage {
    pub kind: LaunchLineageKind,
    pub thread_id: ProjectText,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<ProjectText>")]
    pub environment_id: Option<ProjectText>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub environment_label: Option<String>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub thread_title: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "LaunchLineageVia")]
    pub via: Option<LaunchLineageVia>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "LaunchWorkKind")]
    pub work_kind: Option<LaunchWorkKind>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProjectText")]
    pub run_id: Option<ProjectText>,
}

/// Launch a top-level thread. A caller is woken on run end by default; notifyOnCompletion=false
/// opts out. Workspace is bound before the agent starts. v1 agentSurface/entries/thread.ts:606-684.
#[derive(Debug, Clone, PartialEq, Eq, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadLaunchMcpInput {
    pub title: LaunchTitle,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<LaunchReference>", length(max = 4))]
    pub references: Option<Vec<LaunchReference>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProjectText")]
    pub project_id: Option<ProjectText>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub scratch: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub generate_title: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional, as = "Option<crate::project_ops::ClosedModelSelection>")]
    #[schemars(with = "crate::project_ops::ClosedModelSelection")]
    pub model_selection: Option<crate::ModelSelection>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "LaunchMemoryCeiling")]
    pub memory_grant_ceiling: Option<LaunchMemoryCeiling>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "LaunchPermissionProfile")]
    pub permission_profile_ceiling: Option<LaunchPermissionProfile>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "LaunchGoatclawRole")]
    pub goatclaw_role: Option<LaunchGoatclawRole>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::RuntimeModeKnown")]
    pub runtime_mode: Option<crate::RuntimeModeKnown>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "LaunchInteractionMode")]
    pub interaction_mode: Option<LaunchInteractionMode>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::WorkspaceStrategy")]
    pub workspace_strategy: Option<crate::WorkspaceStrategy>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String", length(max = 120000))]
    pub message: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<LaunchAttachment>", length(max = 8))]
    pub attachments: Option<Vec<LaunchAttachment>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub standing_instructions: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub notify_on_completion: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub notify_webhook: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "LaunchNotifyTarget")]
    pub notify_target: Option<LaunchNotifyTarget>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "LaunchLineage")]
    pub launched_by: Option<LaunchLineage>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "LaunchReportBinding")]
    pub report: Option<LaunchReportBinding>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "LaunchNotes")]
    pub provider_notes: Option<LaunchNotes>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "LaunchPlacement")]
    pub placement: Option<LaunchPlacement>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "KeyedClientRequestId")]
    pub client_request_id: Option<KeyedClientRequestId>,
    /// What this work is for ([crate::BotWorkKind]); only a bot's thread (its session thread, or
    /// a thread that carries a kind) may set it. The host records it on the new thread's card as `botWorkKind`. Absent: the
    /// host records GOAT 1's rule for a bot (a worktree outside Scratch is coding, anything else
    /// general) and nothing for other callers. Null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::BotWorkKindKnown")]
    pub bot_work_kind: Option<crate::BotWorkKindKnown>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadLaunchRaw {
    title: LaunchTitle,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    references: Option<Vec<LaunchReference>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    project_id: Option<ProjectText>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    scratch: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    generate_title: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_optional_launch_model"
    )]
    model_selection: Option<crate::ModelSelection>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    memory_grant_ceiling: Option<LaunchMemoryCeiling>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    permission_profile_ceiling: Option<LaunchPermissionProfile>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    goatclaw_role: Option<LaunchGoatclawRole>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    runtime_mode: Option<crate::RuntimeModeKnown>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    interaction_mode: Option<LaunchInteractionMode>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    workspace_strategy: Option<crate::WorkspaceStrategy>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    message: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    attachments: Option<Vec<LaunchAttachment>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    standing_instructions: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    notify_on_completion: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    notify_webhook: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    notify_target: Option<LaunchNotifyTarget>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    launched_by: Option<LaunchLineage>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    report: Option<LaunchReportBinding>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    provider_notes: Option<LaunchNotes>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    placement: Option<LaunchPlacement>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    client_request_id: Option<KeyedClientRequestId>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    bot_work_kind: Option<crate::BotWorkKindKnown>,
}
impl ThreadLaunchRaw {
    fn valid(&self) -> bool {
        let bounded_model = self
            .model_selection
            .as_ref()
            .is_none_or(|m| checked_launch_model(m).is_some());
        let bounded_workspace = self.workspace_strategy.as_ref().is_none_or(|w| {
            serde_json::to_value(w)
                .ok()
                .and_then(|v| serde_json::from_value::<crate::WorkspaceStrategy>(v).ok())
                .is_some()
        });
        let references_ok = self.references.as_ref().is_none_or(|refs| {
            refs.len() <= 4
                && refs.iter().all(|r| {
                    (1..=8).contains(&r.files.len())
                        && r.repository_key
                            .as_str()
                            .split('/')
                            .all(|p| !p.is_empty() && p != "." && p != "..")
                        && r.files.iter().all(|path| {
                            !path.as_str().contains(['\\', ':'])
                                && path.as_str().chars().all(|c| c >= ' ' && c != '\u{7f}')
                                && path.as_str().split('/').all(|part| {
                                    !part.is_empty()
                                        && part != "."
                                        && part != ".."
                                        && !part.eq_ignore_ascii_case(".git")
                                })
                        })
                })
        });
        let attachments_ok = self.attachments.as_ref().is_none_or(|a| {
            a.len() <= 8
                && a.iter().all(|a| match a {
                    LaunchAttachment::Image {
                        mime_type,
                        size_bytes,
                        ..
                    } => {
                        mime_type
                            .as_str()
                            .to_ascii_lowercase()
                            .starts_with("image/")
                            && *size_bytes <= 10 * 1024 * 1024
                    }
                    LaunchAttachment::File { size_bytes, .. } => {
                        (1..=50 * 1024 * 1024).contains(size_bytes)
                    }
                })
        });
        let profile_ok = self.permission_profile_ceiling.as_ref().is_none_or(|p| {
            p.max_lanes.0 <= crate::limits::MAX_SAFE_WIRE_INTEGER
                && p.max_turns
                    .as_ref()
                    .is_none_or(|n| n.0 > 0 && n.0 <= crate::limits::MAX_SAFE_WIRE_INTEGER)
                && p.max_wall_clock_ms
                    .as_ref()
                    .is_none_or(|n| n.0 > 0 && n.0 <= crate::limits::MAX_SAFE_WIRE_INTEGER)
        });
        bounded_model
            && bounded_workspace
            && references_ok
            && attachments_ok
            && profile_ok
            && self.message.as_ref().is_none_or(|m| utf16_len(m) <= 120000)
            && self
                .placement
                .as_ref()
                .is_none_or(|p| p.attempt <= i32::MAX as u32)
    }
}
impl<'de> Deserialize<'de> for ThreadLaunchMcpInput {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut r = ThreadLaunchRaw::deserialize(d)
            .map_err(|_| de::Error::custom("invalid thread launch input"))?;
        if !r.valid() {
            return Err(de::Error::custom("invalid thread launch input"));
        }
        r.model_selection = r.model_selection.as_ref().and_then(checked_launch_model);
        Ok(Self {
            title: r.title,
            references: r.references,
            project_id: r.project_id,
            scratch: r.scratch,
            generate_title: r.generate_title,
            model_selection: r.model_selection,
            memory_grant_ceiling: r.memory_grant_ceiling,
            permission_profile_ceiling: r.permission_profile_ceiling,
            goatclaw_role: r.goatclaw_role,
            runtime_mode: r.runtime_mode,
            interaction_mode: r.interaction_mode,
            workspace_strategy: r.workspace_strategy,
            message: r.message,
            attachments: r.attachments,
            standing_instructions: r.standing_instructions,
            notify_on_completion: r.notify_on_completion,
            notify_webhook: r.notify_webhook,
            notify_target: r.notify_target,
            launched_by: r.launched_by,
            report: r.report,
            provider_notes: r.provider_notes,
            placement: r.placement,
            client_request_id: r.client_request_id,
            bot_work_kind: r.bot_work_kind,
        })
    }
}
impl Serialize for ThreadLaunchMcpInput {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut r = ThreadLaunchRaw {
            title: self.title.clone(),
            references: self.references.clone(),
            project_id: self.project_id.clone(),
            scratch: self.scratch,
            generate_title: self.generate_title,
            model_selection: self.model_selection.clone(),
            memory_grant_ceiling: self.memory_grant_ceiling,
            permission_profile_ceiling: self.permission_profile_ceiling.clone(),
            goatclaw_role: self.goatclaw_role,
            runtime_mode: self.runtime_mode,
            interaction_mode: self.interaction_mode,
            workspace_strategy: self.workspace_strategy.clone(),
            message: self.message.clone(),
            attachments: self.attachments.clone(),
            standing_instructions: self.standing_instructions,
            notify_on_completion: self.notify_on_completion,
            notify_webhook: self.notify_webhook,
            notify_target: self.notify_target.clone(),
            launched_by: self.launched_by.clone(),
            report: self.report.clone(),
            provider_notes: self.provider_notes.clone(),
            placement: self.placement.clone(),
            client_request_id: self.client_request_id.clone(),
            bot_work_kind: self.bot_work_kind,
        };
        if !r.valid() {
            return Err(serde::ser::Error::custom("invalid thread launch input"));
        }
        r.model_selection = r.model_selection.as_ref().and_then(checked_launch_model);
        r.serialize(s)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LaunchRunStatus {
    Preparing,
    Queued,
    Starting,
    Running,
    Waiting,
    Completed,
    Interrupted,
    Failed,
    Cancelled,
    RolledBack,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LaunchReportResult {
    pub correlation_id: LaunchCorrelationId,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LaunchPressureLevel {
    Elevated,
    Critical,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LaunchPressureAdvice {
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<ProjectText>")]
    pub host: Option<ProjectText>,
    pub level: LaunchPressureLevel,
    pub message: String,
    pub alternatives: Vec<Option<ProjectText>>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LaunchPlacementOutcome {
    Started,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LaunchPlacementResult {
    pub outcome: LaunchPlacementOutcome,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadLaunchMcpResult {
    pub thread_id: ProjectText,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub link: Option<String>,
    pub project_id: ProjectText,
    #[serde(
        deserialize_with = "read_launch_model",
        serialize_with = "write_launch_model"
    )]
    #[schemars(with = "crate::project_ops::ClosedModelSelection")]
    #[ts(as = "crate::project_ops::ClosedModelSelection")]
    pub model_selection: crate::ModelSelection,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<ProjectText>")]
    pub run_id: Option<ProjectText>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<LaunchRunStatus>")]
    pub status: Option<LaunchRunStatus>,
    pub watching: bool,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub standing_instructions_version: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "LaunchReportResult")]
    pub report: Option<LaunchReportResult>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "LaunchPressureAdvice")]
    pub pressure: Option<LaunchPressureAdvice>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "LaunchPlacementResult")]
    pub placement: Option<LaunchPlacementResult>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadLaunchMcpResultRaw {
    thread_id: ProjectText,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    link: Option<String>,
    project_id: ProjectText,
    #[serde(
        deserialize_with = "read_launch_model",
        serialize_with = "write_launch_model"
    )]
    model_selection: crate::ModelSelection,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    run_id: Option<ProjectText>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    status: Option<LaunchRunStatus>,
    watching: bool,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    standing_instructions_version: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    report: Option<LaunchReportResult>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    pressure: Option<LaunchPressureAdvice>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    placement: Option<LaunchPlacementResult>,
}
impl<'de> Deserialize<'de> for ThreadLaunchMcpResult {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let r = ThreadLaunchMcpResultRaw::deserialize(d)
            .map_err(|_| de::Error::custom("invalid thread launch result"))?;
        Ok(Self {
            thread_id: r.thread_id,
            link: r.link,
            project_id: r.project_id,
            model_selection: r.model_selection,
            run_id: r.run_id,
            status: r.status,
            watching: r.watching,
            standing_instructions_version: r.standing_instructions_version,
            report: r.report,
            pressure: r.pressure,
            placement: r.placement,
        })
    }
}

fn checked_launch_model(model: &crate::ModelSelection) -> Option<crate::ModelSelection> {
    let value = serde_json::to_value(model).ok()?;
    let mut closed =
        serde_json::from_value::<crate::project_ops::ClosedModelSelection>(value).ok()?;
    let instance = ProjectText::parse(closed.instance_id.as_str()).ok()?;
    closed.instance_id = crate::ProviderInstanceId::new(instance.as_str());
    Some(closed.into())
}
fn read_optional_launch_model<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<crate::ModelSelection>, D::Error> {
    let raw = crate::project_ops::ClosedModelSelection::deserialize(d)
        .map_err(|_| de::Error::custom("invalid thread launch input"))?;
    let model: crate::ModelSelection = raw.into();
    checked_launch_model(&model)
        .map(Some)
        .ok_or_else(|| de::Error::custom("invalid thread launch input"))
}
fn read_launch_model<'de, D: Deserializer<'de>>(d: D) -> Result<crate::ModelSelection, D::Error> {
    let raw = crate::project_ops::ClosedModelSelection::deserialize(d)
        .map_err(|_| de::Error::custom("invalid thread launch result"))?;
    let model: crate::ModelSelection = raw.into();
    checked_launch_model(&model).ok_or_else(|| de::Error::custom("invalid thread launch result"))
}
fn write_launch_model<S: serde::Serializer>(
    model: &crate::ModelSelection,
    s: S,
) -> Result<S::Ok, S::Error> {
    checked_launch_model(model)
        .ok_or_else(|| serde::ser::Error::custom("invalid thread launch result"))?
        .serialize(s)
}

fn read_nullable_host<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<Option<McpHost>>, D::Error> {
    Option::<McpHost>::deserialize(d).map(Some)
}

// Insert in mcp_ops.rs; uses its serde, schemars and TS imports.
// v1 packages/contracts/src/reviewLedger.ts:20-61,86-108 and orchestratorMcp.ts:301-320 @916b5ccc1b2.
macro_rules! review_text {
    ($name:ident, $max:expr) => {
        #[derive(Debug, Clone, PartialEq, Eq, TS)]
        #[ts(type = "string")]
        pub struct $name(pub String);
        impl $name {
            fn normalized(&self) -> Option<&str> {
                let s = self.0.trim_matches(crate::serde_util::is_ecmascript_whitespace);
                (!s.is_empty() && $max.is_none_or(|max| utf16_len(s) <= max)).then_some(s)
            }
        }
        impl Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                self.normalized().ok_or_else(|| serde::ser::Error::custom("invalid review contract"))?.serialize(s)
            }
        }
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let value = String::deserialize(d).map_err(|_| de::Error::custom("invalid review contract"))?;
                let v = Self(value);
                let normalized = v.normalized().ok_or_else(|| de::Error::custom("invalid review contract"))?.to_owned();
                Ok(Self(normalized))
            }
        }
        impl JsonSchema for $name {
            fn schema_name() -> std::borrow::Cow<'static, str> { stringify!($name).into() }
            fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
                let mut s = schemars::json_schema!({"type":"string", "minLength":1, "pattern":"\\S", "description":"Trim ECMAScript whitespace before checking the UTF-16 code-unit bound; JSON Schema cannot express that bound exactly."});
                if let Some(max) = $max { s.insert("maxLength".into(), serde_json::json!(max)); }
                s
            }
        }
    };
}
review_text!(ReviewId, None::<usize>);
review_text!(ReviewFindingId, Some(512usize));
review_text!(ReviewText, Some(4000usize));
review_text!(ReviewRequestId, Some(256usize));

macro_rules! review_enum {
    ($name:ident { $($variant:ident => $wire:literal),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS, JsonSchema)]
        pub enum $name { $(#[serde(rename = $wire)] $variant),+ }
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let value = String::deserialize(d).map_err(|_| de::Error::custom("invalid review contract"))?;
                match value.as_str() { $($wire => Ok(Self::$variant),)+ _ => Err(de::Error::custom("invalid review contract")) }
            }
        }
    };
}
review_enum!(ReviewDecisionKind { Decision => "decision" });
review_enum!(ReviewOutcomeKind { Outcome => "outcome" });
review_enum!(ReviewSeverity { Critical => "critical", High => "high", Medium => "medium", Low => "low", Info => "info" });
review_enum!(ReviewDecision { Accepted => "accepted", Rebutted => "rebutted" });
review_enum!(ReviewEvidenceKind { Command => "command", Location => "location", Commit => "commit", Test => "test", Other => "other" });
review_enum!(ReviewLinkKind { Commit => "commit", Test => "test", Revert => "revert", Issue => "issue", Other => "other" });
review_enum!(ReviewOutcome { LaterConfirmed => "later_confirmed", Unneeded => "unneeded" });

/// JavaScript safe integer, including integral JSON numbers written with a decimal point.
#[derive(Debug, Clone, Copy, PartialEq, Eq, TS)]
#[ts(type = "number")]
pub struct ReviewExitCode(pub i64);
impl JsonSchema for ReviewExitCode {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "ReviewExitCode".into()
    }
    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({"type":"integer", "minimum":-9007199254740991_i64, "maximum":9007199254740991_i64})
    }
}
impl Serialize for ReviewExitCode {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if self.0.unsigned_abs() > crate::limits::MAX_SAFE_WIRE_INTEGER {
            return Err(serde::ser::Error::custom("invalid review contract"));
        }
        s.serialize_i64(self.0)
    }
}
impl<'de> Deserialize<'de> for ReviewExitCode {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> de::Visitor<'de> for Visitor {
            type Value = ReviewExitCode;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a safe integer")
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
                if v.unsigned_abs() > crate::limits::MAX_SAFE_WIRE_INTEGER {
                    return Err(E::custom("invalid review contract"));
                }
                Ok(ReviewExitCode(v))
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
                if v > crate::limits::MAX_SAFE_WIRE_INTEGER {
                    return Err(E::custom("invalid review contract"));
                }
                Ok(ReviewExitCode(v as i64))
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> Result<Self::Value, E> {
                if !v.is_finite()
                    || v.fract() != 0.0
                    || v.abs() > crate::limits::MAX_SAFE_WIRE_INTEGER as f64
                {
                    return Err(E::custom("invalid review contract"));
                }
                Ok(ReviewExitCode(v as i64))
            }
        }
        d.deserialize_any(Visitor)
            .map_err(|_| de::Error::custom("invalid review contract"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReviewEvidence {
    pub kind: ReviewEvidenceKind,
    #[serde(rename = "ref")]
    pub reference: ReviewText,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional, type = "number")]
    #[schemars(with = "ReviewExitCode")]
    pub exit_code: Option<ReviewExitCode>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
pub struct ReviewLink {
    pub kind: ReviewLinkKind,
    #[serde(rename = "ref")]
    pub reference: ReviewText,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReviewDecisionInput {
    pub kind: ReviewDecisionKind,
    pub finding_id: ReviewFindingId,
    pub severity: ReviewSeverity,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<ReviewText>")]
    pub cites: Option<ReviewText>,
    pub summary: ReviewText,
    pub decision: ReviewDecision,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<ReviewEvidence>")]
    pub evidence: Option<ReviewEvidence>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReviewOutcomeInput {
    pub kind: ReviewOutcomeKind,
    pub finding_id: ReviewFindingId,
    pub link: ReviewLink,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(untagged)]
pub enum ReviewEntryInput {
    Decision(ReviewDecisionInput),
    Outcome(ReviewOutcomeInput),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReviewRecordedDecision {
    pub kind: ReviewDecisionKind,
    pub finding_id: ReviewFindingId,
    pub severity: ReviewSeverity,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<ReviewText>")]
    pub cites: Option<ReviewText>,
    pub summary: ReviewText,
    pub decision: ReviewDecision,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<ReviewEvidence>")]
    pub evidence: Option<ReviewEvidence>,
    pub entry_id: ReviewId,
    // v1 IsoDateTime is Schema.String, not an RFC3339 validator.
    pub recorded_at: String,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<ReviewId>")]
    pub recorded_by_run_id: Option<ReviewId>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReviewRecordedOutcome {
    pub kind: ReviewOutcomeKind,
    pub finding_id: ReviewFindingId,
    pub link: ReviewLink,
    pub entry_id: ReviewId,
    pub recorded_at: String,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<ReviewId>")]
    pub recorded_by_run_id: Option<ReviewId>,
    pub outcome: ReviewOutcome,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(untagged)]
pub enum ReviewRecordedEntry {
    Decision(ReviewRecordedDecision),
    Outcome(ReviewRecordedOutcome),
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReviewFinding {
    pub decision: ReviewRecordedDecision,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<ReviewRecordedOutcome>")]
    pub latest_outcome: Option<ReviewRecordedOutcome>,
}

mod review_entries {
    use super::*;
    pub fn serialize<S: serde::Serializer>(
        v: &[ReviewEntryInput],
        s: S,
    ) -> Result<S::Ok, S::Error> {
        if !(1..=100).contains(&v.len()) {
            return Err(serde::ser::Error::custom("invalid review contract"));
        }
        v.serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<ReviewEntryInput>, D::Error> {
        let v = Vec::<ReviewEntryInput>::deserialize(d)
            .map_err(|_| de::Error::custom("invalid review contract"))?;
        if !(1..=100).contains(&v.len()) {
            return Err(de::Error::custom("invalid review contract"));
        }
        Ok(v)
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
/// Records findings for a review-role task; the host refuses other roles.
pub struct ReviewFindingsRecordMcpInput {
    pub task_id: ReviewId,
    #[serde(with = "review_entries")]
    #[ts(as = "Vec<ReviewEntryInput>")]
    #[schemars(with = "Vec<ReviewEntryInput>", length(min = 1, max = 100))]
    pub entries: Vec<ReviewEntryInput>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ReviewRequestId")]
    pub client_request_id: Option<ReviewRequestId>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewFindingsRecordInputRaw {
    task_id: ReviewId,
    #[serde(with = "review_entries")]
    entries: Vec<ReviewEntryInput>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    client_request_id: Option<ReviewRequestId>,
}
impl<'de> Deserialize<'de> for ReviewFindingsRecordMcpInput {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let r = ReviewFindingsRecordInputRaw::deserialize(d)
            .map_err(|_| de::Error::custom("invalid review contract"))?;
        Ok(Self {
            task_id: r.task_id,
            entries: r.entries,
            client_request_id: r.client_request_id,
        })
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReviewFindingsRecordMcpResult {
    pub task_id: ReviewId,
    pub review_ledger: Vec<ReviewRecordedEntry>,
    pub findings: Vec<ReviewFinding>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewFindingsRecordResultRaw {
    task_id: ReviewId,
    review_ledger: Vec<ReviewRecordedEntry>,
    findings: Vec<ReviewFinding>,
}
impl<'de> Deserialize<'de> for ReviewFindingsRecordMcpResult {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let r = ReviewFindingsRecordResultRaw::deserialize(d)
            .map_err(|_| de::Error::custom("invalid review contract"))?;
        Ok(Self {
            task_id: r.task_id,
            review_ledger: r.review_ledger,
            findings: r.findings,
        })
    }
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}
text_type! { ContinuationPrompt { max: Some(120_000), raw_max: false, pattern: None } }
text_type! { SearchCursor { max: Some(16_384), raw_max: false, pattern: None } }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(transparent)]
pub struct GitRefName(String);
impl JsonSchema for GitRefName {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "GitRefName".into()
    }
    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({"type":"string","minLength":1,"pattern":"[^\\u0009-\\u000d\\u0020]"})
    }
}
impl<'de> Deserialize<'de> for GitRefName {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        let s = s.trim_matches(|c: char| c == ' ' || ('\u{9}'..='\u{d}').contains(&c));
        if s.is_empty() {
            return Err(de::Error::custom("invalid git ref"));
        }
        Ok(Self(s.to_owned()))
    }
}
impl GitRefName {
    /// The name as the wire decoder reads it (ASCII whitespace trimmed, non-empty), or `None`.
    pub fn parse(raw: &str) -> Option<Self> {
        let s = raw.trim_matches(|c: char| c == ' ' || ('\u{9}'..='\u{d}').contains(&c));
        (!s.is_empty()).then(|| Self(s.to_owned()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
crate::open_enum! { pub enum McpThreadStatus => McpThreadStatusKnown { Idle => "idle", Preparing => "preparing", Queued => "queued", Starting => "starting", Running => "running", Waiting => "waiting", Completed => "completed", Interrupted => "interrupted", Failed => "failed", Cancelled => "cancelled", RolledBack => "rolled_back", } }
crate::open_enum! { pub enum WorktreeMcpFailureCode { CapabilityDenied => "capability_denied", ThreadNotFound => "thread_not_found", ProjectNotFound => "project_not_found", AlreadyInWorktree => "already_in_worktree", HandoffInProgress => "handoff_in_progress", InvalidRequest => "invalid_request", OperationFailed => "operation_failed", ThreadCredentialRequired => "thread_credential_required", } }
crate::open_enum! { pub enum WorktreeSetupStatus { Started => "started", NoScript => "no-script", Skipped => "skipped", Failed => "failed", } }
crate::open_enum! { pub enum WorktreeContinuationState { Scheduled => "scheduled", Skipped => "skipped", Failed => "failed", } }
crate::open_enum! { pub enum WorktreeContinuationDelivery { Started => "started", Queued => "queued", Steered => "steered", Restarted => "restarted", } }
crate::open_enum! { pub enum ThreadSearchSource { User => "user", Assistant => "assistant", Title => "title", } }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ThreadOrganizeAction {
    Pin,
    Unpin,
    Snooze,
    Unsnooze,
    Settle,
    Unsettle,
    Archive,
    Unarchive,
    MarkUnread,
}

// Input bounds use JavaScript UTF-16 length, matching v1.
macro_rules! scalar {
    ($name:ident, $ty:ty, $check:expr, $fix:expr, $schema:expr) => {
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
        #[serde(transparent)]
        pub struct $name(pub $ty);
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let value = <$ty>::deserialize(d)?;
                let value = ($fix)(value);
                if !($check)(&value) {
                    return Err(de::Error::custom("invalid input"));
                }
                Ok(Self(value))
            }
        }
        impl JsonSchema for $name {
            fn schema_name() -> std::borrow::Cow<'static, str> {
                stringify!($name).into()
            }
            fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
                $schema
            }
        }
    };
}
scalar!(
    SearchQuery,
    String,
    |s: &String| (2..=200).contains(&utf16_len(s)),
    |s: String| s
        .trim_matches(crate::serde_util::is_ecmascript_whitespace)
        .to_owned(),
    // JSON Schema counts Unicode code points and cannot express the UTF-16 bounds after trimming.
    schemars::json_schema!({"type":"string","minLength":1,"maxLength":200,"pattern":"\\S","description":"After trimming, Rust enforces 2–200 UTF-16 code units; JSON Schema counts Unicode code points and cannot express that bound exactly."})
);
scalar!(
    SearchSnippet,
    String,
    |s: &String| utf16_len(s) <= 240,
    |s: String| s,
    schemars::json_schema!({"type":"string","maxLength":240})
);
scalar!(
    IsoDateTime,
    String,
    |s: &String| crate::serde_util::is_rfc3339(s),
    |s: String| s,
    schemars::json_schema!({"type":"string","pattern":crate::serde_util::RFC3339_PATTERN})
);
scalar!(
    SafeInteger,
    u64,
    |n: &u64| *n <= crate::limits::MAX_SAFE_WIRE_INTEGER,
    |n: u64| n,
    schemars::json_schema!({"type":"integer","minimum":0,"maximum":9007199254740991_u64})
);
scalar!(
    SearchLimit,
    u32,
    |n: &u32| (1..=50).contains(n),
    |n: u32| n,
    schemars::json_schema!({"type":"integer","minimum":1,"maximum":50})
);
scalar!(
    SearchHosts,
    Vec<McpHost>,
    |v: &Vec<McpHost>| v.len() <= 16,
    |v: Vec<McpHost>| v,
    schemars::json_schema!({"type":"array","items":{"type":"string","minLength":1,"maxLength":255,"pattern":"\\S"},"maxItems":16})
);
scalar!(
    SearchStatuses,
    Vec<McpThreadStatusKnown>,
    |v: &Vec<McpThreadStatusKnown>| v.len() <= 10,
    |v: Vec<McpThreadStatusKnown>| v,
    schemars::json_schema!({"type":"array","items":{"enum":["idle","preparing","queued","starting","running","waiting","completed","interrupted","failed","cancelled","rolled_back"]},"maxItems":10})
);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorktreeMcpHandoffInput {
    pub branch: GitRefName,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "GitRefName")]
    pub base_ref: Option<GitRefName>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub start_from_origin: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub run_setup_script: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "ContinuationPrompt")]
    pub continuation_prompt: Option<ContinuationPrompt>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WorktreeMcpHandoffInputRaw {
    branch: GitRefName,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    base_ref: Option<GitRefName>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    start_from_origin: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    run_setup_script: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    continuation_prompt: Option<ContinuationPrompt>,
}
impl<'de> Deserialize<'de> for WorktreeMcpHandoffInput {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = WorktreeMcpHandoffInputRaw::deserialize(d)
            .map_err(|_| de::Error::custom("invalid input"))?;
        Ok(Self {
            branch: raw.branch,
            base_ref: raw.base_ref,
            start_from_origin: raw.start_from_origin,
            run_setup_script: raw.run_setup_script,
            continuation_prompt: raw.continuation_prompt,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorktreeMcpInventoryInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "McpHost")]
    pub host: Option<McpHost>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "ProjectText")]
    pub repo: Option<ProjectText>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WorktreeMcpInventoryInputRaw {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    host: Option<McpHost>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    repo: Option<ProjectText>,
}
impl<'de> Deserialize<'de> for WorktreeMcpInventoryInput {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = WorktreeMcpInventoryInputRaw::deserialize(d)
            .map_err(|_| de::Error::custom("invalid input"))?;
        Ok(Self {
            host: raw.host,
            repo: raw.repo,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorktreeMcpRemoveInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "McpHost")]
    pub host: Option<McpHost>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "ProjectText")]
    pub path: Option<ProjectText>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "ProjectText")]
    pub thread_id: Option<ThreadId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub force: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub delete_branch: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub delete_unsaved_branch: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "KeyedClientRequestId")]
    pub client_request_id: Option<KeyedClientRequestId>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WorktreeMcpRemoveInputRaw {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    host: Option<McpHost>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    path: Option<ProjectText>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    thread_id: Option<ProjectText>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    force: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    delete_branch: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    delete_unsaved_branch: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    client_request_id: Option<KeyedClientRequestId>,
}
impl<'de> Deserialize<'de> for WorktreeMcpRemoveInput {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = WorktreeMcpRemoveInputRaw::deserialize(d)
            .map_err(|_| de::Error::custom("invalid input"))?;
        Ok(Self {
            host: raw.host,
            path: raw.path,
            thread_id: raw.thread_id.map(|id| ThreadId::new(id.as_str())),
            force: raw.force,
            delete_branch: raw.delete_branch,
            delete_unsaved_branch: raw.delete_unsaved_branch,
            client_request_id: raw.client_request_id,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorktreeMcpCleanupInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "McpHost")]
    pub host: Option<McpHost>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "ProjectText")]
    pub repo: Option<ProjectText>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub dry_run: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WorktreeMcpCleanupInputRaw {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    host: Option<McpHost>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    repo: Option<ProjectText>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    dry_run: Option<bool>,
}
impl<'de> Deserialize<'de> for WorktreeMcpCleanupInput {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = WorktreeMcpCleanupInputRaw::deserialize(d)
            .map_err(|_| de::Error::custom("invalid input"))?;
        Ok(Self {
            host: raw.host,
            repo: raw.repo,
            dry_run: raw.dry_run,
        })
    }
}

/// MCP `thread.organize` (v1 apps/server/src/mcp/toolkits/thread/tools.ts:46-76 @916b5ccc1b2).
/// GOAT 2 adds `host`: the machine that owns the thread, omitted for this machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(
    tag = "action",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ThreadOrganizeInput {
    Pin {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ProjectText")]
        thread_id: Option<ThreadId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "KeyedClientRequestId")]
        client_request_id: Option<KeyedClientRequestId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "McpHost")]
        host: Option<McpHost>,
    },
    Unpin {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ProjectText")]
        thread_id: Option<ThreadId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "KeyedClientRequestId")]
        client_request_id: Option<KeyedClientRequestId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "McpHost")]
        host: Option<McpHost>,
    },
    Snooze {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ProjectText")]
        thread_id: Option<ThreadId>,
        snoozed_until: IsoDateTime,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "KeyedClientRequestId")]
        client_request_id: Option<KeyedClientRequestId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "McpHost")]
        host: Option<McpHost>,
    },
    Unsnooze {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ProjectText")]
        thread_id: Option<ThreadId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "KeyedClientRequestId")]
        client_request_id: Option<KeyedClientRequestId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "McpHost")]
        host: Option<McpHost>,
    },
    Settle {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ProjectText")]
        thread_id: Option<ThreadId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "KeyedClientRequestId")]
        client_request_id: Option<KeyedClientRequestId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "McpHost")]
        host: Option<McpHost>,
    },
    Unsettle {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ProjectText")]
        thread_id: Option<ThreadId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "KeyedClientRequestId")]
        client_request_id: Option<KeyedClientRequestId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "McpHost")]
        host: Option<McpHost>,
    },
    Archive {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ProjectText")]
        thread_id: Option<ThreadId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "KeyedClientRequestId")]
        client_request_id: Option<KeyedClientRequestId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "McpHost")]
        host: Option<McpHost>,
    },
    Unarchive {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ProjectText")]
        thread_id: Option<ThreadId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "KeyedClientRequestId")]
        client_request_id: Option<KeyedClientRequestId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "McpHost")]
        host: Option<McpHost>,
    },
    MarkUnread {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ProjectText")]
        thread_id: Option<ThreadId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "KeyedClientRequestId")]
        client_request_id: Option<KeyedClientRequestId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "McpHost")]
        host: Option<McpHost>,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ThreadOrganizeInputRaw {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    thread_id: Option<ProjectText>,
    action: ThreadOrganizeAction,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    snoozed_until: Option<IsoDateTime>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    client_request_id: Option<KeyedClientRequestId>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    host: Option<McpHost>,
}
impl<'de> Deserialize<'de> for ThreadOrganizeInput {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = ThreadOrganizeInputRaw::deserialize(d)
            .map_err(|_| de::Error::custom("invalid input"))?;
        let thread_id = raw.thread_id.map(|id| ThreadId::new(id.as_str()));
        let client_request_id = raw.client_request_id;
        let snoozed_until = raw.snoozed_until;
        let host = raw.host;
        if raw.action != ThreadOrganizeAction::Snooze && snoozed_until.is_some() {
            return Err(de::Error::custom("invalid input"));
        }
        Ok(match raw.action {
            ThreadOrganizeAction::Pin => Self::Pin {
                thread_id,
                client_request_id,
                host,
            },
            ThreadOrganizeAction::Unpin => Self::Unpin {
                thread_id,
                client_request_id,
                host,
            },
            ThreadOrganizeAction::Snooze => Self::Snooze {
                thread_id,
                snoozed_until: snoozed_until.ok_or_else(|| de::Error::custom("invalid input"))?,
                client_request_id,
                host,
            },
            ThreadOrganizeAction::Unsnooze => Self::Unsnooze {
                thread_id,
                client_request_id,
                host,
            },
            ThreadOrganizeAction::Settle => Self::Settle {
                thread_id,
                client_request_id,
                host,
            },
            ThreadOrganizeAction::Unsettle => Self::Unsettle {
                thread_id,
                client_request_id,
                host,
            },
            ThreadOrganizeAction::Archive => Self::Archive {
                thread_id,
                client_request_id,
                host,
            },
            ThreadOrganizeAction::Unarchive => Self::Unarchive {
                thread_id,
                client_request_id,
                host,
            },
            ThreadOrganizeAction::MarkUnread => Self::MarkUnread {
                thread_id,
                client_request_id,
                host,
            },
        })
    }
}

impl ThreadOrganizeInput {
    /// The thread the action names; absent means the calling thread.
    pub fn thread_id(&self) -> Option<&ThreadId> {
        match self {
            Self::Pin { thread_id, .. }
            | Self::Unpin { thread_id, .. }
            | Self::Snooze { thread_id, .. }
            | Self::Unsnooze { thread_id, .. }
            | Self::Settle { thread_id, .. }
            | Self::Unsettle { thread_id, .. }
            | Self::Archive { thread_id, .. }
            | Self::Unarchive { thread_id, .. }
            | Self::MarkUnread { thread_id, .. } => thread_id.as_ref(),
        }
    }

    /// The retry key of this call.
    pub fn client_request_id(&self) -> Option<&KeyedClientRequestId> {
        match self {
            Self::Pin {
                client_request_id, ..
            }
            | Self::Unpin {
                client_request_id, ..
            }
            | Self::Snooze {
                client_request_id, ..
            }
            | Self::Unsnooze {
                client_request_id, ..
            }
            | Self::Settle {
                client_request_id, ..
            }
            | Self::Unsettle {
                client_request_id, ..
            }
            | Self::Archive {
                client_request_id, ..
            }
            | Self::Unarchive {
                client_request_id, ..
            }
            | Self::MarkUnread {
                client_request_id, ..
            } => client_request_id.as_ref(),
        }
    }

    /// The machine that owns the thread; absent means this machine.
    pub fn host(&self) -> Option<&McpHost> {
        match self {
            Self::Pin { host, .. }
            | Self::Unpin { host, .. }
            | Self::Snooze { host, .. }
            | Self::Unsnooze { host, .. }
            | Self::Settle { host, .. }
            | Self::Unsettle { host, .. }
            | Self::Archive { host, .. }
            | Self::Unarchive { host, .. }
            | Self::MarkUnread { host, .. } => host.as_ref(),
        }
    }

    /// The same action without its host: what the owning machine runs as its own call.
    pub fn without_host(mut self) -> Self {
        match &mut self {
            Self::Pin { host, .. }
            | Self::Unpin { host, .. }
            | Self::Snooze { host, .. }
            | Self::Unsnooze { host, .. }
            | Self::Settle { host, .. }
            | Self::Unsettle { host, .. }
            | Self::Archive { host, .. }
            | Self::Unarchive { host, .. }
            | Self::MarkUnread { host, .. } => *host = None,
        }
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OrchestratorMcpThreadSearchInput {
    pub query: SearchQuery,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "SearchLimit")]
    pub limit: Option<SearchLimit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "ProjectText")]
    pub project_id: Option<ProjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub all_projects: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "McpHost")]
    pub host: Option<McpHost>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "SearchHosts")]
    pub hosts: Option<SearchHosts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub all_hosts: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "SearchStatuses")]
    pub statuses: Option<SearchStatuses>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "IsoDateTime")]
    pub updated_after: Option<IsoDateTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "IsoDateTime")]
    pub updated_before: Option<IsoDateTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub include_archived: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "SearchCursor")]
    pub cursor: Option<SearchCursor>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OrchestratorMcpThreadSearchInputRaw {
    query: SearchQuery,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    limit: Option<SearchLimit>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    project_id: Option<ProjectText>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    all_projects: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    host: Option<McpHost>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    hosts: Option<SearchHosts>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    all_hosts: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    statuses: Option<SearchStatuses>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    updated_after: Option<IsoDateTime>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    updated_before: Option<IsoDateTime>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    include_archived: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    cursor: Option<SearchCursor>,
}
impl<'de> Deserialize<'de> for OrchestratorMcpThreadSearchInput {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = OrchestratorMcpThreadSearchInputRaw::deserialize(d)
            .map_err(|_| de::Error::custom("invalid input"))?;
        Ok(Self {
            query: raw.query,
            limit: raw.limit,
            project_id: raw.project_id.map(|id| ProjectId::new(id.as_str())),
            all_projects: raw.all_projects,
            host: raw.host,
            hosts: raw.hosts,
            all_hosts: raw.all_hosts,
            statuses: raw.statuses,
            updated_after: raw.updated_after,
            updated_before: raw.updated_before,
            include_archived: raw.include_archived,
            cursor: raw.cursor,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(untagged)]
pub enum WorktreeMcpSetupScriptStatus {
    Known(WorktreeMcpSetupScriptStatusKnown),
    Unknown(WorktreeMcpSetupScriptStatusUnknown),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "status",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum WorktreeMcpSetupScriptStatusKnown {
    /// A completed setup script; the output is redacted and bounded like a preparation log.
    Completed {
        script_name: ProjectText,
        #[schemars(range(min = -2147483648, max = 2147483647))]
        exit_code: i32,
        #[serde(with = "worktree_setup_output_tail")]
        #[ts(as = "String")]
        #[schemars(
            with = "String",
            length(max = 6000),
            description = "At most 6000 UTF-16 units, 40 lines and 300 UTF-16 units per line; JSON Schema counts Unicode code points."
        )]
        output_tail: String,
    },
    StartedInBackground {
        script_name: ProjectText,
    },
    Started {
        script_name: ProjectText,
        terminal_id: ProjectText,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "String")]
        detail: Option<String>,
    },
    NoScript {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ProjectText")]
        script_name: Option<ProjectText>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ProjectText")]
        terminal_id: Option<ProjectText>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "String")]
        detail: Option<String>,
    },
    Skipped {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ProjectText")]
        script_name: Option<ProjectText>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ProjectText")]
        terminal_id: Option<ProjectText>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "String")]
        detail: Option<String>,
    },
    Failed {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ProjectText")]
        script_name: Option<ProjectText>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ProjectText")]
        terminal_id: Option<ProjectText>,
        detail: String,
    },
}

mod worktree_setup_output_tail {
    use serde::{Deserialize, Deserializer, Serializer};

    fn valid(value: &str) -> bool {
        value.encode_utf16().count() <= 6000
            && value.split('\n').count() <= 40
            && value
                .split('\n')
                .all(|line| line.encode_utf16().count() <= 300)
    }

    pub fn serialize<S: Serializer>(value: &str, serializer: S) -> Result<S::Ok, S::Error> {
        if !valid(value) {
            return Err(serde::ser::Error::custom("invalid setup output tail"));
        }
        serializer.serialize_str(value)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
        let value = String::deserialize(deserializer)?;
        if !valid(&value) {
            return Err(serde::de::Error::custom("invalid setup output tail"));
        }
        Ok(value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[schemars(transform = setupscript_unknown_schema)]
pub struct WorktreeMcpSetupScriptStatusUnknown {
    #[ts(type = "string & { readonly __unknownSetupScriptStatus: unique symbol }")]
    status: String,
    #[serde(flatten)]
    fields: std::collections::BTreeMap<String, serde_json::Value>,
}
impl<'de> Deserialize<'de> for WorktreeMcpSetupScriptStatusUnknown {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut value = serde_json::Map::<String, serde_json::Value>::deserialize(d)?;
        let status = value
            .remove("status")
            .and_then(|v| v.as_str().map(str::to_owned))
            .ok_or_else(|| de::Error::custom("invalid input"))?;
        if matches!(
            status.as_str(),
            "started" | "no-script" | "skipped" | "failed" | "completed" | "started-in-background"
        ) {
            return Err(de::Error::custom("invalid input"));
        }
        Ok(Self {
            status,
            fields: value.into_iter().collect(),
        })
    }
}

fn setupscript_unknown_schema(schema: &mut schemars::Schema) {
    if let Some(properties) = schema.get_mut("properties").and_then(|p| p.as_object_mut()) {
        properties.insert("status".into(), serde_json::json!({"type":"string", "not":{"enum":["started", "no-script", "skipped", "failed", "completed", "started-in-background"]}}));
    }
}

impl<'de> Deserialize<'de> for WorktreeMcpSetupScriptStatus {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value =
            serde_json::Value::deserialize(d).map_err(|_| de::Error::custom("invalid input"))?;
        match value.get("status").and_then(|s| s.as_str()) {
            Some(
                "started"
                | "no-script"
                | "skipped"
                | "failed"
                | "completed"
                | "started-in-background",
            ) => serde_json::from_value(value)
                .map(Self::Known)
                .map_err(|_| de::Error::custom("invalid input")),
            Some(_) => serde_json::from_value(value)
                .map(Self::Unknown)
                .map_err(|_| de::Error::custom("invalid input")),
            None => Err(de::Error::custom("invalid input")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(untagged)]
pub enum WorktreeMcpContinuationStatus {
    Known(WorktreeMcpContinuationStatusKnown),
    Unknown(WorktreeMcpContinuationStatusUnknown),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "status",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum WorktreeMcpContinuationStatusKnown {
    Scheduled {
        delivery: WorktreeContinuationDelivery,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "String")]
        detail: Option<String>,
    },
    Skipped {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "WorktreeContinuationDelivery")]
        delivery: Option<WorktreeContinuationDelivery>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "String")]
        detail: Option<String>,
    },
    Failed {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "WorktreeContinuationDelivery")]
        delivery: Option<WorktreeContinuationDelivery>,
        detail: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[schemars(transform = continuation_unknown_schema)]
pub struct WorktreeMcpContinuationStatusUnknown {
    #[ts(type = "string & { readonly __unknownContinuationStatus: unique symbol }")]
    status: String,
    #[serde(flatten)]
    fields: std::collections::BTreeMap<String, serde_json::Value>,
}
impl<'de> Deserialize<'de> for WorktreeMcpContinuationStatusUnknown {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut value = serde_json::Map::<String, serde_json::Value>::deserialize(d)?;
        let status = value
            .remove("status")
            .and_then(|v| v.as_str().map(str::to_owned))
            .ok_or_else(|| de::Error::custom("invalid input"))?;
        if matches!(status.as_str(), "scheduled" | "skipped" | "failed") {
            return Err(de::Error::custom("invalid input"));
        }
        Ok(Self {
            status,
            fields: value.into_iter().collect(),
        })
    }
}

fn continuation_unknown_schema(schema: &mut schemars::Schema) {
    if let Some(properties) = schema.get_mut("properties").and_then(|p| p.as_object_mut()) {
        properties.insert(
            "status".into(),
            serde_json::json!({"type":"string", "not":{"enum":["scheduled", "skipped", "failed"]}}),
        );
    }
}

impl<'de> Deserialize<'de> for WorktreeMcpContinuationStatus {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value =
            serde_json::Value::deserialize(d).map_err(|_| de::Error::custom("invalid input"))?;
        match value.get("status").and_then(|s| s.as_str()) {
            Some("scheduled" | "skipped" | "failed") => serde_json::from_value(value)
                .map(Self::Known)
                .map_err(|_| de::Error::custom("invalid input")),
            Some(_) => serde_json::from_value(value)
                .map(Self::Unknown)
                .map_err(|_| de::Error::custom("invalid input")),
            None => Err(de::Error::custom("invalid input")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeMcpHandoffResult {
    pub worktree_path: ProjectText,
    pub branch: GitRefName,
    pub base_ref: GitRefName,
    pub started_from_origin: bool,
    pub setup_script: WorktreeMcpSetupScriptStatus,
    pub continuation: WorktreeMcpContinuationStatus,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<crate::WorkspaceNote>")]
    pub note: Option<crate::WorkspaceNote>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub outside_managed_root: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub repository: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub same_repository: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeMcpStatusResult {
    pub attached: bool,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<ProjectText>")]
    pub worktree_path: Option<ProjectText>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<GitRefName>")]
    pub branch: Option<GitRefName>,
    pub project_workspace_root: ProjectText,
    pub default_start_from_origin: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeMcpFailure {
    #[serde(rename = "_tag")]
    pub _tag: WorktreeMcpFailureTag,
    pub code: WorktreeMcpFailureCode,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
pub enum WorktreeMcpFailureTag {
    WorktreeMcpFailure,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeMcpBoundThread {
    #[serde(deserialize_with = "read_thread_id")]
    #[schemars(with = "ProjectText")]
    pub thread_id: ThreadId,
    pub title: String,
    pub status: McpThreadStatus,
    pub archived: bool,
    pub busy: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeMcpInventoryEntry {
    pub path: ProjectText,
    pub repository: ProjectText,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<ProjectText>")]
    pub branch: Option<ProjectText>,
    pub main: bool,
    pub missing: bool,
    pub managed: bool,
    pub threads: Vec<WorktreeMcpBoundThread>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<SafeInteger>")]
    pub dirty_count: Option<SafeInteger>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<SafeInteger>")]
    pub ahead_count: Option<SafeInteger>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeMcpInventoryResult {
    pub worktrees: Vec<WorktreeMcpInventoryEntry>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub host: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeMcpRemoveResult {
    pub path: ProjectText,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<ProjectText>")]
    pub branch: Option<ProjectText>,
    pub branch_deleted: bool,
    pub notes: Vec<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub host: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeMcpCleanupEntry {
    pub path: ProjectText,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<ProjectText>")]
    pub branch: Option<ProjectText>,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeMcpCleanupResult {
    pub dry_run: bool,
    pub removed: Vec<WorktreeMcpCleanupEntry>,
    pub kept: Vec<WorktreeMcpCleanupEntry>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "SafeInteger")]
    pub remaining: Option<SafeInteger>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub host: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrchestratorMcpThreadSearchMatch {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub host: Option<String>,
    #[serde(deserialize_with = "read_thread_id")]
    #[schemars(with = "ProjectText")]
    pub thread_id: ThreadId,
    #[serde(deserialize_with = "read_project_id")]
    #[schemars(with = "ProjectText")]
    pub project_id: ProjectId,
    pub project_title: String,
    pub title: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub link: Option<String>,
    pub status: McpThreadStatus,
    pub updated_at: IsoDateTime,
    pub archived: bool,
    pub source: ThreadSearchSource,
    pub snippet: SearchSnippet,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<IsoDateTime>")]
    pub message_created_at: Option<IsoDateTime>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpUnavailableHost {
    pub host: String,
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrchestratorMcpThreadSearchResult {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_nullable_thread_id"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<ProjectText>")]
    pub current_thread_id: Option<Option<ThreadId>>,
    pub matches: Vec<OrchestratorMcpThreadSearchMatch>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub next_cursor: Option<String>,
    pub truncated: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<McpUnavailableHost>")]
    pub unavailable_hosts: Option<Vec<McpUnavailableHost>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(untagged)]
pub enum ThreadOrganizeResult {
    Sequence {
        sequence: SafeInteger,
    },
    SettlesWhenTurnEnds {
        #[serde(rename = "settlesWhenTurnEnds")]
        #[ts(rename = "settlesWhenTurnEnds")]
        settles_when_turn_ends: TrueLiteral,
    },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(try_from = "bool", into = "bool")]
#[ts(type = "true")]
#[schemars(with = "TrueSchema")]
pub struct TrueLiteral;
struct TrueSchema;
impl JsonSchema for TrueSchema {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "TrueLiteral".into()
    }
    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({"const":true})
    }
}
impl TryFrom<bool> for TrueLiteral {
    type Error = &'static str;
    fn try_from(b: bool) -> Result<Self, Self::Error> {
        if b { Ok(Self) } else { Err("expected true") }
    }
}
impl From<TrueLiteral> for bool {
    fn from(_: TrueLiteral) -> Self {
        true
    }
}

fn read_thread_id<'de, D: Deserializer<'de>>(d: D) -> Result<ThreadId, D::Error> {
    ProjectText::deserialize(d).map(|id| ThreadId::new(id.as_str()))
}
fn read_project_id<'de, D: Deserializer<'de>>(d: D) -> Result<ProjectId, D::Error> {
    ProjectText::deserialize(d).map(|id| ProjectId::new(id.as_str()))
}
fn read_nullable_thread_id<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<Option<ThreadId>>, D::Error> {
    Option::<ProjectText>::deserialize(d).map(|v| Some(v.map(|id| ThreadId::new(id.as_str()))))
}
