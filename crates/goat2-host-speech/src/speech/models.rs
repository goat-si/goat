//! Resumable speech model download manifest validation and SHA-256 verification.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

use crate::http_guard::constant_time_eq;

/// Read buffer size when streaming downloads and computing file digests.
const STREAM_BUFFER_BYTES: usize = 16 * 1024;

/// A manifest describing downloadable local speech models.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeechModelManifest {
    pub version: u32,
    pub models: Vec<SpeechModelEntry>,
}

impl SpeechModelManifest {
    /// Validates every entry in the manifest and ensures ids and filenames are unique.
    pub fn validate(&self) -> Result<(), ModelDownloadError> {
        if self.version == 0 {
            return Err(ModelDownloadError::InvalidManifest(
                "manifest version must be non-zero".to_owned(),
            ));
        }
        let mut seen_ids = HashSet::new();
        let mut seen_filenames = HashSet::new();
        for entry in &self.models {
            entry.validate()?;
            if !seen_ids.insert(entry.id.as_str()) {
                return Err(ModelDownloadError::InvalidManifest(format!(
                    "duplicate model id: {}",
                    entry.id
                )));
            }
            if !seen_filenames.insert(entry.filename.as_str()) {
                return Err(ModelDownloadError::InvalidManifest(format!(
                    "duplicate model filename: {}",
                    entry.filename
                )));
            }
        }
        Ok(())
    }
}

/// One downloadable speech model entry with integrity metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeechModelEntry {
    pub id: String,
    pub name: String,
    pub filename: String,
    pub url: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub description: String,
}

impl SpeechModelEntry {
    /// Validates identifier, filename (no path traversal), SHA-256 format, URL scheme, and size.
    pub fn validate(&self) -> Result<(), ModelDownloadError> {
        // Hugging Face model IDs have an optional namespace, but never become file paths.
        if self.id.len() > 128 {
            return Err(ModelDownloadError::InvalidManifest(
                "id is too long".to_owned(),
            ));
        }
        let parts: Vec<_> = self.id.split('/').collect();
        if parts.len() > 2 {
            return Err(ModelDownloadError::InvalidManifest(
                "invalid model id".to_owned(),
            ));
        }
        for part in parts {
            validate_safe_token(part, "id", 128)?;
        }
        validate_safe_filename(&self.filename)?;
        validate_sha256_hex(&self.sha256)?;
        validate_download_url(&self.url)?;
        if self.size_bytes == 0 {
            return Err(ModelDownloadError::InvalidManifest(
                "model size_bytes must be greater than zero".to_owned(),
            ));
        }
        Ok(())
    }
}

/// Errors returned while validating, downloading, resuming, or verifying a speech model.
#[derive(Debug, thiserror::Error)]
pub enum ModelDownloadError {
    #[error("invalid speech model manifest: {0}")]
    InvalidManifest(String),
    #[error("model download source failed: {0}")]
    SourceError(String),
    #[error("model download was cancelled")]
    Cancelled,
    #[error("model size mismatch: expected {expected} bytes, got {actual} bytes")]
    SizeMismatch { expected: u64, actual: u64 },
    #[error("model SHA-256 mismatch: expected {expected}, got {actual}")]
    ChecksumMismatch { expected: String, actual: String },
    #[error("model storage I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Stream returned by a [ModelByteSource] for a full or ranged download.
pub struct ModelByteStream {
    /// Byte offset where `reader` begins (`0` if the server returned the full file, or equal to
    /// the requested `range_start` when resuming via `Range: bytes=<offset>-`).
    pub start_offset: u64,
    pub reader: Pin<Box<dyn AsyncRead + Send>>,
}

/// Pluggable byte source supporting HTTP `Range` resumption (and deterministic test mocks).
#[async_trait]
pub trait ModelByteSource: Send + Sync {
    async fn open(
        &self,
        url: &str,
        range_start: u64,
    ) -> Result<ModelByteStream, ModelDownloadError>;
}

/// Outcome of a model download/install call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadOutcome {
    /// Model was already present on disk with an exact size and SHA-256 match.
    AlreadyInstalled {
        path: PathBuf,
        sha256: String,
        size_bytes: u64,
    },
    /// Model was downloaded (or resumed), verified, and atomically promoted to its final path.
    Downloaded {
        path: PathBuf,
        sha256: String,
        size_bytes: u64,
        resumed_from_bytes: u64,
    },
}

/// Summary of a verified/installed model file present in the local speech models directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledSpeechModel {
    pub filename: String,
    pub size_bytes: u64,
}

/// Manages resumable, SHA-256-verified speech model downloads under `<data_dir>/speech/models`.
#[derive(Debug, Clone)]
pub struct ModelDownloadManager {
    models_dir: PathBuf,
    file_locks: Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
}

impl ModelDownloadManager {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            models_dir: data_dir.join("speech").join("models"),
            file_locks: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    fn lock_for_filename(&self, filename: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self.file_locks.lock().unwrap_or_else(|p| p.into_inner());
        locks
            .entry(filename.to_owned())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }

    pub fn models_dir(&self) -> &Path {
        &self.models_dir
    }

    /// Lists regular, non-hidden, non-`.part` model files currently installed in `models_dir`.
    pub fn list_installed_models(&self) -> Vec<InstalledSpeechModel> {
        let Ok(entries) = std::fs::read_dir(&self.models_dir) else {
            return Vec::new();
        };
        let mut installed = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if !meta.file_type().is_file() {
                continue;
            }
            let Some(filename) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if filename.starts_with('.') || filename.ends_with(".part") {
                continue;
            }
            installed.push(InstalledSpeechModel {
                filename,
                size_bytes: meta.len(),
            });
        }
        installed.sort_by(|a, b| a.filename.cmp(&b.filename));
        installed
    }

    /// Validated final path for a model file.
    pub fn final_path(&self, entry: &SpeechModelEntry) -> Result<PathBuf, ModelDownloadError> {
        entry.validate()?;
        Ok(self.models_dir.join(&entry.filename))
    }

    /// Validated staging `.part` path scoped by the first 12 hex chars of the expected SHA-256.
    pub fn part_path(&self, entry: &SpeechModelEntry) -> Result<PathBuf, ModelDownloadError> {
        entry.validate()?;
        let sha12 = &entry.sha256[..12];
        Ok(self
            .models_dir
            .join(format!("{}.{sha12}.part", entry.filename)))
    }

    /// Downloads (or resumes) a model without an external cancellation handle.
    pub async fn download(
        &self,
        entry: &SpeechModelEntry,
        source: &dyn ModelByteSource,
    ) -> Result<DownloadOutcome, ModelDownloadError> {
        let (_tx, rx) = tokio::sync::watch::channel(false);
        self.download_with_cancel(entry, source, rx).await
    }

    /// Downloads (or resumes) a model, verifying exact size and SHA-256 before atomic promotion.
    ///
    /// - If the final file already exists and verifies, returns [DownloadOutcome::AlreadyInstalled].
    /// - If a valid partial `.part` file exists (`0 < len < size_bytes`), requests resumption from
    ///   `existing_len` via [ModelByteSource::open].
    /// - If cancelled mid-download, leaves `.part` intact on disk so a later attempt can resume.
    /// - If SHA-256 or final size verification fails, deletes `.part` and never promotes it.
    pub async fn download_with_cancel(
        &self,
        entry: &SpeechModelEntry,
        source: &dyn ModelByteSource,
        cancel: tokio::sync::watch::Receiver<bool>,
    ) -> Result<DownloadOutcome, ModelDownloadError> {
        self.download_with_progress(entry, source, cancel, &|_, _| {})
            .await
    }

    pub async fn download_with_progress(
        &self,
        entry: &SpeechModelEntry,
        source: &dyn ModelByteSource,
        mut cancel: tokio::sync::watch::Receiver<bool>,
        progress: &(dyn Fn(u64, bool) + Send + Sync),
    ) -> Result<DownloadOutcome, ModelDownloadError> {
        entry.validate()?;
        if *cancel.borrow() {
            return Err(ModelDownloadError::Cancelled);
        }

        let file_lock = self.lock_for_filename(&entry.filename);
        let _download_guard = tokio::select! {
            biased;
            () = wait_true(&mut cancel) => {
                return Err(ModelDownloadError::Cancelled);
            }
            guard = file_lock.lock_owned() => guard,
        };

        tokio::fs::create_dir_all(&self.models_dir).await?;
        let final_path = self.final_path(entry)?;
        let part_path = self.part_path(entry)?;
        reject_if_symlink(&final_path).await?;
        reject_if_symlink(&part_path).await?;

        if tokio::fs::try_exists(&final_path).await? {
            progress(entry.size_bytes, true);
            match verify_file_sha256(&final_path, entry.size_bytes, &entry.sha256).await {
                Ok(actual) => {
                    return Ok(DownloadOutcome::AlreadyInstalled {
                        path: final_path,
                        sha256: actual,
                        size_bytes: entry.size_bytes,
                    });
                }
                Err(
                    ModelDownloadError::ChecksumMismatch { .. }
                    | ModelDownloadError::SizeMismatch { .. },
                ) => tokio::fs::remove_file(&final_path).await?,
                Err(err) => return Err(err),
            }
            progress(0, false);
        }

        // Determine resume offset from any existing `.part` file.
        let mut range_start: u64 = 0;
        if let Ok(meta) = tokio::fs::symlink_metadata(&part_path).await {
            if meta.file_type().is_symlink() {
                return Err(ModelDownloadError::InvalidManifest(
                    "symlink path is not allowed".to_owned(),
                ));
            }
            let existing_len = meta.len();
            if existing_len == entry.size_bytes {
                progress(existing_len, true);
                // Already fully written to `.part`: verify and promote if intact, else restart.
                match verify_file_sha256(&part_path, entry.size_bytes, &entry.sha256).await {
                    Ok(actual) => {
                        atomic_promote(&part_path, &final_path).await?;
                        return Ok(DownloadOutcome::Downloaded {
                            path: final_path,
                            sha256: actual,
                            size_bytes: entry.size_bytes,
                            resumed_from_bytes: existing_len,
                        });
                    }
                    Err(_) => {
                        let _ = tokio::fs::remove_file(&part_path).await;
                    }
                }
            } else if existing_len > 0 && existing_len < entry.size_bytes {
                range_start = existing_len;
            } else {
                // Empty or oversized `.part` file: clean restart from byte 0.
                let _ = tokio::fs::remove_file(&part_path).await;
            }
        }

        let mut stream = tokio::select! {
            biased;
            () = wait_true(&mut cancel) => {
                return Err(ModelDownloadError::Cancelled);
            }
            opened = source.open(&entry.url, range_start) => opened?,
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
            return Err(ModelDownloadError::SourceError(format!(
                "unexpected stream start offset {} (requested {})",
                stream.start_offset, range_start
            )));
        };
        progress(written_bytes, false);

        let mut buf = vec![0u8; STREAM_BUFFER_BYTES];
        loop {
            let read_res = tokio::select! {
                biased;
                () = wait_true(&mut cancel) => {
                    let _ = file.flush().await;
                    return Err(ModelDownloadError::Cancelled);
                }
                n = stream.reader.read(&mut buf) => n,
            };

            let n = match read_res {
                Ok(0) => break,
                Ok(n) => n,
                Err(err) => {
                    // Flush whatever was already written so the next call can resume from `.part`.
                    let _ = file.flush().await;
                    return Err(ModelDownloadError::SourceError(err.to_string()));
                }
            };

            written_bytes = written_bytes.saturating_add(n as u64);
            if written_bytes > entry.size_bytes {
                drop(file);
                let _ = tokio::fs::remove_file(&part_path).await;
                return Err(ModelDownloadError::SizeMismatch {
                    expected: entry.size_bytes,
                    actual: written_bytes,
                });
            }

            file.write_all(&buf[..n]).await?;
            progress(written_bytes, false);
        }

        file.flush().await?;
        file.sync_all().await?;
        drop(file);

        if written_bytes != entry.size_bytes {
            // Keep `.part` when the stream ended early so a retry can resume from `written_bytes`.
            return Err(ModelDownloadError::SizeMismatch {
                expected: entry.size_bytes,
                actual: written_bytes,
            });
        }

        progress(written_bytes, true);
        let actual_sha256 =
            match verify_file_sha256(&part_path, entry.size_bytes, &entry.sha256).await {
                Ok(digest) => digest,
                Err(err) => {
                    // Corrupt download: delete `.part` immediately and never promote.
                    let _ = tokio::fs::remove_file(&part_path).await;
                    return Err(err);
                }
            };

        atomic_promote(&part_path, &final_path).await?;
        Ok(DownloadOutcome::Downloaded {
            path: final_path,
            sha256: actual_sha256,
            size_bytes: entry.size_bytes,
            resumed_from_bytes,
        })
    }
}

async fn wait_true(rx: &mut tokio::sync::watch::Receiver<bool>) {
    let _ = rx.wait_for(|stopped| *stopped).await;
}

async fn reject_if_symlink(path: &Path) -> Result<(), ModelDownloadError> {
    match tokio::fs::symlink_metadata(path).await {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(ModelDownloadError::InvalidManifest(
                    "symlink path is not allowed".to_owned(),
                ));
            }
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(ModelDownloadError::Io(err)),
    }
}

/// Computes the full SHA-256 digest of a file on disk and verifies exact size and digest.
pub async fn verify_file_sha256(
    path: &Path,
    expected_size: u64,
    expected_sha256: &str,
) -> Result<String, ModelDownloadError> {
    validate_sha256_hex(expected_sha256)?;
    reject_if_symlink(path).await?;
    let meta = tokio::fs::metadata(path).await?;
    if meta.len() != expected_size {
        return Err(ModelDownloadError::SizeMismatch {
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
        return Err(ModelDownloadError::SizeMismatch {
            expected: expected_size,
            actual: total,
        });
    }

    let actual_hex = encode_hex_lower(&hasher.finalize());
    if !constant_time_eq(actual_hex.as_bytes(), expected_sha256.as_bytes()) {
        return Err(ModelDownloadError::ChecksumMismatch {
            expected: expected_sha256.to_owned(),
            actual: actual_hex,
        });
    }
    Ok(actual_hex)
}

/// Computes lowercase hex SHA-256 of an in-memory byte slice.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    encode_hex_lower(&digest)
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

async fn atomic_promote(part_path: &Path, final_path: &Path) -> Result<(), ModelDownloadError> {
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

fn validate_safe_token(value: &str, field: &str, max_len: usize) -> Result<(), ModelDownloadError> {
    if value.is_empty() || value.len() > max_len {
        return Err(ModelDownloadError::InvalidManifest(format!(
            "{field} must be 1..={max_len} characters"
        )));
    }
    if value == "."
        || value == ".."
        || value.contains("..")
        || value.contains('/')
        || value.contains('\\')
    {
        return Err(ModelDownloadError::InvalidManifest(format!(
            "{field} contains disallowed path segments"
        )));
    }
    if !value
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(ModelDownloadError::InvalidManifest(format!(
            "{field} must contain only ASCII [A-Za-z0-9._-]"
        )));
    }
    Ok(())
}

fn validate_safe_filename(filename: &str) -> Result<(), ModelDownloadError> {
    validate_safe_token(filename, "filename", 255)?;
    if filename.starts_with('.') || filename.ends_with(".part") {
        return Err(ModelDownloadError::InvalidManifest(
            "filename must not start with '.' or end with '.part'".to_owned(),
        ));
    }
    Ok(())
}

fn validate_sha256_hex(sha256: &str) -> Result<(), ModelDownloadError> {
    if sha256.len() != 64
        || !sha256
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(ModelDownloadError::InvalidManifest(
            "sha256 must be 64 lowercase hexadecimal characters".to_owned(),
        ));
    }
    Ok(())
}

fn validate_download_url(raw: &str) -> Result<(), ModelDownloadError> {
    let parsed = url::Url::parse(raw)
        .map_err(|err| ModelDownloadError::InvalidManifest(format!("invalid url: {err}")))?;
    match parsed.scheme() {
        "https" => Ok(()),
        "http" => {
            let is_loopback = matches!(
                parsed.host_str(),
                Some("127.0.0.1" | "localhost" | "[::1]" | "::1")
            );
            if is_loopback {
                Ok(())
            } else {
                Err(ModelDownloadError::InvalidManifest(
                    "plain http URLs are only permitted for loopback hosts".to_owned(),
                ))
            }
        }
        other => Err(ModelDownloadError::InvalidManifest(format!(
            "unsupported download URL scheme: {other}"
        ))),
    }
}
