//! Layer 2 zero-egress direct channel attachment downloader, magic-byte sniffer, staging sink
//! trait, and zero-dependency RFC 7578 multipart builder (§5.5).
//!
//! Layer 2 never depends on Layer 5 `goat2-host-assets`; callers inject an [`AttachmentStageSink`].

use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::ChatAttachment;
use goat2_host_kit::channel_ssrf::{
    AttachmentUrlError, CHANNEL_ATTACHMENT_MAX_BYTES, CHANNEL_ATTACHMENT_MAX_FILES_PER_MSG,
    CHANNEL_ATTACHMENT_MAX_REDIRECTS, CHANNEL_ATTACHMENT_MAX_TOTAL_BYTES,
    resolve_and_validate_channel_host, validate_channel_attachment_url,
};
use reqwest::header::{AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE, HeaderValue, LOCATION};
use sha2::{Digest, Sha256};
use thiserror::Error;
use tokio::io::AsyncWriteExt;

const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_HOP_TIMEOUT: Duration = Duration::from_secs(30);
const SNIFF_BUFFER_BYTES: usize = 8 * 1024;

const BLOCKED_MIME_TYPES: &[&str] = &[
    "text/html",
    "application/xhtml+xml",
    "image/svg+xml",
    "text/javascript",
    "application/javascript",
    "application/ecmascript",
    "application/x-executable",
    "application/x-msdownload",
    "application/x-msdos-program",
    "application/x-dosexec",
    "application/vnd.microsoft.portable-executable",
    "application/x-mach-binary",
    "application/x-elf",
    "application/x-sharedlib",
    "application/x-apple-diskimage",
    "application/x-msi",
    "application/x-sh",
    "application/x-shellscript",
    "application/x-csh",
    "application/x-bat",
    "application/x-powershell",
    "text/x-shellscript",
    "application/java-archive",
    "application/x-java-archive",
    "application/hta",
    "application/x-ms-shortcut",
    "application/x-iso9660-image",
    "application/vnd.ms-cab-compressed",
];

const BLOCKED_EXTENSIONS: &[&str] = &[
    ".html", ".htm", ".xhtml", ".svg", ".svgz", ".exe", ".dll", ".com", ".scr", ".pif", ".dmg",
    ".pkg", ".mpkg", ".app", ".sh", ".bash", ".zsh", ".csh", ".ksh", ".bat", ".cmd", ".ps1",
    ".psm1", ".msi", ".msp", ".vbs", ".vbe", ".wsf", ".wsh", ".hta", ".jar", ".war", ".ear",
    ".lnk", ".iso", ".cab", ".deb", ".rpm", ".apk", ".ipa", ".elf", ".so", ".dylib", ".sys",
    ".drv", ".reg",
];

const SAFE_TEXT_MIME_TYPES: &[&str] = &[
    "text/plain",
    "text/markdown",
    "text/x-markdown",
    "text/csv",
    "text/tab-separated-values",
    "text/yaml",
    "text/x-yaml",
    "text/css",
    "text/x-log",
    "text/x-diff",
    "text/x-patch",
    "text/x-python",
    "text/x-rust",
    "text/x-typescript",
    "text/x-go",
    "text/x-c",
    "text/x-c++",
    "text/x-java-source",
    "text/x-sql",
    "application/json",
    "application/yaml",
    "application/x-yaml",
    "application/toml",
    "application/x-toml",
    "application/sql",
];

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

struct TempFileGuard(PathBuf);
impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn describe_url_origin(raw: &str) -> String {
    url::Url::parse(raw).map_or_else(
        |_| "unparsable URL".to_owned(),
        |u| {
            let port = u.port().map(|p| format!(":{p}")).unwrap_or_default();
            format!(
                "{}://{}{port}",
                u.scheme(),
                u.host_str().unwrap_or_default()
            )
        },
    )
}

fn normalize_mime(raw: Option<&str>) -> String {
    raw.unwrap_or_default()
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
}

fn file_extension_lower(name: &str) -> String {
    match name.rfind('.') {
        Some(i) if i > 0 && i + 1 < name.len() => name[i..].to_ascii_lowercase(),
        _ => String::new(),
    }
}

/// Sanitizes an untrusted attachment filename (strips path traversal, control/bidi chars, `..`).
pub fn sanitize_attachment_filename(raw: Option<&str>, fallback_id: Option<&str>) -> String {
    crate::slack_native::attachments::sanitize_slack_filename(raw, fallback_id)
}

fn is_blocked_mime(mime: &str) -> bool {
    !mime.is_empty() && BLOCKED_MIME_TYPES.contains(&mime)
}
fn is_blocked_extension(filename: &str) -> bool {
    let ext = file_extension_lower(filename);
    !ext.is_empty() && BLOCKED_EXTENSIONS.contains(&ext.as_str())
}

fn is_macho_magic(buf: &[u8]) -> bool {
    buf.len() >= 4
        && matches!(
            &buf[..4],
            [0xfe, 0xed, 0xfa, 0xce]
                | [0xce, 0xfa, 0xed, 0xfe]
                | [0xfe, 0xed, 0xfa, 0xcf]
                | [0xcf, 0xfa, 0xed, 0xfe]
                | [0xca, 0xfe, 0xba, 0xbe]
                | [0xbe, 0xba, 0xfe, 0xca]
                | [0xca, 0xfe, 0xba, 0xbf]
                | [0xbf, 0xba, 0xfe, 0xca]
        )
}

fn is_pe_executable(buf: &[u8]) -> bool {
    if buf.len() < 2 || &buf[..2] != b"MZ" {
        return false;
    }
    if buf.len() >= 64 {
        let pe = u32::from_le_bytes([buf[60], buf[61], buf[62], buf[63]]) as usize;
        if pe + 4 <= buf.len() && &buf[pe..pe + 4] == b"PE\0\0" {
            return true;
        }
    }
    buf.iter()
        .take(64)
        .any(|&b| b == 0 || (b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r')))
}

fn looks_like_html_or_svg(buf: &[u8]) -> Option<&'static str> {
    let body = buf.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(buf);
    let start = body
        .iter()
        .position(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
        .unwrap_or(body.len());
    let lower_head: String = body[start..body.len().min(start + 512)]
        .iter()
        .map(|b| (*b as char).to_ascii_lowercase())
        .collect();
    if lower_head.starts_with("<svg") {
        return Some("image/svg+xml");
    }
    const HTML_PREFIXES: &[&str] = &[
        "<!doctype html",
        "<html",
        "<head",
        "<body",
        "<script",
        "<iframe",
        "<object",
        "<embed",
        "<meta",
        "<title",
    ];
    if HTML_PREFIXES.iter().any(|p| lower_head.starts_with(p)) {
        return Some("text/html");
    }
    if lower_head.starts_with("<?xml") {
        let scan: String = body[start..body.len().min(start + 4096)]
            .iter()
            .map(|b| (*b as char).to_ascii_lowercase())
            .collect();
        if scan.contains("<svg") {
            return Some("image/svg+xml");
        }
        if scan.contains("<html") || scan.contains("<!doctype html") {
            return Some("application/xhtml+xml");
        }
    }
    None
}

fn looks_like_utf8_text(buf: &[u8]) -> bool {
    let valid = match std::str::from_utf8(buf) {
        Ok(s) => s.as_bytes(),
        Err(err) if err.error_len().is_none() => &buf[..err.valid_up_to()],
        Err(_) => return false,
    };
    !valid.is_empty()
        && !valid
            .iter()
            .any(|&b| b == 0 || (b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r' | 0x0c)))
}

/// Sniffs magic bytes, rejecting HTML, SVG, and executables (ELF, PE/MZ, Mach-O/FAT) regardless
/// of declared headers or filenames.
pub fn sniff_and_validate_mime(
    buf: &[u8],
    response_mime: &str,
    declared_mime: &str,
) -> Result<String, ChannelAttachmentError> {
    if is_blocked_mime(response_mime) {
        return Err(ChannelAttachmentError::BlockedMediaType(
            response_mime.to_owned(),
        ));
    }
    if is_blocked_mime(declared_mime) {
        return Err(ChannelAttachmentError::BlockedMediaType(
            declared_mime.to_owned(),
        ));
    }
    if buf.starts_with(b"\x7fELF") {
        return Err(ChannelAttachmentError::BlockedMediaType(
            "application/x-elf".into(),
        ));
    }
    if is_macho_magic(buf) {
        return Err(ChannelAttachmentError::BlockedMediaType(
            "application/x-mach-binary".into(),
        ));
    }
    if is_pe_executable(buf) {
        return Err(ChannelAttachmentError::BlockedMediaType(
            "application/x-msdownload".into(),
        ));
    }
    if let Some(blocked) = looks_like_html_or_svg(buf) {
        return Err(ChannelAttachmentError::BlockedMediaType(blocked.into()));
    }
    let detected = if buf.starts_with(&[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]) {
        Some("image/png")
    } else if buf.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if buf.starts_with(b"GIF87a") || buf.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if buf.len() >= 12 && &buf[0..4] == b"RIFF" {
        match &buf[8..12] {
            b"WEBP" => Some("image/webp"),
            b"WAVE" => Some("audio/wav"),
            b"AVI " => Some("video/x-msvideo"),
            _ => None,
        }
    } else if buf.starts_with(b"%PDF-") {
        Some("application/pdf")
    } else if buf.starts_with(b"OggS") {
        Some("audio/ogg")
    } else if buf.starts_with(b"fLaC") {
        Some("audio/flac")
    } else if buf.starts_with(b"ID3")
        || (buf.len() >= 2 && buf[0] == 0xff && (buf[1] & 0xe0) == 0xe0)
    {
        Some("audio/mpeg")
    } else if buf.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) {
        Some("video/webm")
    } else if buf.len() >= 12 && &buf[4..8] == b"ftyp" {
        Some(match &buf[8..12] {
            b"M4A " | b"M4B " => "audio/mp4",
            b"avif" | b"avis" => "image/avif",
            b"qt  " => "video/quicktime",
            _ => "video/mp4",
        })
    } else {
        None
    };
    if let Some(mime) = detected {
        return Ok(mime.into());
    }
    if looks_like_utf8_text(buf) {
        if SAFE_TEXT_MIME_TYPES.contains(&response_mime) {
            return Ok(response_mime.to_owned());
        }
        if SAFE_TEXT_MIME_TYPES.contains(&declared_mime) {
            return Ok(declared_mime.to_owned());
        }
        return Ok("text/plain".into());
    }
    Ok("application/octet-stream".into())
}

/// Opens a channel file for reading: a regular file at `path` itself, never what a link there points to. Without
/// waiting, because a pipe in its place has no writer.
pub fn open_channel_file(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    Ok(file)
}

/// A link in place of the staging folder would send every file somewhere else.
fn check_staging_dir(dir: &Path) -> std::io::Result<()> {
    if std::fs::symlink_metadata(dir)?.is_dir() {
        return Ok(());
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::InvalidInput,
        "the staging folder is not a folder",
    ))
}

#[cfg(unix)]
fn create_private_staging_file(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
}

#[cfg(not(unix))]
fn create_private_staging_file(path: &Path) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
}

fn format_sha256_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn parse_strict_content_length(response: &reqwest::Response) -> Option<u64> {
    response
        .headers()
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|v| v.parse::<u64>().ok())
        .or_else(|| response.content_length())
}

/// Downloads a single channel attachment directly from its platform CDN with DNS pinning,
/// manual redirect validation (max 3), cross-origin `Authorization` stripping, streaming byte
/// caps, magic-byte sniffing, and `0o600` staging handed to `sink`.
pub async fn download_channel_attachment_direct(
    attachment: &ChannelAttachmentRef,
    opts: &ChannelDownloadOptions<'_>,
    sink: &dyn AttachmentStageSink,
) -> Result<ChatAttachment, ChannelAttachmentError> {
    download_channel_attachment_impl(
        attachment,
        opts,
        sink,
        #[cfg(test)]
        None,
    )
    .await
}

/// Downloads up to [`CHANNEL_ATTACHMENT_MAX_FILES_PER_MSG`] attachments enforcing per-file
/// ([`CHANNEL_ATTACHMENT_MAX_BYTES`]) and cumulative ([`CHANNEL_ATTACHMENT_MAX_TOTAL_BYTES`]) caps.
pub async fn download_channel_attachments_batch(
    attachments: &[ChannelAttachmentRef],
    opts: &ChannelDownloadOptions<'_>,
    sink: &dyn AttachmentStageSink,
) -> ChannelAttachmentBatchResult {
    let mut batch = ChannelAttachmentBatchResult::default();
    let per_file_cap = opts
        .max_bytes
        .filter(|m| *m > 0)
        .map_or(CHANNEL_ATTACHMENT_MAX_BYTES, |m| {
            m.min(CHANNEL_ATTACHMENT_MAX_BYTES)
        });

    for (index, item) in attachments.iter().enumerate() {
        let filename =
            sanitize_attachment_filename(item.filename.as_deref(), Some(&item.external_id));
        if index >= CHANNEL_ATTACHMENT_MAX_FILES_PER_MSG {
            batch.failures.push(ChannelAttachmentFailure {
                external_id: item.external_id.clone(),
                filename,
                reason: format!(
                    "exceeds maximum {CHANNEL_ATTACHMENT_MAX_FILES_PER_MSG} attachments per message"
                ),
            });
            continue;
        }
        let remaining = CHANNEL_ATTACHMENT_MAX_TOTAL_BYTES.saturating_sub(batch.total_bytes);
        if remaining == 0 {
            batch.failures.push(ChannelAttachmentFailure {
                external_id: item.external_id.clone(),
                filename,
                reason: format!("cumulative attachment limit of {CHANNEL_ATTACHMENT_MAX_TOTAL_BYTES} bytes exceeded"),
            });
            continue;
        }
        let item_opts = ChannelDownloadOptions {
            bearer_token: opts.bearer_token,
            max_bytes: Some(per_file_cap.min(remaining)),
            staging_dir: opts.staging_dir,
            hop_timeout: opts.hop_timeout,
        };
        match download_channel_attachment_direct(item, &item_opts, sink).await {
            Ok(staged) => {
                batch.total_bytes = batch.total_bytes.saturating_add(staged.size_bytes);
                batch.attachments.push(staged);
            }
            Err(err) => batch.failures.push(ChannelAttachmentFailure {
                external_id: item.external_id.clone(),
                filename,
                reason: err.to_string(),
            }),
        }
    }
    batch
}

#[cfg(test)]
type TestRouteMap = std::collections::HashMap<String, String>;

async fn download_channel_attachment_impl(
    attachment: &ChannelAttachmentRef,
    opts: &ChannelDownloadOptions<'_>,
    sink: &dyn AttachmentStageSink,
    #[cfg(test)] test_routes: Option<&TestRouteMap>,
) -> Result<ChatAttachment, ChannelAttachmentError> {
    let max_bytes = opts
        .max_bytes
        .filter(|m| *m > 0)
        .map_or(CHANNEL_ATTACHMENT_MAX_BYTES, |m| {
            m.min(CHANNEL_ATTACHMENT_MAX_BYTES)
        });
    if attachment
        .declared_size_bytes
        .is_some_and(|s| s > max_bytes)
    {
        return Err(ChannelAttachmentError::SizeExceeded { limit: max_bytes });
    }
    let filename = sanitize_attachment_filename(
        attachment.filename.as_deref(),
        Some(&attachment.external_id),
    );
    if is_blocked_extension(&filename) {
        return Err(ChannelAttachmentError::BlockedMediaType(
            file_extension_lower(&filename),
        ));
    }
    let declared_mime = normalize_mime(attachment.declared_mime_type.as_deref());
    if is_blocked_mime(&declared_mime) {
        return Err(ChannelAttachmentError::BlockedMediaType(declared_mime));
    }

    let mut current_url =
        validate_channel_attachment_url(&attachment.channel_kind, &attachment.download_url)
            .map_err(|err| match err {
                AttachmentUrlError::InvalidUrl => ChannelAttachmentError::InvalidUrl,
                _ => ChannelAttachmentError::DisallowedUrl(describe_url_origin(
                    &attachment.download_url,
                )),
            })?;
    let initial_origin = current_url.origin();
    let hop_timeout = opts.hop_timeout.unwrap_or(DEFAULT_HOP_TIMEOUT);

    let io_err = |e: std::io::Error| ChannelAttachmentError::Io(e.to_string());
    for hop in 0..=CHANNEL_ATTACHMENT_MAX_REDIRECTS {
        let host = current_url
            .host_str()
            .ok_or_else(|| {
                ChannelAttachmentError::DisallowedUrl(describe_url_origin(current_url.as_str()))
            })?
            .to_owned();
        let port = current_url.port_or_known_default().unwrap_or(443);

        #[cfg(test)]
        let mapped = test_routes.and_then(|routes| routes.get(&host));
        #[cfg(not(test))]
        let mapped: Option<&String> = None;

        let mut builder = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(DEFAULT_CONNECT_TIMEOUT)
            .timeout(hop_timeout)
            .no_proxy();
        let request_url = if let Some(local_base) = mapped {
            let query = current_url
                .query()
                .map(|q| format!("?{q}"))
                .unwrap_or_default();
            format!(
                "{}{}{query}",
                local_base.trim_end_matches('/'),
                current_url.path()
            )
        } else {
            let addrs = resolve_and_validate_channel_host(&host, port)
                .await
                .map_err(|err| match err {
                    AttachmentUrlError::ForbiddenIp(ip) => ChannelAttachmentError::ForbiddenIp {
                        host: host.clone(),
                        ip,
                    },
                    AttachmentUrlError::DnsLookupFailed => {
                        ChannelAttachmentError::DnsLookupFailed { host: host.clone() }
                    }
                    _ => ChannelAttachmentError::DisallowedUrl(describe_url_origin(
                        current_url.as_str(),
                    )),
                })?;
            builder = builder.resolve_to_addrs(&host, &addrs);
            current_url.as_str().to_owned()
        };
        let client = builder
            .build()
            .map_err(|e| ChannelAttachmentError::Network(e.to_string()))?;

        let mut req = client.get(&request_url);
        if current_url.origin() == initial_origin
            && let Some(token) = opts.bearer_token.filter(|t| !t.is_empty())
        {
            let mut val = HeaderValue::from_str(&format!("Bearer {token}"))
                .map_err(|_| ChannelAttachmentError::Network("invalid auth header".into()))?;
            val.set_sensitive(true);
            req = req.header(AUTHORIZATION, val);
        }

        let mut response = req
            .send()
            .await
            .map_err(|e| ChannelAttachmentError::Network(e.without_url().to_string()))?;
        let status = response.status();
        if status.is_redirection() {
            if hop >= CHANNEL_ATTACHMENT_MAX_REDIRECTS {
                return Err(ChannelAttachmentError::TooManyRedirects(
                    CHANNEL_ATTACHMENT_MAX_REDIRECTS,
                ));
            }
            let location = response
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| {
                    ChannelAttachmentError::DisallowedRedirect("missing Location".into())
                })?;
            let next_url = current_url.join(location).map_err(|_| {
                ChannelAttachmentError::DisallowedRedirect("invalid Location".into())
            })?;
            current_url =
                validate_channel_attachment_url(&attachment.channel_kind, next_url.as_str())
                    .map_err(|_| {
                        ChannelAttachmentError::DisallowedRedirect(describe_url_origin(
                            next_url.as_str(),
                        ))
                    })?;
            continue;
        }
        if !status.is_success() {
            return Err(ChannelAttachmentError::HttpStatus(status.as_u16()));
        }

        let response_mime = normalize_mime(
            response
                .headers()
                .get(CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
        );
        if is_blocked_mime(&response_mime) {
            return Err(ChannelAttachmentError::BlockedMediaType(response_mime));
        }
        if let Some(declared_len) = parse_strict_content_length(&response) {
            if declared_len > max_bytes {
                return Err(ChannelAttachmentError::SizeExceeded { limit: max_bytes });
            }
            if declared_len == 0 {
                return Err(ChannelAttachmentError::EmptyFile);
            }
        }

        let staging_dir = opts
            .staging_dir
            .map(Path::to_path_buf)
            .unwrap_or_else(std::env::temp_dir);
        tokio::fs::create_dir_all(&staging_dir)
            .await
            .map_err(io_err)?;
        // The system's own temporary folder may be a link.
        if opts.staging_dir.is_some() {
            check_staging_dir(&staging_dir).map_err(io_err)?;
        }
        let temp_path = staging_dir.join(format!("goat2-ch-att-{}.tmp", uuid::Uuid::new_v4()));
        let path_clone = temp_path.clone();
        let std_file =
            tokio::task::spawn_blocking(move || create_private_staging_file(&path_clone))
                .await
                .map_err(|e| ChannelAttachmentError::Io(e.to_string()))?
                .map_err(io_err)?;
        let _guard = TempFileGuard(temp_path.clone());
        let mut file = tokio::fs::File::from_std(std_file);
        let mut hasher = Sha256::new();
        let mut received: u64 = 0;
        let mut sniff_buf = Vec::with_capacity(SNIFF_BUFFER_BYTES);

        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| ChannelAttachmentError::Network(e.without_url().to_string()))?
        {
            let next_total = received
                .checked_add(chunk.len() as u64)
                .ok_or(ChannelAttachmentError::SizeExceeded { limit: max_bytes })?;
            if next_total > max_bytes {
                drop(file);
                return Err(ChannelAttachmentError::SizeExceeded { limit: max_bytes });
            }
            if sniff_buf.len() < SNIFF_BUFFER_BYTES {
                let take = (SNIFF_BUFFER_BYTES - sniff_buf.len()).min(chunk.len());
                sniff_buf.extend_from_slice(&chunk[..take]);
            }
            hasher.update(&chunk);
            file.write_all(&chunk).await.map_err(io_err)?;
            received = next_total;
        }
        if received == 0 {
            drop(file);
            return Err(ChannelAttachmentError::EmptyFile);
        }
        file.flush().await.map_err(io_err)?;
        file.sync_all().await.map_err(io_err)?;
        drop(file);

        let staged = StagedChannelFile {
            channel_kind: attachment.channel_kind.clone(),
            external_id: attachment.external_id.clone(),
            filename,
            mime_type: sniff_and_validate_mime(&sniff_buf, &response_mime, &declared_mime)?,
            size_bytes: received,
            sha256_hex: format_sha256_hex(&hasher.finalize()),
            temp_path,
        };
        return sink.stage_file(&staged).await;
    }

    Err(ChannelAttachmentError::TooManyRedirects(
        CHANNEL_ATTACHMENT_MAX_REDIRECTS,
    ))
}

// -------------------------------------------------------------------------------------------------
// Zero-dependency RFC 7578 multipart/form-data builder (Discord / Telegram direct outbound uploads)

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultipartField<'a> {
    pub name: &'a str,
    pub value: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultipartFile<'a> {
    pub field_name: &'a str,
    pub filename: &'a str,
    pub content_type: &'a str,
    pub bytes: &'a [u8],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultipartBody {
    pub content_type: String,
    pub boundary: String,
    pub bytes: Vec<u8>,
}

fn escape_header_param(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\r' | '\n' | '\0' => {}
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            _ => out.push(ch),
        }
    }
    out
}

fn sanitize_header_value(raw: &str) -> String {
    let clean: String = raw
        .chars()
        .filter(|c| !matches!(*c, '\r' | '\n' | '\0'))
        .collect();
    if clean.trim().is_empty() {
        "application/octet-stream".to_owned()
    } else {
        clean.trim().to_owned()
    }
}

/// Builds an RFC 7578 `multipart/form-data` body with zero external dependencies.
pub fn build_multipart_form_data(
    fields: &[MultipartField<'_>],
    files: &[MultipartFile<'_>],
) -> MultipartBody {
    let has = |hay: &[u8], n: &[u8]| !n.is_empty() && hay.windows(n.len()).any(|w| w == n);
    let boundary = loop {
        let candidate = format!("----goat2-boundary-{}", uuid::Uuid::new_v4().simple());
        let n = candidate.as_bytes();
        if !fields.iter().any(|f| has(f.value.as_bytes(), n))
            && !files.iter().any(|f| has(f.bytes, n))
        {
            break candidate;
        }
    };
    let mut bytes =
        Vec::with_capacity(128 + files.iter().map(|f| f.bytes.len() + 192).sum::<usize>());
    for f in fields {
        bytes.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"\r\n\r\n{}\r\n",
                escape_header_param(f.name),
                f.value
            )
            .as_bytes(),
        );
    }
    for f in files {
        bytes.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"; filename=\"{}\"\r\nContent-Type: {}\r\n\r\n", escape_header_param(f.field_name), escape_header_param(f.filename), sanitize_header_value(f.content_type)).as_bytes());
        bytes.extend_from_slice(f.bytes);
        bytes.extend_from_slice(b"\r\n");
    }
    bytes.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    MultipartBody {
        content_type: format!("multipart/form-data; boundary={boundary}"),
        boundary,
        bytes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use axum::Router;
    use axum::body::Body;
    use axum::http::{HeaderMap, StatusCode};
    use axum::response::Response;
    use axum::routing::get;
    use goat2_contracts::{BlobRef, ChatAttachmentType};

    const PNG_BYTES: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52,
    ];

    type StagedRecord = (String, String, u64, String, Vec<u8>, Option<u32>);
    struct RecordingSink(Mutex<Vec<StagedRecord>>);

    #[async_trait]
    impl AttachmentStageSink for RecordingSink {
        async fn stage_file(
            &self,
            s: &StagedChannelFile,
        ) -> Result<ChatAttachment, ChannelAttachmentError> {
            let data = std::fs::read(&s.temp_path)
                .map_err(|e| ChannelAttachmentError::Sink(e.to_string()))?;
            #[cfg(unix)]
            let mode = {
                use std::os::unix::fs::PermissionsExt;
                std::fs::metadata(&s.temp_path)
                    .ok()
                    .map(|m| m.permissions().mode() & 0o777)
            };
            #[cfg(not(unix))]
            let mode = None;
            self.0.lock().unwrap().push((
                s.filename.clone(),
                s.mime_type.clone(),
                s.size_bytes,
                s.sha256_hex.clone(),
                data,
                mode,
            ));
            Ok(ChatAttachment {
                kind: if s.mime_type.starts_with("image/") {
                    ChatAttachmentType::Image
                } else {
                    ChatAttachmentType::File
                },
                id: format!("att-{}", s.external_id),
                name: s.filename.clone(),
                mime_type: s.mime_type.clone(),
                size_bytes: s.size_bytes,
                blob: Some(BlobRef {
                    path: format!("blobs/{}", s.external_id),
                    size_bytes: s.size_bytes,
                }),
                duration_ms: None,
                width: None,
                height: None,
            })
        }
    }

    #[cfg(unix)]
    #[test]
    fn only_a_regular_file_at_the_path_itself_opens() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        std::fs::write(at("file"), "content").unwrap();
        std::os::unix::fs::symlink(at("file"), at("link")).unwrap();
        std::os::unix::fs::symlink(at("missing"), at("dangling")).unwrap();
        // Opening a pipe nobody writes to would wait forever.
        let pipe = std::ffi::CString::new(at("pipe").to_str().unwrap()).unwrap();
        // SAFETY: a valid C string, and mkfifo keeps no reference to it.
        assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
        assert!(open_channel_file(&at("file")).is_ok());
        for name in ["link", "dangling", "pipe", ".", "missing"] {
            assert!(open_channel_file(&at(name)).is_err(), "{name}");
        }
        assert!(create_private_staging_file(&at("link")).is_err());
        assert!(create_private_staging_file(&at("dangling")).is_err());
        assert!(!at("missing").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_staging_folder_that_is_a_link_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (real, link) = (dir.path().join("real"), dir.path().join("link"));
        std::fs::create_dir(&real).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(check_staging_dir(&real).is_ok());
        assert!(check_staging_dir(&link).is_err());
    }

    fn make_ref(kind: &str, id: &str, url: &str, name: Option<&str>) -> ChannelAttachmentRef {
        ChannelAttachmentRef {
            channel_kind: kind.into(),
            external_id: id.into(),
            download_url: url.into(),
            filename: name.map(str::to_owned),
            declared_mime_type: None,
            declared_size_bytes: None,
        }
    }

    async fn spawn_server(app: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn cross_origin_redirect_strips_authorization_and_stages_0600_png() {
        let seen_origin = Arc::new(Mutex::new(None::<String>));
        let seen_cdn = Arc::new(Mutex::new(None::<String>));
        let c1 = seen_cdn.clone();
        let cdn_base = spawn_server(Router::new().route(
            "/cdn/pic.png",
            get(move |headers: HeaderMap| {
                *c1.lock().unwrap() = headers
                    .get(AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned);
                async {
                    Response::builder()
                        .status(StatusCode::OK)
                        .header(CONTENT_TYPE, "application/octet-stream")
                        .body(Body::from(PNG_BYTES))
                        .unwrap()
                }
            }),
        ))
        .await;
        let c2 = seen_origin.clone();
        let origin_base = spawn_server(Router::new().route(
            "/files-pri/T1-F1/pic.png",
            get(move |headers: HeaderMap| {
                *c2.lock().unwrap() = headers
                    .get(AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned);
                async {
                    Response::builder()
                        .status(StatusCode::FOUND)
                        .header(LOCATION, "https://files-origin.slack.com/cdn/pic.png")
                        .body(Body::empty())
                        .unwrap()
                }
            }),
        ))
        .await;

        let routes = HashMap::from([
            ("files.slack.com".into(), origin_base),
            ("files-origin.slack.com".into(), cdn_base),
        ]);
        let dir = tempfile::tempdir().unwrap();
        let sink = RecordingSink(Mutex::default());
        let att = make_ref(
            "slack",
            "F01",
            "https://files.slack.com/files-pri/T1-F1/pic.png",
            Some("../../my..pic.png"),
        );
        let opts = ChannelDownloadOptions {
            bearer_token: Some("xoxb-test-secret"),
            max_bytes: Some(1024),
            staging_dir: Some(dir.path()),
            hop_timeout: Some(Duration::from_secs(5)),
        };

        let result = download_channel_attachment_impl(&att, &opts, &sink, Some(&routes))
            .await
            .unwrap();
        assert_eq!(
            seen_origin.lock().unwrap().as_deref(),
            Some("Bearer xoxb-test-secret")
        );
        assert_eq!(
            seen_cdn.lock().unwrap().as_deref(),
            None,
            "Authorization must be stripped cross-origin"
        );
        assert_eq!(result.mime_type, "image/png");
        assert_eq!(result.name, "my_pic.png");
        let rec = sink.0.lock().unwrap();
        assert_eq!(rec[0].4, PNG_BYTES);
        #[cfg(unix)]
        assert_eq!(rec[0].5, Some(0o600));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn rejects_excess_redirects_and_disallowed_redirect_hosts() {
        let base = spawn_server(
            Router::new()
                .route(
                    "/hop/{n}",
                    get(
                        |axum::extract::Path(n): axum::extract::Path<u32>| async move {
                            Response::builder()
                                .status(StatusCode::FOUND)
                                .header(LOCATION, format!("https://files.slack.com/hop/{}", n + 1))
                                .body(Body::empty())
                                .unwrap()
                        },
                    ),
                )
                .route(
                    "/evil",
                    get(|| async {
                        Response::builder()
                            .status(StatusCode::FOUND)
                            .header(LOCATION, "https://evil.example.com/pwn.png")
                            .body(Body::empty())
                            .unwrap()
                    }),
                ),
        )
        .await;
        let routes = HashMap::from([("files.slack.com".into(), base)]);
        let sink = RecordingSink(Mutex::default());
        let opts = ChannelDownloadOptions::default();

        let err = download_channel_attachment_impl(
            &make_ref("slack", "L", "https://files.slack.com/hop/0", Some("a.png")),
            &opts,
            &sink,
            Some(&routes),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, ChannelAttachmentError::TooManyRedirects(3)));

        let err = download_channel_attachment_impl(
            &make_ref("slack", "E", "https://files.slack.com/evil", Some("a.png")),
            &opts,
            &sink,
            Some(&routes),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, ChannelAttachmentError::DisallowedRedirect(_)));
    }

    #[tokio::test]
    async fn aborts_declared_and_streaming_oversize_and_spoofed_executables() {
        let base = spawn_server(
            Router::new()
                .route(
                    "/declared-big",
                    get(|| async {
                        Response::builder()
                            .status(StatusCode::OK)
                            .header(CONTENT_TYPE, "text/plain")
                            .header(CONTENT_LENGTH, "200")
                            .body(Body::from(vec![b'x'; 200]))
                            .unwrap()
                    }),
                )
                .route(
                    "/stream-big",
                    get(|| async {
                        let s = futures_util::stream::iter([
                            Ok::<_, std::io::Error>(axum::body::Bytes::from(vec![b'a'; 64])),
                            Ok::<_, std::io::Error>(axum::body::Bytes::from(vec![b'b'; 64])),
                        ]);
                        Response::builder()
                            .status(StatusCode::OK)
                            .header(CONTENT_TYPE, "text/plain")
                            .body(Body::from_stream(s))
                            .unwrap()
                    }),
                )
                .route(
                    "/spoof-html",
                    get(|| async {
                        Response::builder()
                            .status(StatusCode::OK)
                            .header(CONTENT_TYPE, "image/png")
                            .body(Body::from("<html><body>phish</body></html>"))
                            .unwrap()
                    }),
                )
                .route(
                    "/spoof-elf",
                    get(|| async {
                        Response::builder()
                            .status(StatusCode::OK)
                            .header(CONTENT_TYPE, "image/png")
                            .body(Body::from(&b"\x7fELF\x02\x01\x01\x00"[..]))
                            .unwrap()
                    }),
                ),
        )
        .await;
        let routes = HashMap::from([("cdn.discordapp.com".into(), base)]);
        let dir = tempfile::tempdir().unwrap();
        let sink = RecordingSink(Mutex::default());
        let opts = ChannelDownloadOptions {
            max_bytes: Some(100),
            staging_dir: Some(dir.path()),
            ..Default::default()
        };

        for path in ["/declared-big", "/stream-big"] {
            let err = download_channel_attachment_impl(
                &make_ref(
                    "discord",
                    "D1",
                    &format!("https://cdn.discordapp.com{path}"),
                    Some("n.txt"),
                ),
                &opts,
                &sink,
                Some(&routes),
            )
            .await
            .unwrap_err();
            assert!(
                matches!(err, ChannelAttachmentError::SizeExceeded { limit: 100 }),
                "{path} -> {err:?}"
            );
        }
        for path in ["/spoof-html", "/spoof-elf"] {
            let err = download_channel_attachment_impl(
                &make_ref(
                    "discord",
                    "S1",
                    &format!("https://cdn.discordapp.com{path}"),
                    Some("a.png"),
                ),
                &opts,
                &sink,
                Some(&routes),
            )
            .await
            .unwrap_err();
            assert!(
                matches!(err, ChannelAttachmentError::BlockedMediaType(_)),
                "{path} -> {err:?}"
            );
        }
        for (kind, url) in [
            ("slack", "http://files.slack.com/a.png"),
            ("slack", "https://evil.com/a.png"),
            ("discord", "https://127.0.0.1/a.png"),
            ("telegram", "https://api.telegram.org/bot123/getMe"),
        ] {
            let err = download_channel_attachment_direct(
                &make_ref(kind, "X", url, Some("a.png")),
                &opts,
                &sink,
            )
            .await
            .unwrap_err();
            assert!(
                matches!(err, ChannelAttachmentError::DisallowedUrl(_)),
                "{kind} {url} -> {err:?}"
            );
        }
        assert!(sink.0.lock().unwrap().is_empty());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn magic_byte_sniffer_and_multipart_builder() {
        for (label, bytes) in [
            ("elf", b"\x7fELF\x02\x01\x01\x00".as_slice()),
            ("pe", b"MZ\x90\x00\x03\x00\x00\x00".as_slice()),
            (
                "macho",
                &[0xcf, 0xfa, 0xed, 0xfe, 0x07, 0x00, 0x00, 0x01][..],
            ),
            ("fat", &[0xca, 0xfe, 0xba, 0xbe, 0x00, 0x00, 0x00, 0x02][..]),
            ("html", b"  <!DOCTYPE html><html></html>".as_slice()),
            (
                "svg",
                b"<svg xmlns='http://www.w3.org/2000/svg'></svg>".as_slice(),
            ),
            ("xml-svg", b"<?xml version='1.0'?><svg/>".as_slice()),
        ] {
            assert!(
                matches!(
                    sniff_and_validate_mime(bytes, "image/png", "text/plain"),
                    Err(ChannelAttachmentError::BlockedMediaType(_))
                ),
                "{label}"
            );
        }
        assert_eq!(
            sniff_and_validate_mime(PNG_BYTES, "application/octet-stream", "").unwrap(),
            "image/png"
        );
        assert_eq!(
            sniff_and_validate_mime(&[0xff, 0xd8, 0xff, 0xe0], "", "").unwrap(),
            "image/jpeg"
        );
        assert_eq!(
            sniff_and_validate_mime(b"GIF89a\x01\x00", "", "").unwrap(),
            "image/gif"
        );
        assert_eq!(
            sniff_and_validate_mime(b"RIFF\x10\x00\x00\x00WEBP", "", "").unwrap(),
            "image/webp"
        );
        assert_eq!(
            sniff_and_validate_mime(b"%PDF-1.7\n", "", "").unwrap(),
            "application/pdf"
        );
        assert_eq!(
            sniff_and_validate_mime(b"OggS\x00\x02", "", "").unwrap(),
            "audio/ogg"
        );
        assert_eq!(
            sniff_and_validate_mime(b"\x00\x00\x00\x18ftypisom", "", "").unwrap(),
            "video/mp4"
        );
        assert_eq!(
            sniff_and_validate_mime(b"MZ is my initials", "text/plain", "").unwrap(),
            "text/plain"
        );

        let mp = build_multipart_form_data(
            &[MultipartField {
                name: "payload_json",
                value: r#"{"content":"hi"}"#,
            }],
            &[MultipartFile {
                field_name: "files[0]",
                filename: "a\"\r\nX-Inj: 1.png",
                content_type: "image/png\r\nX-Bad: 2",
                bytes: PNG_BYTES,
            }],
        );
        let text = String::from_utf8_lossy(&mp.bytes);
        assert!(
            mp.content_type
                .starts_with("multipart/form-data; boundary=")
        );
        assert!(text.starts_with(&format!("--{}\r\n", mp.boundary)));
        assert!(text.ends_with(&format!("--{}--\r\n", mp.boundary)));
        assert!(text.contains("name=\"files[0]\"; filename=\"a\\\"X-Inj: 1.png\"\r\n"));
        assert!(!text.contains("\r\nX-Inj:"));
        assert!(!text.contains("\r\nX-Bad:"));
    }

    #[tokio::test]
    async fn batch_enforces_max_files_per_message() {
        let sink = RecordingSink(Mutex::default());
        let items: Vec<_> = (0..12)
            .map(|i| {
                make_ref(
                    "slack",
                    &format!("F{i}"),
                    "http://bad.invalid/a.png",
                    Some(&format!("f{i}.png")),
                )
            })
            .collect();
        let batch =
            download_channel_attachments_batch(&items, &ChannelDownloadOptions::default(), &sink)
                .await;
        assert!(batch.attachments.is_empty());
        assert_eq!(batch.failures.len(), 12);
        assert!(batch.failures[10].reason.contains("exceeds maximum 10"));
    }
}
