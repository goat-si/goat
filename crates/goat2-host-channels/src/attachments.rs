//! Layer 2 zero-egress direct channel attachment downloader, magic-byte sniffer, staging sink
//! trait, and zero-dependency RFC 7578 multipart builder (§5.5).
//!
//! Layer 2 never depends on Layer 5 `goat2-host-assets`; callers inject an [`AttachmentStageSink`].

mod download;
mod fs_safety;
mod multipart;
mod sniff;
#[cfg(test)]
mod tests;

pub use self::download::{download_channel_attachment_direct, download_channel_attachments_batch};
pub use self::fs_safety::open_channel_file;
pub use self::multipart::{
    MultipartBody, MultipartField, MultipartFile, build_multipart_form_data,
};
pub use self::sniff::{sanitize_attachment_filename, sniff_and_validate_mime};

use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::ChatAttachment;
use thiserror::Error;

/// Reference to an inbound channel attachment awaiting direct zero-egress download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelAttachmentRef {
    pub channel_kind: String,
    pub external_id: String,
    pub download_url: String,
    pub filename: Option<String>,
    pub declared_mime_type: Option<String>,
    pub declared_size_bytes: Option<u64>,
}

/// A downloaded, validated attachment staged in a `0o600` temp file on disk.
#[derive(Debug, Clone)]
pub struct StagedChannelFile {
    pub channel_kind: String,
    pub external_id: String,
    pub filename: String,
    pub mime_type: String,
    pub size_bytes: u64,
    pub sha256_hex: String,
    pub temp_path: PathBuf,
}

#[derive(Debug, Error)]
pub enum ChannelAttachmentError {
    #[error("invalid attachment URL")]
    InvalidUrl,
    #[error("disallowed attachment URL or host ({0})")]
    DisallowedUrl(String),
    #[error("DNS lookup failed for {host}")]
    DnsLookupFailed { host: String },
    #[error("resolved to forbidden IP {ip} for {host}")]
    ForbiddenIp { host: String, ip: IpAddr },
    #[error("redirect target disallowed ({0})")]
    DisallowedRedirect(String),
    #[error("too many redirects (max {0})")]
    TooManyRedirects(usize),
    #[error("HTTP download failed with status {0}")]
    HttpStatus(u16),
    #[error("network error: {0}")]
    Network(String),
    #[error("attachment exceeds size limit of {limit} bytes")]
    SizeExceeded { limit: u64 },
    #[error("attachment is empty")]
    EmptyFile,
    #[error("blocked attachment media type ({0})")]
    BlockedMediaType(String),
    #[error("staging I/O error: {0}")]
    Io(String),
    #[error("attachment staging sink failed: {0}")]
    Sink(String),
}

/// Layer 5 sink ingesting a validated `0o600` staged temp file into thread blob storage.
#[async_trait]
pub trait AttachmentStageSink: Send + Sync {
    async fn stage_file(
        &self,
        staged: &StagedChannelFile,
    ) -> Result<ChatAttachment, ChannelAttachmentError>;
}

/// Options controlling one direct channel attachment download.
#[derive(Debug, Clone, Default)]
pub struct ChannelDownloadOptions<'a> {
    /// Bearer token sent ONLY to the initial URL's exact origin (stripped on cross-origin redirect).
    pub bearer_token: Option<&'a str>,
    /// Per-file byte cap (clamped to `1..=CHANNEL_ATTACHMENT_MAX_BYTES`).
    pub max_bytes: Option<u64>,
    /// Directory for temporary `0o600` staging files (defaults to `std::env::temp_dir()`).
    pub staging_dir: Option<&'a Path>,
    /// Per-hop request timeout (defaults to 30 seconds).
    pub hop_timeout: Option<Duration>,
}

/// Structured per-attachment failure so callers append a notice instead of dropping message text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelAttachmentFailure {
    pub external_id: String,
    pub filename: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default)]
pub struct ChannelAttachmentBatchResult {
    pub attachments: Vec<ChatAttachment>,
    pub failures: Vec<ChannelAttachmentFailure>,
    pub total_bytes: u64,
}
