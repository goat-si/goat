//! C5-39 worktree inventory wire values.
//! v1 shape: `packages/contracts/src/worktreeMcp.ts:128-150,196-203` and
//! `packages/contracts/src/agentSurface/entries/worktree.ts:171-214` @ 916b5ccc1b2.
//! The inventory is capped at 4 MiB, leaving room for the 8 MiB host frame envelope.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

macro_rules! text {
    ($name:ident, $min:expr, $max:expr) => {
        #[derive(Debug, Clone, PartialEq, Eq, TS, JsonSchema)]
        #[serde(transparent)]
        pub struct $name(#[schemars(length(min = $min, max = $max))] pub String);
        impl Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                if !($min..=$max).contains(&self.0.encode_utf16().count()) {
                    return Err(serde::ser::Error::custom(
                        "invalid worktree inventory value",
                    ));
                }
                s.serialize_str(&self.0)
            }
        }
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let value = String::deserialize(d)
                    .map_err(|_| serde::de::Error::custom("invalid worktree inventory value"))?;
                if !($min..=$max).contains(&value.encode_utf16().count()) {
                    return Err(serde::de::Error::custom("invalid worktree inventory value"));
                }
                Ok(Self(value))
            }
        }
    };
}
#[derive(Debug, Clone, PartialEq, Eq, TS, JsonSchema)]
#[serde(transparent)]
pub struct InventoryTitle(
    #[schemars(length(min = 1, max = 256), regex(pattern = r"^\S(?:[\s\S]*\S)?$"))] pub String,
);
impl Serialize for InventoryTitle {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if self.0.trim() != self.0 || self.0.is_empty() || self.0.encode_utf16().count() > 256 {
            return Err(serde::ser::Error::custom(
                "invalid worktree inventory value",
            ));
        }
        s.serialize_str(&self.0)
    }
}
impl<'de> Deserialize<'de> for InventoryTitle {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value = String::deserialize(d)
            .map_err(|_| serde::de::Error::custom("invalid worktree inventory value"))?;
        if value.trim() != value || value.is_empty() || value.encode_utf16().count() > 256 {
            return Err(serde::de::Error::custom("invalid worktree inventory value"));
        }
        Ok(Self(value))
    }
}
text!(InventoryReason, 1, 512);
text!(InventoryNote, 0, 1024);
text!(ArtifactFolder, 1, 1024);

/// P5-09: a worktree's build output, which a build makes again: its top-level `target/` and
/// `node_modules/` and the project's `buildOutputs`, each only while git ignores it and tracks
/// nothing inside it. A host that does not look for build output leaves the row's field out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeBuildArtifacts {
    /// Repository-relative folders found, at most 40.
    #[serde(with = "folders")]
    #[ts(as = "Vec<ArtifactFolder>")]
    #[schemars(with = "Vec<ArtifactFolder>", length(max = 40))]
    pub folders: Vec<ArtifactFolder>,
    /// Bytes they hold on disk (what removing them frees); null when not measured in time.
    #[serde(with = "nullable_safe")]
    #[schemars(with = "crate::serde_util::Nullable<crate::SafeInteger>")]
    #[ts(as = "Option<crate::SafeInteger>")]
    pub bytes: Option<crate::SafeInteger>,
    /// `.dSYM` debug-info bundles under `target/` (a dev build with debug info on); counting
    /// stops at 10000.
    pub dsym_count: u32,
}

/// The answer to `clean_worktree_build_artifacts`: what was removed and what was kept, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeBuildArtifactsCleanup {
    #[serde(with = "folders")]
    #[ts(as = "Vec<ArtifactFolder>")]
    #[schemars(with = "Vec<ArtifactFolder>", length(max = 40))]
    pub removed: Vec<ArtifactFolder>,
    /// Bytes the removed folders held; null when they were not measured in time.
    #[serde(with = "nullable_safe")]
    #[schemars(with = "crate::serde_util::Nullable<crate::SafeInteger>")]
    #[ts(as = "Option<crate::SafeInteger>")]
    pub bytes_freed: Option<crate::SafeInteger>,
    /// One note per folder kept (`<folder>: <reason>`), at most 50.
    #[serde(with = "notes")]
    #[ts(as = "Vec<InventoryNote>")]
    #[schemars(with = "Vec<InventoryNote>", length(max = 50))]
    pub notes: Vec<InventoryNote>,
}
mod folders {
    use super::ArtifactFolder;
    use serde::{Deserialize, Serialize};
    pub fn serialize<S: serde::Serializer>(v: &[ArtifactFolder], s: S) -> Result<S::Ok, S::Error> {
        if v.len() > 40 {
            return Err(serde::ser::Error::custom(
                "invalid worktree inventory value",
            ));
        }
        v.serialize(s)
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        d: D,
    ) -> Result<Vec<ArtifactFolder>, D::Error> {
        let v = Vec::<ArtifactFolder>::deserialize(d)
            .map_err(|_| serde::de::Error::custom("invalid worktree inventory value"))?;
        if v.len() > 40 {
            return Err(serde::de::Error::custom("invalid worktree inventory value"));
        }
        Ok(v)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeInventoryThread {
    #[serde(with = "thread_id")]
    #[ts(as = "crate::ThreadId")]
    #[schemars(with = "String", length(min = 1, max = 256))]
    pub thread_id: crate::ThreadId,
    /// The host trims the title and cuts a longer title to 256 UTF-16 units with an ellipsis.
    pub title: InventoryTitle,
    #[serde(with = "status")]
    #[ts(as = "crate::McpThreadStatus")]
    #[schemars(with = "crate::McpThreadStatus", extend("minLength" = 1, "maxLength" = 256))]
    pub status: crate::McpThreadStatus,
    pub archived: bool,
    pub busy: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeInventoryCleanup {
    /// True when the next automatic run will remove this worktree.
    pub planned: bool,
    /// The cleanup preview's kept or removed reason.
    pub reason: InventoryReason,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeRemoval {
    pub removed: bool,
    #[serde(with = "nullable_branch")]
    #[schemars(with = "crate::serde_util::Nullable<crate::ProjectText>", extend("maxLength" = 1024))]
    #[ts(as = "Option<crate::ProjectText>")]
    pub branch: Option<crate::ProjectText>,
    pub branch_deleted: bool,
    #[serde(with = "notes")]
    #[ts(as = "Vec<InventoryNote>")]
    #[schemars(with = "Vec<InventoryNote>", length(max = 50))]
    pub notes: Vec<InventoryNote>,
    #[serde(with = "nullable_path")]
    #[schemars(with = "crate::serde_util::Nullable<crate::ProjectText>", extend("maxLength" = 4096))]
    #[ts(as = "Option<crate::ProjectText>")]
    pub recoverable_path: Option<crate::ProjectText>,
}
mod notes {
    use super::InventoryNote;
    use serde::{Deserialize, Serialize};
    pub fn serialize<S: serde::Serializer>(v: &[InventoryNote], s: S) -> Result<S::Ok, S::Error> {
        if v.len() > 50 {
            return Err(serde::ser::Error::custom(
                "invalid worktree inventory value",
            ));
        }
        v.serialize(s)
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        d: D,
    ) -> Result<Vec<InventoryNote>, D::Error> {
        let v = Vec::<InventoryNote>::deserialize(d)
            .map_err(|_| serde::de::Error::custom("invalid worktree inventory value"))?;
        if v.len() > 50 {
            return Err(serde::de::Error::custom("invalid worktree inventory value"));
        }
        Ok(v)
    }
}

/// One worktree. The host clamps titles before writing; managed=false means set by hand. Paths
/// and repository are ProjectText, capped here at 4096 UTF-16 units on both read and write.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeInventoryRow {
    #[serde(with = "path")]
    #[ts(as = "crate::ProjectText")]
    #[schemars(with = "crate::ProjectText", extend("maxLength" = 4096))]
    pub path: crate::ProjectText,
    #[serde(with = "path")]
    #[ts(as = "crate::ProjectText")]
    #[schemars(with = "crate::ProjectText", extend("maxLength" = 4096))]
    pub repository: crate::ProjectText,
    #[serde(with = "nullable_branch")]
    #[schemars(with = "crate::serde_util::Nullable<crate::ProjectText>", extend("maxLength" = 1024))]
    #[ts(as = "Option<crate::ProjectText>")]
    pub branch: Option<crate::ProjectText>,
    pub main: bool,
    pub missing: bool,
    /// False means set by hand, outside the managed folder.
    pub managed: bool,
    #[serde(with = "threads")]
    #[ts(as = "Vec<WorktreeInventoryThread>")]
    #[schemars(with = "Vec<WorktreeInventoryThread>", length(max = 200))]
    pub threads: Vec<WorktreeInventoryThread>,
    #[serde(with = "nullable_safe")]
    #[schemars(with = "crate::serde_util::Nullable<crate::SafeInteger>")]
    #[ts(as = "Option<crate::SafeInteger>")]
    pub dirty_count: Option<crate::SafeInteger>,
    #[serde(with = "nullable_safe")]
    #[schemars(with = "crate::serde_util::Nullable<crate::SafeInteger>")]
    #[ts(as = "Option<crate::SafeInteger>")]
    pub ahead_count: Option<crate::SafeInteger>,
    #[serde(with = "nullable_project_id")]
    #[schemars(
        with = "crate::serde_util::Nullable<crate::ProjectId>",
        extend("minLength" = 1, "maxLength" = 256)
    )]
    #[ts(as = "Option<crate::ProjectId>")]
    pub project_id: Option<crate::ProjectId>,
    #[serde(with = "nullable_safe")]
    #[schemars(with = "crate::serde_util::Nullable<crate::SafeInteger>")]
    #[ts(as = "Option<crate::SafeInteger>")]
    /// Bytes actually freed, excluding APFS clone sharing; null until measured.
    pub size_bytes: Option<crate::SafeInteger>,
    #[serde(with = "nullable_time")]
    #[schemars(
        with = "crate::serde_util::Nullable<crate::IsoDateTime>",
        extend("maxLength" = 64)
    )]
    #[ts(as = "Option<crate::IsoDateTime>")]
    pub last_used_at: Option<crate::IsoDateTime>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<WorktreeInventoryCleanup>")]
    pub cleanup: Option<WorktreeInventoryCleanup>,
    /// P5-09: build output in this worktree; absent from hosts that do not look for it, and from
    /// main checkouts and missing folders.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "WorktreeBuildArtifacts")]
    pub build_artifacts: Option<WorktreeBuildArtifacts>,
}

mod threads {
    use super::WorktreeInventoryThread;
    use serde::{Deserialize, Serialize};
    pub fn serialize<S: serde::Serializer>(
        v: &[WorktreeInventoryThread],
        s: S,
    ) -> Result<S::Ok, S::Error> {
        if v.len() > 200 {
            return Err(serde::ser::Error::custom(
                "invalid worktree inventory value",
            ));
        }
        v.serialize(s)
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        d: D,
    ) -> Result<Vec<WorktreeInventoryThread>, D::Error> {
        let v = Vec::<WorktreeInventoryThread>::deserialize(d)
            .map_err(|_| serde::de::Error::custom("invalid worktree inventory value"))?;
        if v.len() > 200 {
            return Err(serde::de::Error::custom("invalid worktree inventory value"));
        }
        Ok(v)
    }
}

/// A C5-37 snapshot with its restore time; the fields stay flat on the wire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(extend("allOf" = [{"properties": {
    "threadId": {"type":"string","minLength":1,"maxLength":256},
    "worktreePath": {"type":"string","minLength":1,"maxLength":4096},
    "createdAt": {"type":"string","maxLength":64},
    "reason": {"type":"string","minLength":1,"maxLength":512},
    "headSha": {"type":"string","pattern":"^[0-9a-fA-F]{1,64}$"},
    "snapshotSha": {"type":"string","pattern":"^[0-9a-fA-F]{1,64}$"}
}}]))]
pub struct WorktreeSnapshotRow {
    #[serde(
        flatten,
        serialize_with = "snapshot::serialize",
        deserialize_with = "snapshot::deserialize"
    )]
    #[ts(flatten)]
    #[schemars(with = "crate::storage_cleanup::WorktreeSnapshot")]
    pub snapshot: crate::storage_cleanup::WorktreeSnapshot,
    #[serde(with = "nullable_time")]
    #[ts(as = "Option<crate::IsoDateTime>")]
    #[schemars(
        with = "crate::serde_util::Nullable<crate::IsoDateTime>",
        extend("maxLength" = 64)
    )]
    pub restored_at: Option<crate::IsoDateTime>,
}
mod nullable_time {
    use serde::{Deserialize, Serialize};
    pub fn serialize<S: serde::Serializer>(
        v: &Option<crate::IsoDateTime>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        if v.as_ref()
            .is_some_and(|x| x.0.len() > 64 || !crate::serde_util::is_rfc3339(&x.0))
        {
            return Err(serde::ser::Error::custom(
                "invalid worktree inventory value",
            ));
        }
        v.serialize(s)
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        d: D,
    ) -> Result<Option<crate::IsoDateTime>, D::Error> {
        let v = Option::<crate::IsoDateTime>::deserialize(d)
            .map_err(|_| serde::de::Error::custom("invalid worktree inventory value"))?;
        if v.as_ref().is_some_and(|x| x.0.len() > 64) {
            return Err(serde::de::Error::custom("invalid worktree inventory value"));
        }
        Ok(v)
    }
}
mod snapshot {
    use crate::storage_cleanup::WorktreeSnapshot;
    use serde::{Deserialize, Serialize};
    fn valid(v: &WorktreeSnapshot) -> bool {
        let hex =
            |s: &str| !s.is_empty() && s.len() <= 64 && s.bytes().all(|c| c.is_ascii_hexdigit());
        let len = |s: &str, max| s.encode_utf16().count() <= max;
        !v.thread_id.0.is_empty()
            && len(&v.thread_id.0, 256)
            && !v.worktree_path.0.trim().is_empty()
            && len(&v.worktree_path.0, 4096)
            && hex(&v.head_sha.0)
            && hex(&v.snapshot_sha.0)
            && !v.reason.0.is_empty()
            && len(&v.reason.0, 512)
            && len(&v.snapshot_ref.0, 1024)
            && v.branch.as_ref().is_none_or(|s| len(&s.0, 1024))
            && v.base_ref.as_ref().is_none_or(|s| len(&s.0, 1024))
            && v.created_at.0.len() <= 64
            && crate::serde_util::is_rfc3339(&v.created_at.0)
    }
    pub fn serialize<S: serde::Serializer>(v: &WorktreeSnapshot, s: S) -> Result<S::Ok, S::Error> {
        if !valid(v) {
            return Err(serde::ser::Error::custom(
                "invalid worktree inventory value",
            ));
        }
        v.serialize(s)
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        d: D,
    ) -> Result<WorktreeSnapshot, D::Error> {
        let v = WorktreeSnapshot::deserialize(d)
            .map_err(|_| serde::de::Error::custom("invalid worktree inventory value"))?;
        if !valid(&v) {
            return Err(serde::de::Error::custom("invalid worktree inventory value"));
        }
        Ok(v)
    }
}

/// The host appends rows in order until the next row would exceed 4 MiB or a list limit, then sets
/// truncated. A row whose path exceeds 4096 UTF-16 units is omitted and also sets truncated;
/// paths are never clamped. At most 1000 rows of either kind fit in this response. The 4 MiB budget leaves another 4 MiB
/// for the command envelope within HOST_FRAME_MAX_BYTES. Both readers and writers check the budget.
#[derive(Debug, Clone, PartialEq, Eq, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeInventory {
    #[schemars(length(max = 1000))]
    pub worktrees: Vec<WorktreeInventoryRow>,
    #[schemars(length(max = 1000))]
    pub snapshots: Vec<WorktreeSnapshotRow>,
    pub truncated: bool,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InventoryWire {
    worktrees: Vec<WorktreeInventoryRow>,
    snapshots: Vec<WorktreeSnapshotRow>,
    truncated: bool,
}
impl InventoryWire {
    fn valid(&self) -> bool {
        self.worktrees.len() <= 1000
            && self.snapshots.len() <= 1000
            && serde_json::to_vec(self)
                .is_ok_and(|v| v.len() <= crate::limits::WORKTREE_INVENTORY_MAX_BYTES)
    }
}
impl Serialize for WorktreeInventory {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let wire = InventoryWire {
            worktrees: self.worktrees.clone(),
            snapshots: self.snapshots.clone(),
            truncated: self.truncated,
        };
        if !wire.valid() {
            return Err(serde::ser::Error::custom("invalid worktree inventory"));
        }
        wire.serialize(s)
    }
}
impl<'de> Deserialize<'de> for WorktreeInventory {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let wire = InventoryWire::deserialize(d)
            .map_err(|_| serde::de::Error::custom("invalid worktree inventory"))?;
        if !wire.valid() {
            return Err(serde::de::Error::custom("invalid worktree inventory"));
        }
        Ok(Self {
            worktrees: wire.worktrees,
            snapshots: wire.snapshots,
            truncated: wire.truncated,
        })
    }
}

mod thread_id {
    use serde::{Deserialize, Serialize};
    pub fn serialize<S: serde::Serializer>(v: &crate::ThreadId, s: S) -> Result<S::Ok, S::Error> {
        if v.0.is_empty() || v.0.encode_utf16().count() > 256 {
            return Err(serde::ser::Error::custom(
                "invalid worktree inventory value",
            ));
        }
        v.serialize(s)
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        d: D,
    ) -> Result<crate::ThreadId, D::Error> {
        let v = crate::ThreadId::deserialize(d)
            .map_err(|_| serde::de::Error::custom("invalid worktree inventory value"))?;
        if v.0.is_empty() || v.0.encode_utf16().count() > 256 {
            return Err(serde::de::Error::custom("invalid worktree inventory value"));
        }
        Ok(v)
    }
}
mod status {
    use serde::{Deserialize, Serialize};
    pub fn serialize<S: serde::Serializer>(
        v: &crate::McpThreadStatus,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        if v.as_str().is_empty() || v.as_str().encode_utf16().count() > 256 {
            return Err(serde::ser::Error::custom(
                "invalid worktree inventory value",
            ));
        }
        v.serialize(s)
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        d: D,
    ) -> Result<crate::McpThreadStatus, D::Error> {
        let v = crate::McpThreadStatus::deserialize(d)
            .map_err(|_| serde::de::Error::custom("invalid worktree inventory value"))?;
        if v.as_str().is_empty() || v.as_str().encode_utf16().count() > 256 {
            return Err(serde::de::Error::custom("invalid worktree inventory value"));
        }
        Ok(v)
    }
}
mod nullable_safe {
    use serde::{Deserialize, Serialize};
    pub fn serialize<S: serde::Serializer>(
        v: &Option<crate::SafeInteger>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        if v.as_ref()
            .is_some_and(|n| n.0 > crate::limits::MAX_SAFE_WIRE_INTEGER)
        {
            return Err(serde::ser::Error::custom(
                "invalid worktree inventory value",
            ));
        }
        v.serialize(s)
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        d: D,
    ) -> Result<Option<crate::SafeInteger>, D::Error> {
        Option::<crate::SafeInteger>::deserialize(d)
            .map_err(|_| serde::de::Error::custom("invalid worktree inventory value"))
    }
}
mod nullable_project_id {
    use serde::{Deserialize, Serialize};
    pub fn serialize<S: serde::Serializer>(
        v: &Option<crate::ProjectId>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        if v.as_ref()
            .is_some_and(|id| id.0.is_empty() || id.0.encode_utf16().count() > 256)
        {
            return Err(serde::ser::Error::custom(
                "invalid worktree inventory value",
            ));
        }
        v.serialize(s)
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        d: D,
    ) -> Result<Option<crate::ProjectId>, D::Error> {
        let v = Option::<crate::ProjectId>::deserialize(d)
            .map_err(|_| serde::de::Error::custom("invalid worktree inventory value"))?;
        if v.as_ref()
            .is_some_and(|id| id.0.is_empty() || id.0.encode_utf16().count() > 256)
        {
            return Err(serde::de::Error::custom("invalid worktree inventory value"));
        }
        Ok(v)
    }
}
mod nullable_branch {
    use serde::{Deserialize, Serialize};
    pub fn serialize<S: serde::Serializer>(
        v: &Option<crate::ProjectText>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        if v.as_ref()
            .is_some_and(|n| n.as_str().encode_utf16().count() > 1024)
        {
            return Err(serde::ser::Error::custom(
                "invalid worktree inventory value",
            ));
        }
        v.serialize(s)
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        d: D,
    ) -> Result<Option<crate::ProjectText>, D::Error> {
        let v = Option::<crate::ProjectText>::deserialize(d)
            .map_err(|_| serde::de::Error::custom("invalid worktree inventory value"))?;
        if v.as_ref()
            .is_some_and(|n| n.as_str().encode_utf16().count() > 1024)
        {
            return Err(serde::de::Error::custom("invalid worktree inventory value"));
        }
        Ok(v)
    }
}

pub(crate) mod path {
    use serde::{Deserialize, Serialize};
    pub fn serialize<S: serde::Serializer>(
        value: &crate::ProjectText,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        if value.as_str().encode_utf16().count() > 4096 {
            return Err(serde::ser::Error::custom("invalid worktree path"));
        }
        value.serialize(s)
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        d: D,
    ) -> Result<crate::ProjectText, D::Error> {
        let value = crate::ProjectText::deserialize(d)
            .map_err(|_| serde::de::Error::custom("invalid worktree path"))?;
        if value.as_str().encode_utf16().count() > 4096 {
            return Err(serde::de::Error::custom("invalid worktree path"));
        }
        Ok(value)
    }
    pub fn optional<'de, D: serde::Deserializer<'de>>(
        d: D,
    ) -> Result<Option<crate::ProjectText>, D::Error> {
        deserialize(d).map(Some)
    }
    pub fn serialize_optional<S: serde::Serializer>(
        value: &Option<crate::ProjectText>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        if value
            .as_ref()
            .is_some_and(|p| p.as_str().encode_utf16().count() > 4096)
        {
            return Err(serde::ser::Error::custom("invalid worktree path"));
        }
        value.serialize(s)
    }
}
mod nullable_path {
    use serde::{Deserialize, Serialize};
    pub fn serialize<S: serde::Serializer>(
        value: &Option<crate::ProjectText>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        if value
            .as_ref()
            .is_some_and(|p| p.as_str().encode_utf16().count() > 4096)
        {
            return Err(serde::ser::Error::custom("invalid worktree path"));
        }
        value.serialize(s)
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        d: D,
    ) -> Result<Option<crate::ProjectText>, D::Error> {
        let value = Option::<crate::ProjectText>::deserialize(d)
            .map_err(|_| serde::de::Error::custom("invalid worktree path"))?;
        if value
            .as_ref()
            .is_some_and(|p| p.as_str().encode_utf16().count() > 4096)
        {
            return Err(serde::de::Error::custom("invalid worktree path"));
        }
        Ok(value)
    }
}
