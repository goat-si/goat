//! MCP `thread.search` input and result types.
use super::*;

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
        deserialize_with = "crate::serde_util::present_nullable_thread_id"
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
