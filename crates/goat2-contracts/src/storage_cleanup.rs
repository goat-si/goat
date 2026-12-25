//! Storage cleanup settings (C5-37; v1 packages/contracts/src/storageCleanupSettings.ts:10-57,
//! 120-154 @ 916b5ccc1b2). The host treats an unknown keep policy as `any-local-files`.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

crate::open_enum! {
    pub enum WorktreeKeepWhen => WorktreeKeepWhenKnown {
        AnyLocalFiles => "any-local-files",
        UncommittedChanges => "uncommitted-changes",
        TrackedChanges => "tracked-changes",
    }
}

fn default_keep_when() -> WorktreeKeepWhen {
    WorktreeKeepWhen::UncommittedChanges
}
fn default_after() -> Option<u32> {
    Some(crate::limits::DEFAULT_WORKTREE_AFTER_DAYS)
}
fn default_recent() -> Option<u32> {
    Some(crate::limits::DEFAULT_WORKTREE_KEEP_RECENT)
}
fn default_snapshot_days() -> Option<u32> {
    Some(crate::limits::DEFAULT_WORKTREE_SNAPSHOT_DAYS)
}
fn default_build_output_hours() -> Option<u32> {
    Some(crate::limits::DEFAULT_WORKTREE_BUILD_OUTPUT_HOURS)
}
fn default_build_output_budget_gib() -> Option<u32> {
    Some(crate::limits::DEFAULT_WORKTREE_BUILD_OUTPUT_BUDGET_GIB)
}
// Not sent while they have their defaults: every client loads the settings when it starts, and the
// wire budget of that has no room for them (goat2-host-ws tests/wire_budget.rs).
fn is_default_build_output_hours(hours: &Option<u32>) -> bool {
    *hours == default_build_output_hours()
}
fn is_default_build_output_budget_gib(gib: &Option<u32>) -> bool {
    *gib == default_build_output_budget_gib()
}
fn yes() -> bool {
    true
}

macro_rules! bounded_option {
    ($name:ident, $min:expr, $max:expr) => {
        mod $name {
            use serde::{Deserialize, Deserializer, Serialize, Serializer, de, ser};
            pub fn serialize<S: Serializer>(v: &Option<u32>, s: S) -> Result<S::Ok, S::Error> {
                if v.is_some_and(|n| !($min..=$max).contains(&n)) {
                    return Err(ser::Error::custom("invalid storage cleanup setting"));
                }
                v.serialize(s)
            }
            pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
                let v = Option::<u32>::deserialize(d)
                    .map_err(|_| de::Error::custom("invalid storage cleanup setting"))?;
                if v.is_some_and(|n| !($min..=$max).contains(&n)) {
                    return Err(de::Error::custom("invalid storage cleanup setting"));
                }
                Ok(v)
            }
            pub fn write_patch<S: Serializer>(
                v: &Option<Option<u32>>,
                s: S,
            ) -> Result<S::Ok, S::Error> {
                if v.flatten().is_some_and(|n| !($min..=$max).contains(&n)) {
                    return Err(ser::Error::custom("invalid storage cleanup setting"));
                }
                v.serialize(s)
            }
            pub fn patch<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Option<u32>>, D::Error> {
                deserialize(d).map(Some)
            }
        }
    };
}
bounded_option!(days, 1, 3650);
bounded_option!(settled_days, 0, 3650);
bounded_option!(recent, 1, 1000);
bounded_option!(output_hours, 2, 8760);
bounded_option!(output_gib, 1, 100_000);

/// Host-wide worktree cleanup settings. Missing fields read as the owner's defaults.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StorageCleanupSettings {
    #[serde(default = "default_keep_when", deserialize_with = "read_open")]
    pub worktree_keep_when: WorktreeKeepWhen,
    #[serde(default = "default_after", with = "days")]
    #[ts(as = "Option<u32>")]
    #[schemars(with = "Option<u32>", range(min = 1, max = 3650))]
    pub worktree_after_days: Option<u32>,
    #[serde(default, with = "settled_days")]
    #[ts(as = "Option<u32>")]
    #[schemars(with = "Option<u32>", range(min = 0, max = 3650))]
    pub worktree_settled_after_days: Option<u32>,
    #[serde(default = "yes")]
    pub worktree_on_merge: bool,
    #[serde(default = "yes")]
    pub worktree_on_delete: bool,
    #[serde(default)]
    pub worktree_unchanged: bool,
    #[serde(default = "yes")]
    pub worktree_on_archive: bool,
    #[serde(default = "yes")]
    pub worktree_snapshot_changes: bool,
    #[serde(default = "default_recent", with = "recent")]
    #[ts(as = "Option<u32>")]
    #[schemars(with = "Option<u32>", range(min = 1, max = 1000))]
    pub worktree_keep_recent: Option<u32>,
    #[serde(default = "yes")]
    pub worktree_cleanup_preview: bool,
    #[serde(default = "default_snapshot_days", with = "days")]
    #[ts(as = "Option<u32>")]
    #[schemars(with = "Option<u32>", range(min = 1, max = 3650))]
    pub worktree_snapshot_days: Option<u32>,
    /// Hours a worktree is idle before the debug output a build tool made in it goes (never under 2;
    /// the worktree and its files stay); null turns that cleanup off.
    /// Absent on the wire while it has its default.
    #[serde(
        default = "default_build_output_hours",
        skip_serializing_if = "is_default_build_output_hours",
        with = "output_hours"
    )]
    #[ts(as = "Option<u32>", optional = nullable)]
    #[schemars(with = "Option<u32>", range(min = 2, max = 8760))]
    pub worktree_build_output_hours: Option<u32>,
    /// GiB of such output idle worktrees may hold before the oldest goes sooner; null: no limit.
    /// Absent on the wire while it has its default.
    #[serde(
        default = "default_build_output_budget_gib",
        skip_serializing_if = "is_default_build_output_budget_gib",
        with = "output_gib"
    )]
    #[ts(as = "Option<u32>", optional = nullable)]
    #[schemars(with = "Option<u32>", range(min = 1, max = 100000))]
    pub worktree_build_output_budget_gib: Option<u32>,
}
impl Default for StorageCleanupSettings {
    fn default() -> Self {
        Self {
            worktree_keep_when: default_keep_when(),
            worktree_after_days: default_after(),
            worktree_settled_after_days: None,
            worktree_on_merge: true,
            worktree_on_delete: true,
            worktree_unchanged: false,
            worktree_on_archive: true,
            worktree_snapshot_changes: true,
            worktree_keep_recent: default_recent(),
            worktree_cleanup_preview: true,
            worktree_snapshot_days: default_snapshot_days(),
            worktree_build_output_hours: default_build_output_hours(),
            worktree_build_output_budget_gib: default_build_output_budget_gib(),
        }
    }
}

impl StorageCleanupSettings {
    /// These settings for somebody who reads them: with the values the wire leaves out while they
    /// have their defaults.
    pub fn shown(&self) -> serde_json::Value {
        let mut value = serde_json::json!(self);
        if let Some(fields) = value.as_object_mut() {
            let hours = serde_json::json!(self.worktree_build_output_hours);
            let budget = serde_json::json!(self.worktree_build_output_budget_gib);
            fields.insert("worktreeBuildOutputHours".into(), hours);
            fields.insert("worktreeBuildOutputBudgetGib".into(), budget);
        }
        value
    }
}

/// A closed update: absent leaves a value alone; null clears nullable values.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StorageCleanupSettingsPatch {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "WorktreeKeepWhenKnown")]
    pub worktree_keep_when: Option<WorktreeKeepWhenKnown>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "days::patch",
        serialize_with = "days::write_patch"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<u32>", range(min = 1, max = 3650))]
    pub worktree_after_days: Option<Option<u32>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "settled_days::patch",
        serialize_with = "settled_days::write_patch"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<u32>", range(min = 0, max = 3650))]
    pub worktree_settled_after_days: Option<Option<u32>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub worktree_on_merge: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub worktree_on_delete: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub worktree_unchanged: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub worktree_on_archive: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub worktree_snapshot_changes: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "recent::patch",
        serialize_with = "recent::write_patch"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<u32>", range(min = 1, max = 1000))]
    pub worktree_keep_recent: Option<Option<u32>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub worktree_cleanup_preview: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "days::patch",
        serialize_with = "days::write_patch"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<u32>", range(min = 1, max = 3650))]
    pub worktree_snapshot_days: Option<Option<u32>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "output_hours::patch",
        serialize_with = "output_hours::write_patch"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<u32>", range(min = 2, max = 8760))]
    pub worktree_build_output_hours: Option<Option<u32>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "output_gib::patch",
        serialize_with = "output_gib::write_patch"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<u32>", range(min = 1, max = 100000))]
    pub worktree_build_output_budget_gib: Option<Option<u32>>,
}

impl StorageCleanupSettingsPatch {
    pub fn apply(self, settings: &mut StorageCleanupSettings) {
        if let Some(value) = self.worktree_keep_when {
            settings.worktree_keep_when = value.into();
        }
        if let Some(value) = self.worktree_after_days {
            settings.worktree_after_days = value;
        }
        if let Some(value) = self.worktree_settled_after_days {
            settings.worktree_settled_after_days = value;
        }
        if let Some(value) = self.worktree_on_merge {
            settings.worktree_on_merge = value;
        }
        if let Some(value) = self.worktree_on_delete {
            settings.worktree_on_delete = value;
        }
        if let Some(value) = self.worktree_unchanged {
            settings.worktree_unchanged = value;
        }
        if let Some(value) = self.worktree_on_archive {
            settings.worktree_on_archive = value;
        }
        if let Some(value) = self.worktree_snapshot_changes {
            settings.worktree_snapshot_changes = value;
        }
        if let Some(value) = self.worktree_keep_recent {
            settings.worktree_keep_recent = value;
        }
        if let Some(value) = self.worktree_cleanup_preview {
            settings.worktree_cleanup_preview = value;
        }
        if let Some(value) = self.worktree_snapshot_days {
            settings.worktree_snapshot_days = value;
        }
        if let Some(value) = self.worktree_build_output_hours {
            settings.worktree_build_output_hours = value;
        }
        if let Some(value) = self.worktree_build_output_budget_gib {
            settings.worktree_build_output_budget_gib = value;
        }
    }
}

/// Per-host cleanup mode; an absent override uses host-wide settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum WorktreeCleanup {
    Off,
    Custom { rules: WorktreeCleanupRules },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeCleanupRules {
    #[serde(default = "default_keep_when", deserialize_with = "read_open")]
    pub worktree_keep_when: WorktreeKeepWhen,
    #[serde(with = "days")]
    #[schemars(required)]
    #[ts(as = "Option<u32>")]
    #[schemars(with = "Option<u32>", range(min = 1, max = 3650))]
    pub worktree_after_days: Option<u32>,
    #[serde(default, with = "settled_days")]
    #[ts(as = "Option<u32>")]
    #[schemars(with = "Option<u32>", range(min = 0, max = 3650))]
    pub worktree_settled_after_days: Option<u32>,
    pub worktree_on_merge: bool,
    pub worktree_on_delete: bool,
    pub worktree_unchanged: bool,
    #[serde(default)]
    pub worktree_on_archive: bool,
    #[serde(default)]
    pub worktree_snapshot_changes: bool,
    #[serde(default, with = "recent")]
    #[ts(as = "Option<u32>")]
    #[schemars(with = "Option<u32>", range(min = 1, max = 1000))]
    pub worktree_keep_recent: Option<u32>,
}

impl From<&StorageCleanupSettings> for WorktreeCleanupRules {
    fn from(s: &StorageCleanupSettings) -> Self {
        Self {
            worktree_keep_when: s.worktree_keep_when.clone(),
            worktree_after_days: s.worktree_after_days,
            worktree_settled_after_days: s.worktree_settled_after_days,
            worktree_on_merge: s.worktree_on_merge,
            worktree_on_delete: s.worktree_on_delete,
            worktree_unchanged: s.worktree_unchanged,
            worktree_on_archive: s.worktree_on_archive,
            worktree_snapshot_changes: s.worktree_snapshot_changes,
            worktree_keep_recent: s.worktree_keep_recent,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum WorktreeCleanupPatch {
    Off,
    Custom { rules: WorktreeCleanupRulesPatch },
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorktreeCleanupRulesPatch {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "WorktreeKeepWhenKnown")]
    pub worktree_keep_when: Option<WorktreeKeepWhenKnown>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "days::patch",
        serialize_with = "days::write_patch"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<u32>", range(min = 1, max = 3650))]
    pub worktree_after_days: Option<Option<u32>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "settled_days::patch",
        serialize_with = "settled_days::write_patch"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<u32>", range(min = 0, max = 3650))]
    pub worktree_settled_after_days: Option<Option<u32>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub worktree_on_merge: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub worktree_on_delete: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub worktree_unchanged: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub worktree_on_archive: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub worktree_snapshot_changes: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "recent::patch",
        serialize_with = "recent::write_patch"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<u32>", range(min = 1, max = 1000))]
    pub worktree_keep_recent: Option<Option<u32>>,
}

impl WorktreeCleanupRulesPatch {
    pub fn apply(self, rules: &mut WorktreeCleanupRules) {
        if let Some(value) = self.worktree_keep_when {
            rules.worktree_keep_when = value.into();
        }
        if let Some(value) = self.worktree_after_days {
            rules.worktree_after_days = value;
        }
        if let Some(value) = self.worktree_settled_after_days {
            rules.worktree_settled_after_days = value;
        }
        if let Some(value) = self.worktree_on_merge {
            rules.worktree_on_merge = value;
        }
        if let Some(value) = self.worktree_on_delete {
            rules.worktree_on_delete = value;
        }
        if let Some(value) = self.worktree_unchanged {
            rules.worktree_unchanged = value;
        }
        if let Some(value) = self.worktree_on_archive {
            rules.worktree_on_archive = value;
        }
        if let Some(value) = self.worktree_snapshot_changes {
            rules.worktree_snapshot_changes = value;
        }
        if let Some(value) = self.worktree_keep_recent {
            rules.worktree_keep_recent = value;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn defaults_unknown_and_checked_writes() {
        let s: StorageCleanupSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(s, StorageCleanupSettings::default());
        let mut s: StorageCleanupSettings =
            serde_json::from_str(r#"{"worktreeKeepWhen":"future-policy"}"#).unwrap();
        assert_eq!(
            serde_json::to_value(&s).unwrap()["worktreeKeepWhen"],
            "future-policy"
        );
        s.worktree_after_days = Some(3651);
        assert!(serde_json::to_string(&s).is_err());
        let err = serde_json::from_str::<StorageCleanupSettings>(
            r#"{"worktreeAfterDays":"private-value"}"#,
        )
        .unwrap_err()
        .to_string();
        assert!(!err.contains("private-value"));
    }
}

crate::open_enum! { pub enum StorageCleanupKind { Worktree => "worktree", BrowserArtifacts => "browser-artifacts", Logs => "logs", } }
crate::open_enum! { pub enum StorageCleanupOutcome { Removed => "removed", Kept => "kept", Failed => "failed", } }
crate::open_enum! { pub enum StorageCleanupTrigger { Automatic => "automatic", Manual => "manual", } }
crate::open_enum! { pub enum StorageCleanupRunState { Running => "running", Finished => "finished", } }
crate::open_enum! { pub enum ThreadWorkspaceState { Present => "present", Cleaned => "cleaned", Missing => "missing", None => "none", } }
crate::open_enum! { pub enum WorkspaceRestoredFrom { Present => "present", Snapshot => "snapshot", Branch => "branch", RemoteBranch => "remote-branch", Base => "base", Fresh => "fresh", } }
crate::open_enum! { pub enum WorkspaceSetupScript { Started => "started", None => "none", Failed => "failed", } }
crate::open_enum! { pub enum ThreadWorkspaceRestoreFailure {
    Busy => "busy", NotAWorktreeThread => "not_a_worktree_thread",
    ProjectUnavailable => "project_unavailable", GitFailed => "git_failed",
    SnapshotConflict => "snapshot_conflict", SetupFailed => "setup_failed", VerifyFailed => "verify_failed",
} }
crate::open_enum! { pub enum WorkspaceStartedFrom { Branch => "branch", RemoteBranch => "remote-branch", Base => "base", } }

macro_rules! bounded_text {
    ($name:ident, $min:expr, $max:expr) => {
        #[derive(Debug, Clone, PartialEq, Eq, TS, JsonSchema)]
        #[serde(transparent)]
        pub struct $name(#[schemars(length(min = $min, max = $max))] pub String);
        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                if !($min..=$max).contains(&self.0.encode_utf16().count()) {
                    return Err(serde::ser::Error::custom("invalid storage cleanup value"));
                }
                s.serialize_str(&self.0)
            }
        }
        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let value = String::deserialize(d)
                    .map_err(|_| serde::de::Error::custom("invalid storage cleanup value"))?;
                if !($min..=$max).contains(&value.encode_utf16().count()) {
                    return Err(serde::de::Error::custom("invalid storage cleanup value"));
                }
                Ok(Self(value))
            }
        }
    };
}
bounded_text!(CleanupPreviewId, 1, 256);
bounded_text!(CleanupRunId, 1, 256);
bounded_text!(CleanupText, 0, 1024);
bounded_text!(CleanupPath, 0, 4096);

mod checked_time {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    pub fn serialize<S: Serializer>(v: &crate::IsoDateTime, s: S) -> Result<S::Ok, S::Error> {
        if !crate::serde_util::is_rfc3339(&v.0) {
            return Err(serde::ser::Error::custom(
                "invalid storage cleanup timestamp",
            ));
        }
        v.serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<crate::IsoDateTime, D::Error> {
        crate::IsoDateTime::deserialize(d)
            .map_err(|_| serde::de::Error::custom("invalid storage cleanup timestamp"))
    }
}
mod checked_time_nullable {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    pub fn serialize<S: Serializer>(
        v: &Option<crate::IsoDateTime>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        if v.as_ref()
            .is_some_and(|x| !crate::serde_util::is_rfc3339(&x.0))
        {
            return Err(serde::ser::Error::custom(
                "invalid storage cleanup timestamp",
            ));
        }
        v.serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<crate::IsoDateTime>, D::Error> {
        Option::<crate::IsoDateTime>::deserialize(d)
            .map_err(|_| serde::de::Error::custom("invalid storage cleanup timestamp"))
    }
}
mod count {
    use serde::{Deserialize, Deserializer, Serializer};
    pub fn serialize<S: Serializer>(v: &u64, s: S) -> Result<S::Ok, S::Error> {
        if *v > crate::limits::MAX_SAFE_WIRE_INTEGER {
            return Err(serde::ser::Error::custom("invalid storage cleanup count"));
        }
        s.serialize_u64(*v)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
        let v = u64::deserialize(d)
            .map_err(|_| serde::de::Error::custom("invalid storage cleanup count"))?;
        if v > crate::limits::MAX_SAFE_WIRE_INTEGER {
            return Err(serde::de::Error::custom("invalid storage cleanup count"));
        }
        Ok(v)
    }
}
mod nullable_count {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    pub fn serialize<S: Serializer>(v: &Option<u64>, s: S) -> Result<S::Ok, S::Error> {
        if v.is_some_and(|x| x > crate::limits::MAX_SAFE_WIRE_INTEGER) {
            return Err(serde::ser::Error::custom("invalid storage cleanup count"));
        }
        v.serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
        let v = Option::<u64>::deserialize(d)
            .map_err(|_| serde::de::Error::custom("invalid storage cleanup count"))?;
        if v.is_some_and(|x| x > crate::limits::MAX_SAFE_WIRE_INTEGER) {
            return Err(serde::de::Error::custom("invalid storage cleanup count"));
        }
        Ok(v)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeCleanupPreview {
    pub id: CleanupPreviewId,
    #[serde(with = "count")]
    #[ts(as = "u64")]
    #[schemars(with = "u64", range(max = 9007199254740991u64))]
    pub planned_count: u64,
    #[serde(with = "checked_time")]
    #[ts(as = "crate::IsoDateTime")]
    #[schemars(with = "crate::IsoDateTime")]
    pub started_at: crate::IsoDateTime,
    #[serde(with = "checked_time_nullable")]
    #[ts(as = "Option<crate::IsoDateTime>")]
    #[schemars(with = "crate::serde_util::Nullable<crate::IsoDateTime>")]
    pub seen_at: Option<crate::IsoDateTime>,
    #[serde(with = "checked_time_nullable")]
    #[ts(as = "Option<crate::IsoDateTime>")]
    #[schemars(with = "crate::serde_util::Nullable<crate::IsoDateTime>")]
    pub activates_at: Option<crate::IsoDateTime>,
    #[serde(deserialize_with = "read_open")]
    pub requires_confirmation: bool,
}

fn read_required_nullable<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    Option::<T>::deserialize(d)
        .map_err(|_| serde::de::Error::custom("invalid storage cleanup value"))
}
fn read_present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d)
        .map(Some)
        .map_err(|_| serde::de::Error::custom("invalid storage cleanup value"))
}
fn read_open<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<T, D::Error> {
    T::deserialize(d).map_err(|_| serde::de::Error::custom("invalid storage cleanup value"))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StorageCleanupReportEntry {
    #[serde(deserialize_with = "read_open")]
    pub kind: StorageCleanupKind,
    #[serde(deserialize_with = "read_open")]
    pub outcome: StorageCleanupOutcome,
    pub reason: CleanupText,
    #[serde(deserialize_with = "read_required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<CleanupPath>")]
    pub path: Option<CleanupPath>,
    #[serde(default)]
    pub project_path: Option<CleanupPath>,
    #[serde(deserialize_with = "read_required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<crate::ThreadId>")]
    pub thread_id: Option<crate::ThreadId>,
    #[serde(deserialize_with = "read_required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<CleanupText>")]
    pub thread_title: Option<CleanupText>,
    #[serde(default, with = "nullable_count")]
    #[ts(as = "Option<u64>")]
    #[schemars(with = "Option<u64>", range(max = 9007199254740991u64))]
    pub bytes: Option<u64>,
    #[serde(default, with = "nullable_count")]
    #[ts(as = "Option<u64>")]
    #[schemars(with = "Option<u64>", range(max = 9007199254740991u64))]
    pub files: Option<u64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_present"
    )]
    #[ts(optional)]
    #[schemars(with = "CleanupText")]
    pub snapshot_ref: Option<CleanupText>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_present"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub planned: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StorageCleanupCounts {
    #[serde(with = "count")]
    #[ts(as = "u64")]
    #[schemars(with = "u64", range(max = 9007199254740991u64))]
    pub removed: u64,
    #[serde(with = "count")]
    #[ts(as = "u64")]
    #[schemars(with = "u64", range(max = 9007199254740991u64))]
    pub kept: u64,
    #[serde(with = "count")]
    #[ts(as = "u64")]
    #[schemars(with = "u64", range(max = 9007199254740991u64))]
    pub failed: u64,
}

mod report_entries {
    use super::StorageCleanupReportEntry;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    pub fn serialize<S: Serializer>(
        v: &[StorageCleanupReportEntry],
        s: S,
    ) -> Result<S::Ok, S::Error> {
        if v.len() > 200
            || serde_json::to_vec(v).map_or(true, |bytes| bytes.len() > 4 * 1024 * 1024)
        {
            return Err(serde::ser::Error::custom("invalid cleanup entries"));
        }
        v.serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Vec<StorageCleanupReportEntry>, D::Error> {
        let v = Vec::<StorageCleanupReportEntry>::deserialize(d)
            .map_err(|_| serde::de::Error::custom("invalid cleanup entries"))?;
        if v.len() > 200
            || serde_json::to_vec(&v).map_or(true, |bytes| bytes.len() > 4 * 1024 * 1024)
        {
            return Err(serde::de::Error::custom("invalid cleanup entries"));
        }
        Ok(v)
    }
}

mod trigger_value {
    use super::StorageCleanupTrigger;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    pub fn serialize<S: Serializer>(v: &StorageCleanupTrigger, s: S) -> Result<S::Ok, S::Error> {
        if v.as_str().encode_utf16().count() > 1024 {
            return Err(serde::ser::Error::custom("invalid cleanup trigger"));
        }
        v.serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<StorageCleanupTrigger, D::Error> {
        let v = StorageCleanupTrigger::deserialize(d)
            .map_err(|_| serde::de::Error::custom("invalid cleanup trigger"))?;
        if v.as_str().encode_utf16().count() > 1024 {
            return Err(serde::de::Error::custom("invalid cleanup trigger"));
        }
        Ok(v)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StorageCleanupReport {
    #[serde(with = "trigger_value")]
    #[ts(as = "StorageCleanupTrigger")]
    #[schemars(with = "StorageCleanupTrigger", length(max = 1024))]
    pub trigger: StorageCleanupTrigger,
    #[serde(with = "checked_time")]
    #[ts(as = "crate::IsoDateTime")]
    #[schemars(with = "crate::IsoDateTime")]
    pub started_at: crate::IsoDateTime,
    #[serde(with = "checked_time")]
    #[ts(as = "crate::IsoDateTime")]
    #[schemars(with = "crate::IsoDateTime")]
    pub finished_at: crate::IsoDateTime,
    #[serde(with = "report_entries")]
    #[ts(as = "Vec<StorageCleanupReportEntry>")]
    /// At most 200 entries, which serialize to at most 4 MiB (checked on read and write). The
    /// report's other fields are bounded and small (timestamps, counts, an optional preview), so a
    /// whole report stays far below [crate::limits::HOST_FRAME_MAX_BYTES].
    #[schemars(with = "Vec<StorageCleanupReportEntry>", length(max = 200))]
    pub entries: Vec<StorageCleanupReportEntry>,
    pub counts: StorageCleanupCounts,
    #[serde(with = "count")]
    #[ts(as = "u64")]
    #[schemars(with = "u64", range(max = 9007199254740991u64))]
    pub omitted_count: u64,
    #[serde(default, with = "count")]
    #[ts(as = "u64")]
    #[schemars(with = "u64", range(max = 9007199254740991u64))]
    pub bytes_freed: u64,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_present"
    )]
    #[ts(optional)]
    #[schemars(with = "WorktreeCleanupPreview")]
    pub worktree_preview: Option<WorktreeCleanupPreview>,
    /// The run that made this report (lane WC); absent from older hosts.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_present"
    )]
    #[ts(optional)]
    #[schemars(with = "CleanupRunId")]
    pub run_id: Option<CleanupRunId>,
}

/// One cleanup run on this host (lane WC, PRD worktree-cleanup-async R1-R3). `run_storage_cleanup`
/// and a preview "confirm" answer with the run they started or joined; the `storage_cleanup_run`
/// frame follows it from `running` to `finished` (progress at most about twice a second). A run
/// can make more than one pass (a confirm that arrived while a pass ran gets one more pass under the
/// same id); each pass publishes its report, and `checked`, `total` and `counts` describe the
/// current pass. `counts` of a finished run equal its last report's counts. `error` is set when the
/// run ended without a report (its last pass failed).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StorageCleanupRun {
    pub run_id: CleanupRunId,
    /// This run's number on this host since it started (1, 2, ...). Runs never overlap, so a run
    /// with a higher number started after this one ended.
    #[serde(with = "count")]
    #[ts(as = "u64")]
    #[schemars(with = "u64", range(max = 9007199254740991u64))]
    pub number: u64,
    #[serde(deserialize_with = "read_open")]
    pub state: StorageCleanupRunState,
    #[serde(with = "trigger_value")]
    #[ts(as = "StorageCleanupTrigger")]
    #[schemars(with = "StorageCleanupTrigger", length(max = 1024))]
    pub trigger: StorageCleanupTrigger,
    #[serde(with = "checked_time")]
    #[ts(as = "crate::IsoDateTime")]
    #[schemars(with = "crate::IsoDateTime")]
    pub started_at: crate::IsoDateTime,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_present"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::IsoDateTime")]
    pub finished_at: Option<crate::IsoDateTime>,
    /// Worktrees of the current pass with a final outcome so far.
    #[serde(with = "count")]
    #[ts(as = "u64")]
    #[schemars(with = "u64", range(max = 9007199254740991u64))]
    pub checked: u64,
    /// Worktrees the current pass looks at; 0 until its scan finished.
    #[serde(with = "count")]
    #[ts(as = "u64")]
    #[schemars(with = "u64", range(max = 9007199254740991u64))]
    pub total: u64,
    /// Removed, kept and failed so far in the current pass.
    pub counts: StorageCleanupCounts,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_present"
    )]
    #[ts(optional)]
    #[schemars(with = "CleanupText")]
    pub error: Option<CleanupText>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeSnapshot {
    #[serde(deserialize_with = "read_open")]
    pub thread_id: crate::ThreadId,
    pub worktree_path: CleanupPath,
    #[serde(deserialize_with = "read_required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<CleanupText>")]
    pub branch: Option<CleanupText>,
    #[serde(deserialize_with = "read_required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<CleanupText>")]
    pub base_ref: Option<CleanupText>,
    pub head_sha: CleanupText,
    pub snapshot_ref: CleanupText,
    pub snapshot_sha: CleanupText,
    #[serde(with = "checked_time")]
    #[ts(as = "crate::IsoDateTime")]
    #[schemars(with = "crate::IsoDateTime")]
    pub created_at: crate::IsoDateTime,
    pub reason: CleanupText,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadWorkspaceStatus {
    #[serde(deserialize_with = "read_open")]
    pub thread_id: crate::ThreadId,
    #[serde(deserialize_with = "read_open")]
    pub state: ThreadWorkspaceState,
    #[serde(deserialize_with = "read_required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<CleanupPath>")]
    pub worktree_path: Option<CleanupPath>,
    #[serde(deserialize_with = "read_required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<CleanupText>")]
    pub branch: Option<CleanupText>,
    #[serde(deserialize_with = "read_required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<WorktreeSnapshot>")]
    pub snapshot: Option<WorktreeSnapshot>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_present"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub setup_incomplete: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_present"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub recreatable: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadWorkspaceRestoreResult {
    #[serde(deserialize_with = "read_open")]
    pub thread_id: crate::ThreadId,
    pub worktree_path: CleanupPath,
    pub branch: CleanupText,
    pub head_sha: CleanupText,
    #[serde(deserialize_with = "read_open")]
    pub restored_from: WorkspaceRestoredFrom,
    #[serde(deserialize_with = "read_open")]
    pub setup_script: WorkspaceSetupScript,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_present"
    )]
    #[ts(optional)]
    #[schemars(with = "WorkspaceStartedFrom")]
    pub started_from: Option<WorkspaceStartedFrom>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CleanupPreviewResponse {
    Seen,
    Confirm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceRestoreMode {
    Restore,
    Fresh,
}
