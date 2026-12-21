//! Resumable HTTP `Range` archive downloads for managed ACP Registry installs.

use std::ffi::OsString;
use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures::StreamExt;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

use super::contracts::AcpRegistryOperationErrorReason as Reason;
use super::index::{Agent, BinaryTarget};
use super::install::{
    ARCHIVE_REQUEST_TIMEOUT, ArchiveDownload, ByteStream, Fault, MAX_ARCHIVE_BYTES, RegistryError,
};

/// Maximum consecutive stalled (zero net progress) retries before failing the download.
pub const MAX_STALLED_RETRIES: usize = 3;
/// Base delay for exponential backoff on stalled retries (`250ms`, `500ms`, `1000ms`).
pub const DOWNLOAD_RETRY_BASE_DELAY: Duration = Duration::from_millis(250);

/// Opened download stream returned by [`ArchiveDownload::open_from`].
pub struct DownloadStream {
    /// `true` when the server returned a validated `206 Partial Content` matching the requested
    /// byte offset (or proved the partial file is already complete via `416`), so new bytes append
    /// at `offset`. `false` for a full representation (`200 OK`) that replaces the partial file.
    pub resumed: bool,
    /// Total expected archive length in bytes when declared by `Content-Range` or `Content-Length`.
    pub total_bytes: Option<u64>,
    pub stream: ByteStream,
}

/// Classification of an [`ArchiveDownload::open_from`] failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadOpenError {
    /// Transient transport error or retryable HTTP status (`408`, `429`, `5xx`).
    Transient(String),
    /// Partial offset was rejected (`416 Range Not Satisfiable`); discard partial and restart once.
    RestartFromZero(String),
    /// Declared representation exceeds [`MAX_ARCHIVE_BYTES`].
    TooLarge(String),
    /// Non-retryable client, protocol, redirect, or `Content-Range` validation failure.
    Fatal(String),
}

/// Parsed HTTP `Content-Range` header (`RFC 9110 §14.4`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentRange {
    /// `bytes <start>-<end>/<total|*>`
    Bytes {
        start: u64,
        end: u64,
        total: Option<u64>,
    },
    /// `bytes */<total>` (used with `416 Range Not Satisfiable`)
    Unsatisfied { total: u64 },
}

/// Parse an HTTP `Content-Range` header value.
pub fn parse_content_range(header: &str) -> Option<ContentRange> {
    let trimmed = header.trim();
    let (unit, rest) = trimmed.split_once(char::is_whitespace)?;
    if !unit.eq_ignore_ascii_case("bytes") {
        return None;
    }
    let (range_part, total_part) = rest.trim().split_once('/')?;
    let range_part = range_part.trim();
    let total_part = total_part.trim();
    if range_part == "*" {
        let total = total_part.parse::<u64>().ok()?;
        return Some(ContentRange::Unsatisfied { total });
    }
    let (start_str, end_str) = range_part.split_once('-')?;
    let start = start_str.trim().parse::<u64>().ok()?;
    let end = end_str.trim().parse::<u64>().ok()?;
    if end < start {
        return None;
    }
    let total = if total_part == "*" {
        None
    } else {
        let total = total_part.parse::<u64>().ok()?;
        if end >= total {
            return None;
        }
        Some(total)
    };
    Some(ContentRange::Bytes { start, end, total })
}

/// Exponential backoff delay for the `stalled_retry`-th consecutive zero-progress attempt
/// (`1`-indexed: `base`, `2*base`, `4*base`, ...).
pub fn retry_backoff_delay(stalled_retry: usize, base: Duration) -> Duration {
    if stalled_retry == 0 || base.is_zero() {
        return Duration::ZERO;
    }
    let shift = (stalled_retry - 1).min(4) as u32;
    base.saturating_mul(1u32 << shift)
}

/// Partial file path beside `archive_path` (`<archive_path>.part`).
pub(crate) fn partial_path_for(archive_path: &Path) -> PathBuf {
    let mut name = OsString::from(archive_path.as_os_str());
    name.push(".part");
    PathBuf::from(name)
}

/// GET `url` with optional `Range: bytes=<offset>-` header, validating `206 Partial Content` +
/// `Content-Range` and cleanly falling back to full overwrite on `200 OK`.
pub(crate) async fn http_stream_from(
    client: &reqwest::Client,
    url: &str,
    offset: u64,
) -> Result<DownloadStream, DownloadOpenError> {
    let mut request = client.get(url);
    if offset > 0 {
        request = request.header(reqwest::header::RANGE, format!("bytes={offset}-"));
    }
    let response = request
        .send()
        .await
        .map_err(|e| DownloadOpenError::Transient(e.to_string()))?;
    let status = response.status();
    let final_url = response.url().clone();

    if offset > 0 && status == reqwest::StatusCode::PARTIAL_CONTENT {
        let header = response
            .headers()
            .get(reqwest::header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| {
                DownloadOpenError::Fatal(format!(
                    "Missing Content-Range header on HTTP 206 for {final_url}"
                ))
            })?;
        let Some(ContentRange::Bytes { start, end, total }) = parse_content_range(header) else {
            return Err(DownloadOpenError::Fatal(format!(
                "Invalid Content-Range header '{header}' on HTTP 206 for {final_url}"
            )));
        };
        if start != offset {
            return Err(DownloadOpenError::Fatal(format!(
                "Mismatched Content-Range start {start} (expected {offset}) for {final_url}"
            )));
        }
        let expected_total = total.or_else(|| end.checked_add(1));
        if expected_total.is_some_and(|t| t > MAX_ARCHIVE_BYTES) {
            return Err(DownloadOpenError::TooLarge(format!(
                "Archive exceeds {MAX_ARCHIVE_BYTES} bytes for {final_url}"
            )));
        }
        let stream = response
            .bytes_stream()
            .map(|chunk| chunk.map(|b| b.to_vec()).map_err(|e| e.to_string()))
            .boxed();
        return Ok(DownloadStream {
            resumed: true,
            total_bytes: expected_total,
            stream,
        });
    }

    if offset > 0 && status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
        if let Some(header) = response
            .headers()
            .get(reqwest::header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            && let Some(ContentRange::Unsatisfied { total }) = parse_content_range(header)
            && total == offset
        {
            return Ok(DownloadStream {
                resumed: true,
                total_bytes: Some(total),
                stream: futures::stream::empty().boxed(),
            });
        }
        return Err(DownloadOpenError::RestartFromZero(format!(
            "HTTP status {status} for {final_url}"
        )));
    }

    if status == reqwest::StatusCode::OK || (offset == 0 && status.is_success()) {
        if offset == 0 && status == reqwest::StatusCode::PARTIAL_CONTENT {
            return Err(DownloadOpenError::Fatal(format!(
                "Unexpected HTTP 206 for full download of {final_url}"
            )));
        }
        let content_length = response.content_length();
        if content_length.is_some_and(|len| len > MAX_ARCHIVE_BYTES) {
            return Err(DownloadOpenError::TooLarge(format!(
                "Archive exceeds {MAX_ARCHIVE_BYTES} bytes for {final_url}"
            )));
        }
        let stream = response
            .bytes_stream()
            .map(|chunk| chunk.map(|b| b.to_vec()).map_err(|e| e.to_string()))
            .boxed();
        return Ok(DownloadStream {
            resumed: false,
            total_bytes: content_length,
            stream,
        });
    }

    if matches!(status.as_u16(), 408 | 429 | 500..=599) {
        return Err(DownloadOpenError::Transient(format!(
            "HTTP status {status} for {final_url}"
        )));
    }

    Err(DownloadOpenError::Fatal(format!(
        "HTTP status {status} for {final_url}"
    )))
}

async fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut file = tokio::fs::File::open(path).await?;
    let mut hash = Sha256::new();
    let mut buf = [0u8; 32 * 1024];
    loop {
        let n = file.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Download `target` to a `.part` file beside `archive_path`, resuming via HTTP `Range` with
/// progress-resetting exponential backoff (up to [`MAX_STALLED_RETRIES`]), verifying SHA-256,
/// and atomically renaming `.part` to `archive_path`.
pub(crate) async fn download_resumable(
    download: &dyn ArchiveDownload,
    agent: &Agent,
    target: &BinaryTarget,
    archive_path: &Path,
    timeout: Duration,
    base_backoff: Duration,
) -> Result<(), Fault> {
    let (id, version) = (&agent.id, &agent.version);
    let partial_path = partial_path_for(archive_path);

    let download_failed = || -> Fault {
        RegistryError::new(
            Reason::DownloadFailed,
            format!("Could not download ACP Registry agent {id} {version}."),
        )
        .into()
    };
    let save_failed = || -> Fault {
        RegistryError::new(
            Reason::DownloadFailed,
            format!("Could not save ACP Registry agent {id} {version}."),
        )
        .into()
    };
    let archive_too_large = || -> Fault {
        RegistryError::new(
            Reason::ArchiveInvalid,
            format!("ACP Registry agent {id} archive exceeds {MAX_ARCHIVE_BYTES} bytes."),
        )
        .into()
    };

    // Inspect any existing partial file safely (refuse symlinks or oversized files).
    let mut offset: u64 = match tokio::fs::symlink_metadata(&partial_path).await {
        Ok(meta) if meta.file_type().is_file() && meta.len() <= MAX_ARCHIVE_BYTES => meta.len(),
        Ok(_) => {
            let _ = tokio::fs::remove_file(&partial_path).await;
            0
        }
        Err(_) => 0,
    };
    let mut high_water_offset = offset;
    let mut stalled_retries: usize = 0;
    let mut restarted_from_zero = false;
    let mut opened_any = false;

    let transfer = async {
        loop {
            let opened = match download.open_from(&target.archive, offset).await {
                Ok(stream) => {
                    opened_any = true;
                    stream
                }
                Err(DownloadOpenError::TooLarge(_)) => {
                    let _ = tokio::fs::remove_file(&partial_path).await;
                    return Err(archive_too_large());
                }
                Err(DownloadOpenError::Fatal(_)) => {
                    let _ = tokio::fs::remove_file(&partial_path).await;
                    return Err(download_failed());
                }
                Err(DownloadOpenError::RestartFromZero(_)) => {
                    let _ = tokio::fs::remove_file(&partial_path).await;
                    if !restarted_from_zero && offset > 0 {
                        restarted_from_zero = true;
                        offset = 0;
                        high_water_offset = 0;
                        continue;
                    }
                    return Err(download_failed());
                }
                Err(DownloadOpenError::Transient(_)) => {
                    stalled_retries += 1;
                    if stalled_retries > MAX_STALLED_RETRIES {
                        let _ = tokio::fs::remove_file(&partial_path).await;
                        return Err(download_failed());
                    }
                    let delay = retry_backoff_delay(stalled_retries, base_backoff);
                    if !delay.is_zero() {
                        tokio::time::sleep(delay).await;
                    }
                    continue;
                }
            };

            let DownloadStream {
                resumed,
                total_bytes,
                mut stream,
            } = opened;

            let (mut file, mut downloaded) = if resumed && offset > 0 {
                let mut file = tokio::fs::OpenOptions::new()
                    .write(true)
                    .open(&partial_path)
                    .await
                    .map_err(|_| save_failed())?;
                file.set_len(offset).await.map_err(|_| save_failed())?;
                file.seek(SeekFrom::Start(offset))
                    .await
                    .map_err(|_| save_failed())?;
                (file, offset)
            } else {
                let file = tokio::fs::File::create(&partial_path)
                    .await
                    .map_err(|_| save_failed())?;
                offset = 0;
                (file, 0u64)
            };

            let mut interrupted = false;
            while let Some(chunk) = stream.next().await {
                let chunk = match chunk {
                    Ok(chunk) => chunk,
                    Err(_) => {
                        interrupted = true;
                        break;
                    }
                };
                if downloaded.saturating_add(chunk.len() as u64) > MAX_ARCHIVE_BYTES {
                    drop(file.into_std().await);
                    let _ = tokio::fs::remove_file(&partial_path).await;
                    return Err(archive_too_large());
                }
                file.write_all(&chunk).await.map_err(|_| save_failed())?;
                downloaded = downloaded.saturating_add(chunk.len() as u64);
            }
            file.flush().await.map_err(|_| save_failed())?;
            // Close the fd before verifying/renaming or reopening on retry (avoids ETXTBSY).
            drop(file.into_std().await);

            if !interrupted && let Some(expected_total) = total_bytes {
                if downloaded < expected_total {
                    interrupted = true;
                } else if downloaded > expected_total {
                    let _ = tokio::fs::remove_file(&partial_path).await;
                    return Err(save_failed());
                }
            }

            if interrupted {
                offset = downloaded;
                if downloaded > high_water_offset {
                    high_water_offset = downloaded;
                    stalled_retries = 0;
                } else {
                    stalled_retries += 1;
                    if stalled_retries > MAX_STALLED_RETRIES {
                        let _ = tokio::fs::remove_file(&partial_path).await;
                        return Err(save_failed());
                    }
                    let delay = retry_backoff_delay(stalled_retries, base_backoff);
                    if !delay.is_zero() {
                        tokio::time::sleep(delay).await;
                    }
                }
                continue;
            }

            return Ok(());
        }
    };

    match tokio::time::timeout(timeout, transfer).await {
        Err(_) => {
            let _ = tokio::fs::remove_file(&partial_path).await;
            let message = if opened_any {
                format!("Timed out reading ACP Registry agent {id} download.")
            } else {
                format!("Timed out downloading ACP Registry agent {id} {version}.")
            };
            return Err(RegistryError::new(Reason::DownloadFailed, message).into());
        }
        Ok(result) => result?,
    }

    if let Some(expected) = &target.sha256 {
        let actual = sha256_file(&partial_path)
            .await
            .map_err(|_| save_failed())?;
        if actual != expected.to_lowercase() {
            let _ = tokio::fs::remove_file(&partial_path).await;
            return Err(RegistryError::new(
                Reason::ChecksumMismatch,
                format!("ACP Registry agent {id} download did not match its declared SHA-256."),
            )
            .into());
        }
    }

    tokio::fs::rename(&partial_path, archive_path)
        .await
        .map_err(|_| save_failed())?;
    Ok(())
}

/// Production entrypoint using [`ARCHIVE_REQUEST_TIMEOUT`] and [`DOWNLOAD_RETRY_BASE_DELAY`].
pub(crate) async fn download_archive(
    download: &dyn ArchiveDownload,
    agent: &Agent,
    target: &BinaryTarget,
    archive_path: &Path,
) -> Result<(), Fault> {
    download_resumable(
        download,
        agent,
        target,
        archive_path,
        ARCHIVE_REQUEST_TIMEOUT,
        DOWNLOAD_RETRY_BASE_DELAY,
    )
    .await
}
