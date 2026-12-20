//! Crash-safe legacy RN database & disk store cutover importer and unified sibling shell store (`M1-C`).
//!
//! Disjoint lane ownership: `M1-C` owns `crates/goat2-client-cache/src/legacy_import.rs` and `legacy_import/**`.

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

/// Durable cutover migration checkpoint persisted in `kv_entries` (RFC Section 1.4).
///
/// Variant layout is frozen by `M1-0` (`sibling_store_seam.rs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MigrationPhase {
    Importing,
    ImportedPendingCleanup,
    Complete,
}

/// Manifest of legacy RN files, `note_outbox` keys, and App Group keys pending idempotent cleanup
/// before network reconnects or outbox dispatch begin.
///
/// Field layout is frozen by `M1-0` (`sibling_store_seam.rs`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupManifest {
    pub legacy_file_paths: Vec<String>,
    pub note_outbox_keys: Vec<String>,
    pub app_group_keys: Vec<String>,
}

/// Summary returned after importing legacy RN SQLite databases and disk stores.
///
/// Field layout is frozen by `M1-0` (`sibling_store_seam.rs`).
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
