//! Projects, lifted from GOAT v1 at 916b5ccc1b2 (goat-si/goat): `packages/contracts/src/project.ts` (Project,
//! ProjectScript, project icons), `goatProjectFile.ts` (goat.json) and `environment.ts:400-426`
//! (RepositoryIdentity). Field names are v1's (PRD part5/projects.md section 2: "the same, down to the
//! field names"). The host keeps every project in one `projects.json` ([ProjectsFile]); `goat.json` is
//! the checked-in file a repository may carry ([GoatProjectFile]).
//!
//! Persisted string enums are open (`Unknown(raw)`, step 3h-1). A project icon of a kind this build does not
//! know is kept as written ([ProjectIcon::Unknown]); v1 reads it as no icon.

use std::sync::LazyLock;

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, de};
use serde_json::{Map, Value};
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

/// A project icon this build knows (v1 ProjectIconOverride, project.ts:88-113).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum KnownProjectIcon {
    Lucide {
        name: ProjectLucideIconName,
        color: ProjectIconColor,
    },
    Emoji {
        emoji: ProjectEmoji,
    },
    Monogram {
        text: ProjectMonogramText,
        color: ProjectIconColor,
    },
}

impl<'de> Deserialize<'de> for KnownProjectIcon {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(tag = "kind", rename_all = "camelCase")]
        enum Raw {
            Lucide {
                name: ProjectLucideIconName,
                color: ProjectIconColor,
            },
            Emoji {
                emoji: ProjectEmoji,
            },
            Monogram {
                text: ProjectMonogramText,
                color: ProjectIconColor,
            },
        }
        let raw = Raw::deserialize(d).map_err(|_| de::Error::custom("invalid project icon"))?;
        Ok(match raw {
            Raw::Lucide { name, color } => Self::Lucide { name, color },
            Raw::Emoji { emoji } => Self::Emoji { emoji },
            Raw::Monogram { text, color } => Self::Monogram { text, color },
        })
    }
}

const KNOWN_ICON_KINDS: [&str; 3] = ["lucide", "emoji", "monogram"];

/// An icon object whose `kind` is not one of [KNOWN_ICON_KINDS], kept as written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct UnknownProjectIcon(pub Map<String, Value>);

impl UnknownProjectIcon {
    pub fn kind(&self) -> &str {
        self.0
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or_default()
    }
}

impl ts_rs::TS for UnknownProjectIcon {
    type WithoutGenerics = Self;
    type OptionInnerType = Self;
    fn name(cfg: &ts_rs::Config) -> String {
        <Self as ts_rs::TS>::inline(cfg)
    }
    fn inline(_: &ts_rs::Config) -> String {
        "{ kind: string, [key: string]: unknown }".to_owned()
    }
    fn decl(cfg: &ts_rs::Config) -> String {
        format!(
            "type UnknownProjectIcon = {};",
            <Self as ts_rs::TS>::inline(cfg)
        )
    }
    fn decl_concrete(cfg: &ts_rs::Config) -> String {
        <Self as ts_rs::TS>::decl(cfg)
    }
}

impl JsonSchema for UnknownProjectIcon {
    fn inline_schema() -> bool {
        true
    }
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "UnknownProjectIcon".into()
    }
    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "object",
            "required": ["kind"],
            "properties": {"kind": {"type": "string", "not": {"enum": KNOWN_ICON_KINDS}}},
        })
    }
}

/// v1 ReceivedProjectIcon (project.ts:115-156): a known icon, or one from a newer build. A legacy
/// lucide icon carrying `monogramText` (or `monogram`) reads as a monogram with that text and color
/// (v1 fromLegacyMonogram, project.ts:127-133).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(untagged)]
pub enum ProjectIcon {
    Known(KnownProjectIcon),
    Unknown(UnknownProjectIcon),
}

/// The reader's input: the three known kinds (lucide may carry the legacy `monogramText` or
/// `monogram`, each a [ProjectMonogramText]) or an object of another kind.
impl JsonSchema for ProjectIcon {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "ProjectIcon".into()
    }
    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let name = generator.subschema_for::<ProjectLucideIconName>();
        let color = generator.subschema_for::<ProjectIconColor>();
        let emoji = generator.subschema_for::<ProjectEmoji>();
        let text = generator.subschema_for::<ProjectMonogramText>();
        let unknown = generator.subschema_for::<UnknownProjectIcon>();
        schemars::json_schema!({
            "anyOf": [
                {
                    "type": "object",
                    "required": ["kind", "name", "color"],
                    "properties": {
                        "kind": {"type": "string", "const": "lucide"},
                        "name": name,
                        "color": color,
                        "monogramText": text,
                        "monogram": text,
                    },
                },
                {
                    "type": "object",
                    "required": ["kind", "emoji"],
                    "properties": {"kind": {"type": "string", "const": "emoji"}, "emoji": emoji},
                },
                {
                    "type": "object",
                    "required": ["kind", "text", "color"],
                    "properties": {
                        "kind": {"type": "string", "const": "monogram"},
                        "text": text,
                        "color": color,
                    },
                },
                unknown,
            ]
        })
    }
}

impl<'de> Deserialize<'de> for ProjectIcon {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut map = Map::<String, Value>::deserialize(deserializer)?;
        let kind = match map.get("kind") {
            Some(Value::String(kind)) => kind.clone(),
            _ => return Err(de::Error::custom("project icon needs a string kind")),
        };
        if !KNOWN_ICON_KINDS.contains(&kind.as_str()) {
            return Ok(Self::Unknown(UnknownProjectIcon(map)));
        }
        if kind == "lucide" {
            let monogram_text = map.remove("monogramText");
            let monogram = map.remove("monogram");
            let parse = |v: Option<Value>| -> Result<Option<ProjectMonogramText>, D::Error> {
                v.map(|v| ProjectMonogramText::deserialize(v).map_err(de::Error::custom))
                    .transpose()
            };
            let (monogram_text, monogram) = (parse(monogram_text)?, parse(monogram)?);
            let icon =
                KnownProjectIcon::deserialize(Value::Object(map)).map_err(de::Error::custom)?;
            if let (KnownProjectIcon::Lucide { color, .. }, Some(text)) =
                (&icon, monogram_text.or(monogram))
            {
                return Ok(Self::Known(KnownProjectIcon::Monogram {
                    text,
                    color: color.clone(),
                }));
            }
            return Ok(Self::Known(icon));
        }
        KnownProjectIcon::deserialize(Value::Object(map))
            .map(Self::Known)
            .map_err(de::Error::custom)
    }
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

crate::open_enum! {
    /// The keyed tool a receipt records (v1 `commandType`, ProjectService.ts:276-355).
    pub enum ProjectReceiptTool => ProjectReceiptToolKnown {
        Create => "project.create",
        Update => "project.update",
        Delete => "project.delete",
    }
}

crate::open_enum! {
    /// Whether the recorded call took effect. A rejected call is replayed too, never re-planned
    /// (v1 ProjectService.ts:315-321, 336-354).
    pub enum ProjectReceiptStatus => ProjectReceiptStatusKnown {
        Accepted => "accepted",
        Rejected => "rejected",
    }
}

/// Why a recorded call was rejected (v1 `ProjectMutationError` causes).
/// Tags are snake_case like every GOAT 2 persisted tag; v1 encoded them as ProjectWorkspaceConflictError / ProjectCommandMissingProjectError / ProjectCommandInvariantError (ProjectService.ts:338-350).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum KnownProjectReceiptError {
    /// Another project already holds this workspace.
    WorkspaceConflict {
        workspace_root: ProjectText,
        conflicting_project_id: ProjectId,
    },
    MissingProject,
    Invariant {
        detail: String,
    },
}

const KNOWN_RECEIPT_ERRORS: [&str; 3] = ["workspace_conflict", "missing_project", "invariant"];

/// A rejection of a type this build does not know, kept as written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct UnknownProjectReceiptError(pub Map<String, Value>);

impl ts_rs::TS for UnknownProjectReceiptError {
    type WithoutGenerics = Self;
    type OptionInnerType = Self;
    fn name(cfg: &ts_rs::Config) -> String {
        <Self as ts_rs::TS>::inline(cfg)
    }
    fn inline(_: &ts_rs::Config) -> String {
        "{ type: string, [key: string]: unknown }".to_owned()
    }
    fn decl(cfg: &ts_rs::Config) -> String {
        format!(
            "type UnknownProjectReceiptError = {};",
            <Self as ts_rs::TS>::inline(cfg)
        )
    }
    fn decl_concrete(cfg: &ts_rs::Config) -> String {
        <Self as ts_rs::TS>::decl(cfg)
    }
}

impl JsonSchema for UnknownProjectReceiptError {
    fn inline_schema() -> bool {
        true
    }
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "UnknownProjectReceiptError".into()
    }
    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "object",
            "required": ["type"],
            "properties": {"type": {"type": "string", "not": {"enum": KNOWN_RECEIPT_ERRORS}}},
        })
    }
}

/// A recorded rejection: a known cause, or one from a newer build kept as written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(untagged)]
pub enum ProjectReceiptError {
    Known(KnownProjectReceiptError),
    Unknown(UnknownProjectReceiptError),
}

impl<'de> Deserialize<'de> for ProjectReceiptError {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let map = Map::<String, Value>::deserialize(deserializer)?;
        match map.get("type") {
            Some(Value::String(t)) if KNOWN_RECEIPT_ERRORS.contains(&t.as_str()) => {
                KnownProjectReceiptError::deserialize(Value::Object(map))
                    .map(Self::Known)
                    .map_err(de::Error::custom)
            }
            Some(Value::String(_)) => Ok(Self::Unknown(UnknownProjectReceiptError(map))),
            _ => Err(de::Error::custom("a receipt error needs a string type")),
        }
    }
}

/// A keyed call receipt, atomically persisted with its effect. A retry with the same key,
/// tool, project ID and args digest returns the stored result or rejection; any difference is
/// refused. The host prunes receipts after 24 hours and on each write to at most 200.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(extend("allOf" = [
    {"if": {"properties": {"status": {"const": "accepted"}}}, "then": {"required": ["result"]}},
    {"if": {"properties": {"status": {"const": "rejected"}}}, "then": {"required": ["error"], "not": {"required": ["result"]}}}
]))]
pub struct ProjectReceipt {
    pub client_request_id: crate::project_ops::KeyedClientRequestId,
    pub tool: ProjectReceiptTool,
    pub project_id: ProjectId,
    /// Lowercase SHA-256 of canonical normalized arguments with clientRequestId removed.
    #[serde(
        deserialize_with = "digest_string",
        serialize_with = "serialize_digest"
    )]
    #[schemars(regex(pattern = "^[0-9a-f]{64}$"))]
    pub args_digest: String,
    /// RFC 3339 UTC.
    pub at: String,
    pub status: ProjectReceiptStatus,
    /// Success as first returned. Rejected calls must not carry a result.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProjectReceiptResult")]
    pub result: Option<ProjectReceiptResult>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProjectReceiptError")]
    pub error: Option<ProjectReceiptError>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UncheckedProjectReceipt {
    client_request_id: crate::project_ops::KeyedClientRequestId,
    tool: ProjectReceiptTool,
    project_id: ProjectId,
    #[serde(deserialize_with = "digest_string")]
    args_digest: String,
    at: String,
    status: ProjectReceiptStatus,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    result: Option<ProjectReceiptResult>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    error: Option<ProjectReceiptError>,
}
impl TryFrom<UncheckedProjectReceipt> for ProjectReceipt {
    type Error = &'static str;
    fn try_from(r: UncheckedProjectReceipt) -> Result<Self, Self::Error> {
        if (r.status == ProjectReceiptStatus::Accepted && r.result.is_none())
            || (r.status == ProjectReceiptStatus::Rejected
                && (r.result.is_some() || r.error.is_none()))
        {
            return Err("invalid receipt result for status");
        }
        Ok(Self {
            client_request_id: r.client_request_id,
            tool: r.tool,
            project_id: r.project_id,
            args_digest: r.args_digest,
            at: r.at,
            status: r.status,
            result: r.result,
            error: r.error,
        })
    }
}

impl<'de> Deserialize<'de> for ProjectReceipt {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        UncheckedProjectReceipt::deserialize(d)?
            .try_into()
            .map_err(de::Error::custom)
    }
}

/// Create, update and delete return a project; create may include commitError.
pub type ProjectReceiptResult = crate::project_ops::ProjectCreateResult;

fn digest_string<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    if s.len() != 64
        || !s
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(de::Error::custom(
            "argsDigest must be 64 lowercase hex characters",
        ));
    }
    Ok(s)
}

fn serialize_digest<S: serde::Serializer>(s: &str, serializer: S) -> Result<S::Ok, S::Error> {
    if s.len() != 64
        || !s
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(serde::ser::Error::custom(
            "argsDigest must be 64 lowercase hex characters",
        ));
    }
    serializer.serialize_str(s)
}

/// At most this many receipts in `projects.json`.
pub const PROJECT_RECEIPTS_MAX: usize = 200;

fn bounded_receipts<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<ProjectReceipt>, D::Error> {
    let items = Vec::<ProjectReceipt>::deserialize(d)?;
    if items.len() > PROJECT_RECEIPTS_MAX {
        return Err(de::Error::custom(format!(
            "at most {PROJECT_RECEIPTS_MAX} receipts"
        )));
    }
    for item in &items {
        if (item.status == ProjectReceiptStatus::Accepted && item.result.is_none())
            || (item.status == ProjectReceiptStatus::Rejected
                && (item.result.is_some() || item.error.is_none()))
        {
            return Err(de::Error::custom("invalid receipt result for status"));
        }
    }
    Ok(items)
}

fn serialize_bounded_receipts<S: serde::Serializer>(
    items: &[ProjectReceipt],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    if items.len() > PROJECT_RECEIPTS_MAX {
        return Err(serde::ser::Error::custom("at most 200 receipts"));
    }
    for item in items {
        if (item.status == ProjectReceiptStatus::Accepted && item.result.is_none())
            || (item.status == ProjectReceiptStatus::Rejected
                && (item.result.is_some() || item.error.is_none()))
        {
            return Err(serde::ser::Error::custom(
                "invalid receipt result for status",
            ));
        }
    }
    items.serialize(serializer)
}

mod projects_file_version {
    use serde::{Deserialize, Deserializer, Serializer, de, ser};
    pub fn serialize<S: Serializer>(v: &u32, s: S) -> Result<S::Ok, S::Error> {
        if *v != super::PROJECTS_FILE_VERSION {
            return Err(ser::Error::custom("unsupported projects.json version"));
        }
        s.serialize_u32(*v)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
        let v = u32::deserialize(d)?;
        if v != super::PROJECTS_FILE_VERSION {
            return Err(de::Error::custom(format!(
                "unsupported projects.json version {v}"
            )));
        }
        Ok(v)
    }
}

/// v1 GoatProjectFileScript (goatProjectFile.ts:25-87). Every field but name and command may be
/// absent; v1 refuses null.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GoatProjectFileScript {
    pub name: ProjectText,
    pub command: ProjectText,
    /// Defaults to play.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProjectScriptIcon")]
    pub icon: Option<ProjectScriptIcon>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub run_on_worktree_create: Option<bool>,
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
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub run_as_check: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub check_in_shared_checkout: Option<bool>,
    /// Only for runOnWorktreeCreate scripts; v1 default true.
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

fn bounded_vec<'de, D, T, const MAX: usize>(d: D) -> Result<Option<Vec<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    let items = Vec::<T>::deserialize(d)?;
    if items.len() > MAX {
        return Err(de::Error::custom(format!("at most {MAX} entries")));
    }
    Ok(Some(items))
}

/// What `worktree.agentRules` accepts on disk: one rule or a list of rules.
#[derive(Deserialize, JsonSchema)]
#[serde(untagged)]
enum GoatProjectFileAgentRulesInput {
    One(String),
    Many(Vec<String>),
}

/// Clamps and sanitizes `worktree.agentRules` (see [GoatProjectFileWorktree::agent_rules]).
pub fn sanitize_agent_rules<I: IntoIterator<Item = String>>(rules: I) -> Vec<String> {
    let mut kept = Vec::new();
    let mut total = 0;
    for rule in rules {
        if kept.len() == GOAT_PROJECT_FILE_MAX_AGENT_RULES
            || total == GOAT_PROJECT_FILE_AGENT_RULES_MAX_TOTAL_CHARS
        {
            break;
        }
        let one_line = rule
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect::<String>();
        let words = one_line.split_whitespace().collect::<Vec<_>>().join(" ");
        let room = GOAT_PROJECT_FILE_AGENT_RULE_MAX_CHARS
            .min(GOAT_PROJECT_FILE_AGENT_RULES_MAX_TOTAL_CHARS - total);
        let cut = words.chars().take(room).collect::<String>();
        let cut = cut.trim_end();
        if cut.is_empty() {
            continue;
        }
        total += cut.chars().count();
        kept.push(cut.to_owned());
    }
    kept
}

fn agent_rules<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Vec<String>>, D::Error> {
    let rules = match GoatProjectFileAgentRulesInput::deserialize(d)
        .map_err(|_| de::Error::custom("agentRules must be a string or a list of strings"))?
    {
        GoatProjectFileAgentRulesInput::One(rule) => vec![rule],
        GoatProjectFileAgentRulesInput::Many(rules) => rules,
    };
    Ok(Some(sanitize_agent_rules(rules)))
}

/// `worktree` in `goat.json`: settings for this repository's GOAT-managed worktrees. Unknown keys
/// are ignored.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GoatProjectFileWorktree {
    /// Rules GOAT adds to the instructions of every agent working in one of this repository's
    /// managed worktrees, after its built-in worktree rules: one string or a list. Each rule becomes
    /// one line (control characters and runs of whitespace become one space) and keeps at most 400
    /// characters; at most 16 rules and 2,000 characters in total are kept, the rest is dropped.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "agent_rules"
    )]
    #[ts(optional, type = "string | Array<string>")]
    #[schemars(with = "GoatProjectFileAgentRulesInput")]
    pub agent_rules: Option<Vec<String>>,
}

/// v1 GoatProjectFile (goatProjectFile.ts:90-141): `goat.json` at the repository root. Read when a
/// thread of that project starts (PRD). Unknown keys are ignored, as in v1.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GoatProjectFile {
    /// Usually [GOAT_PROJECT_FILE_SCHEMA_URL].
    #[serde(
        rename = "$schema",
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(rename = "$schema", optional)]
    #[schemars(rename = "$schema", with = "String")]
    pub schema: Option<String>,
    /// Workspace-relative path to the project icon.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "GoatProjectFilePath")]
    pub icon_path: Option<GoatProjectFilePath>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ThreadEnvMode")]
    pub default_thread_env_mode: Option<ThreadEnvMode>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "WorktreeSubmodules")]
    pub worktree_submodules: Option<WorktreeSubmodules>,
    /// Repository-relative directories new worktrees leave out (sparse checkout).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "bounded_vec::<_, _, GOAT_PROJECT_FILE_MAX_SPARSE_EXCLUDE>"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<GoatProjectFilePath>", length(max = 32))]
    pub worktree_sparse_exclude: Option<Vec<GoatProjectFilePath>>,
    /// Repository-relative directories symlinked from the project checkout into new worktrees.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "bounded_vec::<_, _, GOAT_PROJECT_FILE_MAX_SYMLINK_DIRECTORIES>"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<GoatProjectFilePath>", length(max = 32))]
    pub symlink_directories: Option<Vec<GoatProjectFilePath>>,
    /// Repository-relative build output paths recognized as regenerable artifacts.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "bounded_vec::<_, _, GOAT_PROJECT_FILE_MAX_BUILD_OUTPUTS>"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<GoatProjectFilePath>", length(max = 32))]
    pub build_outputs: Option<Vec<GoatProjectFilePath>>,
    /// Settings for this repository's GOAT-managed worktrees.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "GoatProjectFileWorktree")]
    pub worktree: Option<GoatProjectFileWorktree>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "bounded_vec::<_, _, GOAT_PROJECT_FILE_MAX_SCRIPTS>"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<GoatProjectFileScript>", length(max = 50))]
    pub scripts: Option<Vec<GoatProjectFileScript>>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn goat_project_file_parses_symlink_directories_and_build_outputs() {
        let raw = json!({
            "symlinkDirectories": [" .cache/assets ", "vendor/bundle"],
            "buildOutputs": ["out", "packages/app/.next"]
        });
        let parsed: GoatProjectFile = serde_json::from_value(raw).expect("valid goat.json");
        let symlinks: Vec<&str> = parsed
            .symlink_directories
            .as_ref()
            .expect("symlinkDirectories")
            .iter()
            .map(GoatProjectFilePath::as_str)
            .collect();
        let outputs: Vec<&str> = parsed
            .build_outputs
            .as_ref()
            .expect("buildOutputs")
            .iter()
            .map(GoatProjectFilePath::as_str)
            .collect();
        assert_eq!(symlinks, vec![".cache/assets", "vendor/bundle"]);
        assert_eq!(outputs, vec!["out", "packages/app/.next"]);

        let roundtripped = serde_json::to_value(&parsed).expect("serialize");
        assert_eq!(
            roundtripped,
            json!({
                "symlinkDirectories": [".cache/assets", "vendor/bundle"],
                "buildOutputs": ["out", "packages/app/.next"]
            })
        );
    }

    #[test]
    fn goat_project_file_rejects_invalid_and_over_cap_symlink_directories_and_build_outputs() {
        // Null is refused (absent-only fields).
        assert!(
            serde_json::from_value::<GoatProjectFile>(json!({ "symlinkDirectories": null }))
                .is_err()
        );
        assert!(
            serde_json::from_value::<GoatProjectFile>(json!({ "buildOutputs": null })).is_err()
        );

        // Blank path entry is refused.
        assert!(
            serde_json::from_value::<GoatProjectFile>(json!({ "symlinkDirectories": ["   "] }))
                .is_err()
        );
        assert!(
            serde_json::from_value::<GoatProjectFile>(json!({ "buildOutputs": [""] })).is_err()
        );

        // Over-cap (> 32 entries) is refused.
        let too_many_symlinks: Vec<String> = (0..=GOAT_PROJECT_FILE_MAX_SYMLINK_DIRECTORIES)
            .map(|i| format!("dir-{i}"))
            .collect();
        assert!(
            serde_json::from_value::<GoatProjectFile>(json!({
                "symlinkDirectories": too_many_symlinks
            }))
            .is_err()
        );

        let too_many_outputs: Vec<String> = (0..=GOAT_PROJECT_FILE_MAX_BUILD_OUTPUTS)
            .map(|i| format!("out-{i}"))
            .collect();
        assert!(
            serde_json::from_value::<GoatProjectFile>(json!({
                "buildOutputs": too_many_outputs
            }))
            .is_err()
        );

        // Over-long path (> 512 UTF-16 units) is refused.
        let too_long = "a".repeat(GOAT_PROJECT_FILE_PATH_MAX_UTF16 + 1);
        assert!(
            serde_json::from_value::<GoatProjectFile>(json!({ "symlinkDirectories": [too_long] }))
                .is_err()
        );
    }

    fn agent_rules_of(raw: Value) -> Option<Vec<String>> {
        serde_json::from_value::<GoatProjectFile>(raw)
            .expect("valid goat.json")
            .worktree
            .and_then(|w| w.agent_rules)
    }

    #[test]
    fn goat_project_file_reads_worktree_agent_rules_as_string_or_list() {
        assert_eq!(agent_rules_of(json!({})), None);
        assert_eq!(agent_rules_of(json!({ "worktree": {} })), None);
        assert_eq!(
            agent_rules_of(
                json!({ "worktree": { "agentRules": "  Run cargo test -p one crate.\n" } })
            ),
            Some(vec!["Run cargo test -p one crate.".to_owned()])
        );
        assert_eq!(
            agent_rules_of(json!({ "worktree": { "agentRules": [
                "Use pnpm,\n\tnever npm.", "   ", "Keep\u{0007}target/ small", "", "Ask first"
            ], "unknown": 1 } })),
            Some(vec![
                "Use pnpm, never npm.".to_owned(),
                "Keep target/ small".to_owned(),
                "Ask first".to_owned()
            ])
        );
        let parsed: GoatProjectFile =
            serde_json::from_value(json!({ "worktree": { "agentRules": "One" } })).unwrap();
        assert_eq!(
            serde_json::to_value(&parsed).unwrap(),
            json!({ "worktree": { "agentRules": ["One"] } })
        );
    }

    #[test]
    fn goat_project_file_clamps_oversized_worktree_agent_rules() {
        // One rule over the per-rule limit is cut at it (characters, not bytes).
        let long = "é".repeat(GOAT_PROJECT_FILE_AGENT_RULE_MAX_CHARS + 50);
        let rules = agent_rules_of(json!({ "worktree": { "agentRules": long } })).unwrap();
        assert_eq!(
            rules[0].chars().count(),
            GOAT_PROJECT_FILE_AGENT_RULE_MAX_CHARS
        );

        // More rules than the limit: the first ones are kept.
        let many: Vec<String> = (0..40).map(|i| format!("rule {i}")).collect();
        let rules = agent_rules_of(json!({ "worktree": { "agentRules": many } })).unwrap();
        assert_eq!(rules.len(), GOAT_PROJECT_FILE_MAX_AGENT_RULES);
        assert_eq!(rules[0], "rule 0");

        // The total is bounded: the rule crossing it is cut, later ones dropped.
        let big: Vec<String> = (0..8)
            .map(|_| "x".repeat(GOAT_PROJECT_FILE_AGENT_RULE_MAX_CHARS))
            .collect();
        let rules = agent_rules_of(json!({ "worktree": { "agentRules": big } })).unwrap();
        let total: usize = rules.iter().map(|r| r.chars().count()).sum();
        assert_eq!(total, GOAT_PROJECT_FILE_AGENT_RULES_MAX_TOTAL_CHARS);
        assert_eq!(
            rules.len(),
            GOAT_PROJECT_FILE_AGENT_RULES_MAX_TOTAL_CHARS / GOAT_PROJECT_FILE_AGENT_RULE_MAX_CHARS
        );

        // The other settings of an oversized file still load.
        let parsed: GoatProjectFile = serde_json::from_value(json!({
            "worktreeSubmodules": "none",
            "worktree": { "agentRules": vec!["y".repeat(10_000); 100] }
        }))
        .unwrap();
        assert!(parsed.worktree_submodules.is_some());
    }

    #[test]
    fn goat_project_file_refuses_mistyped_worktree_agent_rules() {
        for raw in [
            json!({ "worktree": null }),
            json!({ "worktree": "rules" }),
            json!({ "worktree": { "agentRules": null } }),
            json!({ "worktree": { "agentRules": 3 } }),
            json!({ "worktree": { "agentRules": ["ok", 3] } }),
        ] {
            assert!(
                serde_json::from_value::<GoatProjectFile>(raw.clone()).is_err(),
                "{raw}"
            );
        }
    }
}
