//! Project search contracts from `packages/contracts/src/project.ts` at 916b5ccc1b2.
use crate::project::ProjectText;
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, de};
use ts_rs::TS;

crate::open_enum! {
    pub enum ProjectEntryKind => ProjectEntryKindKnown {
        File => "file",
        Directory => "directory",
    }
}
crate::open_enum! {
    pub enum ProjectEntriesFailure => ProjectEntriesFailureKnown {
        WorkspaceRootNotFound => "workspace_root_not_found",
        WorkspaceRootCreateFailed => "workspace_root_create_failed",
        WorkspaceRootStatFailed => "workspace_root_stat_failed",
        WorkspaceRootNotDirectory => "workspace_root_not_directory",
        SearchIndexCreateFailed => "search_index_create_failed",
        SearchIndexScanTimedOut => "search_index_scan_timed_out",
        SearchIndexSearchFailed => "search_index_search_failed",
        DirectoryListFailed => "directory_list_failed",
    }
}
/// Serde is authoritative: it trims ECMAScript whitespace before counting UTF-16 units.
/// JSON Schema counts the untrimmed query in code points. For example, 256 ASCII `a`s
/// surrounded by spaces pass serde after trimming but exceed the schema's 256 limit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectSearchEntriesInput {
    pub cwd: ProjectText,
    #[schemars(length(max = 256))]
    pub query: String,
    #[schemars(range(min = 1, max = 200))]
    pub limit: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "ProjectEntryKindKnown")]
    pub kind: Option<ProjectEntryKindKnown>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub image_only: Option<bool>,
}
impl<'de> Deserialize<'de> for ProjectSearchEntriesInput {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Raw {
            cwd: ProjectText,
            query: String,
            limit: u64,
            #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
            kind: Option<ProjectEntryKindKnown>,
            #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
            image_only: Option<bool>,
        }
        let v = Raw::deserialize(deserializer)
            .map_err(|_| de::Error::custom("invalid project search input"))?;
        let query = v
            .query
            .trim_matches(crate::serde_util::is_ecmascript_whitespace)
            .to_owned();
        if query.encode_utf16().count() > 256 || !(1..=200).contains(&v.limit) {
            return Err(de::Error::custom("invalid project search input"));
        }
        Ok(Self {
            cwd: v.cwd,
            query,
            limit: v.limit,
            kind: v.kind,
            image_only: v.image_only,
        })
    }
}
/// Serde is authoritative: it counts UTF-16 units without trimming the content query,
/// while JSON Schema counts code points. For example, 129 astral emoji count as 258
/// UTF-16 units and fail serde, but 129 code points pass the schema's 256 limit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectSearchContentsInput {
    pub cwd: ProjectText,
    #[schemars(length(min = 1, max = 256))]
    pub query: String,
    #[schemars(range(min = 1, max = 500))]
    pub limit: u64,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub use_regex: bool,
}
impl<'de> Deserialize<'de> for ProjectSearchContentsInput {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Raw {
            cwd: ProjectText,
            query: String,
            limit: u64,
            case_sensitive: bool,
            whole_word: bool,
            use_regex: bool,
        }
        let v = Raw::deserialize(deserializer)
            .map_err(|_| de::Error::custom("invalid project search input"))?;
        if v.query.is_empty()
            || v.query.encode_utf16().count() > 256
            || !(1..=500).contains(&v.limit)
        {
            return Err(de::Error::custom("invalid project search input"));
        }
        Ok(Self {
            cwd: v.cwd,
            query: v.query,
            limit: v.limit,
            case_sensitive: v.case_sensitive,
            whole_word: v.whole_word,
            use_regex: v.use_regex,
        })
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectEntry {
    pub path: ProjectText,
    pub kind: ProjectEntryKind,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub ignored: Option<bool>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSearchEntriesResult {
    pub entries: Vec<ProjectEntry>,
    pub truncated: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectContentMatchRange {
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub start: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub end: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectContentMatch {
    pub path: ProjectText,
    #[serde(deserialize_with = "positive_line")]
    #[ts(as = "u64")]
    #[schemars(with = "u64", range(min = 1))]
    pub line_number: u64,
    pub line_content: String,
    pub match_ranges: Vec<ProjectContentMatchRange>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSearchContentsResult {
    pub matches: Vec<ProjectContentMatch>,
    pub truncated: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub regex_fallback_error: Option<String>,
}

fn positive_line<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    let n = crate::serde_util::safe_u64::deserialize(d)?;
    if n == 0 {
        return Err(de::Error::custom("invalid line number"));
    }
    Ok(n)
}
