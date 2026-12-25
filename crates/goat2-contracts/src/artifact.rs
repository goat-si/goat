//! Durable artifacts (GOAT Artifacts P1-A): the records of the private local artifact store under
//! `<dataDir>/artifacts/`. Design: `docs/design/artifacts-p1a.md`; PRD `prd-src/artifacts/` (P1-A).
//!
//! GOAT 1 has no durable artifact store (its `html.render` pages are thread blobs and
//! `ChannelBotArtifacts.ts` reads bot folders), so these types are new. Lane AT's transfer names
//! (`artifact.pull` / `artifact.push`, `ArtifactOpen`...) live outside this module.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::ThreadId;

/// The socket capability of a host whose artifact store is open (`host_status.artifacts` on the UI
/// socket): it serves `subscribe_artifacts` / `artifact_updated` (GOAT Artifacts P1-B).
pub const ARTIFACTS_CAPABILITY: &str = "artifacts/1";

/// Schema marker of the artifact store (`artifacts.sqlite` `user_version`). Forward-only.
/// 1: P1-A tables; 2: `artifacts.origin` (P1-B); 3: `blobs.unreferenced_at_ms` (P1-C GC grace);
/// 4: `artifacts.starred`; 5: the library columns, indexes, totals and content search.
pub const ARTIFACT_SCHEMA_VERSION: u32 = 5;

const KIB: u64 = 1024;
const MIB: u64 = 1024 * KIB;

/// Largest uncompressed UTF-8 text of one version, in bytes.
pub const ARTIFACT_MAX_TEXT_BYTES: u64 = MIB;
/// Most uncompressed bytes a streaming zstd decode of one blob may produce.
pub const ARTIFACT_MAX_DECODE_BYTES: u64 = 25 * MIB;
/// Most artifacts one host keeps.
pub const ARTIFACT_MAX_ARTIFACTS: u64 = 100_000;
/// Versions per artifact that are neither pinned nor held; older ones are pruned.
pub const ARTIFACT_MAX_ROLLING_VERSIONS: u32 = 50;
/// Pinned versions per artifact; the next pin is refused.
pub const ARTIFACT_MAX_PINNED_VERSIONS: u32 = 25;
/// Logical quota (compressed stored blob bytes, deduplicated, plus reservations), in GiB, unless a
/// person sets another one ([crate::HostSettings::artifact_storage_limit_gib]).
pub const ARTIFACT_DEFAULT_STORAGE_LIMIT_GIB: u32 = 10;
/// Largest storage limit a person can set, in GiB.
pub const ARTIFACT_MAX_STORAGE_LIMIT_GIB: u32 = 1024;
/// The default quota in bytes: a write past it is refused.
pub const ARTIFACT_HARD_STORED_BYTES: u64 =
    artifact_limit_bytes(ARTIFACT_DEFAULT_STORAGE_LIMIT_GIB);
/// The default soft warning.
pub const ARTIFACT_SOFT_STORED_BYTES: u64 = artifact_soft_limit(ARTIFACT_HARD_STORED_BYTES);

/// A storage limit in bytes.
pub const fn artifact_limit_bytes(gib: u32) -> u64 {
    gib as u64 * 1024 * MIB
}

/// Where the warning for a hard limit starts: 80% of it.
pub const fn artifact_soft_limit(hard_bytes: u64) -> u64 {
    hard_bytes / 5 * 4
}
/// Free bytes the data volume must keep before a write.
pub const ARTIFACT_MIN_FREE_DISK_BYTES: u64 = 512 * MIB;
/// Concurrent writes per host.
pub const ARTIFACT_MAX_CONCURRENT_WRITES: u32 = 8;
/// Concurrent reads per host.
pub const ARTIFACT_MAX_CONCURRENT_READS: u32 = 16;
/// Longest title, in characters after trimming.
pub const ARTIFACT_MAX_TITLE_CHARS: usize = 200;
/// Longest `clientRequestId`.
pub const ARTIFACT_MAX_CLIENT_REQUEST_ID_LEN: usize = 128;
/// How long a `clientRequestId` is remembered, in milliseconds.
pub const ARTIFACT_REQUEST_RETENTION_MS: u64 = 24 * 60 * 60 * 1000;
/// Most remembered `clientRequestId`s; the least recently used go first.
pub const ARTIFACT_MAX_REQUEST_ENTRIES: u64 = 10_000;
/// How long a blob no version names any more stays on disk before GC may unlink it, in
/// milliseconds (P1-C). Inside the grace it still counts toward the quota and is a dedup target.
pub const ARTIFACT_BLOB_GC_GRACE_MS: u64 = 60 * 60 * 1000;
/// `window.goat.storage` (P1-C): largest value of one key, in UTF-8 bytes.
pub const ARTIFACT_KV_MAX_VALUE_BYTES: u64 = 256 * KIB;
/// Longest key, in UTF-8 bytes.
pub const ARTIFACT_KV_MAX_KEY_BYTES: u64 = 512;
/// Most keys one artifact keeps.
pub const ARTIFACT_KV_MAX_KEYS: u64 = 1_000;
/// Most bytes (keys plus values, UTF-8) one artifact keeps.
pub const ARTIFACT_KV_MAX_TOTAL_BYTES: u64 = 10 * MIB;
/// Most writes (set, delete) per artifact per minute.
pub const ARTIFACT_KV_MAX_WRITES_PER_MINUTE: u32 = 30;

/// `artifact_query`: default and largest page.
pub const ARTIFACT_LIBRARY_DEFAULT_LIMIT: u32 = 40;
pub const ARTIFACT_LIBRARY_MAX_LIMIT: u32 = 60;
/// Most versions one `artifact_previews` asks for.
pub const ARTIFACT_PREVIEWS_MAX: usize = 40;
/// Longest summary of one version, in UTF-8 bytes.
pub const ARTIFACT_PREVIEW_MAX_BYTES: usize = 2 * 1024;

macro_rules! artifact_id {
    ($(#[$meta:meta])* $name:ident, $prefix:literal) => {
        $(#[$meta])*
        #[derive(
            Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, TS, JsonSchema,
        )]
        pub struct $name(pub String);

        impl $name {
            /// The id prefix (`<prefix><32 lowercase hex>`).
            pub const PREFIX: &'static str = $prefix;

            pub fn new(value: impl Into<String>) -> Self {
                Self(value.into())
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }

            /// Whether this is a well-formed id: the prefix and 32 lowercase hex digits.
            pub fn is_well_formed(&self) -> bool {
                self.0.strip_prefix($prefix).is_some_and(|hex| {
                    hex.len() == 32 && hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                })
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

artifact_id!(
    /// A durable artifact (`art_<32 hex>`); stable across versions.
    ArtifactId,
    "art_"
);
artifact_id!(
    /// One immutable version of an artifact (`artv_<32 hex>`).
    ArtifactVersionId,
    "artv_"
);

crate::open_enum! {
    /// What an artifact's text is (P1: HTML-first text kinds; `react` comes later).
    pub enum ArtifactKind => ArtifactKindKnown {
        Html => "html",
        Markdown => "markdown",
        Svg => "svg",
        Mermaid => "mermaid",
        ChartJson => "chart_json",
        Code => "code",
    }
}

crate::open_enum! {
    /// Lifecycle state of an artifact. P1-A writes only `active`; later phases add values.
    pub enum ArtifactStatus => ArtifactStatusKnown {
        Active => "active",
    }
}

crate::open_enum! {
    /// How a version was made.
    pub enum ArtifactChange => ArtifactChangeKnown {
        Create => "create",
        Patch => "patch",
        Replace => "replace",
        Restore => "restore",
    }
}

crate::open_enum! {
    /// Where an artifact's text came from (P1-B provenance): written here (`local`), made from
    /// another artifact (`remixed`, later phases) or copied in from a file (`imported`,
    /// `artifact.promote`). `artifact.read` names it in its untrusted-content framing.
    #[derive(Default)]
    pub enum ArtifactOrigin => ArtifactOriginKnown {
        #[default]
        Local => "local",
        Remixed => "remixed",
        Imported => "imported",
    }
}

crate::open_enum! {
    /// Stable error codes of the artifact store (and later of the `artifact.*` tools).
    pub enum ArtifactErrorCode => ArtifactErrorCodeKnown {
        InvalidRequest => "invalid_request",
        NotFound => "not_found",
        VersionConflict => "version_conflict",
        PatchNotFound => "patch_not_found",
        PatchAmbiguous => "patch_ambiguous",
        IdempotencyConflict => "idempotency_conflict",
        TooLarge => "too_large",
        ArtifactLimitExceeded => "artifact_limit_exceeded",
        QuotaExceeded => "quota_exceeded",
        PinnedVersionLimitExceeded => "pinned_version_limit_exceeded",
        DiskSpaceLow => "disk_space_low",
        Busy => "busy",
        DecodeLimitExceeded => "decode_limit_exceeded",
        Corrupt => "corrupt",
        SchemaTooNew => "schema_too_new",
        Locked => "locked",
        IoError => "io_error",
        SqliteError => "sqlite_error",
    }
}

crate::open_enum! {
    /// What an artifact is for. A person's choice wins over an agent's, and an agent's over the rules.
    pub enum ArtifactPurpose => ArtifactPurposeKnown {
        Report => "report",
        Plan => "plan",
        Design => "design",
        Guide => "guide",
        App => "app",
        Visual => "visual",
        Code => "code",
        Other => "other",
    }
}

crate::open_enum! {
    /// Who set the purpose.
    pub enum ArtifactPurposeSource => ArtifactPurposeSourceKnown {
        Person => "person",
        Agent => "agent",
        Rule => "rule",
    }
}

crate::open_enum! {
    /// What made the artifact: a thread, a bot, or a person outside any thread.
    pub enum ArtifactSourceKind => ArtifactSourceKindKnown {
        Thread => "thread",
        Bot => "bot",
        Person => "person",
    }
}

crate::open_enum! {
    /// A view of the library. Only `archived` shows archived artifacts.
    pub enum ArtifactView => ArtifactViewKnown {
        All => "all",
        Opened => "opened",
        Starred => "starred",
        Archived => "archived",
    }
}

crate::open_enum! {
    /// Where a library search looks.
    pub enum ArtifactSearchIn => ArtifactSearchInKnown {
        Title => "title",
        Content => "content",
    }
}

crate::open_enum! {
    /// The order of a library page. `updated` is the view's own recency, newest first: when an
    /// artifact was last opened in `opened`, when it was archived in `archived`, and when it last
    /// changed in the other views. `created` is newest first and `title` goes from A to Z.
    pub enum ArtifactSort => ArtifactSortKnown {
        Updated => "updated",
        Created => "created",
        Title => "title",
    }
}

/// What an artifact may do when it runs. Every capability is off by default; P1-A never turns
/// one on (the bridges they gate arrive in later phases).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactCapabilities {
    #[serde(default)]
    pub ai: bool,
    #[serde(default)]
    pub storage: bool,
    #[serde(default)]
    pub offline_snapshot: bool,
    /// Kept for the wire; always `false`. The live links of an artifact come from `artifact_share`.
    #[serde(default)]
    pub share: bool,
}

/// A durable artifact: identity and metadata. Its text lives in its versions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactRecord {
    pub artifact_id: ArtifactId,
    pub title: String,
    pub kind: ArtifactKind,
    pub status: ArtifactStatus,
    /// The owning project, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub project_id: Option<String>,
    /// The thread that made it; cleared (not deleted) when that thread is deleted for good.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub thread_id: Option<ThreadId>,
    pub latest_version: u32,
    pub latest_version_id: ArtifactVersionId,
    #[serde(default)]
    pub capabilities: ArtifactCapabilities,
    /// Where its text came from; `local` for records written before P1-B.
    #[serde(default)]
    pub origin: ArtifactOrigin,
    /// The person's bookmark on the whole artifact (`artifact_set_starred`), apart from a version's
    /// retention pin. Omitted when false; a host before it never sends it.
    #[serde(default, skip_serializing_if = "crate::serde_util::is_false")]
    #[ts(as = "Option<bool>", optional)]
    pub starred: bool,
    /// How many versions the store keeps now, pinned and rolling (the delete confirmation names
    /// it). A host before it omits it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub version_count: Option<u32>,
    /// How many of the kept versions are pinned, so a list shows pins without one `artifact_get`
    /// per row. Omitted when none.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    #[ts(as = "Option<u32>", optional)]
    pub pinned_count: u32,
    /// What it is for (`artifact_set_purpose`). A host before the library omits it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub purpose: Option<ArtifactPurpose>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub purpose_source: Option<ArtifactPurposeSource>,
    /// What made it; omitted when that is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source_kind: Option<ArtifactSourceKind>,
    /// The thread or bot id of `sourceKind`; cleared when that thread is deleted for good.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source_id: Option<String>,
    /// When it was archived; omitted while it is not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(type = "number", optional)]
    pub archived_at_ms: Option<u64>,
    /// When a person last opened it (`artifact_mark_opened`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(type = "number", optional)]
    pub last_opened_at_ms: Option<u64>,
    #[ts(type = "number")]
    pub created_at_ms: u64,
    #[ts(type = "number")]
    pub updated_at_ms: u64,
}

fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

/// One immutable version of an artifact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactVersionRecord {
    pub artifact_id: ArtifactId,
    /// 1, 2, 3, ... per artifact.
    pub version: u32,
    pub version_id: ArtifactVersionId,
    /// SHA-256 (lowercase hex) of the raw UTF-8 text.
    pub content_sha256: String,
    /// Uncompressed UTF-8 bytes.
    #[ts(type = "number")]
    pub raw_bytes: u64,
    /// Compressed bytes of its blob (shared with other versions holding the same text).
    #[ts(type = "number")]
    pub stored_bytes: u64,
    pub pinned: bool,
    pub change: ArtifactChange,
    #[ts(type = "number")]
    pub created_at_ms: u64,
}

/// A pointer to an artifact, optionally to one version (none = the latest).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactReference {
    pub artifact_id: ArtifactId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub version: Option<u32>,
}

/// Route prefix of rendered artifact frames (P1-C): `/api/artifacts/render/{renderToken}/{slug}`.
pub const ARTIFACT_RENDER_ROUTE: &str = "/api/artifacts/render";
/// Route prefix of the storage bridge (P1-C): `POST /api/artifacts/storage/{op}`.
pub const ARTIFACT_STORAGE_ROUTE: &str = "/api/artifacts/storage";
/// Route prefix of the AI bridge (P3): `POST /api/artifacts/ai/{op}`.
pub const ARTIFACT_AI_ROUTE: &str = "/api/artifacts/ai";
/// How long a render URL and its bridge handle live, in milliseconds.
pub const ARTIFACT_RENDER_TTL_MS: u64 = 60 * 60 * 1000;

crate::open_enum! {
    /// The runtime a rendered artifact frame's parent runs in (P1-C). The host derives the frame's
    /// `frame-ancestors` from it: the exact shell origin for `desktop` and `web`, `'none'` for
    /// `mobile` (its WebView loads the frame top-level).
    pub enum ArtifactShellKind => ArtifactShellKindKnown {
        Desktop => "desktop",
        Web => "web",
        Mobile => "mobile",
    }
}

/// The shell asking to render an artifact (P1-C `artifact_render_open`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactRenderShell {
    pub kind: ArtifactShellKind,
    /// The shell's exact origin (`goat2://app`, `https://app.trygoat.ai`, ...); none for `mobile`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(min = 1, max = 256))]
    pub origin: Option<String>,
}

/// The bridges a shell asks for when it renders an artifact. A bridge is granted only when the
/// artifact declared the capability too (`ArtifactCapabilities`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactRenderCapabilities {
    /// `window.goat.storage` (per-artifact key-value storage through the shell).
    #[serde(default)]
    pub storage: bool,
    /// `window.goat.ai` (tool-free completions a person allowed, through the shell). Asked for only
    /// when `host_status.artifactAi` is set, and omitted when false: older hosts and clients refuse
    /// a field they do not know.
    #[serde(default, skip_serializing_if = "crate::serde_util::is_false")]
    #[ts(as = "Option<bool>", optional)]
    pub ai: bool,
}

/// The answer to `artifact_render_open`: a frame URL for one version and, when a bridge was
/// granted, the handle the shell (never the frame) presents for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactRender {
    /// `/api/artifacts/render/{renderToken}/index.html` on this host.
    pub render_url: String,
    /// Unix ms after which the URL and the handle stop working.
    #[ts(type = "number")]
    pub expires_at: u64,
    pub artifact_id: ArtifactId,
    pub version: u32,
    pub version_id: ArtifactVersionId,
    /// SHA-256 (lowercase hex) of the text the frame serves.
    pub content_sha256: String,
    /// Render opens of this artifact by this connection so far; a newer open makes older handles stale.
    #[ts(type = "number")]
    pub frame_generation: u64,
    /// The bridges granted (the asked ones the artifact declared).
    pub capabilities: ArtifactRenderCapabilities,
    /// Bearer credential for `/api/artifacts/storage/{op}` and `/api/artifacts/ai/{op}`; present only
    /// when a bridge was granted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub bridge_handle: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_check_their_shape() {
        assert!(ArtifactId::new(format!("art_{}", "a".repeat(32))).is_well_formed());
        assert!(!ArtifactId::new(format!("art_{}", "A".repeat(32))).is_well_formed());
        assert!(!ArtifactId::new(format!("artv_{}", "a".repeat(32))).is_well_formed());
        assert!(ArtifactVersionId::new(format!("artv_{}", "0".repeat(32))).is_well_formed());
        assert!(!ArtifactVersionId::new("artv_1").is_well_formed());
    }

    #[test]
    fn records_round_trip_in_camel_case_and_keep_unknown_values() {
        let record = ArtifactRecord {
            artifact_id: ArtifactId::new(format!("art_{}", "1".repeat(32))),
            title: "Plan".into(),
            kind: ArtifactKind::ChartJson,
            status: ArtifactStatus::Active,
            project_id: None,
            thread_id: Some(ThreadId::new("thr_1")),
            latest_version: 2,
            latest_version_id: ArtifactVersionId::new(format!("artv_{}", "2".repeat(32))),
            capabilities: ArtifactCapabilities::default(),
            origin: ArtifactOrigin::Imported,
            starred: false,
            version_count: Some(2),
            pinned_count: 0,
            purpose: None,
            purpose_source: None,
            source_kind: None,
            source_id: None,
            archived_at_ms: None,
            last_opened_at_ms: None,
            created_at_ms: 1,
            updated_at_ms: 2,
        };
        let json = serde_json::to_value(&record).unwrap();
        assert_eq!(json["kind"], "chart_json");
        assert_eq!(json["origin"], "imported");
        assert_eq!(json["threadId"], "thr_1");
        assert!(json.get("projectId").is_none());
        assert_eq!(json["capabilities"]["offlineSnapshot"], false);
        assert_eq!(
            serde_json::from_value::<ArtifactRecord>(json.clone()).unwrap(),
            record
        );
        // A record written before P1-B (no origin) reads as local.
        let mut older = json;
        older.as_object_mut().unwrap().remove("origin");
        assert_eq!(
            serde_json::from_value::<ArtifactRecord>(older)
                .unwrap()
                .origin,
            ArtifactOrigin::Local
        );

        let kind: ArtifactKind = serde_json::from_str("\"react\"").unwrap();
        assert_eq!(kind, ArtifactKind::Unknown("react".into()));
        let code: ArtifactErrorCode = serde_json::from_str("\"version_conflict\"").unwrap();
        assert_eq!(code, ArtifactErrorCode::VersionConflict);
        assert_eq!(
            ArtifactCapabilities::default(),
            serde_json::from_str("{}").unwrap()
        );
    }
}

/// Artifact list returned to a UI connection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactListValue {
    pub artifacts: Vec<ArtifactRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub next_cursor: Option<String>,
}

/// The answer to `artifact_query`: one page of the library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactQueryValue {
    pub items: Vec<ArtifactRecord>,
    /// Opaque, at most 32 KiB; it works only with the same filters and sort.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub next_cursor: Option<String>,
    /// Moves with every change to the store, by one or more. Compare it for equality only.
    #[ts(type = "number")]
    pub revision: u64,
    /// The content index is still being built, so a content search may miss artifacts.
    #[serde(default, skip_serializing_if = "crate::serde_util::is_false")]
    #[ts(as = "Option<bool>", optional)]
    pub indexing: bool,
}

/// How many artifacts one value of a filter shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactFacetCount {
    pub value: String,
    #[ts(type = "number")]
    pub count: u64,
}

/// The answer to `artifact_facets`. Each list leaves its own filter out, so a person can switch to
/// another value; `total` applies every filter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactFacetsValue {
    #[ts(type = "number")]
    pub total: u64,
    /// Always the four views, zero counts included.
    pub by_view: Vec<ArtifactFacetCount>,
    /// Largest count first; values without artifacts are left out.
    pub by_kind: Vec<ArtifactFacetCount>,
    pub by_purpose: Vec<ArtifactFacetCount>,
    /// The 50 projects with the most artifacts, by project id.
    pub by_project: Vec<ArtifactFacetCount>,
    /// As in `ArtifactQueryValue`.
    #[ts(type = "number")]
    pub revision: u64,
    #[serde(default, skip_serializing_if = "crate::serde_util::is_false")]
    #[ts(as = "Option<bool>", optional)]
    pub indexing: bool,
}

/// The readable beginning of one version, for a list row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactPreview {
    pub artifact_id: ArtifactId,
    pub version_id: ArtifactVersionId,
    /// Plain text without markup or scripts, at most 2 KiB of UTF-8.
    pub text: String,
    /// More text follows in the version.
    pub truncated: bool,
}

/// The answer to `artifact_previews`, in the asked order. A version that is gone or unreadable is
/// left out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactPreviewsValue {
    pub previews: Vec<ArtifactPreview>,
}

/// Artifact metadata and retained versions, newest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactDetailValue {
    pub artifact: ArtifactRecord,
    pub versions: Vec<ArtifactVersionRecord>,
}

/// One complete text version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactTextValue {
    pub artifact: ArtifactRecord,
    pub version: ArtifactVersionRecord,
    pub text: String,
}

/// A committed or replayed artifact write.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactWriteValue {
    pub artifact: ArtifactRecord,
    pub version: ArtifactVersionRecord,
    pub replayed: bool,
}

/// The answer to `artifact_delete`: the record as it was before it went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactDeletedValue {
    pub artifact: ArtifactRecord,
    /// True when this answers an earlier delete with the same `clientRequestId`.
    pub replayed: bool,
}

/// The answer to `artifact_save_to_workspace`: where one version's text was written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactSavedValue {
    pub artifact_id: ArtifactId,
    pub version: u32,
    /// The written file, relative to the workspace root, with `/` separators.
    pub path: String,
    /// UTF-8 bytes written.
    #[ts(type = "number")]
    pub bytes: u64,
    /// True when an existing file was replaced (the request said `overwrite`).
    pub overwritten: bool,
}

// ---------------------------------------------------------------------------------------------
// Artifacts P2-P4 (published snapshots, isolated text completion, owner-device offline
// snapshots): the records the host cores in `goat2-host-assets` (`artifact_snapshot`,
// `artifact_ai`) produce. Design: `docs/design/artifacts-p2-p4.md`. A window reads a published
// snapshot as an `ArtifactShareLink` (artifact_share.rs), so these records are not codegen roots.
// ---------------------------------------------------------------------------------------------

/// Longest a published snapshot may live before it expires, in milliseconds (90 days).
pub const ARTIFACT_PUBLISH_MAX_TTL_MS: u64 = 90 * 24 * 60 * 60 * 1000;
/// Longest an owner-device offline snapshot may live before it expires, in milliseconds (30 days).
pub const ARTIFACT_OFFLINE_SNAPSHOT_MAX_TTL_MS: u64 = 30 * 24 * 60 * 60 * 1000;
/// Envelope format of an owner-device offline snapshot.
pub const ARTIFACT_OFFLINE_SNAPSHOT_FORMAT: &str = "goat2.artifact.offline-snapshot/1";
/// What a person reads next to a published link: the copy is protected in transit only.
pub const ARTIFACT_PUBLISH_TRANSPORT_LABEL: &str =
    "Encrypted in transit (TLS), not end-to-end encrypted: the publishing service can read it.";

artifact_id!(
    /// A published snapshot (`pub_<32 hex>`, 128 random bits): the unguessable part of its link.
    PublishedSnapshotId,
    "pub_"
);
artifact_id!(
    /// An owner-device offline snapshot (`offs_<32 hex>`).
    OfflineSnapshotId,
    "offs_"
);

crate::open_enum! {
    /// How a snapshot's bytes are protected on their way and at rest away from the owner's machine.
    pub enum ArtifactSnapshotTransport => ArtifactSnapshotTransportKnown {
        /// A published snapshot: TLS to the publishing service, which stores and serves plaintext.
        TlsNotE2ee => "tls_not_e2ee",
        /// An owner-device offline snapshot: sealed with a key only the owner's devices derive.
        E2eeOwnerDevice => "e2ee_owner_device",
    }
}

crate::open_enum! {
    /// Stable refusal codes of the P2-P4 cores (published snapshots, isolated completion,
    /// offline snapshots). Separate from [ArtifactErrorCode], which the store answers with.
    pub enum ArtifactSnapshotErrorCode => ArtifactSnapshotErrorCodeKnown {
        InvalidRequest => "invalid_request",
        /// The owner has not reviewed this exact redaction scan.
        RedactionReviewRequired => "redaction_review_required",
        /// The artifact declares a capability a published copy cannot have.
        CapabilityNotPublishable => "capability_not_publishable",
        /// No publish endpoint is configured on this machine; nothing was sent.
        PublishNotConfigured => "publish_not_configured",
        NotFound => "not_found",
        AlreadyExists => "already_exists",
        Revoked => "revoked",
        Expired => "expired",
        /// The revocation list could not be read; the snapshot is refused (fail closed).
        RevocationUnavailable => "revocation_unavailable",
        /// Bytes do not match their recorded hash, or an envelope did not authenticate.
        IntegrityFailed => "integrity_failed",
        /// The snapshot was sealed for another device or key epoch.
        WrongKey => "wrong_key",
        /// The artifact did not declare `capabilities.ai`.
        AiNotDeclared => "ai_not_declared",
        /// The provider cannot prove its text completion runs with no tools.
        ProviderNotIsolated => "provider_not_isolated",
        /// The artifact's chat holds Google Workspace data the model's account may not receive.
        GoogleAiTransferBlocked => "google_ai_transfer_blocked",
        /// A guest or offline viewer has no live channel to a model.
        NoLiveChannel => "no_live_channel",
        ProviderFailed => "provider_failed",
        IoError => "io_error",
    }
}

/// One immutable published snapshot (P2): the owner-reviewed, redacted text of one version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PublishedSnapshotRecord {
    pub snapshot_id: PublishedSnapshotId,
    pub artifact_id: ArtifactId,
    pub version: u32,
    pub version_id: ArtifactVersionId,
    pub kind: ArtifactKind,
    pub title: String,
    /// SHA-256 of the version's own text (`ArtifactVersionRecord::content_sha256`).
    pub source_content_sha256: String,
    /// SHA-256 of the published (redacted) text; differs from the source when anything was redacted.
    pub published_content_sha256: String,
    /// SHA-256 of the redaction scan the owner approved.
    pub review_sha256: String,
    /// How many findings the redaction replaced.
    pub redactions: u32,
    /// Always `tls_not_e2ee` for a published snapshot.
    pub transport: ArtifactSnapshotTransport,
    #[ts(type = "number")]
    pub created_at_ms: u64,
    #[ts(type = "number")]
    pub expires_at_ms: u64,
}

/// The authenticated header of an owner-device offline snapshot (P4). The whole header is the
/// AEAD's associated data, so changing any field makes the envelope fail to open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OfflineSnapshotHeader {
    /// [ARTIFACT_OFFLINE_SNAPSHOT_FORMAT].
    pub format: String,
    pub snapshot_id: OfflineSnapshotId,
    pub artifact_id: ArtifactId,
    pub version: u32,
    pub version_id: ArtifactVersionId,
    pub kind: ArtifactKind,
    pub title: String,
    /// SHA-256 of the plaintext, checked again after decryption.
    pub content_sha256: String,
    /// The owner device the snapshot was sealed for.
    pub device_id: String,
    /// The owner-device key epoch; a new epoch retires every older snapshot.
    pub key_epoch: u32,
    /// Always `e2ee_owner_device`.
    pub transport: ArtifactSnapshotTransport,
    #[ts(type = "number")]
    pub created_at_ms: u64,
    #[ts(type = "number")]
    pub expires_at_ms: u64,
}

#[cfg(test)]
mod snapshot_tests {
    use super::*;

    #[test]
    fn snapshot_ids_and_codes_keep_their_wire_shape() {
        assert!(PublishedSnapshotId::new(format!("pub_{}", "a".repeat(32))).is_well_formed());
        assert!(!PublishedSnapshotId::new(format!("offs_{}", "a".repeat(32))).is_well_formed());
        assert!(OfflineSnapshotId::new(format!("offs_{}", "0".repeat(32))).is_well_formed());
        assert_eq!(
            serde_json::to_value(ArtifactSnapshotTransport::TlsNotE2ee).unwrap(),
            "tls_not_e2ee"
        );
        assert_eq!(
            ArtifactSnapshotErrorCode::RevocationUnavailable.as_str(),
            "revocation_unavailable"
        );
        let later: ArtifactSnapshotErrorCode = serde_json::from_str("\"quota_exceeded\"").unwrap();
        assert_eq!(
            later,
            ArtifactSnapshotErrorCode::Unknown("quota_exceeded".into())
        );
    }
}
