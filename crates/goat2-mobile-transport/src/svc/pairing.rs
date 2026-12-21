//! Service invite pairing (contract "Service invites"; Go oracle
//! `pen/internal/phoneoracle/dial.go` `Pair`; the flow of `packages/pen-protocol/src/client/pairingFlow.ts`).
//!
//! A [`ServicePair`] is one kind `0x03` service-pair session spliced into the framed Pen byte stream
//! (`DATA`/`FIN`/`CREDIT`) with one HTTP/1.1 connection on it: requests go one at a time, an answer is at most
//! 8 MiB, and a deadline or an oversized answer closes the stream. [`run_pair_exchange`] is the channel part of the
//! pairing flow (POST, the 202, the long poll) and [`confirm_by_probe`] the Checking step that recovers a pairing whose
//! 200 was lost: the pending key is probed as a listed client until the node issues it a real socket.
//!
//! The pairing records (pending, current, previous keys) stay with the caller, which owns the phone's storage.

use crate::pen::client::{
    CachedHints, PenClientError, PenDialOptions, dial_session, splice_pen_stream,
    upgrade_inner_websocket_with_cancel,
};
use crate::pen::failback::FailbackClock;
use crate::pen::identity::{PenIdentity, encode_b64url};
use crate::pen::noise::{pair_code, pair_sas};
use crate::pen::pathrace::RelayWinnerCache;
use crate::pen::session::PenSession;
use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper::client::conn::http1;
use hyper_util::rt::TokioIo;
use serde::Deserialize;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::Notify;
use zeroize::Zeroizing;

/// The largest pairing answer (Go `maxMessageBytes`): a larger one closes the stream.
pub const MAX_PAIR_MESSAGE_BYTES: usize = 8 << 20;
/// One pairing request's bound: the host holds `GET /api/pen/pair/result` for 25 s before it answers 204.
pub const PAIR_REQUEST_TIMEOUT: Duration = Duration::from_secs(35);
/// The pairing request.
pub const PAIR_PATH: &str = "/api/pen/pair";
/// The long poll for the person's answer on the machine.
pub const PAIR_RESULT_PATH: &str = "/api/pen/pair/result";
/// Phone-side cancel for the pending pairing on this Noise session (#6752).
pub const PAIR_CANCEL_PATH: &str = "/api/pen/pair/cancel";
/// Optional client hold bound header on `GET /api/pen/pair/result` so cancel doesn't stall 25 s.
pub const PAIR_HOLD_MS_HEADER: &str = "x-goat-pair-hold-ms";
const PAIR_POLL_HOLD_MS: u64 = 2_000;
const PAIR_CANCEL_TIMEOUT: Duration = Duration::from_secs(5);
/// How long Checking probes after an unconfirmed 202 (design 5.6).
pub const CHECKING_WINDOW: Duration = Duration::from_secs(10 * 60);
/// The least time between the starts of two probes.
pub const PROBE_INTERVAL: Duration = Duration::from_secs(30);
/// One probe's bound (penPairing.ts opens the probe socket with 30 s).
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(30);
/// The refusal reasons shown as they are; any other reason is [`REFUSED_PAIRING`] (penPairing.ts).
pub const KNOWN_REFUSALS: [&str; 4] = ["mismatch", "declined", "expired", "full"];
/// The reason shown for a refusal whose reason is not one of [`KNOWN_REFUSALS`].
pub const REFUSED_PAIRING: &str = "the machine refused this pairing";
/// The header buffer of a pairing connection (hyper's `max_buf_size`).
const PAIR_HEADER_BUFFER: usize = 64 << 10;

#[derive(Debug, Clone, Error)]
pub enum PairingError {
    #[error("pairing: dial failed: {0}")]
    Dial(PenClientError),
    #[error("pairing: canceled")]
    Canceled,
    #[error("pairing: the pairing stream is closed")]
    Closed,
    #[error("pairing: timed out")]
    Timeout,
    #[error("pairing: unsupported method")]
    InvalidMethod,
    #[error("pairing: invalid path")]
    InvalidPath,
    #[error("pairing: invalid timeout")]
    InvalidTimeout,
    #[error("pairing: response exceeds the limit")]
    ResponseTooLarge,
    #[error("pairing: {0}")]
    Http(String),
    #[error("pairing: invalid pairing response")]
    InvalidResponse,
    #[error("pairing: invalid pairing refusal")]
    InvalidRefusal,
    #[error("pairing: unexpected pairing response {0}")]
    UnexpectedStatus(u16),
}

/// The two methods a pairing stream carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairMethod {
    Get,
    Post,
}

impl PairMethod {
    /// `GET` or `POST`; anything else is refused (Go `Pairing.Request`).
    pub fn parse(raw: &str) -> Result<Self, PairingError> {
        match raw {
            "GET" => Ok(Self::Get),
            "POST" => Ok(Self::Post),
            _ => Err(PairingError::InvalidMethod),
        }
    }
}

/// One answer on the pairing stream. Its body is zeroized when dropped.
pub struct PairHttpResponse {
    pub status: u16,
    pub body: Zeroizing<Vec<u8>>,
}

impl std::fmt::Debug for PairHttpResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PairHttpResponse")
            .field("status", &self.status)
            .field("body_len", &self.body.len())
            .finish()
    }
}

/// A classified pairing answer (penPairing.ts `response`). Each is authenticated: it came inside the Noise session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PairAnswer {
    /// 202: the machine shows the code and waits for the person.
    Accepted,
    /// 204: the long poll ended without an answer yet.
    Waiting,
    /// 200: the person approved; the machine's identity for this phone.
    Paired {
        device_id: String,
        environment_id: String,
        label: String,
    },
    /// 409: refused; `reason` is one of [`KNOWN_REFUSALS`] or [`REFUSED_PAIRING`].
    Refused { reason: String },
}

/// Classify one answer: 202, 204, a 409 whose body names a string `reason`, or a 200 whose body names non-empty
/// `deviceId` and `environmentId` and a non-blank `label`. Anything else is an error.
pub fn classify_pair_response(resp: &PairHttpResponse) -> Result<PairAnswer, PairingError> {
    match resp.status {
        202 => Ok(PairAnswer::Accepted),
        204 => Ok(PairAnswer::Waiting),
        409 => {
            #[derive(Deserialize)]
            struct Refusal {
                reason: serde_json::Value,
            }
            if !json_object(&resp.body) {
                return Err(PairingError::InvalidRefusal);
            }
            let r: Refusal =
                serde_json::from_slice(&resp.body).map_err(|_| PairingError::InvalidRefusal)?;
            let reason = r.reason.as_str().ok_or(PairingError::InvalidRefusal)?;
            let reason = if KNOWN_REFUSALS.contains(&reason) {
                reason.to_owned()
            } else {
                REFUSED_PAIRING.to_owned()
            };
            Ok(PairAnswer::Refused { reason })
        }
        200 => {
            let v: serde_json::Value =
                serde_json::from_slice(&resp.body).map_err(|_| PairingError::InvalidResponse)?;
            let obj = v.as_object().ok_or(PairingError::InvalidResponse)?;
            let text = |k: &str| obj.get(k).and_then(|x| x.as_str());
            match (text("deviceId"), text("environmentId"), text("label")) {
                (Some(d), Some(e), Some(l))
                    if !d.is_empty() && !e.is_empty() && !l.trim().is_empty() =>
                {
                    Ok(PairAnswer::Paired {
                        device_id: d.to_owned(),
                        environment_id: e.to_owned(),
                        label: l.to_owned(),
                    })
                }
                _ => Err(PairingError::InvalidResponse),
            }
        }
        other => Err(PairingError::UnexpectedStatus(other)),
    }
}

/// The pairing request body (pairingFlow.ts `PairRequestBody`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PairRequestBody {
    pub name: String,
    pub platform: String,
    #[serde(rename = "appVersion")]
    pub app_version: String,
    #[serde(rename = "replacesDeviceId", skip_serializing_if = "Option::is_none")]
    pub replaces_device_id: Option<String>,
}

impl PairRequestBody {
    /// The body with the name and platform the host accepts (penPairing.ts `pairingDevice`): control and line or
    /// paragraph separator characters become spaces, the name is trimmed, cut to 64 characters and trimmed again
    /// ("Phone" when empty); the lowercased platform must match `^[a-z0-9][a-z0-9._-]{0,31}$`, else "unknown".
    pub fn new(
        name: &str,
        platform: &str,
        app_version: &str,
        replaces_device_id: Option<String>,
    ) -> Self {
        let cleaned: String = name
            .chars()
            .map(|c| {
                if c.is_control() || c == '\u{2028}' || c == '\u{2029}' {
                    ' '
                } else {
                    c
                }
            })
            .collect();
        let cut: String = cleaned.trim().chars().take(64).collect();
        let cut = cut.trim();
        let platform = platform.to_lowercase();
        Self {
            name: if cut.is_empty() {
                "Phone".to_owned()
            } else {
                cut.to_owned()
            },
            platform: if valid_pairing_platform(&platform) {
                platform
            } else {
                "unknown".to_owned()
            },
            app_version: app_version.to_owned(),
            replaces_device_id,
        }
    }
}

fn valid_pairing_platform(p: &str) -> bool {
    let b = p.as_bytes();
    !b.is_empty()
        && b.len() <= 32
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b[1..].iter().all(|&c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'_' | b'-')
        })
}

// ---- The bounded HTTP/1.1 core shared by the L2-A services ----

/// One HTTP/1.1 client connection on a byte stream; dropping it ends the connection and the stream under it.
pub(crate) struct HttpConn {
    pub(crate) sender: http1::SendRequest<Full<Bytes>>,
    driver: tokio::task::JoinHandle<()>,
}

impl Drop for HttpConn {
    fn drop(&mut self) {
        self.driver.abort();
    }
}

/// Start an HTTP/1.1 client connection on `io`. `header_buffer` bounds hyper's read buffer (at least 8 KiB).
pub(crate) async fn http1_connect<T>(io: T, header_buffer: usize) -> Result<HttpConn, String>
where
    T: AsyncRead + AsyncWrite + Send + Unpin + 'static,
{
    let (sender, conn) = http1::Builder::new()
        .max_buf_size(header_buffer.max(8192))
        .handshake::<_, Full<Bytes>>(TokioIo::new(io))
        .await
        .map_err(|e| format!("http handshake: {e}"))?;
    let driver = tokio::spawn(async move {
        let _ = conn.await;
    });
    Ok(HttpConn { sender, driver })
}

/// Why a body read stopped.
pub(crate) enum BodyError {
    TooLarge,
    Http(String),
}

/// Read a whole response body, refusing one longer than `cap` bytes before it is buffered past `cap`.
pub(crate) async fn read_body_capped(
    mut body: Incoming,
    cap: usize,
) -> Result<Zeroizing<Vec<u8>>, BodyError> {
    let mut out = Zeroizing::new(Vec::new());
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|e| BodyError::Http(e.to_string()))?;
        if let Ok(data) = frame.into_data() {
            if out.len() + data.len() > cap {
                return Err(BodyError::TooLarge);
            }
            out.extend_from_slice(&data);
        }
    }
    Ok(out)
}

/// A byte buffer handed to hyper that is zeroized when hyper drops its last reference.
pub(crate) fn zeroizing_bytes(v: Zeroizing<Vec<u8>>) -> Bytes {
    struct Owner(Zeroizing<Vec<u8>>);
    impl AsRef<[u8]> for Owner {
        fn as_ref(&self) -> &[u8] {
            &self.0
        }
    }
    Bytes::from_owner(Owner(v))
}

/// A string from the wire that holds a secret, moved into `Zeroizing` as it is decoded (no unwiped copy of ours).
#[derive(Default, Clone)]
pub(crate) struct SecretString(pub(crate) Zeroizing<String>);

impl<'de> Deserialize<'de> for SecretString {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d).map(|s| Self(Zeroizing::new(s)))
    }
}

/// Whether `raw` is a JSON object (serde's derived structs would also take a positional array).
pub(crate) fn json_object(raw: &[u8]) -> bool {
    raw.trim_ascii_start().first() == Some(&b'{')
}

/// Serialize `v` into one exactly sized zeroizing buffer: the length is counted first, so no growth leaves a copy.
pub(crate) fn to_zeroizing_json<T: serde::Serialize>(v: &T) -> Zeroizing<Vec<u8>> {
    struct Count(usize);
    impl std::io::Write for Count {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0 += b.len();
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    let _ = serde_json::to_writer(&mut count, v);
    let mut out = Zeroizing::new(Vec::with_capacity(count.0));
    let _ = serde_json::to_writer(&mut *out, v);
    out
}

/// [`to_zeroizing_json`] as text.
pub(crate) fn to_zeroizing_json_string<T: serde::Serialize>(v: &T) -> Zeroizing<String> {
    let mut bytes = to_zeroizing_json(v);
    Zeroizing::new(String::from_utf8(std::mem::take(&mut *bytes)).unwrap_or_default())
}

/// A stream whose reads fail once more than `remaining` bytes have come in: a bound on a whole response, head and
/// body together, below the HTTP parser.
pub(crate) struct CappedIo<T> {
    inner: T,
    remaining: usize,
}

impl<T> CappedIo<T> {
    pub(crate) fn new(inner: T, cap: usize) -> Self {
        Self {
            inner,
            remaining: cap,
        }
    }
}

impl<T: AsyncRead + Unpin> AsyncRead for CappedIo<T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let res = Pin::new(&mut self.inner).poll_read(cx, buf);
        if let Poll::Ready(Ok(())) = &res {
            let n = buf.filled().len() - before;
            if n > self.remaining {
                return Poll::Ready(Err(std::io::Error::other("response exceeds the limit")));
            }
            self.remaining -= n;
        }
        res
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for CappedIo<T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

// ---- The pairing handle ----

/// One pairing stream with HTTP/1.1 on it. Requests run one at a time; a deadline, an oversized answer or
/// [`ServicePair::close`] closes the stream, and every later request fails. Dropping it closes the stream too.
/// Closing it does not confirm the pairing.
pub struct ServicePair {
    host: String,
    code: String,
    sas: [u8; 32],
    handshake_hash: [u8; 32],
    conn: tokio::sync::Mutex<Option<HttpConn>>,
    closed: AtomicBool,
    close_notify: Notify,
}

impl std::fmt::Debug for ServicePair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServicePair")
            .field("host", &self.host)
            .field("closed", &self.closed.load(Ordering::Acquire))
            .finish_non_exhaustive()
    }
}

impl ServicePair {
    /// Dial a service-pair session to `opts.node_id` for `service` with the invite's secret, then open HTTP/1.1 on
    /// the framed stream. The dial races `opts`'s direct candidates and relays like any phone session.
    // discipline-allow: suppression-reason the pairing takes the dial_session inputs plus its service and secret
    #[allow(clippy::too_many_arguments)]
    pub async fn open(
        opts: &PenDialOptions,
        identity: &PenIdentity,
        winners: &RelayWinnerCache,
        cached: &CachedHints,
        cancel: &Notify,
        canceled_flag: &AtomicBool,
        service: &str,
        invite_secret: Zeroizing<[u8; 32]>,
    ) -> Result<Self, PairingError> {
        let session = PenSession::ServicePair {
            service: service.to_owned(),
            invite_secret,
        };
        let dialed = dial_session(
            opts,
            &session,
            identity,
            winners,
            cached,
            cancel,
            canceled_flag,
        )
        .await
        .map_err(|e| match e {
            PenClientError::Canceled => PairingError::Canceled,
            e => PairingError::Dial(e),
        })?;
        let hash = dialed.session.handshake_hash;
        let (io, _closed) = splice_pen_stream(dialed.link, dialed.session);
        Self::over_io(io, &opts.node_id, hash).await
    }

    /// The handle over an already spliced pairing stream `io` whose Noise handshake hash is `handshake_hash`.
    pub async fn over_io<T>(
        io: T,
        host: &str,
        handshake_hash: [u8; 32],
    ) -> Result<Self, PairingError>
    where
        T: AsyncRead + AsyncWrite + Send + Unpin + 'static,
    {
        let conn = http1_connect(io, PAIR_HEADER_BUFFER)
            .await
            .map_err(PairingError::Http)?;
        let sas = pair_sas(&handshake_hash);
        Ok(Self {
            host: host.to_owned(),
            code: pair_code(&sas),
            sas,
            handshake_hash,
            conn: tokio::sync::Mutex::new(Some(conn)),
            closed: AtomicBool::new(false),
            close_notify: Notify::new(),
        })
    }

    /// The six-digit pairing code the person compares with the machine's.
    pub fn code(&self) -> &str {
        &self.code
    }

    /// The full comparison value `SHA-256("goat-pair/1 sas" || h)`, base64url.
    pub fn sas_b64(&self) -> String {
        encode_b64url(&self.sas)
    }

    /// The Noise handshake hash the code is derived from.
    pub fn handshake_hash(&self) -> [u8; 32] {
        self.handshake_hash
    }

    /// Whether the stream is closed.
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    /// Close the stream. A request in flight fails with [`PairingError::Closed`].
    pub fn close(&self) {
        if !self.closed.swap(true, Ordering::AcqRel) {
            self.close_notify.notify_waiters();
        }
        if let Ok(mut conn) = self.conn.try_lock() {
            conn.take();
        }
    }

    /// Send one complete request and read its whole answer (Go `Pairing.Request`): GET or POST, a path with one
    /// leading `/`, `Content-Type: application/json`, an empty body sent as none (`Content-Length: 0` on a POST).
    pub async fn request(
        &self,
        method: PairMethod,
        path: &str,
        json_body: &str,
        timeout: Duration,
    ) -> Result<PairHttpResponse, PairingError> {
        if timeout.is_zero() {
            return Err(PairingError::InvalidTimeout);
        }
        if !path.starts_with('/') || path.starts_with("//") {
            return Err(PairingError::InvalidPath);
        }
        let uri: hyper::Uri = path.parse().map_err(|_| PairingError::InvalidPath)?;
        if uri.scheme().is_some() || uri.authority().is_some() {
            return Err(PairingError::InvalidPath);
        }
        let closed = self.close_notify.notified();
        tokio::pin!(closed);
        closed.as_mut().enable();
        if self.is_closed() {
            return Err(PairingError::Closed);
        }
        let deadline = tokio::time::Instant::now() + timeout;
        let mut guard = tokio::select! {
            biased;
            () = &mut closed => return Err(PairingError::Closed),
            g = tokio::time::timeout_at(deadline, self.conn.lock()) => match g {
                Ok(guard) => guard,
                Err(_) => return Err(PairingError::Timeout),
            },
        };
        if self.is_closed() {
            guard.take();
            return Err(PairingError::Closed);
        }
        let Some(conn) = guard.as_mut() else {
            return Err(PairingError::Closed);
        };
        let mut builder = hyper::Request::builder()
            .method(match method {
                PairMethod::Get => hyper::Method::GET,
                PairMethod::Post => hyper::Method::POST,
            })
            .uri(uri)
            .header(hyper::header::HOST, self.host.as_str())
            .header(hyper::header::CONTENT_TYPE, "application/json");
        if method == PairMethod::Get && path == PAIR_RESULT_PATH {
            builder = builder.header(PAIR_HOLD_MS_HEADER, PAIR_POLL_HOLD_MS.to_string());
        }
        if method == PairMethod::Post || !json_body.is_empty() {
            builder = builder.header(hyper::header::CONTENT_LENGTH, json_body.len());
        }
        let body = Full::new(zeroizing_bytes(Zeroizing::new(
            json_body.as_bytes().to_vec(),
        )));
        let req = builder
            .body(body)
            .map_err(|e| PairingError::Http(e.to_string()))?;
        let exchange = async {
            conn.sender
                .ready()
                .await
                .map_err(|e| PairingError::Http(format!("pairing request: {e}")))?;
            let resp = conn
                .sender
                .send_request(req)
                .await
                .map_err(|e| PairingError::Http(format!("pairing response: {e}")))?;
            let status = resp.status().as_u16();
            let body = read_body_capped(resp.into_body(), MAX_PAIR_MESSAGE_BYTES)
                .await
                .map_err(|e| match e {
                    BodyError::TooLarge => PairingError::ResponseTooLarge,
                    BodyError::Http(e) => PairingError::Http(format!("pairing body: {e}")),
                })?;
            Ok(PairHttpResponse { status, body })
        };
        let result = tokio::select! {
            biased;
            () = &mut closed => Err(PairingError::Closed),
            r = tokio::time::timeout_at(deadline, exchange) => r.unwrap_or(Err(PairingError::Timeout)),
        };
        // A close that came while the answer was being read wins over that answer.
        let result = match result {
            Ok(_) if self.is_closed() => Err(PairingError::Closed),
            r => r,
        };
        match result {
            Ok(resp) => Ok(resp),
            Err(e) => {
                // A deadline, an oversized answer or a broken stream ends this pairing stream (Go closes it).
                guard.take();
                self.closed.store(true, Ordering::Release);
                self.close_notify.notify_waiters();
                Err(e)
            }
        }
    }

    /// POST `/api/pen/pair` with `body` and classify the answer.
    pub async fn submit(&self, body: &PairRequestBody) -> Result<PairAnswer, PairingError> {
        let json = Zeroizing::new(
            serde_json::to_string(body).map_err(|e| PairingError::Http(e.to_string()))?,
        );
        let resp = self
            .request(PairMethod::Post, PAIR_PATH, &json, PAIR_REQUEST_TIMEOUT)
            .await?;
        classify_pair_response(&resp)
    }

    /// GET `/api/pen/pair/result` (held by the host up to 25 s) and classify the answer.
    pub async fn poll(&self) -> Result<PairAnswer, PairingError> {
        let resp = self
            .request(PairMethod::Get, PAIR_RESULT_PATH, "", PAIR_REQUEST_TIMEOUT)
            .await?;
        classify_pair_response(&resp)
    }

    /// Best-effort POST `/api/pen/pair/cancel` on this Noise session before closing (#6752).
    pub async fn cancel(&self) -> Result<(), PairingError> {
        let _ = self
            .request(PairMethod::Post, PAIR_CANCEL_PATH, "", PAIR_CANCEL_TIMEOUT)
            .await?;
        Ok(())
    }
}

impl Drop for ServicePair {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Release);
        self.close_notify.notify_waiters();
    }
}

// ---- The pairing exchange (pairingFlow.ts runPairing, the channel part) ----

/// The caller's side of an exchange: the pairing record lives with it.
pub trait PairHooks: Send {
    /// Record the post-202 marker before the code is shown; false when this attempt is no longer the pending one.
    fn mark_post_202(&mut self) -> impl Future<Output = bool> + Send;
    /// Show the pairing code (after the marker).
    fn show_code(&mut self, code: &str);
    /// After a 204: whether this attempt still owns the pending record (a discard or a newer attempt ends it).
    fn still_owner(&mut self) -> impl Future<Output = bool> + Send;
    /// Whether the person cancelled; checked after every answer, before a 200 is accepted.
    fn canceled(&self) -> bool;
}

/// How an exchange ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PairExchange {
    /// The machine answered 200 on this stream: promote the pending key.
    Paired {
        device_id: String,
        environment_id: String,
        label: String,
    },
    /// The machine refused (409): drop the pending key.
    Refused { reason: String },
    /// Before the 202 nothing can have committed: drop the pending key and show `reason`.
    NotPaired { reason: String },
    /// After the 202 the stream ended without an authenticated outcome (the lost 200): run [`confirm_by_probe`].
    NeedsChecking,
    /// The attempt was discarded or replaced meanwhile; nothing changed and nothing is shown.
    Superseded,
    /// The person cancelled.
    Canceled,
}

/// Run the pairing request and the long poll on `pair` (pairingFlow.ts `runPairing` from the open stream on). The
/// stream is closed when this returns.
pub async fn run_pair_exchange<H: PairHooks>(
    pair: &ServicePair,
    body: &PairRequestBody,
    hooks: &mut H,
) -> PairExchange {
    let out = exchange(pair, body, hooks).await;
    if matches!(out, PairExchange::Canceled | PairExchange::Superseded) {
        let _ = pair.cancel().await;
    }
    pair.close();
    out
}

async fn exchange<H: PairHooks>(
    pair: &ServicePair,
    body: &PairRequestBody,
    hooks: &mut H,
) -> PairExchange {
    let answer = pair.submit(body).await;
    if hooks.canceled() {
        return PairExchange::Canceled;
    }
    match answer {
        Err(_) => {
            return PairExchange::NotPaired {
                reason: "the pairing stream closed before the server answered".into(),
            };
        }
        Ok(PairAnswer::Refused { reason }) => return PairExchange::Refused { reason },
        Ok(PairAnswer::Accepted) => {}
        Ok(other) => {
            return PairExchange::NotPaired {
                reason: format!("unexpected answer {}", answer_status(&other)),
            };
        }
    }
    // The marker comes before the code: a code can only be typed after it, so before it nothing can have committed.
    if !hooks.mark_post_202().await {
        return PairExchange::Superseded;
    }
    if hooks.canceled() {
        return PairExchange::Canceled;
    }
    hooks.show_code(pair.code());
    loop {
        let answer = pair.poll().await;
        if hooks.canceled() {
            return PairExchange::Canceled;
        }
        match answer {
            Ok(PairAnswer::Waiting) => {
                if hooks.still_owner().await {
                    continue;
                }
                return PairExchange::Superseded;
            }
            Ok(PairAnswer::Paired {
                device_id,
                environment_id,
                label,
            }) => {
                return PairExchange::Paired {
                    device_id,
                    environment_id,
                    label,
                };
            }
            Ok(PairAnswer::Refused { reason }) => return PairExchange::Refused { reason },
            Ok(PairAnswer::Accepted) | Err(_) => return PairExchange::NeedsChecking,
        }
    }
}

fn answer_status(a: &PairAnswer) -> u16 {
    match a {
        PairAnswer::Accepted => 202,
        PairAnswer::Waiting => 204,
        PairAnswer::Paired { .. } => 200,
        PairAnswer::Refused { .. } => 409,
    }
}

// ---- Checking: recover a pairing whose 200 was lost ----

/// Whether the node issued the pending key a client session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeResult {
    Issued { device_id: Option<String> },
    NotIssued,
}

/// One probe of the pending key. An error is reported as [`ProbeResult::NotIssued`].
pub trait PairProbe: Send + Sync {
    fn probe(&self) -> Pin<Box<dyn Future<Output = ProbeResult> + Send + '_>>;
}

/// How Checking ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckingOutcome {
    /// A probe proved the key: promote it (the device id may come later from the host's first frame).
    Issued { device_id: Option<String> },
    /// Ten minutes passed without proof.
    NotConfirmed,
    /// The caller cancelled (a discard, a newer attempt, the person).
    Canceled,
}

/// Probe the pending key until the node issues it a session (design 5.6, pairingFlow.ts `checking`): one deadline
/// [`CHECKING_WINDOW`] from the start; each probe starts at least [`PROBE_INTERVAL`] after the previous one started;
/// no probe starts after the deadline, and one still unanswered at it is ignored.
pub async fn confirm_by_probe(
    probe: &dyn PairProbe,
    clock: &dyn FailbackClock,
    cancel: &Notify,
    canceled_flag: &AtomicBool,
) -> CheckingOutcome {
    let canceled = cancel.notified();
    tokio::pin!(canceled);
    canceled.as_mut().enable();
    if canceled_flag.load(Ordering::Acquire) {
        return CheckingOutcome::Canceled;
    }
    let until = clock.now() + CHECKING_WINDOW;
    let mut deadline = clock.sleep_until(until);
    loop {
        if clock.now() >= until {
            return CheckingOutcome::NotConfirmed;
        }
        let probe_start = clock.now();
        let result = tokio::select! {
            biased;
            () = &mut canceled => return CheckingOutcome::Canceled,
            () = &mut deadline => return CheckingOutcome::NotConfirmed,
            r = probe.probe() => r,
        };
        if canceled_flag.load(Ordering::Acquire) {
            return CheckingOutcome::Canceled;
        }
        if let ProbeResult::Issued { device_id } = result {
            return CheckingOutcome::Issued { device_id };
        }
        let next = probe_start + PROBE_INTERVAL;
        if next >= until {
            tokio::select! {
                biased;
                () = &mut canceled => return CheckingOutcome::Canceled,
                () = &mut deadline => return CheckingOutcome::NotConfirmed,
            }
        }
        let wait = clock.sleep_until(next);
        tokio::select! {
            biased;
            () = &mut canceled => return CheckingOutcome::Canceled,
            () = &mut deadline => return CheckingOutcome::NotConfirmed,
            () = wait => {}
        }
    }
}

/// The production probe (penPairing.ts `probe`): dial the node as a listed client with the pending key and open
/// the inner WebSocket; issued only after the inner upgrade succeeded (a confirmed Noise session is not enough: the
/// node may still refuse the delivery). The socket is closed normally after. Each probe is bounded by
/// [`PROBE_TIMEOUT`].
pub struct ListedProbe {
    pub opts: PenDialOptions,
    pub identity: Arc<PenIdentity>,
    pub winners: Arc<RelayWinnerCache>,
    pub cached: CachedHints,
    pub service: String,
    pub ws_path: String,
}

impl ListedProbe {
    async fn run(&self) -> Result<(), PenClientError> {
        let cancel = Notify::new();
        let flag = AtomicBool::new(false);
        let opts = PenDialOptions {
            timeout: if self.opts.timeout.is_zero() {
                PROBE_TIMEOUT
            } else {
                self.opts.timeout.min(PROBE_TIMEOUT)
            },
            ..self.opts.clone()
        };
        let session = PenSession::Listed {
            service: self.service.clone(),
            ask_refusal: true,
        };
        let started = tokio::time::Instant::now();
        let dialed = dial_session(
            &opts,
            &session,
            &self.identity,
            &self.winners,
            &self.cached,
            &cancel,
            &flag,
        )
        .await?;
        let (io, _closed) = splice_pen_stream(dialed.link, dialed.session);
        let left = PROBE_TIMEOUT.saturating_sub(started.elapsed());
        if left.is_zero() {
            return Err(PenClientError::Timeout);
        }
        let mut ws = upgrade_inner_websocket_with_cancel(
            io,
            &self.opts.node_id,
            &self.ws_path,
            left,
            &cancel,
            &flag,
        )
        .await?;
        // Close normally (penPairing.ts closes the probe socket with 1000) inside the same 30 s budget; the key is
        // already proven by the inner upgrade.
        let close = tokio_tungstenite::tungstenite::protocol::CloseFrame {
            code: tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode::Normal,
            reason: "".into(),
        };
        let left = PROBE_TIMEOUT.saturating_sub(started.elapsed());
        // The close handshake: send the close, then read until the node's side answers it or the stream ends.
        let _ = tokio::time::timeout(left, async {
            use futures_util::StreamExt;
            if ws.close(Some(close)).await.is_ok() {
                while let Some(Ok(_)) = ws.next().await {}
            }
        })
        .await;
        Ok(())
    }
}

impl PairProbe for ListedProbe {
    fn probe(&self) -> Pin<Box<dyn Future<Output = ProbeResult> + Send + '_>> {
        Box::pin(async move {
            match self.run().await {
                Ok(()) => ProbeResult::Issued { device_id: None },
                Err(_) => ProbeResult::NotIssued,
            }
        })
    }
}

#[cfg(test)]
mod tests;
