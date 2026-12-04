//! Additive wire types for importing non-secret settings from GOAT 2 (Dev) into a Nightly or
//! Release host.
//!
//! Never carries paths, credentials, secrets, provider login homes, Pen state, or threads.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Availability and one-time prompt state advertised on `HostFrame::HostStatus` for a Nightly or
/// Release host when a distinct GOAT 2 (Dev) data directory exists on the same machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DevImportStatus {
    /// True when this Nightly/Release host found a local GOAT 2 (Dev) data dir with importable
    /// settings, provider instances, projects, or approved setup scripts.
    pub available: bool,
    /// True at most once on a fresh Nightly/Release data dir until the person imports or
    /// dismisses the prompt.
    pub offer_prompt: bool,
}

/// Outcome for one imported category during `import_from_dev`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DevImportSectionStatus {
    /// Imported cleanly into a target file that did not yet exist.
    Imported,
    /// Target already had its own file on disk, so it was left untouched.
    SkippedExisting,
    /// Source GOAT 2 (Dev) data dir had no data for this category.
    NotFound,
}

/// Summary returned by `import_from_dev` (`command_result.value.devImport`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DevImportReport {
    pub settings: DevImportSectionStatus,
    pub provider_instances: DevImportSectionStatus,
    /// Number of provider instances imported from Dev's `provider-instances.json`.
    pub provider_instances_imported: u32,
    pub projects: DevImportSectionStatus,
    /// Number of live projects re-registered from Dev's `projects.json`.
    pub projects_imported: u32,
    /// Number of Dev projects skipped (missing folder, duplicate workspace, or inside Dev's data dir).
    pub projects_skipped: u32,
    pub approved_setup_scripts: DevImportSectionStatus,
    /// Number of approved setup script / hook digests imported from Dev's `approved-setup-scripts.json`.
    pub approved_setup_scripts_imported: u32,
}
