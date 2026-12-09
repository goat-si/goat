//! Download, resume, SHA-256 verification and atomic promotion of the Bekko model artifacts.

use std::path::Path;
use std::sync::atomic::Ordering;

use goat2_contracts::{MemorySemanticState, MemorySemanticStatus};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::watch;

use super::manifest::{BekkoArtifactSpec, BekkoModelManifest, validate_sha256_hex};
use super::source::classify_stream_io_error;
use super::{
    BEKKO_NOTICE_TEXT, BekkoDownloadError, BekkoInstallOutcome, BekkoModelManager,
    STREAM_BUFFER_BYTES,
};
use crate::http_guard::constant_time_eq;

impl BekkoModelManager {
    /// Signals cancellation to any in-flight `download()` call (leaving `.part` intact for resume).
    pub fn cancel_download(&self) {
        let tx = self.cancel_tx.lock().unwrap_or_else(|p| p.into_inner());
        let _ = tx.send(true);
    }

    /// Downloads (or resumes) all manifest artifacts, deferring cleanly if on a metered network.
    pub async fn download(&self) -> Result<MemorySemanticStatus, BekkoDownloadError> {
        let rx = self.reset_cancel_channel();
        self.download_with_cancel(rx, false).await
    }

    /// Downloads (or resumes) all manifest artifacts, bypassing metered-network deferral.
    pub async fn download_forced(&self) -> Result<MemorySemanticStatus, BekkoDownloadError> {
        let rx = self.reset_cancel_channel();
        self.download_with_cancel(rx, true).await
    }

    /// Downloads (or resumes) all manifest artifacts with an explicit cancellation channel.
    pub async fn download_with_cancel(
        &self,
        cancel: watch::Receiver<bool>,
        force_on_metered: bool,
    ) -> Result<MemorySemanticStatus, BekkoDownloadError> {
        let outcome = self.ensure_downloaded(cancel, force_on_metered).await?;
        Ok(outcome.status().clone())
    }

    /// Downloads (or resumes) and verifies every manifest artifact, returning whether all files
    /// were already installed or newly downloaded/resumed.
    pub async fn ensure_downloaded(
        &self,
        mut cancel: watch::Receiver<bool>,
        force_on_metered: bool,
    ) -> Result<BekkoInstallOutcome, BekkoDownloadError> {
        if let Err(err) = self.manifest.validate() {
            self.record_error_status(&err);
            return Err(err);
        }

        if *cancel.borrow() {
            self.mark_download_cancelled();
            return Err(BekkoDownloadError::Cancelled);
        }

        let _guard = tokio::select! {
            biased;
            () = wait_true(&mut cancel) => {
                self.mark_download_cancelled();
                return Err(BekkoDownloadError::Cancelled);
            }
            guard = self.download_lock.lock() => guard,
        };

        // Fast path: check if all artifacts are already installed and SHA-256 verified before
        // checking metered network so an already-installed model never fails on metered links.
        if self.verify_all_installed().await {
            // Write local MIT attribution `NOTICE.txt` beside verified artifacts unless the manifest
            // already manages a custom `NOTICE.txt` entry.
            if !self
                .manifest
                .artifacts
                .iter()
                .any(|a| a.filename == "NOTICE.txt")
            {
                write_local_notice_file(&self.model_dir).await?;
            }

            let status = self.mark_download_complete();
            return Ok(BekkoInstallOutcome::AlreadyInstalled {
                model_dir: self.model_dir.clone(),
                status,
            });
        }

        if !force_on_metered && self.is_metered_network_live().await {
            self.update_status(|st| {
                if st.enabled {
                    st.state = MemorySemanticState::FallbackFtsOnly;
                    st.error = Some(BekkoDownloadError::MeteredNetworkDeferred.to_string());
                }
            });
            return Err(BekkoDownloadError::MeteredNetworkDeferred);
        }

        if let Err(err) = tokio::fs::create_dir_all(&self.model_dir).await {
            let dl_err = BekkoDownloadError::Io(err);
            self.record_error_status(&dl_err);
            return Err(dl_err);
        }
        if let Err(err) = reject_if_symlink(&self.model_dir).await {
            self.record_error_status(&err);
            return Err(err);
        }

        let total_manifest_bytes = self.manifest.total_bytes().max(1);
        let mut completed_prefix_bytes: u64 = 0;
        let mut total_resumed_bytes: u64 = 0;
        let mut downloaded_any = false;

        self.update_status(|st| {
            st.state = MemorySemanticState::Downloading;
            st.download_percent = Some(0);
            st.error = None;
        });

        for spec in &self.manifest.artifacts {
            let outcome = self
                .download_single_artifact(
                    spec,
                    completed_prefix_bytes,
                    total_manifest_bytes,
                    &mut cancel,
                )
                .await;

            match outcome {
                Ok(ArtifactResult::AlreadyInstalled) => {
                    completed_prefix_bytes = completed_prefix_bytes.saturating_add(spec.size_bytes);
                    self.set_download_progress(completed_prefix_bytes, total_manifest_bytes);
                }
                Ok(ArtifactResult::Downloaded { resumed_from_bytes }) => {
                    downloaded_any = true;
                    total_resumed_bytes = total_resumed_bytes.saturating_add(resumed_from_bytes);
                    completed_prefix_bytes = completed_prefix_bytes.saturating_add(spec.size_bytes);
                    self.set_download_progress(completed_prefix_bytes, total_manifest_bytes);
                }
                Err(BekkoDownloadError::Cancelled) => {
                    self.mark_download_cancelled();
                    return Err(BekkoDownloadError::Cancelled);
                }
                Err(err) => {
                    self.record_error_status(&err);
                    return Err(err);
                }
            }
        }

        // Write local MIT attribution `NOTICE.txt` beside verified artifacts unless the manifest
        // already manages a custom `NOTICE.txt` entry.
        if !self
            .manifest
            .artifacts
            .iter()
            .any(|a| a.filename == "NOTICE.txt")
        {
            write_local_notice_file(&self.model_dir).await?;
        }

        let status = self.mark_download_complete();
        if downloaded_any {
            Ok(BekkoInstallOutcome::Downloaded {
                model_dir: self.model_dir.clone(),
                resumed_from_bytes: total_resumed_bytes,
                status,
            })
        } else {
            Ok(BekkoInstallOutcome::AlreadyInstalled {
                model_dir: self.model_dir.clone(),
                status,
            })
        }
    }

    // -----------------------------------------------------------------------
    // Internal download & status helpers
    // -----------------------------------------------------------------------

    pub(super) fn reset_cancel_channel(&self) -> watch::Receiver<bool> {
        let mut guard = self.cancel_tx.lock().unwrap_or_else(|p| p.into_inner());
        let (tx, rx) = watch::channel(false);
        *guard = tx;
        rx
    }

    async fn verify_all_installed(&self) -> bool {
        if self.manifest.validate().is_err() {
            return false;
        }
        for spec in &self.manifest.artifacts {
            let Ok(final_path) = self.artifact_final_path(spec) else {
                return false;
            };
            if verify_file_sha256(&final_path, &spec.filename, spec.size_bytes, &spec.sha256)
                .await
                .is_err()
            {
                return false;
            }
        }
        true
    }

    async fn download_single_artifact(
        &self,
        spec: &BekkoArtifactSpec,
        completed_prefix_bytes: u64,
        total_manifest_bytes: u64,
        cancel: &mut watch::Receiver<bool>,
    ) -> Result<ArtifactResult, BekkoDownloadError> {
        spec.validate()?;
        if *cancel.borrow() {
            return Err(BekkoDownloadError::Cancelled);
        }

        let final_path = self.artifact_final_path(spec)?;
        let part_path = self.artifact_part_path(spec)?;
        reject_if_symlink(&final_path).await?;
        reject_if_symlink(&part_path).await?;

        if tokio::fs::try_exists(&final_path).await?
            && verify_file_sha256(&final_path, &spec.filename, spec.size_bytes, &spec.sha256)
                .await
                .is_ok()
        {
            return Ok(ArtifactResult::AlreadyInstalled);
        }

        let mut range_start: u64 = 0;
        if let Ok(meta) = tokio::fs::symlink_metadata(&part_path).await {
            if meta.file_type().is_symlink() {
                return Err(BekkoDownloadError::InvalidManifest(
                    "symlink path is not allowed".to_owned(),
                ));
            }
            let existing_len = meta.len();
            if existing_len == spec.size_bytes {
                match verify_file_sha256(&part_path, &spec.filename, spec.size_bytes, &spec.sha256)
                    .await
                {
                    Ok(_) => {
                        atomic_promote(&part_path, &final_path).await?;
                        return Ok(ArtifactResult::Downloaded {
                            resumed_from_bytes: existing_len,
                        });
                    }
                    Err(_) => {
                        let _ = tokio::fs::remove_file(&part_path).await;
                    }
                }
            } else if existing_len > 0 && existing_len < spec.size_bytes {
                range_start = existing_len;
            } else {
                let _ = tokio::fs::remove_file(&part_path).await;
            }
        }

        self.set_download_progress(
            completed_prefix_bytes.saturating_add(range_start),
            total_manifest_bytes,
        );

        let mut stream = tokio::select! {
            biased;
            () = wait_true(cancel) => {
                return Err(BekkoDownloadError::Cancelled);
            }
            opened = self.source.open(&spec.url, range_start) => opened?,
        };

        reject_if_symlink(&part_path).await?;
        let (mut file, resumed_from_bytes, mut written_bytes) = if stream.start_offset == 0 {
            let file = tokio::fs::OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&part_path)
                .await?;
            (file, 0u64, 0u64)
        } else if stream.start_offset == range_start {
            let file = tokio::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&part_path)
                .await?;
            (file, range_start, range_start)
        } else {
            return Err(BekkoDownloadError::OfflineOrNetwork(format!(
                "unexpected stream start offset {} (requested {})",
                stream.start_offset, range_start
            )));
        };

        let mut buf = vec![0u8; STREAM_BUFFER_BYTES];
        loop {
            let read_res = tokio::select! {
                biased;
                () = wait_true(cancel) => {
                    let _ = file.flush().await;
                    return Err(BekkoDownloadError::Cancelled);
                }
                n = stream.reader.read(&mut buf) => n,
            };

            let n = match read_res {
                Ok(0) => break,
                Ok(n) => n,
                Err(err) => {
                    // Flush bytes already written so the next call resumes cleanly from `.part`.
                    let _ = file.flush().await;
                    return Err(classify_stream_io_error(err));
                }
            };

            written_bytes = written_bytes.saturating_add(n as u64);
            if written_bytes > spec.size_bytes {
                drop(file);
                let _ = tokio::fs::remove_file(&part_path).await;
                return Err(BekkoDownloadError::SizeMismatch {
                    filename: spec.filename.clone(),
                    expected: spec.size_bytes,
                    actual: written_bytes,
                });
            }

            file.write_all(&buf[..n]).await?;
            self.set_download_progress(
                completed_prefix_bytes.saturating_add(written_bytes),
                total_manifest_bytes,
            );
        }

        file.flush().await?;
        file.sync_all().await?;
        drop(file);

        if written_bytes != spec.size_bytes {
            // Preserve `.part` when the stream ended early so retry resumes from `written_bytes`.
            return Err(BekkoDownloadError::SizeMismatch {
                filename: spec.filename.clone(),
                expected: spec.size_bytes,
                actual: written_bytes,
            });
        }

        if let Err(err) =
            verify_file_sha256(&part_path, &spec.filename, spec.size_bytes, &spec.sha256).await
        {
            // Corrupted payload: delete `.part` immediately and never promote.
            let _ = tokio::fs::remove_file(&part_path).await;
            return Err(err);
        }

        atomic_promote(&part_path, &final_path).await?;
        Ok(ArtifactResult::Downloaded { resumed_from_bytes })
    }

    fn set_download_progress(&self, downloaded: u64, total: u64) {
        let pct = ((downloaded.saturating_mul(100)) / total.max(1)).min(100) as u8;
        let mut guard = self.status_state.lock().unwrap_or_else(|p| p.into_inner());
        if guard.download_percent != Some(pct) || guard.state != MemorySemanticState::Downloading {
            guard.state = MemorySemanticState::Downloading;
            guard.download_percent = Some(pct);
            let snapshot = guard.clone();
            drop(guard);
            let _ = self.status_tx.send(snapshot);
        }
    }

    fn mark_download_complete(&self) -> MemorySemanticStatus {
        let loaded = self.loaded.load(Ordering::SeqCst);
        let enabled = self.is_enabled();
        self.update_status(|st| {
            st.download_percent = Some(100);
            st.error = None;
            st.state = if !enabled {
                MemorySemanticState::Disabled
            } else if loaded {
                MemorySemanticState::ReadyWarm
            } else {
                MemorySemanticState::ReadyUnloaded
            };
        })
    }

    fn mark_download_cancelled(&self) {
        let installed = check_manifest_installed_sync(&self.model_dir, &self.manifest);
        let loaded = self.loaded.load(Ordering::SeqCst);
        self.update_status(|st| {
            st.state = if !st.enabled {
                MemorySemanticState::Disabled
            } else if installed {
                if loaded {
                    MemorySemanticState::ReadyWarm
                } else {
                    MemorySemanticState::ReadyUnloaded
                }
            } else {
                MemorySemanticState::FallbackFtsOnly
            };
            st.error = None;
        });
    }

    fn record_error_status(&self, err: &BekkoDownloadError) {
        self.update_status(|st| {
            st.state = MemorySemanticState::Error;
            st.error = Some(err.to_string());
        });
    }

    pub(super) fn update_status<F>(&self, f: F) -> MemorySemanticStatus
    where
        F: FnOnce(&mut MemorySemanticStatus),
    {
        let mut guard = self.status_state.lock().unwrap_or_else(|p| p.into_inner());
        f(&mut guard);
        let snapshot = guard.clone();
        drop(guard);
        let _ = self.status_tx.send(snapshot.clone());
        snapshot
    }
}

enum ArtifactResult {
    AlreadyInstalled,
    Downloaded { resumed_from_bytes: u64 },
}

/// Computes lowercase hex SHA-256 of an in-memory byte slice.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    encode_hex_lower(&digest)
}

/// Computes and verifies exact byte size and constant-time SHA-256 of a file on disk.
pub async fn verify_file_sha256(
    path: &Path,
    filename: &str,
    expected_size: u64,
    expected_sha256: &str,
) -> Result<String, BekkoDownloadError> {
    validate_sha256_hex(expected_sha256)?;
    reject_if_symlink(path).await?;
    let meta = tokio::fs::metadata(path).await?;
    if meta.len() != expected_size {
        return Err(BekkoDownloadError::SizeMismatch {
            filename: filename.to_owned(),
            expected: expected_size,
            actual: meta.len(),
        });
    }

    let mut file = tokio::fs::File::open(path).await?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; STREAM_BUFFER_BYTES];
    let mut total: u64 = 0;
    loop {
        let n = file.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        hasher.update(&buf[..n]);
    }
    if total != expected_size {
        return Err(BekkoDownloadError::SizeMismatch {
            filename: filename.to_owned(),
            expected: expected_size,
            actual: total,
        });
    }

    let actual_hex = encode_hex_lower(&hasher.finalize());
    if !constant_time_eq(actual_hex.as_bytes(), expected_sha256.as_bytes()) {
        return Err(BekkoDownloadError::ChecksumMismatch {
            filename: filename.to_owned(),
            expected: expected_sha256.to_owned(),
            actual: actual_hex,
        });
    }
    Ok(actual_hex)
}

// ---------------------------------------------------------------------------
// Internal validation, I/O & error classification helpers
// ---------------------------------------------------------------------------

pub(super) fn manifest_onnx_sha256(manifest: &BekkoModelManifest) -> Option<String> {
    manifest
        .artifacts
        .iter()
        .find(|a| a.filename == "model_quantized.onnx")
        .or_else(|| {
            manifest
                .artifacts
                .iter()
                .find(|a| a.filename == "model.onnx")
        })
        .or_else(|| {
            manifest
                .artifacts
                .iter()
                .find(|a| a.filename.ends_with(".onnx"))
        })
        .map(|a| a.sha256.clone())
}

pub(super) fn check_manifest_installed_sync(
    model_dir: &Path,
    manifest: &BekkoModelManifest,
) -> bool {
    if manifest.validate().is_err() {
        return false;
    }
    for spec in &manifest.artifacts {
        let path = model_dir.join(&spec.filename);
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            return false;
        };
        if meta.file_type().is_symlink() || !meta.is_file() || meta.len() != spec.size_bytes {
            return false;
        }
    }
    true
}

async fn wait_true(rx: &mut watch::Receiver<bool>) {
    let _ = rx.wait_for(|stopped| *stopped).await;
}

async fn reject_if_symlink(path: &Path) -> Result<(), BekkoDownloadError> {
    match tokio::fs::symlink_metadata(path).await {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(BekkoDownloadError::InvalidManifest(
                    "symlink path is not allowed".to_owned(),
                ));
            }
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(BekkoDownloadError::Io(err)),
    }
}

async fn atomic_promote(part_path: &Path, final_path: &Path) -> Result<(), BekkoDownloadError> {
    reject_if_symlink(part_path).await?;
    reject_if_symlink(final_path).await?;
    tokio::fs::rename(part_path, final_path).await?;
    #[cfg(unix)]
    if let Some(parent) = final_path.parent() {
        let parent_owned = parent.to_path_buf();
        let _ = tokio::task::spawn_blocking(move || {
            if let Ok(dir) = std::fs::File::open(&parent_owned) {
                let _ = dir.sync_all();
            }
        })
        .await;
    }
    Ok(())
}

fn encode_hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

async fn write_local_notice_file(model_dir: &Path) -> Result<(), BekkoDownloadError> {
    let notice_path = model_dir.join("NOTICE.txt");
    reject_if_symlink(&notice_path).await?;
    let tmp_path = model_dir.join(format!(".NOTICE.{}.tmp", uuid::Uuid::new_v4().simple()));
    reject_if_symlink(&tmp_path).await?;
    let mut file = tokio::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&tmp_path)
        .await?;
    file.write_all(BEKKO_NOTICE_TEXT.as_bytes()).await?;
    file.flush().await?;
    file.sync_all().await?;
    drop(file);
    if let Err(err) = atomic_promote(&tmp_path, &notice_path).await {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return Err(err);
    }
    Ok(())
}
