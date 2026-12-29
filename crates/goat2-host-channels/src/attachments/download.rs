//! Zero-egress direct channel attachment downloader with DNS pinning, redirect validation,
//! cross-origin `Authorization` stripping, and streaming byte-cap enforcement.

use std::path::Path;
use std::time::Duration;

use goat2_contracts::ChatAttachment;
use goat2_host_kit::channel_ssrf::{
    AttachmentUrlError, CHANNEL_ATTACHMENT_MAX_BYTES, CHANNEL_ATTACHMENT_MAX_FILES_PER_MSG,
    CHANNEL_ATTACHMENT_MAX_REDIRECTS, CHANNEL_ATTACHMENT_MAX_TOTAL_BYTES,
    resolve_and_validate_channel_host, validate_channel_attachment_url,
};
use reqwest::header::{AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE, HeaderValue, LOCATION};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

use super::fs_safety::{
    TempFileGuard, check_staging_dir, create_private_staging_file, format_sha256_hex,
};
use super::sniff::{
    file_extension_lower, is_blocked_extension, is_blocked_mime, normalize_mime,
    sanitize_attachment_filename, sniff_and_validate_mime,
};
use super::{
    AttachmentStageSink, ChannelAttachmentBatchResult, ChannelAttachmentError,
    ChannelAttachmentFailure, ChannelAttachmentRef, ChannelDownloadOptions, StagedChannelFile,
};

const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_HOP_TIMEOUT: Duration = Duration::from_secs(30);
const SNIFF_BUFFER_BYTES: usize = 8 * 1024;

#[cfg(test)]
pub(super) type TestRouteMap = std::collections::HashMap<String, String>;

fn clamp_max_bytes(max_bytes: Option<u64>) -> u64 {
    max_bytes
        .filter(|m| *m > 0)
        .map_or(CHANNEL_ATTACHMENT_MAX_BYTES, |m| {
            m.min(CHANNEL_ATTACHMENT_MAX_BYTES)
        })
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
    let per_file_cap = clamp_max_bytes(opts.max_bytes);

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
                reason: format!(
                    "cumulative attachment limit of {CHANNEL_ATTACHMENT_MAX_TOTAL_BYTES} bytes exceeded"
                ),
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

pub(super) async fn download_channel_attachment_impl(
    attachment: &ChannelAttachmentRef,
    opts: &ChannelDownloadOptions<'_>,
    sink: &dyn AttachmentStageSink,
    #[cfg(test)] test_routes: Option<&TestRouteMap>,
) -> Result<ChatAttachment, ChannelAttachmentError> {
    let max_bytes = clamp_max_bytes(opts.max_bytes);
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
