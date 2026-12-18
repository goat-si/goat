//! Crash-safe legacy RN database & disk store cutover importer (`M1-C`).
//!
//! Disjoint lane ownership: `M1-C` owns `crates/goat2-client-cache/src/legacy_import.rs`.

use serde::{Deserialize, Serialize};

/// Durable cutover migration checkpoint persisted in `kv_entries` (RFC Section 1.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MigrationPhase {
    Importing,
    ImportedPendingCleanup,
    Complete,
}

/// Manifest of legacy RN files, `note_outbox` keys, and App Group keys pending idempotent cleanup
/// before network reconnects or outbox dispatch begin.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupManifest {
    pub legacy_file_paths: Vec<String>,
    pub note_outbox_keys: Vec<String>,
    pub app_group_keys: Vec<String>,
}

/// Summary returned after importing legacy RN SQLite databases and disk stores.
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
