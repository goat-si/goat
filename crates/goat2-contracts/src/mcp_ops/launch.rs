//! MCP `thread.launch` building blocks and result types.
use super::*;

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
