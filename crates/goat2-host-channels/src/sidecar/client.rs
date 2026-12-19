//! Hardened loopback-only HTTP/1.1 + SSE client for pluggable external bot sidecars.
//!
//! Built directly on `tokio::net::TcpStream` with zero extra crate dependencies:
//! - Resolves and verifies every target `SocketAddr::ip().is_loopback()` before connecting.
//! - Attaches `Authorization: Bearer <token>` on every request without leaking the token
//!   in errors or logs.
//! - Rejects 3xx redirects fail-closed so credentials can never be forwarded off loopback.
//! - Enforces strict HTTP/1.1 header/body size limits and smuggling checks.
//! - Supports `Content-Length`, `Transfer-Encoding: chunked`, and connection-close EOF bodies
//!   for both unary JSON requests and streaming SSE responses.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use goat2_contracts::sidecar::{SidecarHealthPayload, SidecarOutboundMessage};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tracing::debug;

use super::config::{ValidatedSidecarConfig, validate_header_value_safe};
use super::sse::{SseDecoder, SseEvent};
use super::{SidecarError, redact_sidecar_message};

const MAX_HTTP_HEADERS: usize = 64;
const MAX_CHUNK_SIZE_LINE_BYTES: usize = 256;
const USER_AGENT: &str = "goat2-sidecar-client/1";

/// Response returned after successfully dispatching an outbound message to a sidecar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidecarOutboundAck {
    pub status: u16,
    pub body: Option<serde_json::Value>,
}

/// One item yielded by an open [`SseStream`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SseStreamItem {
    Event(SseEvent),
    KeepAlive,
    Eof,
}

/// Hardened loopback-only HTTP/1.1 client bound to one validated sidecar configuration.
#[derive(Debug, Clone)]
pub struct SidecarHttpClient {
    config: ValidatedSidecarConfig,
}

impl SidecarHttpClient {
    pub fn new(config: ValidatedSidecarConfig) -> Self {
        Self { config }
    }

    pub fn config(&self) -> &ValidatedSidecarConfig {
        &self.config
    }

    /// Probes `GET <health_path>` with bearer authentication and parses [`SidecarHealthPayload`].
    pub async fn health_check(&self) -> Result<SidecarHealthPayload, SidecarError> {
        let path = self.config.endpoint.join_path(&self.config.health_path);
        let resp = self
            .unary_request(
                "GET",
                &path,
                &[("Accept", "application/json")],
                None,
                self.config.request_timeout,
            )
            .await?;

        if resp.status != 200 {
            return Err(SidecarError::UnexpectedStatus {
                status: resp.status,
                detail: self.redact_body_preview(&resp.body),
            });
        }

        serde_json::from_slice::<SidecarHealthPayload>(&resp.body)
            .map_err(|err| SidecarError::Serialization(self.redact(&err.to_string())))
    }

    /// Dispatches `POST <outbound_path>` with a JSON [`SidecarOutboundMessage`].
    pub async fn send_message(
        &self,
        message: &SidecarOutboundMessage,
    ) -> Result<SidecarOutboundAck, SidecarError> {
        let payload = serde_json::to_vec(message)
            .map_err(|err| SidecarError::Serialization(self.redact(&err.to_string())))?;
        if payload.len() > self.config.max_http_body_bytes {
            return Err(SidecarError::RequestTooLarge {
                limit: self.config.max_http_body_bytes,
            });
        }

        let path = self.config.endpoint.join_path(&self.config.outbound_path);
        let resp = self
            .unary_request_with(
                "POST",
                &path,
                &[
                    ("Accept", "application/json"),
                    ("Content-Type", "application/json"),
                ],
                Some(&payload),
                self.config.request_timeout,
                true,
            )
            .await?;

        if !(200..=299).contains(&resp.status) {
            return Err(SidecarError::UnexpectedStatus {
                status: resp.status,
                detail: self.redact_body_preview(&resp.body),
            });
        }

        // A 2xx is an acceptance whatever its body says: an acknowledgement that is not JSON
        // only carries no metadata (an error here would make the caller send the reply again).
        let body = if resp.body.iter().all(|b| b.is_ascii_whitespace()) {
            None
        } else {
            serde_json::from_slice::<serde_json::Value>(&resp.body).ok()
        };

        Ok(SidecarOutboundAck {
            status: resp.status,
            body,
        })
    }

    /// Sends a bounded best-effort `POST <shutdown_path>` notification to the sidecar.
    pub async fn notify_shutdown(&self) -> Result<(), SidecarError> {
        let path = self.config.endpoint.join_path(&self.config.shutdown_path);
        let resp = self
            .unary_request(
                "POST",
                &path,
                &[
                    ("Accept", "application/json"),
                    ("Content-Type", "application/json"),
                ],
                Some(b"{}"),
                self.config.shutdown_timeout,
            )
            .await?;

        if !(200..=299).contains(&resp.status) {
            return Err(SidecarError::UnexpectedStatus {
                status: resp.status,
                detail: self.redact_body_preview(&resp.body),
            });
        }
        Ok(())
    }

    /// Opens an authenticated loopback SSE stream on `GET <events_path>`, optionally
    /// propagating `Last-Event-ID` on reconnect.
    pub async fn open_sse(&self, last_event_id: Option<&str>) -> Result<SseStream, SidecarError> {
        let mut reader = self.connect_loopback().await?;
        let path = self.config.endpoint.join_path(&self.config.events_path);

        let mut extra_headers: Vec<(&str, &str)> = vec![
            ("Accept", "text/event-stream"),
            ("Cache-Control", "no-cache"),
        ];
        if let Some(id) = last_event_id {
            if validate_header_value_safe(id) {
                extra_headers.push(("Last-Event-ID", id));
            } else {
                debug!(
                    slot_id = %self.config.slot_id,
                    id_len = id.len(),
                    "skipping Last-Event-ID header: value failed safe ASCII/length header validation"
                );
            }
        }

        let head = tokio::time::timeout(self.config.request_timeout, async {
            self.write_request(reader.get_mut(), "GET", &path, &extra_headers, None)
                .await?;
            read_response_head(&mut reader, self.config.max_http_header_bytes).await
        })
        .await
        .map_err(|_| SidecarError::Timeout("opening SSE stream"))??;

        check_status_security(head.status)?;

        if head.status != 200 {
            let mut body_stream = HttpBodyStream::new(reader, head.framing);
            let body = tokio::time::timeout(
                self.config.request_timeout,
                body_stream.read_all_bounded(
                    self.config.max_http_body_bytes.min(4096),
                    self.config.max_http_header_bytes,
                ),
            )
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default();
            return Err(SidecarError::UnexpectedStatus {
                status: head.status,
                detail: self.redact_body_preview(&body),
            });
        }

        let is_sse = head
            .content_type
            .as_deref()
            .and_then(|ct| ct.split(';').next())
            .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("text/event-stream"));
        if !is_sse {
            return Err(SidecarError::Protocol(
                "SSE endpoint did not return Content-Type: text/event-stream".into(),
            ));
        }

        Ok(SseStream {
            body: HttpBodyStream::new(reader, head.framing),
            decoder: SseDecoder::new(
                self.config.max_sse_line_bytes,
                self.config.max_sse_event_bytes,
            ),
            pending_events: VecDeque::new(),
            max_http_header_bytes: self.config.max_http_header_bytes,
            read_buf: [0u8; 4096],
        })
    }

    async fn unary_request(
        &self,
        method: &str,
        path: &str,
        extra_headers: &[(&str, &str)],
        body: Option<&[u8]>,
        timeout: Duration,
    ) -> Result<RawHttpResponse, SidecarError> {
        self.unary_request_with(method, path, extra_headers, body, timeout, false)
            .await
    }

    /// `oversized_body_ok`: a response body over the limit is dropped (the status is kept), for
    /// a caller that already acted on the status (an accepted outbound message).
    async fn unary_request_with(
        &self,
        method: &str,
        path: &str,
        extra_headers: &[(&str, &str)],
        body: Option<&[u8]>,
        timeout: Duration,
        oversized_body_ok: bool,
    ) -> Result<RawHttpResponse, SidecarError> {
        let mut reader = self.connect_loopback().await?;
        tokio::time::timeout(timeout, async {
            self.write_request(reader.get_mut(), method, path, extra_headers, body)
                .await?;
            let head = read_response_head(&mut reader, self.config.max_http_header_bytes).await?;
            check_status_security(head.status)?;
            let mut body_stream = HttpBodyStream::new(reader, head.framing);
            let bytes = match body_stream
                .read_all_bounded(
                    self.config.max_http_body_bytes,
                    self.config.max_http_header_bytes,
                )
                .await
            {
                Err(SidecarError::BodyTooLarge { .. }) if oversized_body_ok => Vec::new(),
                other => other?,
            };
            Ok(RawHttpResponse {
                status: head.status,
                body: bytes,
            })
        })
        .await
        .map_err(|_| SidecarError::Timeout("HTTP request"))?
    }

    async fn connect_loopback(&self) -> Result<BufReader<TcpStream>, SidecarError> {
        let deadline = Instant::now() + self.config.connect_timeout;
        let host = self.config.endpoint.connect_host();
        let port = self.config.endpoint.port();

        let remaining = deadline.saturating_duration_since(Instant::now());
        let resolved: Vec<SocketAddr> =
            tokio::time::timeout(remaining, tokio::net::lookup_host((host, port)))
                .await
                .map_err(|_| SidecarError::Timeout("DNS lookup"))?
                .map_err(|err| SidecarError::Connect(self.redact(&err.to_string())))?
                .collect();

        if resolved.is_empty() {
            return Err(SidecarError::Connect(
                "sidecar endpoint resolved to zero addresses".into(),
            ));
        }

        // Fail closed if ANY resolved address is not loopback.
        for addr in &resolved {
            if !addr.ip().is_loopback() {
                return Err(SidecarError::NonLoopbackEndpoint(format!(
                    "resolved address {addr} is not loopback"
                )));
            }
        }

        let mut last_err = None;
        for addr in resolved {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(SidecarError::Timeout("TCP connect"));
            }
            match tokio::time::timeout(remaining, TcpStream::connect(addr)).await {
                Ok(Ok(stream)) => {
                    let peer = stream
                        .peer_addr()
                        .map_err(|err| SidecarError::Connect(self.redact(&err.to_string())))?;
                    if !peer.ip().is_loopback() {
                        return Err(SidecarError::NonLoopbackEndpoint(format!(
                            "connected peer {peer} is not loopback"
                        )));
                    }
                    let _ = stream.set_nodelay(true);
                    return Ok(BufReader::with_capacity(8192, stream));
                }
                Ok(Err(err)) => {
                    last_err = Some(err.to_string());
                }
                Err(_) => {
                    return Err(SidecarError::Timeout("TCP connect"));
                }
            }
        }

        Err(SidecarError::Connect(self.redact(
            &last_err.unwrap_or_else(|| "unable to connect to loopback sidecar".into()),
        )))
    }

    async fn write_request(
        &self,
        stream: &mut TcpStream,
        method: &str,
        path: &str,
        extra_headers: &[(&str, &str)],
        body: Option<&[u8]>,
    ) -> Result<(), SidecarError> {
        let mut req = String::with_capacity(256);
        req.push_str(method);
        req.push(' ');
        req.push_str(path);
        req.push_str(" HTTP/1.1\r\n");
        req.push_str("Host: ");
        req.push_str(self.config.endpoint.host_header());
        req.push_str("\r\n");
        req.push_str("Authorization: Bearer ");
        req.push_str(self.config.bearer_token.expose());
        req.push_str("\r\n");
        req.push_str("User-Agent: ");
        req.push_str(USER_AGENT);
        req.push_str("\r\n");
        req.push_str("Connection: close\r\n");

        for &(name, value) in extra_headers {
            if !is_valid_header_name(name) || !validate_header_value_safe(value) {
                return Err(SidecarError::InvalidConfig(format!(
                    "unsafe HTTP request header '{name}'"
                )));
            }
            req.push_str(name);
            req.push_str(": ");
            req.push_str(value);
            req.push_str("\r\n");
        }

        if let Some(bytes) = body {
            req.push_str(&format!("Content-Length: {}\r\n", bytes.len()));
        }
        req.push_str("\r\n");

        stream
            .write_all(req.as_bytes())
            .await
            .map_err(|err| SidecarError::Io(self.redact(&err.to_string())))?;
        if let Some(bytes) = body
            && !bytes.is_empty()
        {
            stream
                .write_all(bytes)
                .await
                .map_err(|err| SidecarError::Io(self.redact(&err.to_string())))?;
        }
        stream
            .flush()
            .await
            .map_err(|err| SidecarError::Io(self.redact(&err.to_string())))?;
        Ok(())
    }

    fn redact(&self, raw: &str) -> String {
        redact_sidecar_message(raw, Some(&self.config.bearer_token))
    }

    fn redact_body_preview(&self, body: &[u8]) -> String {
        let slice = &body[..body.len().min(256)];
        let text = String::from_utf8_lossy(slice);
        self.redact(text.trim())
    }
}

/// Active streaming SSE connection backed by a loopback TCP stream.
pub struct SseStream {
    body: HttpBodyStream,
    decoder: SseDecoder,
    pending_events: VecDeque<SseEvent>,
    max_http_header_bytes: usize,
    read_buf: [u8; 4096],
}

impl SseStream {
    /// Returns any committed `id:` update that was not yet consumed by an emitted event.
    pub fn take_committed_id_update(&mut self) -> Option<Option<String>> {
        self.decoder.take_committed_id_update()
    }

    /// Reads the next decoded SSE event, keep-alive comment signal, or clean EOF.
    pub async fn next_item(&mut self) -> Result<SseStreamItem, SidecarError> {
        if let Some(event) = self.pending_events.pop_front() {
            return Ok(SseStreamItem::Event(event));
        }

        loop {
            let n = self
                .body
                .read_next_chunk(&mut self.read_buf, self.max_http_header_bytes)
                .await?;
            if n == 0 {
                return Ok(SseStreamItem::Eof);
            }
            let fed = self.decoder.feed(&self.read_buf[..n])?;
            if !fed.events.is_empty() {
                self.pending_events.extend(fed.events);
                if let Some(first) = self.pending_events.pop_front() {
                    return Ok(SseStreamItem::Event(first));
                }
            }
            if fed.saw_comment {
                return Ok(SseStreamItem::KeepAlive);
            }
        }
    }
}

struct RawHttpResponse {
    status: u16,
    body: Vec<u8>,
}

struct ResponseHead {
    status: u16,
    content_type: Option<String>,
    framing: BodyFraming,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BodyFraming {
    Empty,
    ContentLength(usize),
    Chunked,
    Eof,
}

fn check_status_security(status: u16) -> Result<(), SidecarError> {
    if (300..=399).contains(&status) {
        return Err(SidecarError::RedirectRejected { status });
    }
    if status == 401 || status == 403 {
        return Err(SidecarError::Unauthorized { status });
    }
    Ok(())
}

async fn read_response_head(
    reader: &mut BufReader<TcpStream>,
    max_header_bytes: usize,
) -> Result<ResponseHead, SidecarError> {
    let mut total_bytes = 0usize;

    let status_line_raw = read_bounded_crlf_line(reader, max_header_bytes, &mut total_bytes)
        .await?
        .ok_or_else(|| SidecarError::Protocol("unexpected EOF before HTTP status line".into()))?;
    let status = parse_status_line(&status_line_raw)?;

    let mut header_count = 0usize;
    let mut content_length: Option<usize> = None;
    let mut transfer_encoding_chunked = false;
    let mut content_type: Option<String> = None;

    loop {
        let line_raw = read_bounded_crlf_line(reader, max_header_bytes, &mut total_bytes)
            .await?
            .ok_or_else(|| {
                SidecarError::Protocol("unexpected EOF before end of HTTP headers".into())
            })?;
        if line_raw.is_empty() {
            break;
        }
        header_count += 1;
        if header_count > MAX_HTTP_HEADERS {
            return Err(SidecarError::Protocol(format!(
                "HTTP response exceeded {MAX_HTTP_HEADERS} headers"
            )));
        }

        let line = std::str::from_utf8(&line_raw)
            .map_err(|_| SidecarError::Protocol("non-UTF-8 HTTP response header".into()))?;
        if line.starts_with(' ') || line.starts_with('\t') {
            return Err(SidecarError::Protocol(
                "obsolete line-folded HTTP header rejected".into(),
            ));
        }

        let (name, raw_val) = line
            .split_once(':')
            .ok_or_else(|| SidecarError::Protocol("malformed HTTP response header line".into()))?;
        if !is_valid_header_name(name) {
            return Err(SidecarError::Protocol(
                "invalid HTTP response header name".into(),
            ));
        }
        let value = raw_val.trim_matches(|c| c == ' ' || c == '\t');
        if value.bytes().any(|b| (b < 0x20 && b != b'\t') || b == 0x7F) {
            return Err(SidecarError::Protocol(
                "control character in HTTP response header value".into(),
            ));
        }

        if name.eq_ignore_ascii_case("content-length") {
            if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
                return Err(SidecarError::Protocol(
                    "invalid Content-Length header value".into(),
                ));
            }
            let parsed = value
                .parse::<usize>()
                .map_err(|_| SidecarError::Protocol("Content-Length overflow".into()))?;
            if let Some(prev) = content_length
                && prev != parsed
            {
                return Err(SidecarError::Protocol(
                    "conflicting duplicate Content-Length headers".into(),
                ));
            }
            content_length = Some(parsed);
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            if transfer_encoding_chunked {
                return Err(SidecarError::Protocol(
                    "duplicate Transfer-Encoding header rejected".into(),
                ));
            }
            if !value.eq_ignore_ascii_case("chunked") {
                return Err(SidecarError::Protocol(
                    "unsupported Transfer-Encoding value".into(),
                ));
            }
            transfer_encoding_chunked = true;
        } else if name.eq_ignore_ascii_case("content-type") && content_type.is_none() {
            content_type = Some(value.to_owned());
        }
    }

    if transfer_encoding_chunked && content_length.is_some() {
        return Err(SidecarError::Protocol(
            "conflicting Transfer-Encoding and Content-Length headers".into(),
        ));
    }

    let framing = if status == 204 || status == 304 || (100..=199).contains(&status) {
        BodyFraming::Empty
    } else if transfer_encoding_chunked {
        BodyFraming::Chunked
    } else if let Some(len) = content_length {
        BodyFraming::ContentLength(len)
    } else {
        BodyFraming::Eof
    };

    Ok(ResponseHead {
        status,
        content_type,
        framing,
    })
}

fn parse_status_line(raw: &[u8]) -> Result<u16, SidecarError> {
    let line = std::str::from_utf8(raw)
        .map_err(|_| SidecarError::Protocol("non-UTF-8 HTTP status line".into()))?;
    let rest = line
        .strip_prefix("HTTP/1.1 ")
        .or_else(|| line.strip_prefix("HTTP/1.0 "))
        .ok_or_else(|| SidecarError::Protocol("malformed HTTP status line version".into()))?;

    let code_bytes = rest.as_bytes();
    if code_bytes.len() < 3
        || !code_bytes[0].is_ascii_digit()
        || !code_bytes[1].is_ascii_digit()
        || !code_bytes[2].is_ascii_digit()
    {
        return Err(SidecarError::Protocol("malformed HTTP status code".into()));
    }
    if code_bytes.len() > 3 && code_bytes[3] != b' ' {
        return Err(SidecarError::Protocol(
            "malformed HTTP status line delimiter".into(),
        ));
    }
    let code = rest[..3]
        .parse::<u16>()
        .map_err(|_| SidecarError::Protocol("invalid HTTP status code".into()))?;
    if !(100..=599).contains(&code) {
        return Err(SidecarError::Protocol(
            "HTTP status code out of range".into(),
        ));
    }
    Ok(code)
}

fn is_valid_header_name(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

async fn read_bounded_crlf_line(
    reader: &mut BufReader<TcpStream>,
    max_total_bytes: usize,
    total_bytes: &mut usize,
) -> Result<Option<Vec<u8>>, SidecarError> {
    let mut line = Vec::new();
    loop {
        let available = reader
            .fill_buf()
            .await
            .map_err(|err| SidecarError::Io(err.to_string()))?;
        if available.is_empty() {
            if line.is_empty() {
                return Ok(None);
            }
            return Err(SidecarError::Protocol(
                "unexpected EOF inside HTTP header line".into(),
            ));
        }

        let remaining_budget = max_total_bytes.saturating_sub(*total_bytes);
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            if take > remaining_budget {
                return Err(SidecarError::ResponseHeadersTooLarge {
                    limit: max_total_bytes,
                });
            }
            line.extend_from_slice(&available[..pos]);
            reader.consume(take);
            *total_bytes += take;

            if line.last() == Some(&b'\r') {
                line.pop();
            }
            if line.contains(&b'\r') || line.contains(&0) {
                return Err(SidecarError::Protocol(
                    "illegal CR or NUL byte inside HTTP header line".into(),
                ));
            }
            return Ok(Some(line));
        }

        if available.len() > remaining_budget {
            return Err(SidecarError::ResponseHeadersTooLarge {
                limit: max_total_bytes,
            });
        }
        line.extend_from_slice(available);
        let len = available.len();
        reader.consume(len);
        *total_bytes += len;
    }
}

struct HttpBodyStream {
    reader: BufReader<TcpStream>,
    state: BodyState,
}

enum BodyState {
    Empty,
    ContentLength {
        remaining: usize,
    },
    Eof,
    Chunked {
        remaining_in_chunk: usize,
        finished: bool,
    },
}

impl HttpBodyStream {
    fn new(reader: BufReader<TcpStream>, framing: BodyFraming) -> Self {
        let state = match framing {
            BodyFraming::Empty => BodyState::Empty,
            BodyFraming::ContentLength(len) => BodyState::ContentLength { remaining: len },
            BodyFraming::Chunked => BodyState::Chunked {
                remaining_in_chunk: 0,
                finished: false,
            },
            BodyFraming::Eof => BodyState::Eof,
        };
        Self { reader, state }
    }

    async fn read_next_chunk(
        &mut self,
        buf: &mut [u8],
        max_trailer_bytes: usize,
    ) -> Result<usize, SidecarError> {
        match &mut self.state {
            BodyState::Empty => Ok(0),
            BodyState::ContentLength { remaining } => {
                if *remaining == 0 {
                    return Ok(0);
                }
                let max_read = buf.len().min(*remaining);
                let n = self
                    .reader
                    .read(&mut buf[..max_read])
                    .await
                    .map_err(|err| SidecarError::Io(err.to_string()))?;
                if n == 0 {
                    return Err(SidecarError::Protocol(
                        "unexpected EOF before Content-Length bytes were received".into(),
                    ));
                }
                *remaining -= n;
                Ok(n)
            }
            BodyState::Eof => self
                .reader
                .read(buf)
                .await
                .map_err(|err| SidecarError::Io(err.to_string())),
            BodyState::Chunked {
                remaining_in_chunk,
                finished,
            } => {
                if *finished {
                    return Ok(0);
                }
                if *remaining_in_chunk == 0 {
                    let mut size_line_bytes = 0usize;
                    let size_line = read_bounded_crlf_line(
                        &mut self.reader,
                        MAX_CHUNK_SIZE_LINE_BYTES,
                        &mut size_line_bytes,
                    )
                    .await?
                    .ok_or_else(|| {
                        SidecarError::Protocol("unexpected EOF reading chunk size".into())
                    })?;
                    let size = parse_chunk_size(&size_line)?;
                    if size == 0 {
                        // Consume bounded optional trailer section up to empty CRLF line.
                        let mut trailer_bytes = 0usize;
                        loop {
                            let line = read_bounded_crlf_line(
                                &mut self.reader,
                                max_trailer_bytes,
                                &mut trailer_bytes,
                            )
                            .await?
                            .ok_or_else(|| {
                                SidecarError::Protocol(
                                    "unexpected EOF reading chunked response trailers".into(),
                                )
                            })?;
                            if line.is_empty() {
                                break;
                            }
                        }
                        *finished = true;
                        return Ok(0);
                    }
                    *remaining_in_chunk = size;
                }

                let max_read = buf.len().min(*remaining_in_chunk);
                let n = self
                    .reader
                    .read(&mut buf[..max_read])
                    .await
                    .map_err(|err| SidecarError::Io(err.to_string()))?;
                if n == 0 {
                    return Err(SidecarError::Protocol(
                        "unexpected EOF inside HTTP chunk payload".into(),
                    ));
                }
                *remaining_in_chunk -= n;
                if *remaining_in_chunk == 0 {
                    let mut crlf = [0u8; 2];
                    self.reader.read_exact(&mut crlf).await.map_err(|_| {
                        SidecarError::Protocol("missing CRLF terminator after HTTP chunk".into())
                    })?;
                    if crlf != *b"\r\n" {
                        return Err(SidecarError::Protocol(
                            "invalid chunk terminator (expected CRLF)".into(),
                        ));
                    }
                }
                Ok(n)
            }
        }
    }

    async fn read_all_bounded(
        &mut self,
        max_body_bytes: usize,
        max_trailer_bytes: usize,
    ) -> Result<Vec<u8>, SidecarError> {
        if let BodyState::ContentLength { remaining } = self.state
            && remaining > max_body_bytes
        {
            return Err(SidecarError::BodyTooLarge {
                limit: max_body_bytes,
            });
        }

        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let n = self.read_next_chunk(&mut buf, max_trailer_bytes).await?;
            if n == 0 {
                break;
            }
            if out.len().saturating_add(n) > max_body_bytes {
                return Err(SidecarError::BodyTooLarge {
                    limit: max_body_bytes,
                });
            }
            out.extend_from_slice(&buf[..n]);
        }
        Ok(out)
    }
}

fn parse_chunk_size(raw: &[u8]) -> Result<usize, SidecarError> {
    let line = std::str::from_utf8(raw)
        .map_err(|_| SidecarError::Protocol("non-UTF-8 chunk size line".into()))?;
    let hex_part = line.split(';').next().unwrap_or("").trim();
    if hex_part.is_empty() || !hex_part.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(SidecarError::Protocol("invalid HTTP chunk size".into()));
    }
    usize::from_str_radix(hex_part, 16)
        .map_err(|_| SidecarError::Protocol("HTTP chunk size overflow".into()))
}
