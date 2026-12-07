//! Startup recovery (design section 5, "Startup recovery"). Runs at open with `store.lock` held, so
//! no other writer exists; every step is idempotent, so a crash during recovery is finished by the
//! next open.

use std::fs;
use std::path::Path;

use rusqlite::{OptionalExtension, TransactionBehavior, params};

use super::sqlite::sql;
use super::{ArtifactStore, FailPoint, Stop, blobs, hash_in_use};

/// What startup recovery found and fixed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RecoveryReport {
    /// Files left in `blobs/tmp/` by writers that died.
    pub tmp_files_removed: u64,
    /// `pending_blob_writes` intents released (their reservations with them).
    pub intents_released: u64,
    /// Final blob files no row references (e.g. a crash after rename before commit).
    pub orphan_blobs_removed: u64,
    /// Blob rows with no version left, unlinked and dropped.
    pub unreferenced_blobs_removed: u64,
    /// Blob rows whose `ref_count` did not match their versions.
    pub ref_counts_repaired: u64,
    /// Files under `blobs/` the store never writes; left alone, outside the logical quota.
    pub unknown_files: u64,
    pub unknown_file_bytes: u64,
    /// `window.goat.storage` files of artifacts that no longer exist (P1-C).
    pub kv_orphans_removed: u64,
}

pub(super) fn recover(store: &ArtifactStore) -> Result<RecoveryReport, Stop> {
    let root = store.root().to_path_buf();
    let mut report = RecoveryReport::default();

    // 1. tmp files. Every scan below fails closed: an entry or file type that cannot be read could
    // be a file no row accounts for, so the open refuses instead of guessing.
    for (entry, kind) in entries(store, &blobs::tmp_dir(&root))? {
        if entry.file_name().to_string_lossy().ends_with(".tmp") {
            // A tmp file that stays would be disk use no row accounts for.
            if !kind.is_file() {
                return Err(io());
            }
            blobs::remove_if_exists(&entry.path()).map_err(|_| io())?;
            report.tmp_files_removed += 1;
        } else {
            count_unknown(&mut report, &entry, kind);
        }
    }

    // 2. ref_count repair before any GC, so a wrong zero never deletes a referenced blob. Then the
    // GC grace (P1-C): a referenced row carries no stamp, and an unreferenced one without a stamp
    // (a schema 2 row, or a counter repaired to 0) starts its grace now.
    {
        let mut conn = store.writer();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql)?;
        let repaired = tx
            .execute(
                "UPDATE blobs SET ref_count = (SELECT COUNT(*) FROM artifact_versions v WHERE v.blob_sha256 = blobs.blob_sha256) WHERE ref_count != (SELECT COUNT(*) FROM artifact_versions v WHERE v.blob_sha256 = blobs.blob_sha256)",
                [],
            )
            .map_err(sql)?;
        tx.execute(
            "UPDATE blobs SET unreferenced_at_ms = NULL WHERE ref_count > 0 AND unreferenced_at_ms IS NOT NULL",
            [],
        )
        .map_err(sql)?;
        super::stamp_unreferenced(&tx, store.now())?;
        tx.commit().map_err(sql)?;
        report.ref_counts_repaired = repaired as u64;
    }

    // 3. Intents of writers that died (pending or aborted), one transaction each.
    let intents: Vec<(String, String)> = {
        let conn = store.writer();
        let mut stmt = conn
            .prepare("SELECT intent_id, blob_sha256 FROM pending_blob_writes ORDER BY intent_id")
            .map_err(sql)?;
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(sql)?
            .collect::<Result<_, _>>()
            .map_err(sql)?
    };
    for (intent_id, sha) in intents {
        let mut conn = store.writer();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql)?;
        let exists: bool = tx
            .query_row(
                "SELECT 1 FROM pending_blob_writes WHERE intent_id = ?1",
                params![intent_id],
                |_| Ok(true),
            )
            .optional()
            .map_err(sql)?
            .unwrap_or(false);
        if !exists {
            continue;
        }
        if !hash_in_use(&tx, &sha, Some(&intent_id))? && blobs::is_sha256_hex(&sha) {
            store.fail(FailPoint::RecoveryBeforeUnlink)?;
            blobs::remove_if_exists(&blobs::final_path(&root, &sha)).map_err(|_| io())?;
            store.fail(FailPoint::RecoveryAfterUnlink)?;
        }
        tx.execute(
            "DELETE FROM pending_blob_writes WHERE intent_id = ?1",
            params![intent_id],
        )
        .map_err(sql)?;
        tx.commit().map_err(sql)?;
        report.intents_released += 1;
    }

    // 4. Orphan final files: a well-formed hash name with no blob row.
    let sha_dir = blobs::sha_dir(&root);
    for (ab, ab_kind) in entries(store, &sha_dir)? {
        if !ab_kind.is_dir() {
            count_unknown(&mut report, &ab, ab_kind);
            continue;
        }
        for (cd, cd_kind) in entries(store, &ab.path())? {
            if !cd_kind.is_dir() {
                count_unknown(&mut report, &cd, cd_kind);
                continue;
            }
            for (file, kind) in entries(store, &cd.path())? {
                let name = file.file_name().to_string_lossy().into_owned();
                let well_placed = blobs::sha_of_file_name(&name)
                    .filter(|sha| kind.is_file() && blobs::final_path(&root, sha) == file.path());
                let Some(sha) = well_placed else {
                    count_unknown(&mut report, &file, kind);
                    continue;
                };
                let conn = store.writer();
                let known: bool = conn
                    .query_row(
                        "SELECT EXISTS (SELECT 1 FROM blobs WHERE blob_sha256 = ?1) OR EXISTS (SELECT 1 FROM pending_blob_writes WHERE blob_sha256 = ?1)",
                        params![sha],
                        |r| r.get(0),
                    )
                    .map_err(sql)?;
                if !known {
                    blobs::remove_if_exists(&file.path()).map_err(|_| io())?;
                    report.orphan_blobs_removed += 1;
                }
            }
        }
    }
    // Other entries directly under blobs/ (besides tmp and sha256).
    for (entry, kind) in entries(store, &blobs::blobs_dir(&root))? {
        let name = entry.file_name();
        if name != "tmp" && name != "sha256" {
            count_unknown(&mut report, &entry, kind);
        }
    }

    // 5. Unreferenced blob rows.
    report.unreferenced_blobs_removed = store.gc()?;

    // 6. Storage files of deleted artifacts (a delete whose unlink failed, or a write that raced
    // the delete). Best effort: the files are outside the blob quota and hold no blob.
    let known: std::collections::HashSet<String> = {
        let conn = store.writer();
        let mut stmt = conn
            .prepare("SELECT artifact_id FROM artifacts")
            .map_err(sql)?;
        stmt.query_map([], |r| r.get(0))
            .map_err(sql)?
            .collect::<Result<_, _>>()
            .map_err(sql)?
    };
    report.kv_orphans_removed = store
        .kv()
        .sweep_orphans(&|id| known.contains(id.as_str()))
        .unwrap_or(0);
    Ok(report)
}

/// Every entry of a directory with its file type (not following symlinks); any read error stops
/// recovery.
fn entries(store: &ArtifactStore, dir: &Path) -> Result<Vec<(fs::DirEntry, fs::FileType)>, Stop> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).map_err(|_| io())? {
        let entry = entry.map_err(|_| io())?;
        store.fail(FailPoint::RecoveryScanEntry)?;
        let kind = entry.file_type().map_err(|_| io())?;
        out.push((entry, kind));
    }
    Ok(out)
}

fn count_unknown(report: &mut RecoveryReport, entry: &fs::DirEntry, kind: fs::FileType) {
    report.unknown_files += 1;
    if kind.is_file() {
        report.unknown_file_bytes += entry.metadata().map_or(0, |m| m.len());
    }
}

fn io() -> Stop {
    Stop::Err(super::err(
        super::Code::IoError,
        "could not read the artifact store directories",
    ))
}
