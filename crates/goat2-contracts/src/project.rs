//! Projects, lifted from GOAT v1 at 916b5ccc1b2 (goat-si/goat): `packages/contracts/src/project.ts` (Project,
//! ProjectScript, project icons), `goatProjectFile.ts` (goat.json) and `environment.ts:400-426`
//! (RepositoryIdentity). Field names are v1's (PRD part5/projects.md section 2: "the same, down to the
//! field names"). The host keeps every project in one `projects.json` ([ProjectsFile]); `goat.json` is
//! the checked-in file a repository may carry ([GoatProjectFile]).
//!
//! Persisted string enums are open (`Unknown(raw)`, step 3h-1). A project icon of a kind this build does not
//! know is kept as written ([ProjectIcon::Unknown]); v1 reads it as no icon.

mod goat_file;
mod icon;
mod receipt;
#[cfg(test)]
mod tests;

pub use goat_file::{
    GoatProjectFile, GoatProjectFileScript, GoatProjectFileWorktree, sanitize_agent_rules,
};
pub use icon::{KnownProjectIcon, ProjectIcon, UnknownProjectIcon};
pub use receipt::{
    KnownProjectReceiptError, PROJECT_RECEIPTS_MAX, ProjectReceipt, ProjectReceiptError,
    ProjectReceiptResult, ProjectReceiptStatus, ProjectReceiptStatusKnown, ProjectReceiptTool,
    ProjectReceiptToolKnown, UnknownProjectReceiptError,
};

use std::sync::LazyLock;

use receipt::{bounded_receipts, projects_file_version, serialize_bounded_receipts};
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, de};
use ts_rs::TS;

use crate::card::ThreadEnvMode;
use crate::ids::ProjectId;
use crate::model::ModelSelection;

/// v1 GOAT_PROJECT_FILE_NAME (goatProjectFile.ts:8).
pub const GOAT_PROJECT_FILE_NAME: &str = "goat.json";
/// v1 GOAT_PROJECT_FILE_SCHEMA_URL (goatProjectFile.ts:10).
pub const GOAT_PROJECT_FILE_SCHEMA_URL: &str = "https://goat-si.github.io/goat/schema/goat.json";
/// v1 GOAT_PROJECT_FILE_PATH_MAX_LENGTH (goatProjectFile.ts:12), UTF-16 units.
pub const GOAT_PROJECT_FILE_PATH_MAX_UTF16: usize = 512;
/// v1 GOAT_PROJECT_FILE_MAX_SCRIPTS (goatProjectFile.ts:13).
pub const GOAT_PROJECT_FILE_MAX_SCRIPTS: usize = 50;
/// v1 worktreeSparseExclude isMaxLength(32) (goatProjectFile.ts:128).
pub const GOAT_PROJECT_FILE_MAX_SPARSE_EXCLUDE: usize = 32;
/// Maximum number of `symlinkDirectories` entries allowed in `goat.json`.
pub const GOAT_PROJECT_FILE_MAX_SYMLINK_DIRECTORIES: usize = 32;
/// Maximum number of `buildOutputs` entries allowed in `goat.json`.
pub const GOAT_PROJECT_FILE_MAX_BUILD_OUTPUTS: usize = 32;
/// `worktree.agentRules`: rules kept from `goat.json`; later ones are dropped.
pub const GOAT_PROJECT_FILE_MAX_AGENT_RULES: usize = 16;
/// `worktree.agentRules`: characters kept per rule; the rest is cut.
pub const GOAT_PROJECT_FILE_AGENT_RULE_MAX_CHARS: usize = 400;
/// `worktree.agentRules`: characters kept across all rules; the rule that crosses it is cut there.
pub const GOAT_PROJECT_FILE_AGENT_RULES_MAX_TOTAL_CHARS: usize = 2000;
/// [ProjectsFile::version] this build writes. A reader refuses a newer version (no-downgrade rule).
pub const PROJECTS_FILE_VERSION: u32 = 1;

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// Implements `ts_rs::TS` and `schemars::JsonSchema` for an open forward-compat unknown-tag
/// JSON object wrapper (`struct Unknown*(pub Map<String, Value>)`).
macro_rules! impl_unknown_tagged_map_schema {
    ($ty:ident, $tag:literal, $known:ident) => {
        impl ts_rs::TS for $ty {
            type WithoutGenerics = Self;
            type OptionInnerType = Self;
            fn name(cfg: &ts_rs::Config) -> String {
                <Self as ts_rs::TS>::inline(cfg)
            }
            fn inline(_: &ts_rs::Config) -> String {
                concat!("{ ", $tag, ": string, [key: string]: unknown }").to_owned()
            }
            fn decl(cfg: &ts_rs::Config) -> String {
                format!(
                    "type {} = {};",
                    stringify!($ty),
                    <Self as ts_rs::TS>::inline(cfg)
                )
            }
            fn decl_concrete(cfg: &ts_rs::Config) -> String {
                <Self as ts_rs::TS>::decl(cfg)
            }
        }

        impl schemars::JsonSchema for $ty {
            fn inline_schema() -> bool {
                true
            }
            fn schema_name() -> std::borrow::Cow<'static, str> {
                stringify!($ty).into()
            }
            fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
                schemars::json_schema!({
                    "type": "object",
                    "required": [$tag],
                    "properties": {$tag: {"type": "string", "not": {"enum": $known}}},
                })
            }
        }
    };
}
pub(super) use impl_unknown_tagged_map_schema;

/// A string that v1 reads as a TrimmedNonEmptyString with optional extra checks. Serde trims
/// ECMAScript whitespace and returns the trimmed value. The schema allows that whitespace around a
/// patterned value; its `maxLength` counts the untrimmed string in code points, while serde
/// counts the trimmed one in UTF-16 units (the crate precedent, tests/roundtrip.rs
/// decision_reason_counts_utf16_units_like_v1), so the two differ only for padded or astral text
/// at the bound.
macro_rules! text_type {
    ($(#[$meta:meta])* $name:ident { max: $max:expr, raw_max: $raw:expr, pattern: $pattern:expr }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            const MAX: Option<usize> = $max;
            const RAW_MAX: bool = $raw;
            const PATTERN: Option<&'static str> = $pattern;

            /// Trim and check, as the reader does.
            pub fn parse(raw: &str) -> Result<Self, String> {
                let what = stringify!($name);
                if Self::RAW_MAX {
                    if let Some(max) = Self::MAX {
                        if raw.is_empty() || utf16_len(raw) > max {
                            return Err(format!("invalid {what}"));
                        }
                    }
                }
                let value = raw.trim_matches(crate::serde_util::is_ecmascript_whitespace);
                if value.is_empty() || Self::MAX.is_some_and(|max| utf16_len(value) > max) {
                    return Err(format!("invalid {what}"));
                }
                if let Some(pattern) = Self::PATTERN {
                    static RE: LazyLock<Result<regex::Regex, regex::Error>> =
                        LazyLock::new(|| regex::Regex::new($pattern.unwrap_or("")));
                    let _ = pattern;
                    let regex = RE.as_ref().map_err(|error| format!("invalid {what} pattern: {error}"))?;
                    if !regex.is_match(value) {
                        return Err(format!("invalid {what}"));
                    }
                }
                Ok(Self(value.to_owned()))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let raw = String::deserialize(deserializer)?;
                Self::parse(&raw).map_err(de::Error::custom)
            }
        }

        impl ts_rs::TS for $name {
            type WithoutGenerics = Self;
            type OptionInnerType = Self;
            fn name(_: &ts_rs::Config) -> String {
                "string".to_owned()
            }
            fn inline(_: &ts_rs::Config) -> String {
                "string".to_owned()
            }
            fn decl(_: &ts_rs::Config) -> String {
                format!("type {} = string;", stringify!($name))
            }
            fn decl_concrete(cfg: &ts_rs::Config) -> String {
                <Self as ts_rs::TS>::decl(cfg)
            }
        }

        impl JsonSchema for $name {
            fn inline_schema() -> bool {
                true
            }
            fn schema_name() -> std::borrow::Cow<'static, str> {
                stringify!($name).into()
            }
            fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
                // Serde trims before checking, so the schema pattern allows the same surrounding
                // ECMAScript whitespace around the checked value.
                let pattern = match Self::PATTERN {
                    Some(p) => format!(r"^\s*(?:{})\s*$", p.trim_start_matches('^').trim_end_matches('$')),
                    None => r"\S".to_owned(),
                };
                let mut schema = schemars::json_schema!({
                    "type": "string",
                    "minLength": 1,
                    "pattern": pattern,
                });
                if let Some(max) = Self::MAX {
                    schema.insert("maxLength".into(), max.into());
                }
                schema
            }
        }
    };
}
pub(crate) use text_type;

text_type! {
    /// v1 TrimmedNonEmptyString (baseSchemas.ts).
    ProjectText { max: None, raw_max: false, pattern: None }
}
text_type! {
    /// v1 ProjectLucideIconName (project.ts:75-78): at most 64, kebab-case.
    ProjectLucideIconName { max: Some(64), raw_max: false, pattern: Some(r"^[a-z0-9]+(?:-[a-z0-9]+)*$") }
}
text_type! {
    /// v1 ProjectEmoji (project.ts:80): at most 32.
    ProjectEmoji { max: Some(32), raw_max: false, pattern: None }
}
text_type! {
    /// v1 ProjectMonogramText (project.ts:83-86): at most 32, a letter or digit first, then
    /// letters, digits, marks, ZWNJ or ZWJ. Grapheme counting stays at the command boundary (v1).
    ProjectMonogramText { max: Some(32), raw_max: false, pattern: Some(r"^[\p{L}\p{N}][\p{L}\p{N}\p{M}\u200c\u200d]*$") }
}
text_type! {
    /// v1 SourceControlProviderKind (sourceControl.ts:6-9): at most 64, `^[a-z][a-z0-9-]*$`.
    SourceControlProviderKind { max: Some(64), raw_max: false, pattern: Some(r"^[a-z][a-z0-9-]*$") }
}
text_type! {
    /// A goat.json path (goatProjectFile.ts:16-23 with GOAT_PROJECT_FILE_PATH_MAX_LENGTH): v1 checks
    /// the written string (non-empty, at most 512) and then the trimmed one.
    GoatProjectFilePath { max: Some(GOAT_PROJECT_FILE_PATH_MAX_UTF16), raw_max: true, pattern: None }
}

crate::open_enum! {
    /// v1 ProjectScriptIcon (project.ts:25-32).
    pub enum ProjectScriptIcon => ProjectScriptIconKnown {
        Play => "play",
        Test => "test",
        Lint => "lint",
        Configure => "configure",
        Build => "build",
        Debug => "debug",
    }
}

crate::open_enum! {
    /// v1 ProjectIconColor (project.ts:53-72).
    pub enum ProjectIconColor => ProjectIconColorKnown {
        Gray => "gray",
        Red => "red",
        Orange => "orange",
        Amber => "amber",
        Yellow => "yellow",
        Lime => "lime",
        Green => "green",
        Emerald => "emerald",
        Teal => "teal",
        Cyan => "cyan",
        Sky => "sky",
        Blue => "blue",
        Indigo => "indigo",
        Violet => "violet",
        Purple => "purple",
        Fuchsia => "fuchsia",
        Pink => "pink",
        Rose => "rose",
    }
}

crate::open_enum! {
    /// v1 RepositoryIdentityLocator.source (environment.ts:401).
    pub enum RepositoryLocatorSource => RepositoryLocatorSourceKnown {
        GitRemote => "git-remote",
    }
}

crate::open_enum! {
    /// v1 WorktreeSubmodules (environment.ts:68).
    pub enum WorktreeSubmodules => WorktreeSubmodulesKnown {
        Recursive => "recursive",
        TopLevel => "top-level",
        None => "none",
    }
}

/// v1 ProjectScript (project.ts:35-50). Optional fields are absent when unset; v1 refuses null.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectScript {
    pub id: ProjectText,
    pub name: ProjectText,
    pub command: ProjectText,
    pub icon: ProjectScriptIcon,
    pub run_on_worktree_create: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub run_on_settle: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub stop_on_settle: Option<bool>,
    /// Runs when a thread's run completes; GOAT records its exit code beside the reported tests.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub run_as_check: Option<bool>,
    /// Lets the check also run for threads in the shared checkout.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub check_in_shared_checkout: Option<bool>,
    #[serde(
        rename = "async",
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(rename = "async", optional)]
    #[schemars(rename = "async", with = "bool")]
    pub run_async: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProjectText")]
    pub preview_url: Option<ProjectText>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub auto_open_preview: Option<bool>,
}

/// v1 RepositoryIdentityLocator (environment.ts:400-404).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryIdentityLocator {
    pub source: RepositoryLocatorSource,
    pub remote_name: ProjectText,
    pub remote_url: ProjectText,
}

/// v1 RepositoryOrigin (environment.ts:407-411).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryOrigin {
    pub canonical_key: ProjectText,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProjectText")]
    pub remote_url: Option<ProjectText>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProjectText")]
    pub display_name: Option<ProjectText>,
}

/// v1 RepositoryIdentity (environment.ts:414-425). The sidebar groups projects by
/// `origin.canonicalKey ?? canonicalKey` (v1 repositoryGroupingKeyOf, environment.ts:428-430).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryIdentity {
    pub canonical_key: ProjectText,
    pub locator: RepositoryIdentityLocator,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProjectText")]
    pub web_url: Option<ProjectText>,
    /// Work tree root, or the git dir for a bare repository.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProjectText")]
    pub root_path: Option<ProjectText>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProjectText")]
    pub display_name: Option<ProjectText>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "SourceControlProviderKind")]
    pub provider: Option<SourceControlProviderKind>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProjectText")]
    pub owner: Option<ProjectText>,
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
    #[schemars(with = "RepositoryOrigin")]
    pub origin: Option<RepositoryOrigin>,
}

impl RepositoryIdentity {
    /// The key the sidebar groups projects by across machines: `origin.canonicalKey ?? canonicalKey`
    /// (v1 `repositoryGroupingKeyOf`, environment.ts:428-430 @ 916b5ccc1b2).
    pub fn grouping_key(&self) -> &str {
        self.origin
            .as_ref()
            .map_or(self.canonical_key.as_str(), |origin| {
                origin.canonical_key.as_str()
            })
    }
}

/// v1 Project (project.ts:158-175). Fields v1 marks `optional(NullOr(..))` read absent or null and are
/// written absent when unset; `defaultModelSelection` and `deletedAt` are always written (null when unset).
/// Timestamps are RFC 3339 UTC. The host drops a deleted project 30 days after `deletedAt` (PRD).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: ProjectId,
    pub title: ProjectText,
    /// Set once someone renames the project (v1 `OrchestrationProjectShell.hasCustomTitle`,
    /// orchestrationProject.ts:11-13): a folder-default title can equal the repository name, so
    /// grouped labels need this to tell a chosen name apart. The host sets it on a title update and
    /// keeps it once set (v1 ProjectStore.ts:189-194, 262).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub has_custom_title: Option<bool>,
    pub workspace_root: ProjectText,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub repository_identity: Option<RepositoryIdentity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub favicon_path: Option<ProjectText>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub project_icon: Option<ProjectIcon>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<ModelSelection>")]
    pub default_model_selection: Option<ModelSelection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub default_thread_env_mode: Option<ThreadEnvMode>,
    /// Opt-in: background sync performs network I/O and may move the checkout.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub auto_pull: Option<bool>,
    /// Absent on older projects means repository actions are enabled.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub repository_actions_enabled: Option<bool>,
    pub scripts: Vec<ProjectScript>,
    /// The folders of a multi-repo task folder (P15-PR5); absent for a single-folder project.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<crate::TaskFolderMember>>")]
    pub member_roots: Vec<crate::TaskFolderMember>,
    /// Secrets the project's processes get on the machine that runs them (references only).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::ProjectSecrets")]
    pub secrets: Option<crate::ProjectSecrets>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub pinned_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub archived_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub deleted_at: Option<String>,
}

/// The host's `projects.json` (PRD part5/projects.md section 2: one file, written to a temporary file and
/// renamed, like card.json). `version` is [PROJECTS_FILE_VERSION].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectsFile {
    /// Always [PROJECTS_FILE_VERSION]; any other value is refused, so a build never rewrites a
    /// newer file it cannot fully read.
    #[serde(with = "projects_file_version")]
    #[ts(type = "1")]
    #[schemars(with = "u32", extend("const" = 1))]
    pub version: u32,
    pub projects: Vec<Project>,
    /// Receipts of keyed project calls ([ProjectReceipt]); omitted when empty.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "bounded_receipts",
        serialize_with = "serialize_bounded_receipts"
    )]
    #[ts(optional, as = "Option<Vec<ProjectReceipt>>")]
    #[schemars(length(max = 200))]
    pub receipts: Vec<ProjectReceipt>,
}
