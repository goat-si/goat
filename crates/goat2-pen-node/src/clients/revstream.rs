//! The relay's instant revocation push stream (`revocation.go:620-958`): NDJSON or SSE lines of revocations, keepalives,
//! `resync` and `synced` markers. While a watched stream is down or not synced, token checks and new tracked sessions
//! fail closed; each event is applied as it arrives and the cursor (epoch and last event id) is sent back as
//! `Last-Event-ID` on reconnect. Plain HTTP is accepted only for a loopback host; a redirect may not leave the origin.
//!
//! Go starts no watcher in the daemon itself (`WatchRevocationStream` is library API); [`watch`] is the same entry
//! point here.
//!
//! Owner: lane P2-H (phones and browsers).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt as _, Empty};
use hyper_util::rt::TokioIo;
use serde::Deserialize;
use url::Url;

use super::revocation::{Event, Revocations, RevokeError};
use crate::runtime::StopSignal;

/// The bearer header, the idle bound and the line cap (`RevocationAuthorizationHeader`,
/// `DefaultRevocationStreamIdleTimeout`, `revocationStreamLineCap`).
pub const REVOCATION_AUTH_HEADER: &str = "X-GOAT-Revocation-Authorization";
pub const DEFAULT_STREAM_IDLE: Duration = Duration::from_secs(45);
pub const STREAM_LINE_CAP: usize = 32 << 10;

/// Why a watch ended.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StreamError {
    #[error("daemon: revocation stream URL must use https (http allowed only for loopback): {0}")]
    Insecure(String),
    #[error("daemon: revocation stream {0} returned HTTP {1}")]
    Permanent(String, u16),
}

/// The stream's flags and cursor (`revStreamWatched`, `revStreamSynced`, `revStreamEpoch`, `revStreamLastID`,
/// `revStreamResyncs`).
#[derive(Debug, Default)]
pub struct StreamState {
    watched: AtomicBool,
    synced: AtomicBool,
    resyncs: AtomicU64,
    cursor: Mutex<(String, u64)>,
}

impl StreamState {
    pub fn watched(&self) -> bool {
        self.watched.load(Ordering::SeqCst)
    }
    pub fn synced(&self) -> bool {
        self.synced.load(Ordering::SeqCst)
    }
    pub fn resyncs(&self) -> u64 {
        self.resyncs.load(Ordering::SeqCst)
    }
    /// (epoch, last event id).
    pub fn cursor(&self) -> (String, u64) {
        self.cursor
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// `revStreamCursorHeader`.
    pub fn cursor_header(&self) -> String {
        match self.cursor() {
            (e, 0) if e.is_empty() => String::new(),
            (e, id) if e.is_empty() => id.to_string(),
            (e, id) => format!("{e}:{id}"),
        }
    }

    /// `updateRevStreamCursor`.
    pub fn update_cursor(&self, epoch: &str, id: u64, allow_reset: bool) {
        let mut c = self.cursor.lock().unwrap_or_else(|e| e.into_inner());
        if !epoch.is_empty() && epoch != c.0 {
            *c = (epoch.to_owned(), id);
        } else if (allow_reset && id < c.1) || id > c.1 {
            // An authoritative marker may move it back (a relay restarted without an epoch); an event only forward.
            c.1 = id;
        }
    }
}

/// `validateRevocationStreamURL`.
pub fn validate_url(raw: &str) -> Result<Url, StreamError> {
    let bad = |why: &str| StreamError::Insecure(why.to_owned());
    let u = Url::parse(raw.trim()).map_err(|_| bad("invalid url"))?;
    let host = u
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or_else(|| bad("missing host"))?;
    match u.scheme() {
        "https" => Ok(u),
        "http" if loopback(host) => Ok(u),
        "http" => Err(bad(&format!("non-loopback http host {host:?}"))),
        s => Err(bad(&format!("unsupported scheme {s:?}"))),
    }
}

fn loopback(host: &str) -> bool {
    let h = host.trim_start_matches('[').trim_end_matches(']');
    h.eq_ignore_ascii_case("localhost")
        || h.parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// `parseDaemonStreamCursor`.
pub fn parse_cursor(raw: &str) -> (String, u64) {
    let raw = raw.trim();
    if let Some((ep, id)) = raw.split_once(':') {
        return id
            .trim()
            .parse()
            .map_or((String::new(), 0), |n| (ep.trim().to_owned(), n));
    }
    raw.parse()
        .map_or((String::new(), 0), |n| (String::new(), n))
}

fn go_time<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<i128>, D::Error> {
    let Some(s) = Option::<String>::deserialize(d)? else {
        return Ok(None);
    };
    let t = chrono::DateTime::parse_from_rfc3339(&s).map_err(serde::de::Error::custom)?;
    let ns = i128::from(t.timestamp()) * 1_000_000_000 + i128::from(t.timestamp_subsec_nanos());
    // Go's zero time is "no time".
    Ok((t.timestamp() != -62_135_596_800 || t.timestamp_subsec_nanos() != 0).then_some(ns))
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Frame {
    #[serde(rename = "type")]
    kind: String,
    epoch: String,
    #[serde(rename = "latestEventId")]
    latest_event_id: u64,
    #[serde(rename = "eventId")]
    event_id: u64,
    jti: String,
    sub: String,
    #[serde(rename = "nodeId")]
    node_id: String,
    reason: String,
    #[serde(rename = "revokedAt", deserialize_with = "go_time")]
    revoked_at: Option<i128>,
    #[serde(rename = "expiresAt", deserialize_with = "go_time")]
    expires_at: Option<i128>,
}

/// What one stream connection's consumer keeps between lines.
#[derive(Default)]
pub struct Consumer {
    pending_epoch: String,
    pending_id: u64,
    conn_synced: bool,
}

/// What a line did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Continue,
    /// The first `synced` of this connection.
    Synced,
    /// The cache is full: the connection ends unsynced (the cursor did not advance).
    Stop,
}

impl Consumer {
    /// One line of `consumeRevocationStreamBody`.
    pub fn line(&mut self, r: &Revocations, raw: &str) -> Step {
        let line = raw.trim();
        if line.is_empty() {
            (self.pending_epoch, self.pending_id) = (String::new(), 0);
            return Step::Continue;
        }
        if line.starts_with(':') || line.starts_with("event:") {
            return Step::Continue;
        }
        if let Some(id) = line.strip_prefix("id:") {
            (self.pending_epoch, self.pending_id) = parse_cursor(id);
            return Step::Continue;
        }
        let line = line.strip_prefix("data:").map_or(line, str::trim);
        if !line.starts_with('{') {
            return Step::Continue;
        }
        let Ok(f) = serde_json::from_str::<Frame>(line) else {
            return Step::Continue;
        };
        let epoch = match f.epoch.trim() {
            "" => self.pending_epoch.clone(),
            e => e.to_owned(),
        };
        let pending_id = self.pending_id;
        (self.pending_epoch, self.pending_id) = (String::new(), 0);
        match f.kind.as_str() {
            "keepalive" => return Step::Continue,
            "resync" => {
                r.stream.resyncs.fetch_add(1, Ordering::SeqCst);
                r.stream.synced.store(false, Ordering::SeqCst);
                if !epoch.is_empty() {
                    r.stream.update_cursor(&epoch, 0, true);
                }
                return Step::Continue;
            }
            "synced" => {
                let latest = if f.latest_event_id == 0 {
                    pending_id
                } else {
                    f.latest_event_id
                };
                r.stream.update_cursor(&epoch, latest, true);
                r.stream.synced.store(true, Ordering::SeqCst);
                if !self.conn_synced {
                    self.conn_synced = true;
                    return Step::Synced;
                }
                return Step::Continue;
            }
            _ => {}
        }
        if f.jti.is_empty() && f.sub.is_empty() && f.node_id.is_empty() {
            return Step::Continue;
        }
        let id = if f.event_id == 0 {
            pending_id
        } else {
            f.event_id
        };
        let ev = Event {
            epoch: epoch.clone(),
            event_id: id,
            jti: f.jti,
            subject: f.sub,
            node_id: f.node_id,
            reason: f.reason,
            revoked_at: f.revoked_at,
            expires_at: f.expires_at,
        };
        let advance = || r.stream.update_cursor(&epoch, id, false);
        match r.apply(ev, Some(&advance)).0 {
            Err(RevokeError::Full) => {
                r.stream.synced.store(false, Ordering::SeqCst);
                Step::Stop
            }
            _ => Step::Continue,
        }
    }
}

async fn connect(u: &Url) -> Result<Box<dyn crate::control::conn::Io>, String> {
    let host = u
        .host_str()
        .unwrap_or_default()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_owned();
    let port = u.port_or_known_default().unwrap_or(443);
    let tcp = tokio::net::TcpStream::connect((host.as_str(), port))
        .await
        .map_err(|e| e.to_string())?;
    if u.scheme() == "http" {
        return Ok(Box::new(tcp));
    }
    let name = rustls::pki_types::ServerName::try_from(host).map_err(|e| e.to_string())?;
    let tls = tokio_rustls::TlsConnector::from(goat2_pen_net::ws::default_tls())
        .connect(name, tcp)
        .await
        .map_err(|e| e.to_string())?;
    Ok(Box::new(tls))
}

/// One attempt: (status or error, whether it synced).
async fn attempt(
    r: &Revocations,
    u: &Url,
    bearer: &str,
    idle: Duration,
    mut on_synced: impl FnMut(),
) -> Result<u16, String> {
    let io = tokio::time::timeout(idle, connect(u))
        .await
        .map_err(|_| "connect timeout".to_owned())??;
    let (mut send, conn) = hyper::client::conn::http1::handshake(TokioIo::new(io))
        .await
        .map_err(|e| e.to_string())?;
    let driver = tokio::spawn(conn);
    let path = match u.query() {
        Some(q) => format!("{}?{q}", u.path()),
        None => u.path().to_owned(),
    };
    let mut req =
        hyper::Request::get(path).header(hyper::header::HOST, u.host_str().unwrap_or_default());
    if !bearer.is_empty() {
        req = req.header(REVOCATION_AUTH_HEADER, format!("Bearer {bearer}"));
    }
    let cursor = r.stream.cursor_header();
    if !cursor.is_empty() {
        req = req.header("Last-Event-ID", cursor);
    }
    let req = req.body(Empty::<Bytes>::new()).map_err(|e| e.to_string())?;
    let resp = tokio::time::timeout(idle, send.send_request(req))
        .await
        .map_err(|_| "timeout".to_owned())?
        .map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    if status != 200 {
        driver.abort();
        return Ok(status);
    }
    let mut body = resp.into_body();
    let mut buf: Vec<u8> = Vec::new();
    let mut c = Consumer::default();
    loop {
        let frame = match tokio::time::timeout(idle, body.frame()).await {
            Ok(Some(Ok(f))) => f,
            _ => break,
        };
        let Ok(data) = frame.into_data() else {
            continue;
        };
        buf.extend_from_slice(&data);
        while let Some(i) = buf.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = buf.drain(..=i).collect();
            match c.line(r, &String::from_utf8_lossy(&line)) {
                Step::Synced => on_synced(),
                Step::Stop => {
                    driver.abort();
                    return Ok(200);
                }
                Step::Continue => {}
            }
        }
        if buf.len() > STREAM_LINE_CAP {
            break;
        }
    }
    // A last line without its LF still counts, as Go's scanner returns it at EOF.
    if !buf.is_empty()
        && buf.len() <= STREAM_LINE_CAP
        && c.line(r, &String::from_utf8_lossy(&buf)) == Step::Synced
    {
        on_synced();
    }
    driver.abort();
    Ok(200)
}

/// `WatchRevocationStream`: watches `url` until `stop`, reconnecting with backoff (100 ms doubling to 5 s); a 401,
/// 403, 404 or 405 ends it with an error, as does an insecure URL. `on_synced` runs on each connection's first
/// `synced`.
pub async fn watch(
    r: Arc<Revocations>,
    url: &str,
    bearer: &str,
    idle: Duration,
    mut stop: StopSignal,
    on_synced: impl Fn() + Send,
) -> Result<(), StreamError> {
    let u = validate_url(url)?;
    let idle = if idle.is_zero() {
        DEFAULT_STREAM_IDLE
    } else {
        idle
    };
    r.stream.watched.store(true, Ordering::SeqCst);
    r.stream.synced.store(false, Ordering::SeqCst);
    let mut backoff = Duration::from_millis(100);
    let result = loop {
        let outcome = tokio::select! {
            o = attempt(&r, &u, bearer, idle, &on_synced) => o,
            _ = stop.stopped() => break Ok(()),
        };
        r.stream.synced.store(false, Ordering::SeqCst);
        match outcome {
            Ok(200) => backoff = Duration::from_millis(100),
            Ok(s @ (401 | 403 | 404 | 405)) => {
                break Err(StreamError::Permanent(url.to_owned(), s));
            }
            _ => {}
        }
        tokio::select! {
            () = tokio::time::sleep(backoff) => {}
            _ = stop.stopped() => break Ok(()),
        }
        backoff = (backoff * 2).min(Duration::from_secs(5));
    };
    r.stream.synced.store(false, Ordering::SeqCst);
    result
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use super::*;
    use crate::clients::lineage::OwnerLineageGuard;
    use crate::clients::ports::NoMemberSessions;
    use crate::clients::revocation::RevocationCache;

    fn revs(max: usize) -> Revocations {
        Revocations::new(
            RevocationCache::new(max, 0, Arc::new(SystemTime::now)),
            Arc::new(OwnerLineageGuard::new(Arc::new(SystemTime::now))),
            Arc::new(NoMemberSessions),
        )
    }

    #[test]
    fn urls_and_cursors() {
        assert!(validate_url("https://relay.example/v1/revocations").is_ok());
        assert!(validate_url("http://127.0.0.1:8080/x").is_ok());
        assert!(validate_url("http://[::1]/x").is_ok());
        assert!(validate_url("http://localhost/x").is_ok());
        assert!(validate_url("http://relay.example/x").is_err());
        assert!(validate_url("ws://127.0.0.1/x").is_err());
        assert_eq!(parse_cursor(" e1:42 "), ("e1".to_owned(), 42));
        assert_eq!(parse_cursor("7"), (String::new(), 7));
        assert_eq!(parse_cursor("e1:x"), (String::new(), 0));
        let s = StreamState::default();
        assert_eq!(s.cursor_header(), "");
        s.update_cursor("", 5, false);
        assert_eq!(s.cursor_header(), "5");
        s.update_cursor("", 3, false);
        assert_eq!(s.cursor_header(), "5", "an older id never moves it back");
        s.update_cursor("", 3, true);
        assert_eq!(s.cursor_header(), "3", "an authoritative marker resets it");
        s.update_cursor("e2", 1, false);
        assert_eq!(s.cursor_header(), "e2:1", "a new epoch resets it");
    }

    /// NDJSON and SSE frames: synced, events with SSE ids, keepalives, resync, and a full cache stopping unsynced.
    #[test]
    fn consumer_applies_frames() {
        let r = revs(1);
        let mut c = Consumer::default();
        assert_eq!(
            c.line(
                &r,
                "{\"type\":\"synced\",\"epoch\":\"e\",\"latestEventId\":3}"
            ),
            Step::Synced
        );
        assert!(r.stream.synced());
        assert_eq!(c.line(&r, ": comment"), Step::Continue);
        assert_eq!(c.line(&r, "id: e:4"), Step::Continue);
        assert_eq!(
            c.line(&r, "data: {\"jti\":\"a\",\"reason\":\"x\"}"),
            Step::Continue
        );
        assert!(r.cache.is_revoked("a", "", "", None));
        assert_eq!(r.stream.cursor(), ("e".to_owned(), 4));
        assert_eq!(c.line(&r, "{\"type\":\"keepalive\"}"), Step::Continue);
        assert_eq!(
            c.line(&r, "{\"jti\":\"b\",\"eventId\":5}"),
            Step::Stop,
            "full"
        );
        assert!(!r.stream.synced());
        assert_eq!(
            r.stream.cursor(),
            ("e".to_owned(), 4),
            "the cursor did not advance"
        );
        assert_eq!(
            c.line(&r, "{\"type\":\"resync\",\"epoch\":\"f\"}"),
            Step::Continue
        );
        assert_eq!(
            (r.stream.resyncs(), r.stream.cursor()),
            (1, ("f".to_owned(), 0))
        );
        assert_eq!(
            c.line(&r, "{\"type\":\"synced\"}"),
            Step::Continue,
            "only the first synced of a connection"
        );
    }
}
