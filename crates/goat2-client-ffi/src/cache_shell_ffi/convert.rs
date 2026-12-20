//! Pure conversions between `goat2-client-cache` domain types and `cache_shell_ffi` UniFFI types.

use std::path::PathBuf;

use goat2_client_cache::fts::{FtsHit, FtsSearchQuery};
use goat2_client_cache::kv::{KvDurability, KvEntry, KvStats, KvWrite};
use goat2_client_cache::legacy_import::{
    AppGroupEntry, CleanupManifest, LegacyImportSources, MigrationPhase, MigrationReport,
};
use goat2_client_cache::shell_cards::{
    ShellCardBucketCount, ShellCardCountFilter, ShellCardCounts, ShellCardCursor, ShellCardDelta,
    ShellCardKey, ShellCardPage, ShellCardPageQuery, ShellCardSyncReport, ShellCardUpsert,
};
use goat2_client_cache::{CacheError, QuiesceOutcome, QuiesceReport};

use crate::cache::{CacheCheckpoint, CachePhase, CacheQuiesceOutcome, CacheQuiesceReport};
use crate::cache_shell_ffi::types::{
    CacheShellError, FfiAppGroupEntry, FfiCleanupManifest, FfiFtsHit, FfiFtsSearchQuery,
    FfiKvDurability, FfiKvEntry, FfiKvStats, FfiKvWrite, FfiLegacyImportSources, FfiMigrationPhase,
    FfiMigrationReport, FfiShellCard, FfiShellCardBucketCount, FfiShellCardCountFilter,
    FfiShellCardCounts, FfiShellCardCursor, FfiShellCardDelta, FfiShellCardKey, FfiShellCardPage,
    FfiShellCardPageQuery, FfiShellCardSyncReport,
};

impl From<CacheError> for CacheShellError {
    fn from(err: CacheError) -> Self {
        match err {
            CacheError::Paused => CacheShellError::Paused,
            CacheError::Suspended => CacheShellError::Suspended,
            CacheError::Faulted => CacheShellError::Faulted,
            CacheError::StaleGeneration { submitted, current } => {
                CacheShellError::StaleGeneration { submitted, current }
            }
            CacheError::Interrupted => CacheShellError::Interrupted,
            CacheError::Busy { waited_ms } => CacheShellError::Busy { waited_ms },
            CacheError::InvalidInput(reason) => CacheShellError::InvalidInput { reason },
            other => CacheShellError::Storage {
                reason: other.to_string(),
            },
        }
    }
}

pub(crate) fn quiesce_report_from_crate(
    report: QuiesceReport,
    phase: CachePhase,
) -> CacheQuiesceReport {
    CacheQuiesceReport {
        outcome: match report.outcome {
            QuiesceOutcome::Closed => CacheQuiesceOutcome::Closed,
            QuiesceOutcome::CloseFailed => CacheQuiesceOutcome::CloseFailed,
            QuiesceOutcome::Joined => CacheQuiesceOutcome::Joined,
            QuiesceOutcome::AlreadyQuiescent => CacheQuiesceOutcome::AlreadyQuiescent,
            QuiesceOutcome::Stale => CacheQuiesceOutcome::Stale,
        },
        generation: report.generation,
        phase,
        drained_writes: report.drained_writes,
        cancelled_writes: report.cancelled_writes,
        interrupted_reads: report.interrupted_reads,
        deadline_expired: report.deadline_expired,
        checkpoint: report.checkpoint.map(CacheCheckpoint::from),
        resumed_during_drain: report.resumed_during_drain,
        open_connections_after: report.open_connections_after,
        active_transactions_after: report.active_transactions_after,
        close_failures: report.close_failures,
        elapsed_micros: report.elapsed_micros,
    }
}

pub(crate) fn early_quiesce_report(
    outcome: CacheQuiesceOutcome,
    generation: u64,
    phase: CachePhase,
    open_connections_after: u32,
    active_transactions_after: u32,
    close_failures: u32,
) -> CacheQuiesceReport {
    CacheQuiesceReport {
        outcome,
        generation,
        phase,
        drained_writes: 0,
        cancelled_writes: 0,
        interrupted_reads: 0,
        deadline_expired: false,
        checkpoint: None,
        resumed_during_drain: false,
        open_connections_after,
        active_transactions_after,
        close_failures,
        elapsed_micros: 0,
    }
}

impl From<KvEntry> for FfiKvEntry {
    fn from(entry: KvEntry) -> Self {
        Self {
            namespace: entry.namespace,
            key: entry.key,
            value: entry.value,
            updated_at_ms: entry.updated_at_ms,
        }
    }
}

impl From<FfiKvDurability> for KvDurability {
    fn from(value: FfiKvDurability) -> Self {
        match value {
            FfiKvDurability::Volatile => KvDurability::Volatile,
            FfiKvDurability::Durable => KvDurability::Durable,
        }
    }
}

impl From<FfiKvWrite> for KvWrite {
    fn from(w: FfiKvWrite) -> Self {
        Self {
            namespace: w.namespace,
            key: w.key,
            value: w.value,
            durability: w.durability.into(),
            expires_at_ms: w.expires_at_ms,
            updated_at_ms: w.updated_at_ms,
        }
    }
}

impl From<KvStats> for FfiKvStats {
    fn from(s: KvStats) -> Self {
        Self {
            total_entries: s.total_entries,
            durable_entries: s.durable_entries,
            volatile_entries: s.volatile_entries,
            total_bytes: s.total_bytes,
            durable_bytes: s.durable_bytes,
            volatile_bytes: s.volatile_bytes,
        }
    }
}

impl From<FfiShellCard> for ShellCardUpsert {
    fn from(c: FfiShellCard) -> Self {
        Self {
            environment_id: c.environment_id,
            thread_id: c.thread_id,
            kind: c.kind,
            title: c.title,
            subtitle: c.subtitle,
            project_id: c.project_id,
            status: c.status,
            owned: c.owned,
            unread_count: c.unread_count,
            sort_ts_ms: c.sort_ts_ms,
            json_blob: c.json_blob,
        }
    }
}

impl From<ShellCardUpsert> for FfiShellCard {
    fn from(c: ShellCardUpsert) -> Self {
        Self {
            environment_id: c.environment_id,
            thread_id: c.thread_id,
            kind: c.kind,
            title: c.title,
            subtitle: c.subtitle,
            project_id: c.project_id,
            status: c.status,
            owned: c.owned,
            unread_count: c.unread_count,
            sort_ts_ms: c.sort_ts_ms,
            json_blob: c.json_blob,
        }
    }
}

impl From<FfiShellCardCursor> for ShellCardCursor {
    fn from(c: FfiShellCardCursor) -> Self {
        Self {
            updated_at_ms: c.updated_at_ms,
            thread_id: c.thread_id,
            environment_id: c.environment_id,
        }
    }
}

impl From<ShellCardCursor> for FfiShellCardCursor {
    fn from(c: ShellCardCursor) -> Self {
        Self {
            updated_at_ms: c.updated_at_ms,
            thread_id: c.thread_id,
            environment_id: c.environment_id,
        }
    }
}

impl From<FfiShellCardPageQuery> for ShellCardPageQuery {
    fn from(q: FfiShellCardPageQuery) -> Self {
        Self {
            environment_id: q.environment_id,
            kind: q.kind,
            status: q.status,
            owned_only: q.owned_only,
            cursor: q.cursor.map(Into::into),
            limit: q.limit,
        }
    }
}

impl From<ShellCardPage> for FfiShellCardPage {
    fn from(p: ShellCardPage) -> Self {
        Self {
            items: p.items.into_iter().map(Into::into).collect(),
            next_cursor: p.next_cursor.map(Into::into),
            has_more: p.has_more,
        }
    }
}

impl From<FfiShellCardCountFilter> for ShellCardCountFilter {
    fn from(f: FfiShellCardCountFilter) -> Self {
        Self {
            environment_id: f.environment_id,
            kind: f.kind,
            owned_only: f.owned_only,
        }
    }
}

impl From<ShellCardBucketCount> for FfiShellCardBucketCount {
    fn from(b: ShellCardBucketCount) -> Self {
        Self {
            key: b.key,
            count: b.count,
            unread_total: b.unread_total,
        }
    }
}

impl From<ShellCardCounts> for FfiShellCardCounts {
    fn from(c: ShellCardCounts) -> Self {
        Self {
            total: c.total,
            owned_total: c.owned_total,
            unread_total: c.unread_total,
            by_environment: c.by_environment.into_iter().map(Into::into).collect(),
            by_status: c.by_status.into_iter().map(Into::into).collect(),
            by_kind: c.by_kind.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<FfiShellCardKey> for ShellCardKey {
    fn from(k: FfiShellCardKey) -> Self {
        Self {
            environment_id: k.environment_id,
            thread_id: k.thread_id,
        }
    }
}

impl From<FfiShellCardDelta> for ShellCardDelta {
    fn from(d: FfiShellCardDelta) -> Self {
        Self {
            upserts: d.upserts.into_iter().map(Into::into).collect(),
            deletes: d.deletes.into_iter().map(Into::into).collect(),
            prune_environment_id: d.prune_environment_id,
            prune_before_ts_ms: d.prune_before_ts_ms,
        }
    }
}

impl From<ShellCardSyncReport> for FfiShellCardSyncReport {
    fn from(r: ShellCardSyncReport) -> Self {
        Self {
            upserted: r.upserted,
            deleted: r.deleted,
            pruned: r.pruned,
        }
    }
}

impl From<FtsHit> for FfiFtsHit {
    fn from(h: FtsHit) -> Self {
        Self {
            environment_id: h.environment_id,
            thread_id: h.thread_id,
            kind: h.kind,
            title: h.title,
            subtitle: h.subtitle,
            sort_ts_ms: h.sort_ts_ms,
        }
    }
}

impl From<FfiFtsSearchQuery> for FtsSearchQuery {
    fn from(q: FfiFtsSearchQuery) -> Self {
        Self {
            query: q.query,
            environment_id: q.environment_id,
            kind: q.kind,
            owned_only: q.owned_only,
            limit: q.limit,
        }
    }
}

impl From<MigrationPhase> for FfiMigrationPhase {
    fn from(p: MigrationPhase) -> Self {
        match p {
            MigrationPhase::Importing => FfiMigrationPhase::Importing,
            MigrationPhase::ImportedPendingCleanup => FfiMigrationPhase::ImportedPendingCleanup,
            MigrationPhase::Complete => FfiMigrationPhase::Complete,
        }
    }
}

impl From<CleanupManifest> for FfiCleanupManifest {
    fn from(m: CleanupManifest) -> Self {
        Self {
            legacy_file_paths: m.legacy_file_paths,
            note_outbox_keys: m.note_outbox_keys,
            app_group_keys: m.app_group_keys,
        }
    }
}

impl From<MigrationReport> for FfiMigrationReport {
    fn from(r: MigrationReport) -> Self {
        Self {
            phase: r.phase.map(Into::into),
            imported_kv_entries: r.imported_kv_entries,
            imported_shell_cards: r.imported_shell_cards,
            imported_outbox_entries: r.imported_outbox_entries,
            imported_drafts: r.imported_drafts,
            cleanup_manifest: r.cleanup_manifest.into(),
        }
    }
}

impl From<FfiAppGroupEntry> for AppGroupEntry {
    fn from(e: FfiAppGroupEntry) -> Self {
        Self {
            key: e.key,
            value: e.value,
        }
    }
}

impl From<FfiLegacyImportSources> for LegacyImportSources {
    fn from(s: FfiLegacyImportSources) -> Self {
        Self {
            hot_shell_db_path: s.hot_shell_db_path.map(PathBuf::from),
            client_db_path: s.client_db_path.map(PathBuf::from),
            conversations_db_path: s.conversations_db_path.map(PathBuf::from),
            thread_outbox_dir: s.thread_outbox_dir.map(PathBuf::from),
            app_group_entries: s.app_group_entries.into_iter().map(Into::into).collect(),
        }
    }
}
