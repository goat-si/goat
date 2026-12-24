//! The background check of the whole store (`docs/design/artifacts-library.md`, "Sweep"). It runs
//! after open while the store is used, in steps small enough that a writer hardly waits. A step
//! moves on before it works, so one that fails is skipped and the next sweep tries it again.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::Duration;

use super::recovery::{count_unknown, entries, io};
use super::*;

/// Rows or files one step looks at.
const BATCH: usize = 256;
/// Blob folders one step looks at; most hold one or two files.
const FOLDERS: usize = 64;
/// Artifacts one step of the library stage looks at; it may read the text of each.
const ARTIFACTS: usize = 32;
/// Texts one transaction indexes.
const DIGESTS: usize = 4;
const PAUSE: Duration = Duration::from_millis(5);

enum Stage {
    /// Blob rows after this hash still need their reference count checked.
    RefCounts(String),
    /// First level blob folders to open, and second level ones to look into.
    BlobFiles(VecDeque<PathBuf>, VecDeque<PathBuf>),
    /// Artifacts with a storage file (`None` until they are listed).
    Storage(Option<Vec<ArtifactId>>),
    Totals,
    /// Artifacts after this id still need to be filed and indexed.
    Library(String),
    /// The merge that drops deleted words, with what [search::merge_step] continues from.
    Words(Option<i64>),
    Done,
}

/// One pass over the store and what it found so far.
pub struct Sweep {
    stage: Stage,
    pub report: RecoveryReport,
}

impl Default for Sweep {
    fn default() -> Self {
        Self {
            stage: Stage::RefCounts(String::new()),
            report: RecoveryReport::default(),
        }
    }
}

impl Sweep {
    /// The storage files were listed and none was looked at yet.
    #[cfg(test)]
    pub(super) fn listed_storage(&self) -> bool {
        matches!(self.stage, Stage::Storage(Some(_)))
    }

    /// The merge of the content index began and is not finished.
    #[cfg(test)]
    pub(super) fn is_merging(&self) -> bool {
        matches!(self.stage, Stage::Words(Some(_)))
    }

    pub fn is_done(&self) -> bool {
        matches!(self.stage, Stage::Done)
    }
}

impl ArtifactStore {
    /// Runs a whole sweep with a pause after every step. Blocking.
    pub fn sweep_in_background(&self) {
        let mut sweep = Sweep::default();
        while !sweep.is_done() {
            if let Err(error) = self.sweep_step(&mut sweep) {
                tracing::warn!(
                    code = error.code.as_str(),
                    detail = error.detail,
                    "an artifact store check was skipped"
                );
            }
            std::thread::sleep(PAUSE);
        }
        if sweep.report != RecoveryReport::default() {
            tracing::info!(report = ?sweep.report, "artifact store sweep finished");
        }
    }

    /// Runs one step. After an error the sweep goes on with the next one.
    pub fn sweep_step(&self, sweep: &mut Sweep) -> Result<(), ArtifactStoreError> {
        let report = &mut sweep.report;
        let (next, result) = match std::mem::replace(&mut sweep.stage, Stage::Done) {
            Stage::RefCounts(after) => {
                let mut last = after.clone();
                let result = self.sweep_ref_counts(&mut last, report);
                let next = if last == after {
                    Stage::BlobFiles([blobs::sha_dir(&self.inner.root)].into(), VecDeque::new())
                } else {
                    Stage::RefCounts(last)
                };
                (next, result)
            }
            Stage::BlobFiles(mut outer, mut inner) => {
                let result = self.sweep_blob_files(&mut outer, &mut inner, report);
                let done = outer.is_empty() && inner.is_empty();
                let next = if done {
                    Stage::Storage(None)
                } else {
                    Stage::BlobFiles(outer, inner)
                };
                (next, result)
            }
            Stage::Storage(None) => match self.inner.kv.stored_ids() {
                Ok(ids) => (Stage::Storage(Some(ids)), Ok(())),
                Err(_) => (
                    Stage::Totals,
                    Err(err(
                        Code::IoError,
                        "could not list the artifact storage files",
                    )),
                ),
            },
            Stage::Storage(Some(mut ids)) => {
                let batch = ids.split_off(ids.len().saturating_sub(BATCH));
                let result = self.sweep_storage(&batch, report);
                let next = if ids.is_empty() {
                    Stage::Totals
                } else {
                    Stage::Storage(Some(ids))
                };
                (next, result)
            }
            Stage::Totals => (Stage::Library(String::new()), self.sweep_totals()),
            Stage::Library(after) => {
                let mut last = after.clone();
                let result = self.sweep_library(&mut last);
                let next = if last == after {
                    Stage::Words(None)
                } else {
                    Stage::Library(last)
                };
                (next, result)
            }
            Stage::Words(started) => match self.sweep_words(started) {
                Ok(Some(started)) => (Stage::Words(Some(started)), Ok(())),
                done => (Stage::Done, done.map(|_| ())),
            },
            Stage::Done => (Stage::Done, Ok(())),
        };
        sweep.stage = next;
        result
    }

    /// Repairs the reference counts of the blob rows after `after` and moves it to the last one,
    /// before the work, so a failure skips these rows only. At the end it stays. A referenced row
    /// carries no grace stamp, and an unreferenced one without a stamp starts its grace now.
    fn sweep_ref_counts(
        &self,
        after: &mut String,
        report: &mut RecoveryReport,
    ) -> Result<(), ArtifactStoreError> {
        const WRONG: &str =
            "(SELECT COUNT(*) FROM artifact_versions v WHERE v.blob_sha256 = blobs.blob_sha256)";
        let mut conn = self.writer();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql)?;
        let last: Option<String> = tx
            .query_row(
                "SELECT MAX(blob_sha256) FROM (SELECT blob_sha256 FROM blobs WHERE blob_sha256 > ?1 ORDER BY blob_sha256 LIMIT ?2)",
                params![*after, BATCH as i64],
                |r| r.get(0),
            )
            .map_err(sql)?;
        let Some(last) = last else { return Ok(()) };
        let after = std::mem::replace(after, last.clone());
        let repaired = tx
            .execute(
                &format!("UPDATE blobs SET ref_count = {WRONG} WHERE blob_sha256 > ?1 AND blob_sha256 <= ?2 AND ref_count != {WRONG}"),
                params![after, last],
            )
            .map_err(sql)?;
        tx.execute(
            "UPDATE blobs SET unreferenced_at_ms = NULL WHERE blob_sha256 > ?1 AND blob_sha256 <= ?2 AND ref_count > 0 AND unreferenced_at_ms IS NOT NULL",
            params![after, last],
        )
        .map_err(sql)?;
        stamp_unreferenced(&tx, self.now())?;
        tx.commit().map_err(sql)?;
        report.ref_counts_repaired += repaired as u64;
        Ok(())
    }

    /// Looks into the next blob folders for files no row names.
    fn sweep_blob_files(
        &self,
        outer: &mut VecDeque<PathBuf>,
        inner: &mut VecDeque<PathBuf>,
        report: &mut RecoveryReport,
    ) -> Result<(), ArtifactStoreError> {
        let sha_dir = blobs::sha_dir(&self.inner.root);
        if inner.is_empty() {
            let Some(dir) = outer.pop_front() else {
                return Ok(());
            };
            if dir == sha_dir {
                // Other entries directly under blobs/ (besides tmp and sha256).
                for (entry, kind) in entries(self, &blobs::blobs_dir(&self.inner.root))? {
                    let name = entry.file_name();
                    if name != "tmp" && name != "sha256" {
                        count_unknown(report, &entry, kind);
                    }
                }
            }
            let to = if dir == sha_dir { outer } else { inner };
            for (entry, kind) in entries(self, &dir)? {
                if kind.is_dir() {
                    to.push_back(entry.path());
                } else {
                    count_unknown(report, &entry, kind);
                }
            }
            return Ok(());
        }
        let folders: Vec<PathBuf> = inner.drain(..inner.len().min(FOLDERS)).collect();
        let mut unowned = Vec::new();
        let mut failed = false;
        for folder in folders {
            let Ok(files) = entries(self, &folder) else {
                failed = true;
                continue;
            };
            let conn = self.reader()?;
            for (file, kind) in files {
                let name = file.file_name().to_string_lossy().into_owned();
                let sha = blobs::sha_of_file_name(&name).filter(|sha| {
                    kind.is_file() && blobs::final_path(&self.inner.root, sha) == file.path()
                });
                match sha {
                    None => count_unknown(report, &file, kind),
                    Some(sha) if !hash_in_use(&conn, sha, None)? => unowned.push(sha.to_owned()),
                    Some(_) => {}
                }
            }
        }
        for sha in unowned {
            // A writer names the hash in an intent before it publishes the file and publishes under
            // this lock, so a file that is still unnamed here belongs to nobody.
            let _publish = lock(&self.inner.publish);
            let conn = self.writer();
            if !hash_in_use(&conn, &sha, None)? {
                blobs::remove_if_exists(&blobs::final_path(&self.inner.root, &sha))
                    .map_err(|_| io())?;
                report.orphan_blobs_removed += 1;
            }
        }
        if failed { Err(io().into()) } else { Ok(()) }
    }

    /// Removes storage files of artifacts that are gone (a delete whose unlink failed).
    fn sweep_storage(
        &self,
        ids: &[ArtifactId],
        report: &mut RecoveryReport,
    ) -> Result<(), ArtifactStoreError> {
        let gone = |id: &ArtifactId| -> Result<bool, ArtifactStoreError> {
            self.reader()?
                .query_row(
                    "SELECT NOT EXISTS (SELECT 1 FROM artifacts WHERE artifact_id = ?1)",
                    params![id.as_str()],
                    |r| r.get(0),
                )
                .map_err(sql)
        };
        for id in ids {
            // Ids are never used twice, so an artifact that is gone stays gone: a storage call
            // checks the artifact under this gate and cannot make the file again.
            if !gone(id)? {
                continue;
            }
            let _gate = self
                .inner
                .kv_gate
                .write()
                .unwrap_or_else(|p| p.into_inner());
            if gone(id)? && self.inner.kv.remove_artifact(id).is_ok() {
                report.kv_orphans_removed += 1;
            }
        }
        Ok(())
    }

    /// Files the next artifacts by the current purpose rules (after a migration or a rule change)
    /// and indexes the ones whose document is missing or old. `after` moves as in
    /// [Self::sweep_ref_counts]. An artifact whose text cannot be read now waits for the next
    /// sweep, and on a nearly full disk so does every document.
    fn sweep_library(&self, after: &mut String) -> Result<(), ArtifactStoreError> {
        let rows: Vec<(ArtifactId, u32, String, bool)> = {
            let conn = self.reader()?;
            let mut stmt = conn
                .prepare_cached("SELECT a.artifact_id, a.latest_version, a.latest_version_id, d.version_id IS a.latest_version_id FROM artifacts a LEFT JOIN artifact_search_docs d ON d.artifact_id = a.artifact_id WHERE a.artifact_id > ?1 ORDER BY a.artifact_id LIMIT ?2")
                .map_err(sql)?;
            stmt.query_map(params![*after, ARTIFACTS as i64], |r| {
                Ok((
                    ArtifactId::new(r.get::<_, String>(0)?),
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                ))
            })
            .map_err(sql)?
            .collect::<Result<_, _>>()
            .map_err(sql)?
        };
        let Some(last) = rows.last() else {
            return Ok(());
        };
        *after = last.0.as_str().to_owned();
        let has_room = disk::available_bytes(&self.inner.root)
            .is_some_and(|free| free >= self.inner.limits.min_free_disk_bytes);
        let mut filed = Vec::new();
        let mut digests = Vec::new();
        for (id, version, version_id, indexed) in rows {
            let input = library_write::load_rule_input(&*self.reader()?, &id)?;
            if let Some(input) = input
                && !input
                    .rule
                    .as_deref()
                    .is_some_and(|rule| rule.starts_with(purpose::VERSION))
            {
                if let Ok(interactive) = self.is_interactive(&input) {
                    filed.push((input, interactive));
                }
            }
            if !indexed && has_room {
                let digest = match self.read(&id, Some(version)) {
                    Ok(content) => search::Digest::new(&content.artifact.kind, &content.text),
                    Err(e) if e.code != Code::Corrupt => continue,
                    // A damaged text gets an empty document, so the index still completes.
                    Err(_) => search::Digest::default(),
                };
                digests.push((id, version_id, digest));
            }
        }
        self.fail(FailPoint::SweepBeforeFiling)?;
        for (input, interactive) in &filed {
            library_write::store_rule(&self.writer(), input, *interactive)?;
        }
        // Few per transaction: a long text takes a while to index, and writers wait meanwhile.
        for few in digests.chunks(DIGESTS) {
            let mut conn = self.writer();
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(sql)?;
            for (id, version_id, digest) in few {
                // Another version, or none, is the latest by now: its writer indexed it.
                let latest: bool = tx
                    .prepare_cached("SELECT EXISTS (SELECT 1 FROM artifacts WHERE artifact_id = ?1 AND latest_version_id = ?2)")
                    .and_then(|mut stmt| stmt.query_row([id.as_str(), version_id], |r| r.get(0)))
                    .map_err(sql)?;
                if latest {
                    search::store_digest(&tx, id.as_str(), version_id, digest)?;
                }
            }
            tx.commit().map_err(sql)?;
        }
        Ok(())
    }

    /// Takes the words of deleted and replaced texts out of the content index.
    fn sweep_words(&self, started: Option<i64>) -> Result<Option<i64>, ArtifactStoreError> {
        let mut conn = self.writer();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql)?;
        let next = search::merge_step(&tx, started)?;
        tx.commit().map_err(sql)?;
        Ok(next)
    }

    /// Compares the running totals with the rows they stand for.
    fn sweep_totals(&self) -> Result<(), ArtifactStoreError> {
        const COUNTED: &str = "SELECT (SELECT COUNT(*) FROM artifacts), (SELECT COALESCE(SUM(stored_bytes), 0) FROM blobs), (SELECT COALESCE(SUM(stored_bytes), 0) FROM pending_blob_writes), (SELECT COUNT(*) FROM artifact_search_docs)";
        let mut conn = self.writer();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql)?;
        let repaired = tx
            .execute(
                &format!("UPDATE store_totals SET (artifacts, committed_bytes, reserved_bytes, search_docs) = ({COUNTED}), revision = revision + 1 WHERE (artifacts, committed_bytes, reserved_bytes, search_docs) IS NOT ({COUNTED})"),
                [],
            )
            .map_err(sql)?;
        tx.commit().map_err(sql)?;
        if repaired > 0 {
            tracing::warn!("artifact store totals did not match their rows and were repaired");
        }
        Ok(())
    }
}
