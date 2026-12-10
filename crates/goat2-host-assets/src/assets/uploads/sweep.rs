//! Removing expired uploads and stale part files.

use super::*;

impl AttachmentUploads {
    /// Remove uploads no input named once [PENDING_ATTACHMENT_MAX_AGE_MS] passed (record, blob
    /// and asset index entry), and part files older than [PARTIAL_UPLOAD_MAX_AGE_MS]. Reads only
    /// the threads that have an uploads folder. A sent upload is never removed.
    pub fn sweep(&self) -> SweepReport {
        let mut report = SweepReport::default();
        // A data folder whose thread store refuses writes (read-only) is not swept at all: no
        // upload record, blob, draft or part file is rewritten or removed (review R2 P1-1).
        if self.assets.write_refusal().is_some() {
            return report;
        }
        let Ok(entries) = std::fs::read_dir(&self.threads_dir) else {
            return report;
        };
        for entry in entries.flatten() {
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            let uploads = entry.path().join(UPLOADS_DIR);
            if !std::fs::symlink_metadata(&uploads).is_ok_and(|m| m.is_dir()) {
                continue;
            }
            let swept = self.sweep_thread(&ThreadId::from(name.as_str()));
            report.uploads += swept.uploads;
            report.parts += swept.parts;
        }
        let swept = self.sweep_thread(&draft_id());
        report.uploads += swept.uploads;
        report.parts += swept.parts;
        report.parts += self.sweep_parts();
        report
    }

    /// Part files in [PARTS_DIR] no upload is streaming into, older than
    /// [PARTIAL_UPLOAD_MAX_AGE_MS] (a body cut off by a crash). Not a thread folder: no gate.
    fn sweep_parts(&self) -> usize {
        let now = self.now();
        let active = self
            .active_parts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let Ok(entries) = std::fs::read_dir(&self.parts_dir) else {
            return 0;
        };
        let mut removed = 0;
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_millis() as u64);
            if meta.is_file()
                && entry
                    .file_name()
                    .to_str()
                    .is_some_and(|n| n.ends_with(PART_SUFFIX))
                && !active.contains(&path)
                && now.saturating_sub(modified) >= PARTIAL_UPLOAD_MAX_AGE_MS
                && std::fs::remove_file(&path).is_ok()
            {
                removed += 1;
            }
        }
        removed
    }

    fn sweep_thread(&self, thread_id: &ThreadId) -> SweepReport {
        if is_draft(thread_id) {
            return self.sweep_thread_unlocked(thread_id);
        }
        self.assets
            .gated(thread_id, || self.sweep_thread_unlocked(thread_id))
            .unwrap_or_default()
    }

    fn sweep_thread_unlocked(&self, thread_id: &ThreadId) -> SweepReport {
        let mut report = SweepReport::default();
        let Some(thread_dir) = self.thread_dir(thread_id) else {
            return report;
        };
        let now = self.now();
        let lock = self.thread_lock(thread_id);
        let _guard = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let blobs = thread_dir.join(BLOB_DIR);
        let blobs_real = std::fs::symlink_metadata(&blobs).is_ok_and(|m| m.is_dir());
        if let Ok(mut record) = Self::read_record(&thread_dir) {
            let mut swept = Vec::new();
            // A bound draft is finished once its thread's record holds it (the binding wrote it
            // last) and its own copy is gone; a swept one once its copy is gone.
            let thread_holds = |id: &str, bound: &ThreadId| -> bool {
                let Some(dir) = self.thread_dir(bound) else {
                    return false;
                };
                // Lock order: the draft area (held here), then the thread.
                let lock = self.thread_lock(bound);
                let _guard = lock
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                Self::read_record(&dir)
                    .is_ok_and(|r| r.uploads.get(id).is_some_and(|u| u.blob.is_some()))
            };
            let copy_gone = |id: &str, upload: &Upload| {
                std::fs::symlink_metadata(blobs.join(Self::blob_name(id, upload))).is_err()
            };
            let before = record.uploads.len();
            if is_draft(thread_id) {
                // A draft's record goes a while after it was bound or swept (DRAFT_RECORD_KEEP_MS),
                // and only once nothing is left to finish (review r1 P2 on f4a969b03e).
                record.uploads.retain(|id, u| {
                    let old = u
                        .bound_at
                        .or(u.swept_at)
                        .is_some_and(|at| now.saturating_sub(at) >= DRAFT_RECORD_KEEP_MS);
                    let done = u.binding.is_none()
                        && copy_gone(id, u)
                        && (u.swept_at.is_some()
                            || u.bound_to.as_ref().is_some_and(|t| thread_holds(id, t)));
                    !(old && done)
                });
            }
            let pruned = record.uploads.len() != before;
            for (id, upload) in record.uploads.iter_mut() {
                // A bound draft's copy, once its thread's record holds the upload and the input
                // that bound it is long settled ([Self::settle_binding] removes it at once when
                // that input was accepted; review r1 P1 on f4a969b03e: never before the thread
                // has it, or an interrupted binding could not be finished).
                // A binding still tentative keeps everything until it is settled.
                if upload.binding.is_some() {
                    continue;
                }
                if let Some(bound) = upload.bound_to.clone() {
                    let name = Self::blob_name(id, upload);
                    let settled = upload
                        .bound_at
                        .is_some_and(|at| now.saturating_sub(at) >= PARTIAL_UPLOAD_MAX_AGE_MS);
                    if settled && blobs_real && valid_blob_file(&name) && thread_holds(id, &bound) {
                        let _ = std::fs::remove_file(blobs.join(&name));
                    }
                    continue;
                }
                // A tombstone whose cleanup a crash or a failed removal cut short: again (review
                // r2 P2 on 063401871b). Both steps are no-ops once done.
                if upload.swept_at.is_some() || upload.discarded_at.is_some() {
                    let name = Self::blob_name(id, upload);
                    self.assets.forget_thread_blob(
                        thread_id,
                        id,
                        &BlobRef {
                            path: format!("{BLOB_DIR}/{name}"),
                            size_bytes: upload.size_bytes,
                        },
                    );
                    if blobs_real && valid_blob_file(&name) {
                        let _ = std::fs::remove_file(blobs.join(&name));
                    }
                    continue;
                }
                if upload.sent_at.is_some()
                    || now.saturating_sub(upload.since()) < PENDING_ATTACHMENT_MAX_AGE_MS
                {
                    continue;
                }
                // The blob by its fixed name, also when a crash kept the record from naming it.
                let name = Self::blob_name(id, upload);
                let blob = BlobRef {
                    path: format!("{BLOB_DIR}/{name}"),
                    size_bytes: upload.size_bytes,
                };
                upload.blob = None;
                upload.sha256 = None;
                upload.swept_at = Some(now);
                swept.push((id.clone(), name, blob));
            }
            // The record first: a blob is removed only once nothing can resolve it.
            if (pruned || !swept.is_empty()) && Self::write_record(&thread_dir, &record).is_ok() {
                for (id, name, blob) in swept {
                    self.assets.forget_thread_blob(thread_id, &id, &blob);
                    if blobs_real && valid_blob_file(&name) {
                        let _ = std::fs::remove_file(blobs.join(&name));
                    }
                    report.uploads += 1;
                }
            }
        }
        let active = self
            .active_parts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let stale = |path: &Path| {
            let Ok(meta) = std::fs::symlink_metadata(path) else {
                return false;
            };
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_millis() as u64);
            meta.is_file()
                && !active.contains(path)
                && now.saturating_sub(modified) >= PARTIAL_UPLOAD_MAX_AGE_MS
        };
        if let Ok(entries) = std::fs::read_dir(thread_dir.join(UPLOADS_DIR)) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                if name.to_str().is_some_and(|n| n.ends_with(PART_SUFFIX))
                    && stale(&entry.path())
                    && std::fs::remove_file(entry.path()).is_ok()
                {
                    report.parts += 1;
                }
            }
        }
        // A copy interrupted before it was published ([copy_exclusive]).
        if blobs_real && let Ok(entries) = std::fs::read_dir(&blobs) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                if name
                    .to_str()
                    .is_some_and(|n| n.starts_with(COPY_PREFIX) && n.ends_with(".tmp"))
                    && stale(&entry.path())
                    && std::fs::remove_file(entry.path()).is_ok()
                {
                    report.parts += 1;
                }
            }
        }
        report
    }
}
