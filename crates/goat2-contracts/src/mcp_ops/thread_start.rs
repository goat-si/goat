//! MCP `thread.start` (task.create) input, result and wait types.
use super::*;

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
    /// The provider, when the host shall choose the account. Not together with an instance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub driver: Option<String>,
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
            driver: Option<String>,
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
        if provider_instance_id.is_some() && r.driver.is_some() {
            return Err(de::Error::custom("invalid thread start input"));
        }
        Ok(Self {
            provider_instance_id,
            driver: r.driver,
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
