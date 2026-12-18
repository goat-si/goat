//! Crash-safe, idempotent, race-free one-time legacy cutover state machine.

use rusqlite::Connection;

use crate::error::CacheError;
use crate::kv::{self, KvDurability, KvWrite, RESERVED_CUTOVER_NAMESPACE};
use crate::legacy_import::sources::{
    LegacyImportSources, StagedLegacyImport, stage_legacy_sources,
};
use crate::legacy_import::{MigrationPhase, MigrationReport};
use crate::shell_cards::{self, MAX_SHELL_CARD_BATCH_OPS};

/// Protected durable KV namespace storing cutover state (`NEVER` wiped by `clear_volatile()`
/// and blocked from generic KV mutations).
pub const CUTOVER_NAMESPACE: &str = RESERVED_CUTOVER_NAMESPACE;
/// Key holding JSON-encoded `MigrationPhase`.
pub const CUTOVER_PHASE_KEY: &str = "phase";
/// Key holding JSON-encoded `MigrationReport` (including `CleanupManifest`).
pub const CUTOVER_REPORT_KEY: &str = "report";

/// Reads the current persisted `MigrationReport` and `MigrationPhase` from `kv_entries`.
///
/// Fails closed if the phase is `ImportedPendingCleanup` or `Complete` while the persisted
/// report is missing, malformed, or phase-inconsistent (never fabricating an empty manifest).
pub fn read_migration_report_on_conn(
    conn: &Connection,
    now_ms: i64,
) -> Result<MigrationReport, CacheError> {
    let phase = read_phase(conn, now_ms)?;
    match phase {
        None => {
            if kv::get(conn, CUTOVER_NAMESPACE, CUTOVER_REPORT_KEY, now_ms)?.is_some() {
                return Err(CacheError::InvalidInput(
                    "orphaned cutover migration report present without phase marker".into(),
                ));
            }
            Ok(MigrationReport::default())
        }
        Some(MigrationPhase::Importing) => {
            if let Some(entry) = kv::get(conn, CUTOVER_NAMESPACE, CUTOVER_REPORT_KEY, now_ms)?
                && let Ok(mut report) = serde_json::from_str::<MigrationReport>(&entry.value)
            {
                report.phase = Some(MigrationPhase::Importing);
                return Ok(report);
            }
            Ok(MigrationReport {
                phase: Some(MigrationPhase::Importing),
                ..MigrationReport::default()
            })
        }
        Some(
            terminal_or_pending @ (MigrationPhase::ImportedPendingCleanup
            | MigrationPhase::Complete),
        ) => {
            let Some(entry) = kv::get(conn, CUTOVER_NAMESPACE, CUTOVER_REPORT_KEY, now_ms)? else {
                return Err(CacheError::InvalidInput(format!(
                    "cutover migration report missing for phase {terminal_or_pending:?}"
                )));
            };
            let report = serde_json::from_str::<MigrationReport>(&entry.value).map_err(|err| {
                CacheError::InvalidInput(format!(
                    "corrupt cutover migration report for phase {terminal_or_pending:?}: {err}"
                ))
            })?;
            if report.phase != Some(terminal_or_pending) {
                return Err(CacheError::InvalidInput(format!(
                    "cutover migration report phase {:?} does not match marker {:?}",
                    report.phase, terminal_or_pending
                )));
            }
            Ok(report)
        }
    }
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
    kv::ops::set_internal(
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
    kv::ops::set_internal(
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
    let existing = read_migration_report_on_conn(conn, now_ms)?;
    if matches!(
        existing.phase,
        Some(MigrationPhase::ImportedPendingCleanup | MigrationPhase::Complete)
    ) {
        return Ok(existing);
    }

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
    let existing = read_migration_report_on_conn(conn, now_ms)?;
    if matches!(
        existing.phase,
        Some(MigrationPhase::ImportedPendingCleanup | MigrationPhase::Complete)
    ) {
        return Ok(existing);
    }
    let staged = stage_legacy_sources(sources, now_ms)?;
    apply_staged_import(conn, &staged, now_ms)
}

/// Marks legacy cleanup verified and transitions `ImportedPendingCleanup -> Complete`.
///
/// Idempotent when already `Complete` (with a valid persisted report). Fails closed if migration
/// has not reached `ImportedPendingCleanup` or if the persisted report is missing/corrupt.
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
