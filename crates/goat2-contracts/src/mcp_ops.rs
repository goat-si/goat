//! MCP types lifted from GOAT v1 at 916b5ccc1b2.
use crate::project::text_type;
use crate::{KeyedClientRequestId, McpHost, ProjectId, ProjectText, ThreadId};
use schemars::JsonSchema;
use serde::de;
use serde::{Deserialize, Deserializer, Serialize};
use std::sync::LazyLock;
use ts_rs::TS;

/// MCP `thread.start` arguments. The host adopts this input in a later lane and must
/// refuse remote targets as not_available until R-D is wired. With no machine the
/// existing host input semantics apply.
/// This mirrors the current `api.rs` decoder: its string fields have no per-field bound. The host
/// refuses a task payload over 64 KiB in `core/mcp_ops.rs`; per-field bounds come when lane E
/// switches its decode to this type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadStartMcpInput {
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
    #[serde(default)]
    #[ts(optional = nullable)]
    pub mode: Option<crate::StartMode>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub client_request_id: Option<String>,
    /// Absent selects this host. An offline target remains queued in the UI; no automatic resend.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::subscribe::closed_optional_machine_ref"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::subscribe::ClosedMachineRef")]
    pub machine: Option<crate::MachineRef>,
}

impl<'de> Deserialize<'de> for ThreadStartMcpInput {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Raw {
            task: String,
            #[serde(default)]
            title: Option<String>,
            #[serde(default)]
            cwd: Option<String>,
            #[serde(default)]
            model: Option<String>,
            #[serde(default)]
            mode: Option<crate::StartMode>,
            #[serde(default)]
            timeout_ms: Option<u64>,
            #[serde(default)]
            client_request_id: Option<String>,
            #[serde(
                default,
                deserialize_with = "crate::subscribe::closed_optional_machine_ref"
            )]
            machine: Option<crate::MachineRef>,
        }
        let r = Raw::deserialize(deserializer)
            .map_err(|_| de::Error::custom("invalid thread start input"))?;
        Ok(Self {
            task: r.task,
            title: r.title,
            cwd: r.cwd,
            model: r.model,
            mode: r.mode,
            timeout_ms: r.timeout_ms,
            client_request_id: r.client_request_id,
            machine: r.machine,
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
}
impl<'de> Deserialize<'de> for ThreadOrganizeInput {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = ThreadOrganizeInputRaw::deserialize(d)
            .map_err(|_| de::Error::custom("invalid input"))?;
        let thread_id = raw.thread_id.map(|id| ThreadId::new(id.as_str()));
        let client_request_id = raw.client_request_id;
        let snoozed_until = raw.snoozed_until;
        if raw.action != ThreadOrganizeAction::Snooze && snoozed_until.is_some() {
            return Err(de::Error::custom("invalid input"));
        }
        Ok(match raw.action {
            ThreadOrganizeAction::Pin => Self::Pin {
                thread_id,
                client_request_id,
            },
            ThreadOrganizeAction::Unpin => Self::Unpin {
                thread_id,
                client_request_id,
            },
            ThreadOrganizeAction::Snooze => Self::Snooze {
                thread_id,
                snoozed_until: snoozed_until.ok_or_else(|| de::Error::custom("invalid input"))?,
                client_request_id,
            },
            ThreadOrganizeAction::Unsnooze => Self::Unsnooze {
                thread_id,
                client_request_id,
            },
            ThreadOrganizeAction::Settle => Self::Settle {
                thread_id,
                client_request_id,
            },
            ThreadOrganizeAction::Unsettle => Self::Unsettle {
                thread_id,
                client_request_id,
            },
            ThreadOrganizeAction::Archive => Self::Archive {
                thread_id,
                client_request_id,
            },
            ThreadOrganizeAction::Unarchive => Self::Unarchive {
                thread_id,
                client_request_id,
            },
            ThreadOrganizeAction::MarkUnread => Self::MarkUnread {
                thread_id,
                client_request_id,
            },
        })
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
            "started" | "no-script" | "skipped" | "failed"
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
        properties.insert("status".into(), serde_json::json!({"type":"string", "not":{"enum":["started", "no-script", "skipped", "failed"]}}));
    }
}

impl<'de> Deserialize<'de> for WorktreeMcpSetupScriptStatus {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value =
            serde_json::Value::deserialize(d).map_err(|_| de::Error::custom("invalid input"))?;
        match value.get("status").and_then(|s| s.as_str()) {
            Some("started" | "no-script" | "skipped" | "failed") => serde_json::from_value(value)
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
