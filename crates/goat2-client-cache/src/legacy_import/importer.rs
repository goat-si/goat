//! Crash-safe, idempotent, race-free one-time legacy cutover state machine.

use rusqlite::Connection;

use crate::error::CacheError;
use crate::kv::{self, KvDurability, KvWrite};
use crate::legacy_import::sources::{
    LegacyImportSources, StagedLegacyImport, stage_legacy_sources,
};
use crate::legacy_import::{MigrationPhase, MigrationReport};
use crate::shell_cards::{self, MAX_SHELL_CARD_BATCH_OPS};

/// Protected durable KV namespace storing cutover state (`NEVER` wiped by `clear_volatile()`).
pub const CUTOVER_NAMESPACE: &str = "cutover";
/// Key holding JSON-encoded `MigrationPhase`.
pub const CUTOVER_PHASE_KEY: &str = "phase";
/// Key holding JSON-encoded `MigrationReport` (including `CleanupManifest`).
pub const CUTOVER_REPORT_KEY: &str = "report";

/// Reads the current persisted `MigrationReport` and `MigrationPhase` from `kv_entries`.
pub fn read_migration_report_on_conn(
    conn: &Connection,
    now_ms: i64,
) -> Result<MigrationReport, CacheError> {
    let phase = read_phase(conn, now_ms)?;
    if let Some(entry) = kv::get(conn, CUTOVER_NAMESPACE, CUTOVER_REPORT_KEY, now_ms)?
        && let Ok(mut report) = serde_json::from_str::<MigrationReport>(&entry.value)
    {
        report.phase = phase;
        return Ok(report);
    }
    Ok(MigrationReport {
        phase,
        ..MigrationReport::default()
    })
}

fn read_phase(conn: &Connection, now_ms: i64) -> Result<Option<MigrationPhase>, CacheError> {
    let Some(entry) = kv::get(conn, CUTOVER_NAMESPACE, CUTOVER_PHASE_KEY, now_ms)? else {
        return Ok(None);
    };
    serde_json::from_str::<MigrationPhase>(&entry.value)
        .map(Some)
        .map_err(|err| {
            CacheError::InvalidInput(format!("corrupt cutover migration phase marker: {err}"))
        })
}

fn persist_phase_and_report(
    conn: &Connection,
    phase: MigrationPhase,
    report: &MigrationReport,
    now_ms: i64,
) -> Result<(), CacheError> {
    let phase_json = serde_json::to_string(&phase).map_err(|err| {
        CacheError::InvalidInput(format!("failed to encode migration phase: {err}"))
    })?;
    let report_json = serde_json::to_string(report).map_err(|err| {
        CacheError::InvalidInput(format!("failed to encode migration report: {err}"))
    })?;
    kv::set(
        conn,
        &KvWrite {
            namespace: CUTOVER_NAMESPACE.to_owned(),
            key: CUTOVER_PHASE_KEY.to_owned(),
            value: phase_json,
            durability: KvDurability::Durable,
            expires_at_ms: None,
            updated_at_ms: now_ms,
        },
    )?;
    kv::set(
        conn,
        &KvWrite {
            namespace: CUTOVER_NAMESPACE.to_owned(),
            key: CUTOVER_REPORT_KEY.to_owned(),
            value: report_json,
            durability: KvDurability::Durable,
            expires_at_ms: None,
            updated_at_ms: now_ms,
        },
    )?;
    Ok(())
}

/// Applies pre-staged legacy data inside the caller's active `BEGIN IMMEDIATE` transaction.
///
/// Double-checks `cutover/phase` under the write lock so concurrent callers never double-import.
/// If a prior run crashed in `Importing`, idempotent upserts safely complete and advance the
/// marker to `ImportedPendingCleanup`.
pub fn apply_staged_import(
    conn: &Connection,
    staged: &StagedLegacyImport,
    now_ms: i64,
) -> Result<MigrationReport, CacheError> {
    let existing_phase = read_phase(conn, now_ms)?;
    if matches!(
        existing_phase,
        Some(MigrationPhase::ImportedPendingCleanup | MigrationPhase::Complete)
    ) {
        return read_migration_report_on_conn(conn, now_ms);
    }

    // Record `Importing` first inside the transaction (survives explicit multi-step tooling too).
    let importing_report = MigrationReport {
        phase: Some(MigrationPhase::Importing),
        ..MigrationReport::default()
    };
    persist_phase_and_report(conn, MigrationPhase::Importing, &importing_report, now_ms)?;

    for write in &staged.kv_writes {
        kv::set(conn, write)?;
    }
    for chunk in staged.shell_cards.chunks(MAX_SHELL_CARD_BATCH_OPS) {
        shell_cards::upsert_cards(conn, chunk)?;
    }

    let final_report = MigrationReport {
        phase: Some(MigrationPhase::ImportedPendingCleanup),
        imported_kv_entries: staged.imported_kv_entries,
        imported_shell_cards: staged.imported_shell_cards,
        imported_outbox_entries: staged.imported_outbox_entries,
        imported_drafts: staged.imported_drafts,
        cleanup_manifest: staged.cleanup_manifest.clone(),
    };
    persist_phase_and_report(
        conn,
        MigrationPhase::ImportedPendingCleanup,
        &final_report,
        now_ms,
    )?;
    Ok(final_report)
}

/// Convenience helper for callers holding a direct connection inside a transaction.
pub fn run_legacy_import_on_conn(
    conn: &Connection,
    sources: &LegacyImportSources,
    now_ms: i64,
) -> Result<MigrationReport, CacheError> {
    let existing_phase = read_phase(conn, now_ms)?;
    if matches!(
        existing_phase,
        Some(MigrationPhase::ImportedPendingCleanup | MigrationPhase::Complete)
    ) {
        return read_migration_report_on_conn(conn, now_ms);
    }
    let staged = stage_legacy_sources(sources, now_ms)?;
    apply_staged_import(conn, &staged, now_ms)
}

/// Marks legacy cleanup verified and transitions `ImportedPendingCleanup -> Complete`.
///
/// Idempotent when already `Complete`. Fails closed if migration has not yet reached
/// `ImportedPendingCleanup`.
pub fn confirm_cleanup_complete_on_conn(
    conn: &Connection,
    now_ms: i64,
) -> Result<MigrationReport, CacheError> {
    let current = read_migration_report_on_conn(conn, now_ms)?;
    match current.phase {
        Some(MigrationPhase::Complete) => Ok(current),
        Some(MigrationPhase::ImportedPendingCleanup) => {
            let done = MigrationReport {
                phase: Some(MigrationPhase::Complete),
                ..current
            };
            persist_phase_and_report(conn, MigrationPhase::Complete, &done, now_ms)?;
            Ok(done)
        }
        other => Err(CacheError::InvalidInput(format!(
            "cannot confirm legacy cleanup in phase {other:?}; expected ImportedPendingCleanup"
        ))),
    }
}
