//! Loopback-only HTTP callback receiver and `Cache-Control: no-store` response renderer for
//! [`super::SignInHandoffDriver`].

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use goat2_host_secrets::ZeroizingString;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, Semaphore, mpsc};
use tokio::task::JoinSet;

use super::{HandoffOutcome, HandoffRegisterError, HandoffRejectReason, SignInHandoffDriver};

/// Maximum HTTP request head bytes read by the loopback receiver.
const MAX_HTTP_REQUEST_BYTES: usize = 16 * 1024;
/// Maximum time allowed to read an HTTP request head or write the response.
const HTTP_IO_TIMEOUT: Duration = Duration::from_secs(3);
/// Maximum concurrent TCP connections accepted by a loopback receiver.
pub(super) const MAX_HTTP_CONCURRENT_CONNS: usize = 4;
/// Maximum dispatched callback requests handled by one loopback receiver before shutting down.
const MAX_HTTP_DISPATCHED_REQUESTS: usize = 32;
/// Generous upper bound on raw TCP accepts (prevents idle-socket floods without killing on benign
/// browser speculative preconnects).
const MAX_HTTP_TOTAL_ACCEPTS: usize = 256;

/// Loopback-only HTTP callback receiver bound to a single armed handoff session.
///
/// Every HTTP response carries `Cache-Control: no-store` and static zero-script HTML copy.
pub struct LoopbackCallbackReceiver {
    driver: Arc<SignInHandoffDriver>,
    flow_id: String,
    expected_origin: String,
    expected_host: String,
    expected_port: u16,
    expires_at_ms: u64,
    cancel: Arc<Notify>,
    local_addr: SocketAddr,
    listener: TcpListener,
}

pub(super) fn bind_loopback_receiver(
    driver: Arc<SignInHandoffDriver>,
    flow_id: &str,
    expected_origin: &str,
    expires_at_ms: u64,
    cancel: Arc<Notify>,
    bind_addr: SocketAddr,
) -> Result<LoopbackCallbackReceiver, HandoffRegisterError> {
    if !bind_addr.ip().is_loopback() {
        return Err(HandoffRegisterError::InvalidOrigin);
    }
    let parsed =
        url::Url::parse(expected_origin).map_err(|_| HandoffRegisterError::InvalidOrigin)?;
    if parsed.scheme() != "http" || !goat2_engine_api::loopback_callback::is_loopback_host(&parsed)
    {
        return Err(HandoffRegisterError::InvalidOrigin);
    }
    // Enforce exact IP-literal matching when expected_origin names an IPv4/IPv6 loopback address.
    match parsed.host() {
        Some(url::Host::Ipv4(ip)) if bind_addr.ip() != IpAddr::V4(ip) => {
            return Err(HandoffRegisterError::InvalidOrigin);
        }
        Some(url::Host::Ipv6(ip)) if bind_addr.ip() != IpAddr::V6(ip) => {
            return Err(HandoffRegisterError::InvalidOrigin);
        }
        Some(url::Host::Domain(d)) if d.eq_ignore_ascii_case("localhost") => {}
        Some(url::Host::Ipv4(_)) | Some(url::Host::Ipv6(_)) => {}
        _ => return Err(HandoffRegisterError::InvalidOrigin),
    }
    let expected_host = parsed
        .host_str()
        .ok_or(HandoffRegisterError::InvalidOrigin)?
        .to_ascii_lowercase();
    let expected_port = parsed
        .port_or_known_default()
        .filter(|&p| p != 0)
        .ok_or(HandoffRegisterError::InvalidOrigin)?;
    // Require exact port match (never allow bind_addr.port() == 0 to silently bind a random port
    // that disagrees with expected_origin).
    if bind_addr.port() != expected_port {
        return Err(HandoffRegisterError::InvalidOrigin);
    }

    let std_listener =
        std::net::TcpListener::bind(bind_addr).map_err(|_| HandoffRegisterError::InvalidOrigin)?;
    std_listener
        .set_nonblocking(true)
        .map_err(|_| HandoffRegisterError::InvalidOrigin)?;
    let local_addr = std_listener
        .local_addr()
        .map_err(|_| HandoffRegisterError::InvalidOrigin)?;
    if local_addr.port() != expected_port {
        return Err(HandoffRegisterError::InvalidOrigin);
    }
    let listener =
        TcpListener::from_std(std_listener).map_err(|_| HandoffRegisterError::InvalidOrigin)?;
    Ok(LoopbackCallbackReceiver {
        driver,
        flow_id: flow_id.to_owned(),
        expected_origin: expected_origin.to_owned(),
        expected_host,
        expected_port,
        expires_at_ms,
        cancel,
        local_addr,
        listener,
    })
}

impl LoopbackCallbackReceiver {
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// Serve incoming loopback HTTP requests concurrently (bounded by [`MAX_HTTP_CONCURRENT_CONNS`])
    /// until the flow reaches a terminal outcome (`Accepted`, `Expired`, `UnknownOutcome`,
    /// `Replayed`, `SinkRejected`), session is cancelled, request cap is reached, or TTL expires.
    pub async fn run_until_terminal(self) -> HandoffOutcome {
        let sem = Arc::new(Semaphore::new(MAX_HTTP_CONCURRENT_CONNS));
        let dispatched = Arc::new(AtomicUsize::new(0));
        let (done_tx, mut done_rx) = mpsc::channel::<HandoffOutcome>(1);
        let mut tasks = JoinSet::new();
        let mut accepted_conns: usize = 0;

        let outcome = loop {
            if accepted_conns >= MAX_HTTP_TOTAL_ACCEPTS
                || dispatched.load(Ordering::SeqCst) >= MAX_HTTP_DISPATCHED_REQUESTS
            {
                break HandoffOutcome::Rejected {
                    reason: HandoffRejectReason::UnknownFlow,
                };
            }
            let now_ms = self.driver.now_ms();
            if now_ms >= self.expires_at_ms {
                break HandoffOutcome::Expired;
            }
            let remaining = Duration::from_millis(self.expires_at_ms.saturating_sub(now_ms));

            tokio::select! {
                biased;
                maybe_done = done_rx.recv() => {
                    if let Some(outcome) = maybe_done {
                        break outcome;
                    }
                    break HandoffOutcome::UnknownOutcome;
                }
                _ = self.cancel.notified() => {
                    // Wait briefly for an in-flight connection task that just claimed the session
                    // to report its terminal outcome; if the session was cancelled externally,
                    // exit cleanly.
                    match tokio::time::timeout(Duration::from_millis(50), done_rx.recv()).await {
                        Ok(Some(outcome)) => break outcome,
                        _ => {
                            let final_now = self.driver.now_ms();
                            if final_now >= self.expires_at_ms {
                                break HandoffOutcome::Expired;
                            }
                            break HandoffOutcome::Rejected {
                                reason: HandoffRejectReason::UnknownFlow,
                            };
                        }
                    }
                }
                accept_timed = tokio::time::timeout(remaining, self.listener.accept()) => {
                    let Ok(accept_res) = accept_timed else {
                        break HandoffOutcome::Expired;
                    };
                    let Ok((mut stream, _peer)) = accept_res else {
                        break HandoffOutcome::UnknownOutcome;
                    };
                    accepted_conns += 1;

                    let Ok(permit) = sem.clone().try_acquire_owned() else {
                        let resp = build_http_response(
                            "429 Too Many Requests",
                            "Too many sign-in callback attempts. Return to GOAT and try again.",
                            None,
                        );
                        tokio::spawn(async move {
                            write_http_response(&mut stream, &resp).await;
                        });
                        continue;
                    };

                    let driver = Arc::clone(&self.driver);
                    let flow_id = self.flow_id.clone();
                    let expected_origin = self.expected_origin.clone();
                    let expected_host = self.expected_host.clone();
                    let expected_port = self.expected_port;
                    let dispatched_ref = Arc::clone(&dispatched);
                    let tx = done_tx.clone();

                    tasks.spawn(async move {
                        let _permit = permit;
                        match read_loopback_http_target(&mut stream, &expected_host, expected_port).await {
                            HttpReadResult::Target(target) => {
                                let count = dispatched_ref.fetch_add(1, Ordering::SeqCst) + 1;
                                if count > MAX_HTTP_DISPATCHED_REQUESTS {
                                    let resp = build_http_response(
                                        "429 Too Many Requests",
                                        "Too many sign-in callback attempts. Return to GOAT and try again.",
                                        None,
                                    );
                                    write_http_response(&mut stream, &resp).await;
                                    return;
                                }
                                // Pre-sized String prevents intermediate reallocations while building callback_url.
                                let mut raw = String::with_capacity(
                                    expected_origin.len().saturating_add(target.len()),
                                );
                                raw.push_str(&expected_origin);
                                raw.push_str(target.as_str());
                                let callback_url = ZeroizingString::new(raw);
                                drop(target);

                                let outcome = driver
                                    .handle_callback(&flow_id, callback_url.as_str())
                                    .await;
                                drop(callback_url);

                                let resp = render_http_callback_response(outcome);
                                write_http_response(&mut stream, &resp).await;

                                if is_terminal_outcome(outcome) {
                                    let _ = tx.try_send(outcome);
                                }
                            }
                            HttpReadResult::Reject {
                                status,
                                message,
                                extra_header,
                            } => {
                                let resp = build_http_response(status, message, extra_header);
                                write_http_response(&mut stream, &resp).await;
                            }
                            HttpReadResult::Drop => {}
                        }
                    });
                }
            }
        };

        // Release listening socket immediately and abort any lingering idle connections.
        drop(self.listener);
        tasks.abort_all();
        while tasks.join_next().await.is_some() {}
        outcome
    }
}

fn is_terminal_outcome(outcome: HandoffOutcome) -> bool {
    matches!(
        outcome,
        HandoffOutcome::Accepted
            | HandoffOutcome::Expired
            | HandoffOutcome::UnknownOutcome
            | HandoffOutcome::Rejected {
                reason: HandoffRejectReason::Replayed
                    | HandoffRejectReason::UnknownFlow
                    | HandoffRejectReason::SinkRejected
            }
    )
}

/// Render a complete HTTP/1.1 callback response page for `outcome`.
///
/// Guarantees:
/// - ALWAYS sets `Cache-Control: no-store`, `Pragma: no-cache`, `Referrer-Policy: no-referrer`,
///   `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY`, and a zero-script CSP.
/// - Body uses static `&'static str` copy only and NEVER reflects query strings, codes, or states.
pub fn render_http_callback_response(outcome: HandoffOutcome) -> String {
    let (status, message) = match outcome {
        HandoffOutcome::Accepted => (
            "200 OK",
            "Sign-in received by GOAT. You can close this tab and return to GOAT.",
        ),
        HandoffOutcome::Expired => (
            "410 Gone",
            "This sign-in link has expired. Return to GOAT to start a new sign-in.",
        ),
        HandoffOutcome::UnknownOutcome => (
            "202 Accepted",
            "Sign-in was forwarded to GOAT, but confirmation timed out. Return to GOAT to check status.",
        ),
        HandoffOutcome::Rejected {
            reason: HandoffRejectReason::Replayed,
        } => (
            "409 Conflict",
            "This sign-in callback was already used. Return to GOAT to check status.",
        ),
        HandoffOutcome::Rejected {
            reason: HandoffRejectReason::OAuthError,
        } => (
            "400 Bad Request",
            "Sign-in was cancelled or denied by the provider. Return to GOAT to try again.",
        ),
        HandoffOutcome::Rejected { .. } => (
            "400 Bad Request",
            "This callback does not match an active GOAT sign-in flow. Return to GOAT and try again.",
        ),
    };
    build_http_response(status, message, None)
}

fn build_http_response(status: &str, message: &str, extra_header: Option<&str>) -> String {
    let body = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>GOAT Sign-In</title>\
<style>body{{font-family:-apple-system,BlinkMacSystemFont,sans-serif;background:#111;color:#f2f2f2;\
display:flex;align-items:center;justify-content:center;min-height:100vh;margin:0;padding:24px}}\
main{{max-width:440px;padding:24px;border:1px solid #2a2a2a;border-radius:12px;background:#171717}}\
h1{{font-size:16px;margin:0 0 8px}}p{{font-size:14px;line-height:1.5;margin:0;color:#b8b8b8}}</style>\
</head><body><main><h1>GOAT</h1><p>{message}</p></main></body></html>"
    );
    let extra = extra_header.map(|h| format!("{h}\r\n")).unwrap_or_default();
    format!(
        "HTTP/1.1 {status}\r\n\
Content-Type: text/html; charset=utf-8\r\n\
Content-Length: {}\r\n\
Cache-Control: no-store\r\n\
Pragma: no-cache\r\n\
X-Content-Type-Options: nosniff\r\n\
X-Frame-Options: DENY\r\n\
Referrer-Policy: no-referrer\r\n\
Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'\r\n\
{extra}\
Connection: close\r\n\r\n\
{body}",
        body.len()
    )
}

async fn write_http_response(stream: &mut TcpStream, response: &str) {
    let _ = tokio::time::timeout(HTTP_IO_TIMEOUT, stream.write_all(response.as_bytes())).await;
    let _ = stream.shutdown().await;
}

/// Zeroizing byte buffer so raw HTTP request heads (carrying `code=` and `state=`) are wiped on drop.
struct ZeroizingBytes(Vec<u8>);

impl ZeroizingBytes {
    fn with_capacity(cap: usize) -> Self {
        Self(Vec::with_capacity(cap))
    }
}

impl Drop for ZeroizingBytes {
    fn drop(&mut self) {
        self.0.fill(0);
        std::hint::black_box(&mut self.0);
        std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
    }
}

enum HttpReadResult {
    Target(ZeroizingString),
    Reject {
        status: &'static str,
        message: &'static str,
        extra_header: Option<&'static str>,
    },
    Drop,
}

pub(super) fn host_matches_expected(
    host_val: &str,
    expected_host: &str,
    expected_port: u16,
) -> bool {
    if expected_port == 80 && host_val.eq_ignore_ascii_case(expected_host) {
        return true;
    }
    host_val.eq_ignore_ascii_case(&format!("{expected_host}:{expected_port}"))
}

fn is_http_tchar(b: u8) -> bool {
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
}

fn has_disallowed_header_ctl(s: &str) -> bool {
    s.bytes().any(|b| (b < 0x20 && b != b'\t') || b == 0x7f)
}

async fn read_loopback_http_target(
    stream: &mut TcpStream,
    expected_host: &str,
    expected_port: u16,
) -> HttpReadResult {
    // Pre-allocate full MAX_HTTP_REQUEST_BYTES so buf.0 can NEVER reallocate and leave an
    // unzeroized earlier copy of the request target (code/state) on the heap.
    let mut buf = ZeroizingBytes::with_capacity(MAX_HTTP_REQUEST_BYTES);
    let mut chunk = ZeroizingBytes(vec![0u8; 2048]);
    let head_end = match tokio::time::timeout(HTTP_IO_TIMEOUT, async {
        loop {
            let n = stream.read(&mut chunk.0).await.ok()?;
            if n == 0 {
                return None;
            }
            let prev_len = buf.0.len();
            if prev_len + n > MAX_HTTP_REQUEST_BYTES {
                return Some(Err(()));
            }
            buf.0.extend_from_slice(&chunk.0[..n]);
            let scan_from = prev_len.saturating_sub(3);
            if let Some(rel) = buf.0[scan_from..].windows(4).position(|w| w == b"\r\n\r\n") {
                return Some(Ok(scan_from + rel));
            }
        }
    })
    .await
    {
        Ok(Some(Ok(pos))) => pos,
        Ok(Some(Err(()))) => {
            return HttpReadResult::Reject {
                status: "431 Request Header Fields Too Large",
                message: "Callback request header is too large.",
                extra_header: None,
            };
        }
        _ => return HttpReadResult::Drop,
    };

    // Reject trailing pipelined/body bytes on a single-use GET callback connection.
    if head_end + 4 < buf.0.len() {
        return HttpReadResult::Reject {
            status: "400 Bad Request",
            message: "Unexpected trailing request payload.",
            extra_header: None,
        };
    }

    let Ok(head) = std::str::from_utf8(&buf.0[..head_end]) else {
        return HttpReadResult::Reject {
            status: "400 Bad Request",
            message: "Invalid HTTP request encoding.",
            extra_header: None,
        };
    };
    let mut lines = head.split("\r\n");
    let Some(request_line) = lines.next() else {
        return HttpReadResult::Reject {
            status: "400 Bad Request",
            message: "Missing HTTP request line.",
            extra_header: None,
        };
    };
    if has_disallowed_header_ctl(request_line) {
        return HttpReadResult::Reject {
            status: "400 Bad Request",
            message: "Invalid control character in HTTP request line.",
            extra_header: None,
        };
    }
    let mut parts = request_line.split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return HttpReadResult::Reject {
            status: "400 Bad Request",
            message: "Malformed HTTP request line.",
            extra_header: None,
        };
    };
    if !matches!(version, "HTTP/1.1" | "HTTP/1.0") {
        return HttpReadResult::Reject {
            status: "505 HTTP Version Not Supported",
            message: "Unsupported HTTP version.",
            extra_header: None,
        };
    }
    if method != "GET" {
        return HttpReadResult::Reject {
            status: "405 Method Not Allowed",
            message: "Only GET sign-in callbacks are accepted.",
            extra_header: Some("Allow: GET"),
        };
    }
    if !target.starts_with('/')
        || target.starts_with("//")
        || target.contains(['\r', '\n', '\0', '\\'])
        || target.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return HttpReadResult::Reject {
            status: "400 Bad Request",
            message: "Invalid callback request target.",
            extra_header: None,
        };
    }

    let mut host_header: Option<&str> = None;
    for line in lines {
        if has_disallowed_header_ctl(line) {
            return HttpReadResult::Reject {
                status: "400 Bad Request",
                message: "Invalid control character in HTTP header.",
                extra_header: None,
            };
        }
        let Some((name, val)) = line.split_once(':') else {
            return HttpReadResult::Reject {
                status: "400 Bad Request",
                message: "Malformed HTTP header.",
                extra_header: None,
            };
        };
        if name.is_empty() || !name.bytes().all(is_http_tchar) {
            return HttpReadResult::Reject {
                status: "400 Bad Request",
                message: "Malformed HTTP header name.",
                extra_header: None,
            };
        }
        let trimmed_val = val.trim_matches([' ', '\t']);
        if name.eq_ignore_ascii_case("transfer-encoding") {
            return HttpReadResult::Reject {
                status: "400 Bad Request",
                message: "Transfer-Encoding is not permitted on callback GET requests.",
                extra_header: None,
            };
        }
        if name.eq_ignore_ascii_case("content-length") && trimmed_val != "0" {
            return HttpReadResult::Reject {
                status: "400 Bad Request",
                message: "Non-zero Content-Length is not permitted on callback GET requests.",
                extra_header: None,
            };
        }
        if name.eq_ignore_ascii_case("host") {
            if host_header.is_some() {
                return HttpReadResult::Reject {
                    status: "400 Bad Request",
                    message: "Duplicate Host header rejected.",
                    extra_header: None,
                };
            }
            host_header = Some(trimmed_val);
        }
    }
    let Some(host_val) = host_header else {
        return HttpReadResult::Reject {
            status: "400 Bad Request",
            message: "Missing Host header.",
            extra_header: None,
        };
    };
    if !host_matches_expected(host_val, expected_host, expected_port) {
        return HttpReadResult::Reject {
            status: "400 Bad Request",
            message: "Host header does not match expected loopback callback.",
            extra_header: None,
        };
    }

    HttpReadResult::Target(ZeroizingString::new(target))
}
