//! Resumable migration from React Native storage to the sibling shell store.

pub mod importer;
mod snapshot;
pub mod sources;
mod sources_legacy_dbs;
pub mod store;
mod validate;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_edge;
#[cfg(test)]
mod tests_validate;

use serde::{Deserialize, Serialize};

pub use importer::{
    CUTOVER_NAMESPACE, CUTOVER_PHASE_KEY, CUTOVER_REPORT_KEY, apply_staged_import,
    confirm_cleanup_complete_on_conn, read_migration_report_on_conn, run_legacy_import_on_conn,
};
pub use sources::{
    AppGroupEntry, LegacyImportSources, MAX_LEGACY_FILE_BYTES, MAX_LEGACY_FILES, MAX_LEGACY_ROWS,
    MAX_STAGED_IMPORT_BYTES, StagedLegacyImport, stage_legacy_sources,
};
pub use store::{SHELL_STORE_SCHEMA_VERSION, ShellStoreSchema, SiblingShellStore};

/// Durable phase in `kv_entries` with fixed variants (`sibling_store_seam.rs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MigrationPhase {
    Importing,
    ImportedPendingCleanup,
    Complete,
}

/// Finish idempotent cleanup before reconnecting or dispatching the outbox. Fields are fixed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupManifest {
    pub legacy_file_paths: Vec<String>,
    pub note_outbox_keys: Vec<String>,
    pub app_group_keys: Vec<String>,
}

/// Import totals and cleanup targets with fixed layout (`sibling_store_seam.rs`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationReport {
    pub phase: Option<MigrationPhase>,
    pub imported_kv_entries: u64,
    pub imported_shell_cards: u64,
    pub imported_outbox_entries: u64,
    pub imported_drafts: u64,
    pub cleanup_manifest: CleanupManifest,
}
