//! SSRF-hardened HTTPS downloader with DNS IP pinning, manual redirect handling,
//! cross-origin credential header stripping, and streaming byte caps.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use futures_util::StreamExt;
use reqwest::header::{AUTHORIZATION, COOKIE, HeaderMap, HeaderName, LOCATION};
use url::Url;

use crate::error::MediaGenError;

const MAX_REDIRECTS: usize = 5;
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);

/// Policy controlling SSRF checks for outbound downloads.
/// Production always uses `DownloadPolicy::strict()`.
#[derive(Debug, Clone, Copy)]
pub struct DownloadPolicy {
    allow_http_loopback: bool,
}

impl DownloadPolicy {
    pub const fn strict() -> Self {
        Self {
            allow_http_loopback: false,
        }
    }

    #[cfg(test)]
    pub const fn for_loopback_test() -> Self {
        Self {
            allow_http_loopback: true,
        }
    }
}

/// Returns true only for globally routable unicast IPs (blocks loopback, RFC1918, link-local,
/// CGNAT `100.64.0.0/10`, ULA `fc00::/7`, multicast, unspecified, documentation, and unwraps
/// IPv4-mapped IPv6 `::ffff:0:0/96`).
pub fn is_globally_routable_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_global_v4(v4),
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_global_v4(mapped);
            }
            is_global_v6(v6)
        }
    }
}

fn is_global_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    let is_cgnat = o[0] == 100 && (o[1] & 0b1100_0000) == 64;
    let is_bench = o[0] == 198 && (o[1] == 18 || o[1] == 19);
    let is_reserved = o[0] >= 240;
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_unspecified()
        || ip.is_multicast()
        || o[0] == 0
        || is_cgnat
        || is_bench
        || is_reserved)
}

fn is_global_v6(ip: Ipv6Addr) -> bool {
    let segs = ip.segments();
    let is_ula = (segs[0] & 0xfe00) == 0xfc00;
    let is_link_local = (segs[0] & 0xffc0) == 0xfe80;
    let is_site_local = (segs[0] & 0xffc0) == 0xfec0;
    let is_doc = segs[0] == 0x2001 && segs[1] == 0x0db8;
    let is_teredo = segs[0] == 0x2001 && segs[1] == 0x0000;
    let is_6to4 = segs[0] == 0x2002;
    let is_discard = segs[0] == 0x0100 && segs[1] == 0 && segs[2] == 0 && segs[3] == 0;
    let is_nat64 = segs[0] == 0x0064
        && segs[1] == 0xff9b
        && segs[2] == 0
        && segs[3] == 0
        && segs[4] == 0
        && segs[5] == 0;
    !(ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || is_ula
        || is_link_local
        || is_site_local
        || is_doc
        || is_teredo
        || is_6to4
        || is_discard
        || is_nat64)
}

/// Download a remote media artifact URL with strict SSRF protection, DNS pinning,
/// manual redirect following (<= 5 hops), cross-origin auth stripping, and hard `max_bytes` cap.
pub async fn download_media_url(
    initial_url: &str,
    initial_headers: HeaderMap,
    max_bytes: usize,
    policy: DownloadPolicy,
) -> Result<Vec<u8>, MediaGenError> {
    let mut current = Url::parse(initial_url)
        .map_err(|_| MediaGenError::SsrfBlocked("Invalid download URL.".into()))?;
    let initial_origin = current.origin();
    let mut headers = initial_headers;

    for hop in 0..=MAX_REDIRECTS {
        validate_scheme(&current, policy)?;
        if current
            .query_pairs()
            .any(|(k, _)| matches!(k.to_ascii_lowercase().as_str(), "apikey" | "api_key"))
        {
            return Err(MediaGenError::SsrfBlocked(
                "Refused provider media URL containing embedded API key parameter.".into(),
            ));
        }
        let (host, port, pinned) = resolve_and_validate(&current, policy).await?;
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(DOWNLOAD_TIMEOUT)
            .resolve(&host, pinned)
            .build()
            .map_err(|e| MediaGenError::Storage(format!("Failed to build HTTP client: {e}")))?;

        let send_headers = if current.origin() == initial_origin {
            headers.clone()
        } else {
            strip_sensitive_headers(&headers)
        };

        let resp = client
            .get(current.clone())
            .headers(send_headers)
            .send()
            .await
            .map_err(|e| {
                MediaGenError::Provider(goat2_secret_redaction::redact_text(&format!(
                    "Media download failed: {e}"
                )))
            })?;

        if resp.status().is_redirection() {
            if hop == MAX_REDIRECTS {
                return Err(MediaGenError::SsrfBlocked(
                    "Media download exceeded maximum redirect hops.".into(),
                ));
            }
            let loc = resp
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| {
                    MediaGenError::SsrfBlocked("Redirect response missing Location header.".into())
                })?;
            let next = current
                .join(loc)
                .map_err(|_| MediaGenError::SsrfBlocked("Invalid redirect URL.".into()))?;
            if next.origin() != initial_origin {
                headers = strip_sensitive_headers(&headers);
            }
            current = next;
            continue;
        }

        if !resp.status().is_success() {
            return Err(MediaGenError::Provider(format!(
                "Media download returned HTTP {}.",
                resp.status().as_u16()
            )));
        }

        if let Some(len) = resp.content_length()
            && len > max_bytes as u64
        {
            return Err(MediaGenError::InvalidRequest(format!(
                "Downloaded media exceeds maximum size of {} MiB.",
                max_bytes / (1024 * 1024)
            )));
        }

        let mut out = Vec::new();
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| {
                MediaGenError::Provider(goat2_secret_redaction::redact_text(&format!(
                    "Media stream read failed: {e}"
                )))
            })?;
            if out.len().saturating_add(chunk.len()) > max_bytes {
                return Err(MediaGenError::InvalidRequest(format!(
                    "Downloaded media exceeds maximum size of {} MiB.",
                    max_bytes / (1024 * 1024)
                )));
            }
            out.extend_from_slice(&chunk);
        }
        if out.is_empty() {
            return Err(MediaGenError::Provider(
                "Downloaded media payload was empty.".into(),
            ));
        }
        let _ = port;
        return Ok(out);
    }

    Err(MediaGenError::SsrfBlocked(
        "Media download failed after redirects.".into(),
    ))
}

fn validate_scheme(url: &Url, policy: DownloadPolicy) -> Result<(), MediaGenError> {
    match url.scheme() {
        "https" => Ok(()),
        "http" if policy.allow_http_loopback => Ok(()),
        other => Err(MediaGenError::SsrfBlocked(format!(
            "Refused non-HTTPS media download scheme '{other}'."
        ))),
    }
}

async fn resolve_and_validate(
    url: &Url,
    policy: DownloadPolicy,
) -> Result<(String, u16, SocketAddr), MediaGenError> {
    let host = url
        .host_str()
        .ok_or_else(|| MediaGenError::SsrfBlocked("Download URL missing host.".into()))?
        .to_owned();
    let port = url
        .port_or_known_default()
        .ok_or_else(|| MediaGenError::SsrfBlocked("Download URL missing port.".into()))?;

    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
        .await
        .map_err(|_| MediaGenError::SsrfBlocked("DNS lookup failed for download host.".into()))?
        .collect();
    if addrs.is_empty() {
        return Err(MediaGenError::SsrfBlocked(
            "Download host resolved to zero IP addresses.".into(),
        ));
    }

    for addr in &addrs {
        if policy.allow_http_loopback && addr.ip().is_loopback() {
            continue;
        }
        if !is_globally_routable_ip(addr.ip()) {
            return Err(MediaGenError::SsrfBlocked(
                "Refused download from private, loopback, or non-global IP address.".into(),
            ));
        }
    }
    Ok((host, port, addrs[0]))
}

pub fn strip_sensitive_headers(headers: &HeaderMap) -> HeaderMap {
    let mut cleaned = HeaderMap::new();
    for (k, v) in headers {
        if is_sensitive_header(k) {
            continue;
        }
        cleaned.append(k.clone(), v.clone());
    }
    cleaned
}

fn is_sensitive_header(name: &HeaderName) -> bool {
    *name == AUTHORIZATION
        || *name == COOKIE
        || name.as_str().eq_ignore_ascii_case("x-api-key")
        || name.as_str().eq_ignore_ascii_case("x-goog-api-key")
}
