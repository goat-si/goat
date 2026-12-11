//! Bounded 1-hop HTTP/1.1 proxy over a bound Pen 2 peer stream (`PeerDialer::open_rpc_stream`).
//!
//! Used by `bot_avatar_http` and `media_gen_http` when a UI/phone client passes `?machine=<nodeId>`
//! to view or edit a remote machine's bot avatars or generate avatars using that owning machine's
//! own BYOS/BYOK image models (credentials and tokens never cross Pen 2).

use std::time::Duration;

use axum::http::StatusCode;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::api::WsHost;

const MAX_HEADER_BYTES: usize = 16 * 1024;
const READ_BUF_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone)]
pub(crate) struct PeerHttpResponse {
    pub status: StatusCode,
    pub content_type: Option<String>,
    pub body: Vec<u8>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct PeerHttpRequest<'a> {
    pub method: &'a str,
    pub path_and_query: &'a str,
    pub content_type: Option<&'a str>,
    pub body: &'a [u8],
    pub max_response_bytes: usize,
    pub timeout: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PeerProxyError {
    Unavailable,
    Timeout,
    BadGateway,
    PayloadTooLarge,
}

impl PeerProxyError {
    pub(crate) fn status(self) -> StatusCode {
        match self {
            Self::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
            Self::Timeout => StatusCode::GATEWAY_TIMEOUT,
            Self::BadGateway => StatusCode::BAD_GATEWAY,
            Self::PayloadTooLarge => StatusCode::PAYLOAD_TOO_LARGE,
        }
    }

    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::Unavailable => "remote_unavailable",
            Self::Timeout => "remote_timeout",
            Self::BadGateway => "remote_error",
            Self::PayloadTooLarge => "payload_too_large",
        }
    }

    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::Unavailable => "The remote machine is currently unreachable.",
            Self::Timeout => "The remote machine did not answer in time.",
            Self::BadGateway => "The remote machine returned an invalid response.",
            Self::PayloadTooLarge => "The remote machine response exceeded the size limit.",
        }
    }
}

pub(crate) fn valid_machine_id(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= 128
        && !raw.contains("..")
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

/// Extracts an optional `?machine=<nodeId>` query parameter and returns `(machine_id, remaining_query)`
/// when it names a *remote* machine (different from `host.this_machine()`). Returns `Ok(None)` when
/// absent or targeting this local host.
pub(crate) fn extract_remote_machine(
    host: &dyn WsHost,
    raw_query: Option<&str>,
) -> Result<Option<(String, String)>, &'static str> {
    let Some(raw) = raw_query.filter(|q| !q.is_empty()) else {
        return Ok(None);
    };
    let mut machine: Option<String> = None;
    let mut rest = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in url::form_urlencoded::parse(raw.as_bytes()) {
        if k == "machine" {
            if machine.is_some() {
                return Err("Duplicate machine query parameter.");
            }
            if !valid_machine_id(&v) {
                return Err("Invalid machine query parameter.");
            }
            machine = Some(v.into_owned());
        } else {
            rest.append_pair(&k, &v);
        }
    }
    let Some(target) = machine else {
        return Ok(None);
    };
    if host
        .this_machine()
        .is_some_and(|local| local.node_id == target)
    {
        return Ok(None);
    }
    Ok(Some((target, rest.finish())))
}

fn safe_header_value(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 256
        || trimmed.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0)
    {
        return None;
    }
    Some(trimmed)
}

fn safe_request_target(path_and_query: &str) -> bool {
    path_and_query.starts_with('/')
        && path_and_query.len() <= 2048
        && !path_and_query.bytes().any(|b| b <= 0x20 || b == 0x7f)
}

/// Sends a single bounded HTTP/1.1 request over an open bound Pen 2 peer stream (`Connection: close`).
pub(crate) async fn proxy_peer_http(
    host: &dyn WsHost,
    machine_id: &str,
    req: PeerHttpRequest<'_>,
) -> Result<PeerHttpResponse, PeerProxyError> {
    if !matches!(req.method, "GET" | "POST") || !safe_request_target(req.path_and_query) {
        return Err(PeerProxyError::BadGateway);
    }
    let dialer = host.peer_dialer().ok_or(PeerProxyError::Unavailable)?;
    let opened = tokio::time::timeout(req.timeout, dialer.open_rpc_stream(machine_id))
        .await
        .map_err(|_| PeerProxyError::Timeout)?
        .map_err(|_| PeerProxyError::Unavailable)?;
    // Fail closed unless the peer stream is bound to exactly this device ID.
    if opened.expect_device.as_deref() != Some(machine_id) {
        return Err(PeerProxyError::Unavailable);
    }
    tokio::time::timeout(
        req.timeout,
        exchange_http_once(
            opened.stream,
            req.method,
            req.path_and_query,
            req.content_type,
            req.body,
            req.max_response_bytes,
        ),
    )
    .await
    .map_err(|_| PeerProxyError::Timeout)?
}

async fn exchange_http_once<S>(
    mut stream: S,
    method: &str,
    path_and_query: &str,
    content_type: Option<&str>,
    body: &[u8],
    max_response_bytes: usize,
) -> Result<PeerHttpResponse, PeerProxyError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut head = format!(
        "{method} {path_and_query} HTTP/1.1\r\nHost: goat2.peer\r\nConnection: close\r\nAccept: */*\r\nContent-Length: {}\r\n",
        body.len()
    );
    if let Some(ct) = content_type.and_then(safe_header_value) {
        head.push_str("Content-Type: ");
        head.push_str(ct);
        head.push_str("\r\n");
    }
    head.push_str("\r\n");

    stream
        .write_all(head.as_bytes())
        .await
        .map_err(|_| PeerProxyError::BadGateway)?;
    if !body.is_empty() {
        stream
            .write_all(body)
            .await
            .map_err(|_| PeerProxyError::BadGateway)?;
    }
    stream
        .flush()
        .await
        .map_err(|_| PeerProxyError::BadGateway)?;

    read_http_response(&mut stream, max_response_bytes).await
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4)
}

async fn read_http_response<S: AsyncRead + Unpin>(
    stream: &mut S,
    max_response_bytes: usize,
) -> Result<PeerHttpResponse, PeerProxyError> {
    let mut raw = Vec::with_capacity(4096);
    let mut chunk = [0u8; READ_BUF_BYTES];
    let header_end = loop {
        if let Some(pos) = find_header_end(&raw) {
            break pos;
        }
        if raw.len() >= MAX_HEADER_BYTES {
            return Err(PeerProxyError::BadGateway);
        }
        let n = stream
            .read(&mut chunk)
            .await
            .map_err(|_| PeerProxyError::BadGateway)?;
        if n == 0 {
            return Err(PeerProxyError::BadGateway);
        }
        raw.extend_from_slice(&chunk[..n]);
    };

    let head_str =
        std::str::from_utf8(&raw[..header_end - 4]).map_err(|_| PeerProxyError::BadGateway)?;
    let mut lines = head_str.split("\r\n");
    let status_line = lines.next().ok_or(PeerProxyError::BadGateway)?;
    let status_code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .and_then(|code| StatusCode::from_u16(code).ok())
        .ok_or(PeerProxyError::BadGateway)?;

    let mut content_type: Option<String> = None;
    let mut content_length: Option<usize> = None;
    let mut chunked = false;

    for line in lines {
        let Some((name, val)) = line.split_once(':') else {
            continue;
        };
        let lower = name.trim().to_ascii_lowercase();
        let value = val.trim();
        match lower.as_str() {
            "content-type" => content_type = Some(value.to_owned()),
            "content-length" => {
                let parsed = value
                    .parse::<usize>()
                    .map_err(|_| PeerProxyError::BadGateway)?;
                if let Some(prev) = content_length
                    && prev != parsed
                {
                    return Err(PeerProxyError::BadGateway);
                }
                content_length = Some(parsed);
            }
            "transfer-encoding" if value.to_ascii_lowercase().contains("chunked") => {
                chunked = true;
            }
            _ => {}
        }
    }

    let leftover = raw.split_off(header_end);
    let body = if chunked {
        read_chunked_body(stream, leftover, max_response_bytes).await?
    } else if let Some(expected) = content_length {
        if expected > max_response_bytes {
            return Err(PeerProxyError::PayloadTooLarge);
        }
        read_exact_bounded(stream, leftover, expected).await?
    } else {
        read_until_eof_bounded(stream, leftover, max_response_bytes).await?
    };

    Ok(PeerHttpResponse {
        status: status_code,
        content_type,
        body,
    })
}

async fn read_exact_bounded<S: AsyncRead + Unpin>(
    stream: &mut S,
    mut buf: Vec<u8>,
    expected: usize,
) -> Result<Vec<u8>, PeerProxyError> {
    if buf.len() > expected {
        buf.truncate(expected);
        return Ok(buf);
    }
    let mut tmp = [0u8; READ_BUF_BYTES];
    while buf.len() < expected {
        let remaining = expected - buf.len();
        let to_read = remaining.min(tmp.len());
        let n = stream
            .read(&mut tmp[..to_read])
            .await
            .map_err(|_| PeerProxyError::BadGateway)?;
        if n == 0 {
            return Err(PeerProxyError::BadGateway);
        }
        buf.extend_from_slice(&tmp[..n]);
    }
    Ok(buf)
}

async fn read_until_eof_bounded<S: AsyncRead + Unpin>(
    stream: &mut S,
    mut buf: Vec<u8>,
    max_bytes: usize,
) -> Result<Vec<u8>, PeerProxyError> {
    if buf.len() > max_bytes {
        return Err(PeerProxyError::PayloadTooLarge);
    }
    let mut tmp = [0u8; READ_BUF_BYTES];
    loop {
        let n = stream
            .read(&mut tmp)
            .await
            .map_err(|_| PeerProxyError::BadGateway)?;
        if n == 0 {
            return Ok(buf);
        }
        if buf.len().saturating_add(n) > max_bytes {
            return Err(PeerProxyError::PayloadTooLarge);
        }
        buf.extend_from_slice(&tmp[..n]);
    }
}

async fn read_chunked_body<S: AsyncRead + Unpin>(
    stream: &mut S,
    mut pending: Vec<u8>,
    max_bytes: usize,
) -> Result<Vec<u8>, PeerProxyError> {
    let mut out = Vec::new();
    let mut cursor = 0usize;
    let mut tmp = [0u8; READ_BUF_BYTES];

    loop {
        // Ensure we have the next chunk-size line ending in `\r\n`.
        let line_end = loop {
            if let Some(rel) = pending[cursor..].windows(2).position(|w| w == b"\r\n") {
                break cursor + rel;
            }
            if pending.len().saturating_sub(cursor) > 1024 {
                return Err(PeerProxyError::BadGateway);
            }
            let n = stream
                .read(&mut tmp)
                .await
                .map_err(|_| PeerProxyError::BadGateway)?;
            if n == 0 {
                return Err(PeerProxyError::BadGateway);
            }
            pending.extend_from_slice(&tmp[..n]);
        };

        let size_line = std::str::from_utf8(&pending[cursor..line_end])
            .map_err(|_| PeerProxyError::BadGateway)?;
        let hex_part = size_line.split(';').next().unwrap_or("").trim();
        let chunk_size =
            usize::from_str_radix(hex_part, 16).map_err(|_| PeerProxyError::BadGateway)?;
        cursor = line_end + 2;

        if chunk_size == 0 {
            return Ok(out);
        }
        if out.len().saturating_add(chunk_size) > max_bytes {
            return Err(PeerProxyError::PayloadTooLarge);
        }

        let needed = chunk_size
            .checked_add(2)
            .ok_or(PeerProxyError::PayloadTooLarge)?;
        while pending.len().saturating_sub(cursor) < needed {
            let n = stream
                .read(&mut tmp)
                .await
                .map_err(|_| PeerProxyError::BadGateway)?;
            if n == 0 {
                return Err(PeerProxyError::BadGateway);
            }
            pending.extend_from_slice(&tmp[..n]);
        }

        out.extend_from_slice(&pending[cursor..cursor + chunk_size]);
        if &pending[cursor + chunk_size..cursor + chunk_size + 2] != b"\r\n" {
            return Err(PeerProxyError::BadGateway);
        }
        cursor += needed;

        // Compact consumed bytes so memory stays bounded.
        if cursor > 64 * 1024 {
            pending.drain(..cursor);
            cursor = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn exchanges_content_length_and_chunked_responses_with_bounds() {
        // Content-Length response
        let (client, mut server) = tokio::io::duplex(4096);
        let server_task = tokio::spawn(async move {
            let mut req_buf = vec![0u8; 512];
            let n = server.read(&mut req_buf).await.unwrap();
            let req = String::from_utf8_lossy(&req_buf[..n]);
            assert!(req.starts_with("POST /api/bots/avatars HTTP/1.1\r\n"));
            assert!(req.contains("Content-Type: image/png\r\n"));
            server
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\n\r\n{\"ok\":true}",
                )
                .await
                .unwrap();
        });
        let resp = exchange_http_once(
            client,
            "POST",
            "/api/bots/avatars",
            Some("image/png"),
            b"abc",
            1024,
        )
        .await
        .unwrap();
        server_task.await.unwrap();
        assert_eq!(resp.status, StatusCode::OK);
        assert_eq!(resp.content_type.as_deref(), Some("application/json"));
        assert_eq!(resp.body, b"{\"ok\":true}");

        // Chunked response
        let (client2, mut server2) = tokio::io::duplex(4096);
        let server_task2 = tokio::spawn(async move {
            let mut req_buf = vec![0u8; 512];
            let _ = server2.read(&mut req_buf).await.unwrap();
            server2
                .write_all(
                    b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: image/png\r\n\r\n4\r\n\x89PNG\r\n2\r\nok\r\n0\r\n\r\n",
                )
                .await
                .unwrap();
        });
        let resp2 = exchange_http_once(
            client2,
            "GET",
            "/api/bots/avatars/av_1.png",
            None,
            &[],
            1024,
        )
        .await
        .unwrap();
        server_task2.await.unwrap();
        assert_eq!(resp2.body, b"\x89PNGok");

        // Oversized response fails closed with PayloadTooLarge
        let (client3, mut server3) = tokio::io::duplex(4096);
        let server_task3 = tokio::spawn(async move {
            let mut req_buf = vec![0u8; 512];
            let _ = server3.read(&mut req_buf).await.unwrap();
            server3
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2048\r\n\r\n")
                .await
                .unwrap();
        });
        let err = exchange_http_once(client3, "GET", "/api/bots/avatars/av_1.png", None, &[], 64)
            .await
            .unwrap_err();
        server_task3.await.unwrap();
        assert_eq!(err, PeerProxyError::PayloadTooLarge);
    }
}
