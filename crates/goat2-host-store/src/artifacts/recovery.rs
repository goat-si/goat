//! Startup recovery (design section 5, "Startup recovery"). Runs at open with `store.lock` held, so
//! no other writer exists; every step is idempotent, so a crash during recovery is finished by the
//! next open.

use std::fs;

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
}

pub(super) fn recover(store: &ArtifactStore) -> Result<RecoveryReport, Stop> {
    let root = store.root().to_path_buf();
    let mut report = RecoveryReport::default();

    // 1. tmp files.
    for entry in fs::read_dir(blobs::tmp_dir(&root))
        .map_err(|_| io())?
        .flatten()
    {
        let is_file = entry.file_type().is_ok_and(|t| t.is_file());
        if is_file && entry.file_name().to_string_lossy().ends_with(".tmp") {
            // Fail closed: a tmp file that stays would be disk use no row accounts for.
            blobs::remove_if_exists(&entry.path()).map_err(|_| io())?;
            report.tmp_files_removed += 1;
        } else {
            count_unknown(&mut report, &entry);
        }
    }

    // 2. ref_count repair before any GC, so a wrong zero never deletes a referenced blob.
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
    for ab in fs::read_dir(&sha_dir).map_err(|_| io())?.flatten() {
        if !ab.file_type().is_ok_and(|t| t.is_dir()) {
            count_unknown(&mut report, &ab);
            continue;
        }
        for cd in fs::read_dir(ab.path()).map_err(|_| io())?.flatten() {
            if !cd.file_type().is_ok_and(|t| t.is_dir()) {
                count_unknown(&mut report, &cd);
                continue;
            }
            for file in fs::read_dir(cd.path()).map_err(|_| io())?.flatten() {
                let name = file.file_name().to_string_lossy().into_owned();
                let well_placed = blobs::sha_of_file_name(&name).filter(|sha| {
                    file.file_type().is_ok_and(|t| t.is_file())
                        && blobs::final_path(&root, sha) == file.path()
                });
                let Some(sha) = well_placed else {
                    count_unknown(&mut report, &file);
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
                if !known && blobs::remove_if_exists(&file.path()).is_ok() {
                    report.orphan_blobs_removed += 1;
                }
            }
        }
    }
    // Other entries directly under blobs/ (besides tmp and sha256).
    for entry in fs::read_dir(blobs::blobs_dir(&root))
        .map_err(|_| io())?
        .flatten()
    {
        let name = entry.file_name();
        if name != "tmp" && name != "sha256" {
            count_unknown(&mut report, &entry);
        }
    }

    // 5. Unreferenced blob rows.
    report.unreferenced_blobs_removed = store.gc()?;
    Ok(report)
}

fn count_unknown(report: &mut RecoveryReport, entry: &fs::DirEntry) {
    report.unknown_files += 1;
    report.unknown_file_bytes += entry
        .metadata()
        .map_or(0, |m| if m.is_file() { m.len() } else { 0 });
}

fn io() -> Stop {
    Stop::Err(super::err(
        super::Code::IoError,
        "could not read the artifact store directories",
    ))
}
