//! Loopback-only HTTP callback receiver and `Cache-Control: no-store` response renderer for
//! [`super::SignInHandoffDriver`].

use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use goat2_host_secrets::ZeroizingString;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, mpsc};
use tokio::task::JoinSet;

use super::{
    CancelFlag, HandoffDelivery, HandoffOutcome, HandoffRegisterError, HandoffRejectReason,
    SignInHandoffDriver,
};

/// Maximum HTTP request head bytes read by the loopback receiver.
const MAX_HTTP_REQUEST_BYTES: usize = 16 * 1024;
/// Maximum time allowed to read an HTTP request head or write the response.
const HTTP_IO_TIMEOUT: Duration = Duration::from_secs(3);
/// Maximum concurrent TCP connections accepted by a loopback receiver.
pub(super) const MAX_HTTP_CONCURRENT_CONNS: usize = 4;
/// Maximum dispatched callback requests handled by one loopback receiver before shutting down.
pub(super) const MAX_HTTP_DISPATCHED_REQUESTS: usize = 32;
/// Generous upper bound on raw TCP accepts (prevents idle-socket floods without killing on benign
/// browser speculative preconnects).
pub(super) const MAX_HTTP_TOTAL_ACCEPTS: usize = 256;

/// Loopback-only HTTP callback receiver bound to a single armed handoff session.
///
/// Every HTTP response carries `Cache-Control: no-store` and static zero-script HTML copy.
/// Once a valid callback wins the atomic single-use claim, the listener stops accepting new
/// connections immediately and owns the in-flight delivery to completion (bounded only by the sink
/// timeout) without ever aborting it on TTL expiry, accept/dispatch caps, or subsequent requests.
pub struct LoopbackCallbackReceiver {
    driver: Arc<SignInHandoffDriver>,
    flow_id: String,
    expected_origin: String,
    expected_host: String,
    expected_port: u16,
    expires_at_ms: u64,
    cancel: Arc<CancelFlag>,
    listeners: Vec<TcpListener>,
}

fn bind_tcp_nonblocking(addr: SocketAddr) -> std::io::Result<TcpListener> {
    let std_listener = std::net::TcpListener::bind(addr)?;
    std_listener.set_nonblocking(true)?;
    TcpListener::from_std(std_listener)
}

/// Bind loopback listener(s) atomically:
/// - For `localhost`, bind BOTH `127.0.0.1:<port>` and `[::1]:<port>` so another local process
///   cannot squat on `[::1]:<port>` and hijack the callback (keeps IPv4-only if the machine has no
///   IPv6 loopback, see [`is_missing_address`]; drops IPv4 immediately on `AddrInUse`).
/// - For explicit IPv4 or IPv6 literals, bind that exact address only.
pub(super) fn bind_loopback_listeners<L>(
    is_localhost: bool,
    bind_addr: SocketAddr,
    mut bind: impl FnMut(SocketAddr) -> std::io::Result<L>,
) -> Result<Vec<L>, HandoffRegisterError> {
    if !is_localhost {
        let listener = bind(bind_addr).map_err(|_| HandoffRegisterError::InvalidOrigin)?;
        return Ok(vec![listener]);
    }

    let port = bind_addr.port();
    let v4_addr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port));
    let v6_addr = SocketAddr::V6(SocketAddrV6::new(Ipv6Addr::LOCALHOST, port, 0, 0));
    let v4 = bind(v4_addr).map_err(|_| HandoffRegisterError::InvalidOrigin)?;
    match bind(v6_addr) {
        Ok(v6) => Ok(vec![v4, v6]),
        Err(err) if is_missing_address(&err) => Ok(vec![v4]),
        Err(_) => {
            drop(v4);
            Err(HandoffRegisterError::InvalidOrigin)
        }
    }
}

/// Whether the machine lacks the address family or the address, as opposed to a port in use or a
/// refused permission.
fn is_missing_address(error: &std::io::Error) -> bool {
    // std gives this error no kind of its own.
    #[cfg(unix)]
    let no_family = error.raw_os_error() == Some(libc::EAFNOSUPPORT);
    // WSAEAFNOSUPPORT.
    #[cfg(not(unix))]
    let no_family = error.raw_os_error() == Some(10047);
    no_family
        || matches!(
            error.kind(),
            ErrorKind::AddrNotAvailable | ErrorKind::Unsupported
        )
}

pub(super) fn bind_loopback_receiver(
    driver: Arc<SignInHandoffDriver>,
    flow_id: &str,
    expected_origin: &str,
    expires_at_ms: u64,
    cancel: Arc<CancelFlag>,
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
    let is_localhost = match parsed.host() {
        Some(url::Host::Ipv4(ip)) if bind_addr.ip() != IpAddr::V4(ip) => {
            return Err(HandoffRegisterError::InvalidOrigin);
        }
        Some(url::Host::Ipv6(ip)) if bind_addr.ip() != IpAddr::V6(ip) => {
            return Err(HandoffRegisterError::InvalidOrigin);
        }
        Some(url::Host::Domain(d)) if d.eq_ignore_ascii_case("localhost") => true,
        Some(url::Host::Ipv4(_)) | Some(url::Host::Ipv6(_)) => false,
        _ => return Err(HandoffRegisterError::InvalidOrigin),
    };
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

    let listeners = bind_loopback_listeners(is_localhost, bind_addr, bind_tcp_nonblocking)?;
    Ok(LoopbackCallbackReceiver {
        driver,
        flow_id: flow_id.to_owned(),
        expected_origin: expected_origin.to_owned(),
        expected_host,
        expected_port,
        expires_at_ms,
        cancel,
        listeners,
    })
}

async fn accept_any(listeners: &[TcpListener]) -> std::io::Result<TcpStream> {
    match listeners {
        [only] => only.accept().await.map(|(s, _)| s),
        [first, second, ..] => {
            tokio::select! {
                res = first.accept() => res.map(|(s, _)| s),
                res = second.accept() => res.map(|(s, _)| s),
            }
        }
        [] => Err(std::io::Error::new(
            ErrorKind::InvalidInput,
            "no listeners bound",
        )),
    }
}

enum AcceptLoopResult {
    /// A valid callback won the atomic single-use claim and handed its stream + delivery payload
    /// directly to `run_until_terminal` for uninterruptible delivery.
    Claimed(TcpStream, Box<HandoffDelivery>),
    /// The accept loop terminated before any callback claimed the session.
    Unclaimed(HandoffOutcome),
}

impl LoopbackCallbackReceiver {
    #[cfg(test)]
    pub fn local_addr(&self) -> SocketAddr {
        self.listeners[0].local_addr().unwrap()
    }

    /// Number of underlying loopback sockets bound (2 for dual-stack `localhost` when IPv6 is
    /// available, 1 otherwise).
    #[cfg(test)]
    pub(super) fn listener_count(&self) -> usize {
        self.listeners.len()
    }

    /// Serve incoming loopback HTTP requests concurrently (bounded by [`MAX_HTTP_CONCURRENT_CONNS`])
    /// until a valid callback claims the session (after which listening stops immediately and the
    /// owned delivery runs to completion bounded only by the sink timeout), or until the session
    /// expires, is cancelled, or hits pre-claim DoS caps.
    pub async fn run_until_terminal(self) -> HandoffOutcome {
        let sem = Arc::new(Semaphore::new(MAX_HTTP_CONCURRENT_CONNS));
        let dispatched = Arc::new(AtomicUsize::new(0));
        let claimed_flag = Arc::new(AtomicBool::new(false));
        let (claim_tx, mut claim_rx) = mpsc::channel::<(TcpStream, HandoffDelivery)>(1);
        let (unclaimed_tx, mut unclaimed_rx) = mpsc::channel::<HandoffOutcome>(1);
        let mut tasks = JoinSet::new();
        let mut accepted_conns: usize = 0;

        let loop_result = loop {
            // If a connection task already won the atomic single-use claim, wait exclusively for
            // it to hand over `(stream, delivery)` — never exit early on caps, TTL, or cancel.
            if claimed_flag.load(Ordering::SeqCst) {
                break match claim_rx.recv().await {
                    Some((stream, delivery)) => {
                        AcceptLoopResult::Claimed(stream, Box::new(delivery))
                    }
                    None => AcceptLoopResult::Unclaimed(HandoffOutcome::UnknownOutcome),
                };
            }
            if let Ok((stream, delivery)) = claim_rx.try_recv() {
                break AcceptLoopResult::Claimed(stream, Box::new(delivery));
            }
            let caps_hit = accepted_conns >= MAX_HTTP_TOTAL_ACCEPTS
                || dispatched.load(Ordering::SeqCst) >= MAX_HTTP_DISPATCHED_REQUESTS;
            if caps_hit && tasks.is_empty() {
                break AcceptLoopResult::Unclaimed(HandoffOutcome::Rejected {
                    reason: HandoffRejectReason::UnknownFlow,
                });
            }
            if self.cancel.is_cancelled() {
                let final_now = self.driver.now_ms();
                break AcceptLoopResult::Unclaimed(if final_now >= self.expires_at_ms {
                    HandoffOutcome::Expired
                } else {
                    HandoffOutcome::Rejected {
                        reason: HandoffRejectReason::UnknownFlow,
                    }
                });
            }
            let now_ms = self.driver.now_ms();
            if now_ms >= self.expires_at_ms {
                break AcceptLoopResult::Unclaimed(HandoffOutcome::Expired);
            }
            let remaining = Duration::from_millis(self.expires_at_ms.saturating_sub(now_ms));

            if caps_hit {
                // Pre-claim caps reached while in-flight connection task(s) are still parsing:
                // stop accepting new sockets and wait for in-flight tasks to finish or claim.
                tokio::select! {
                    biased;
                    maybe_claimed = claim_rx.recv() => {
                        break match maybe_claimed {
                            Some((stream, delivery)) => AcceptLoopResult::Claimed(stream, Box::new(delivery)),
                            None => AcceptLoopResult::Unclaimed(HandoffOutcome::UnknownOutcome),
                        };
                    }
                    _ = self.cancel.cancelled() => {
                        if claimed_flag.load(Ordering::SeqCst) {
                            continue;
                        }
                        break AcceptLoopResult::Unclaimed(HandoffOutcome::Rejected {
                            reason: HandoffRejectReason::UnknownFlow,
                        });
                    }
                    joined = tokio::time::timeout(remaining, tasks.join_next()) => {
                        match joined {
                            Ok(Some(_)) => continue,
                            Ok(None) => {
                                if claimed_flag.load(Ordering::SeqCst) {
                                    continue;
                                }
                                break AcceptLoopResult::Unclaimed(HandoffOutcome::Rejected {
                                    reason: HandoffRejectReason::UnknownFlow,
                                });
                            }
                            Err(_) => {
                                if claimed_flag.load(Ordering::SeqCst) {
                                    continue;
                                }
                                break AcceptLoopResult::Unclaimed(HandoffOutcome::Expired);
                            }
                        }
                    }
                }
            }

            tokio::select! {
                biased;
                maybe_claimed = claim_rx.recv() => {
                    break match maybe_claimed {
                        Some((stream, delivery)) => AcceptLoopResult::Claimed(stream, Box::new(delivery)),
                        None => AcceptLoopResult::Unclaimed(HandoffOutcome::UnknownOutcome),
                    };
                }
                maybe_unclaimed = unclaimed_rx.recv() => {
                    // Never allow a racing unclaimed outcome (such as a second connection hitting
                    // Replayed) to override a winning claim.
                    if claimed_flag.load(Ordering::SeqCst) {
                        continue;
                    }
                    if let Ok((stream, delivery)) = claim_rx.try_recv() {
                        break AcceptLoopResult::Claimed(stream, Box::new(delivery));
                    }
                    break AcceptLoopResult::Unclaimed(
                        maybe_unclaimed.unwrap_or(HandoffOutcome::UnknownOutcome),
                    );
                }
                _ = self.cancel.cancelled() => {
                    if claimed_flag.load(Ordering::SeqCst) {
                        continue;
                    }
                    let final_now = self.driver.now_ms();
                    break AcceptLoopResult::Unclaimed(if final_now >= self.expires_at_ms {
                        HandoffOutcome::Expired
                    } else {
                        HandoffOutcome::Rejected {
                            reason: HandoffRejectReason::UnknownFlow,
                        }
                    });
                }
                accept_timed = tokio::time::timeout(remaining, accept_any(&self.listeners)) => {
                    let Ok(accept_res) = accept_timed else {
                        if claimed_flag.load(Ordering::SeqCst) {
                            continue;
                        }
                        break AcceptLoopResult::Unclaimed(HandoffOutcome::Expired);
                    };
                    let Ok(mut stream) = accept_res else {
                        if claimed_flag.load(Ordering::SeqCst) {
                            continue;
                        }
                        break AcceptLoopResult::Unclaimed(HandoffOutcome::UnknownOutcome);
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
                    let claimed_ref = Arc::clone(&claimed_flag);
                    let claim_tx_clone = claim_tx.clone();
                    let unclaimed_tx_clone = unclaimed_tx.clone();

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

                                // Synchronous atomic single-use claim; if we win, hand `(stream, delivery)`
                                // straight to `run_until_terminal` so delivery can NEVER be aborted.
                                let claimed = driver.try_claim_callback(&flow_id, callback_url.as_str());
                                drop(callback_url);

                                match claimed {
                                    Ok(delivery) => {
                                        claimed_ref.store(true, Ordering::SeqCst);
                                        // One session is claimed once, so there is room. No await here: an abort
                                        // cannot come between the claim and its hand-over.
                                        let _ = claim_tx_clone.try_send((stream, delivery));
                                    }
                                    Err(outcome) => {
                                        let resp = render_http_callback_response(outcome);
                                        write_http_response(&mut stream, &resp).await;
                                        if is_terminal_unclaimed(outcome)
                                            && !claimed_ref.load(Ordering::SeqCst)
                                        {
                                            let _ = unclaimed_tx_clone.try_send(outcome);
                                        }
                                    }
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

        // Release listening socket(s) immediately before awaiting sink delivery (and abort only
        // non-winning / idle connection tasks — never the winning delivery).
        drop(self.listeners);
        drop(claim_tx);
        drop(unclaimed_tx);
        tasks.abort_all();
        while tasks.join_next().await.is_some() {}
        // A connection can win its claim after the loop decided to leave. Every task is over now, so a claim is either
        // here or never comes.
        let loop_result = match (loop_result, claim_rx.try_recv()) {
            (AcceptLoopResult::Unclaimed(_), Ok((stream, delivery))) => {
                AcceptLoopResult::Claimed(stream, Box::new(delivery))
            }
            (decided, _) => decided,
        };

        match loop_result {
            AcceptLoopResult::Claimed(mut stream, delivery) => {
                // Owned delivery phase: bounded ONLY by SINK_DELIVERY_TIMEOUT. Neither TTL expiry,
                // cancel_session, connection caps, nor follow-up requests can interrupt this call.
                let outcome = self.driver.deliver_claimed(*delivery).await;
                let resp = render_http_callback_response(outcome);
                write_http_response(&mut stream, &resp).await;
                outcome
            }
            AcceptLoopResult::Unclaimed(outcome) => {
                // Nobody listens any more, so the session does not stay armed.
                self.driver.disarm(&self.flow_id, &self.cancel);
                outcome
            }
        }
    }
}

fn is_terminal_unclaimed(outcome: HandoffOutcome) -> bool {
    matches!(
        outcome,
        HandoffOutcome::Expired
            | HandoffOutcome::Rejected {
                reason: HandoffRejectReason::Replayed | HandoffRejectReason::UnknownFlow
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
        HandoffOutcome::Rejected {
            reason: HandoffRejectReason::HostUnreachable,
        } => (
            "503 Service Unavailable",
            "GOAT could not reach the machine you are signing in. Return to GOAT, cancel this sign-in and start a new one once the machine is back.",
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
