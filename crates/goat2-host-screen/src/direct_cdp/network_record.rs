//! One tab's HTTP and WebSocket record (network, ws_frames, analyze, export_har) and its count of
//! open requests (networkIdle), fed by the tab session's `Network.*` events.
//!
//! Bounded and redacted when recorded: URLs keep no credentials, query values or fragment, only the
//! allowlisted header values are kept and every other header is a name, bodies are never read, and
//! WebSocket previews are cut and scrubbed. Values only the page knows (cookies, field values) are
//! masked when the record is read ([super::ops_network]).

use super::ops_logs::scrub_log_url;
use regex::Regex;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, VecDeque};
use std::sync::LazyLock;
use std::time::Duration;
use tokio::sync::oneshot;
use tokio::time::Instant;

/// Entries kept per tab and kind; older ones are dropped and counted.
pub(crate) const RING_LIMIT: usize = 200;
const MAX_TRACKED: usize = 512;
const MAX_SOCKETS: usize = 64;
/// Paused requests that may wait for their document at once.
pub(crate) const MAX_UNNAMED: usize = 128;
/// Frames whose navigations under way are followed, and navigations per frame.
const MAX_LEAVING_FRAMES: usize = 1024;
const MAX_LEAVING: usize = 8;
/// Characters of a WebSocket preview a reply shows.
pub(crate) const PREVIEW_CHARS: usize = 256;
/// Characters kept past the shown ones, so masking sees more than a reply shows.
const PREVIEW_LOOKAHEAD: usize = 256;
const MAX_HEADER_NAMES: usize = 32;
const MAX_HEADER_VALUE_CHARS: usize = 256;
const MAX_MIME_CHARS: usize = 128;
const MAX_ERROR_CHARS: usize = 200;
/// Cookie values remembered after they were replaced, so older entries that echo them stay masked.
/// Every reply is masked with each of them, so there are few.
const MAX_COOKIE_VALUES: usize = 128;
const MAX_COOKIE_BYTES: usize = 32 * 1024;
/// Shorter values are common words and flags, and longer ones are over the browser's own limit.
const COOKIE_VALUE_BYTES: std::ops::RangeInclusive<usize> = 6..=4_096;
/// How long no counted request may start, end or be open before the network is idle.
const QUIET_WINDOW: Duration = Duration::from_millis(500);
/// JSON payloads up to this size are parsed and redacted by key.
const MAX_PREVIEW_PARSE_BYTES: usize = 65_536;
const MAX_REDACT_DEPTH: usize = 32;
const REDACTED: &str = "[redacted]";

/// Headers whose values are shown; every other header is listed by name only.
const SAFE_HEADER_VALUES: &[&str] = &[
    "content-type",
    "content-length",
    "content-encoding",
    "cache-control",
    "access-control-allow-origin",
    "server",
];
const HTTP_METHODS: &[&str] = &[
    "GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS", "CONNECT", "TRACE",
];

const SENSITIVE_KEY: &str = r"[a-z0-9_.-]*(?:token|secret|passw(?:or)?d|auth|session|cookie|api[_-]?key|credential|otp|signature|sig|private)[a-z0-9_.-]*";

#[allow(clippy::expect_used)] // reason: the patterns are constants the tests compile
fn pattern(source: &str) -> Regex {
    Regex::new(source).expect("constant pattern")
}
static SENSITIVE_KEY_NAME: LazyLock<Regex> =
    LazyLock::new(|| pattern(&format!("(?i)^{SENSITIVE_KEY}$")));
/// A sensitive key in text that is not JSON: everything after the first one is dropped.
static SENSITIVE_MARKER: LazyLock<Regex> =
    LazyLock::new(|| pattern(&format!(r#"(?i)["']?\b{SENSITIVE_KEY}["']?\s*[:=]"#)));
static SENSITIVE_PAIR: LazyLock<Regex> =
    LazyLock::new(|| pattern(&format!(r#"(?i)(\b{SENSITIVE_KEY}=)[^&\s"']+"#)));
static BEARER: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)\b(Bearer|Basic)\s+[A-Za-z0-9._~+/-]+=*"));
static JWT: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"\beyJ[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}(?:\.[A-Za-z0-9_-]*)?"));

/// The tab facts an event is recorded against.
pub(crate) struct PageFacts<'a> {
    pub(crate) main_frame_id: &'a str,
    pub(crate) url: &'a str,
    /// Frames of other processes: their requests end on sessions of their own.
    pub(crate) frame_sessions: &'a HashMap<String, String>,
    /// An attached Chrome tab: its main frame's real id is not known.
    pub(crate) external: bool,
}

/// Header values fit to show, and the names of the others.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SafeHeaders {
    pub(crate) values: Vec<(String, String)>,
    pub(crate) names: Vec<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct HttpEntry {
    pub(crate) seq: u64,
    pub(crate) url: String,
    pub(crate) method: &'static str,
    pub(crate) resource_type: &'static str,
    /// Milliseconds since the Unix epoch.
    pub(crate) started_at: i64,
    pub(crate) status: Option<u64>,
    pub(crate) mime_type: Option<String>,
    pub(crate) from_cache: bool,
    pub(crate) failed: Option<String>,
    pub(crate) canceled: bool,
    pub(crate) duration_ms: Option<u64>,
    pub(crate) encoded_bytes: Option<u64>,
    pub(crate) request_headers: SafeHeaders,
    pub(crate) response_headers: Option<SafeHeaders>,
}

impl HttpEntry {
    pub(crate) fn is_failure(&self) -> bool {
        self.failed.is_some() || self.status.is_some_and(|s| s >= 400)
    }
}

/// The start of a text frame, longer than what a reply shows.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Preview {
    pub(crate) text: String,
    /// The payload went on after `text`.
    pub(crate) cut: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct WsEntry {
    pub(crate) seq: u64,
    pub(crate) url: String,
    pub(crate) kind: &'static str,
    pub(crate) at: i64,
    pub(crate) direction: Option<&'static str>,
    pub(crate) opcode: Option<u64>,
    pub(crate) size: Option<u64>,
    pub(crate) preview: Option<Preview>,
    pub(crate) status: Option<u64>,
    pub(crate) error: Option<String>,
}

struct Tracked {
    seq: u64,
    start_mono: Option<f64>,
    loader_id: String,
    frame_id: String,
    /// Whether a page of this computer made the request, None when its report does not tell.
    local: Option<bool>,
    /// The request a preflight is for, whose report tells who made both.
    cause: Option<String>,
    /// Counts for networkIdle.
    counted: bool,
}

/// One tab's record (no Debug: previews may hold page values until they are read).
#[derive(Default)]
pub(crate) struct NetworkRecorder {
    http: VecDeque<HttpEntry>,
    ws: VecDeque<WsEntry>,
    http_dropped: u64,
    ws_dropped: u64,
    last_seq: u64,
    tracked: HashMap<String, Tracked>,
    sockets: VecDeque<(String, String)>,
    last_activity: Option<Instant>,
    cookies: VecDeque<(String, String)>,
    /// When an attached Chrome tab's record began (epoch milliseconds); a headless tab's is complete.
    recorded_since: Option<i64>,
    /// Turn recording on at the next document (an attached Chrome tab the agent navigates).
    wanted: bool,
    /// Paused requests whose document is not named yet, by request id.
    unnamed: Vec<(String, oneshot::Sender<()>)>,
    /// By frame, the navigations under way, oldest first: the loader id, and whether it goes through the history.
    leaving: HashMap<String, Vec<(String, bool)>>,
    /// A navigation over the cap was not recorded: any frame may be on its way, for as long as the tab lives.
    leaving_overflow: bool,
}

fn text<'a>(value: &'a Value, pointer: &str) -> Option<&'a str> {
    value.pointer(pointer).and_then(Value::as_str)
}

/// A count CDP may write as an integer or as a floating point number.
fn count(value: &Value) -> Option<u64> {
    value
        .as_f64()
        .filter(|n| n.is_finite() && *n >= 0.0)
        .map(|n| n.round() as u64)
}

fn chars_prefix(text: &str, max: usize) -> &str {
    text.char_indices()
        .nth(max)
        .map_or(text, |(at, _)| &text[..at])
}

/// A URL fit to record: http and ws URLs scrubbed like a log URL (only the origin when it is too
/// long to scrub), any other scheme by its name alone. None when it does not parse.
pub(crate) fn recordable_url(raw: &str) -> Option<String> {
    let scheme: String = raw
        .split_once(':')
        .map(|(scheme, _)| scheme)
        .filter(|s| {
            s.starts_with(|c: char| c.is_ascii_alphabetic())
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
        })?
        .to_ascii_lowercase();
    if !matches!(scheme.as_str(), "http" | "https" | "ws" | "wss") {
        return Some(format!("{scheme}:"));
    }
    let clean = scrub_log_url(raw, None);
    if !clean.is_empty() {
        return Some(clean);
    }
    let parsed = url::Url::parse(raw).ok()?;
    let host = parsed.host_str()?;
    let port = parsed.port().map(|p| format!(":{p}")).unwrap_or_default();
    Some(format!("{scheme}://{host}{port}/\u{2026}"))
}

/// Allowlisted header values and the sorted, capped names of every other header. An allowlisted value
/// that is too long is listed by name: a cut value could end inside a secret.
fn safe_headers(raw: &Value) -> SafeHeaders {
    let mut out = SafeHeaders::default();
    for (key, value) in raw.as_object().into_iter().flatten() {
        let name = key.to_ascii_lowercase();
        let valid = (1..=64).contains(&name.len())
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+.^_`|~-".contains(&b));
        if !valid {
            continue;
        }
        match value.as_str() {
            Some(v)
                if SAFE_HEADER_VALUES.contains(&name.as_str())
                    && v.chars().count() <= MAX_HEADER_VALUE_CHARS =>
            {
                out.values
                    .push((name, crate::secrets::redact::redact_text(v)));
            }
            _ => out.names.push(name),
        }
    }
    out.values.sort();
    out.names.sort();
    out.names.dedup();
    out.names.truncate(MAX_HEADER_NAMES);
    out
}

fn resource_type(raw: Option<&str>) -> Option<&'static str> {
    Some(match raw? {
        "Document" => "document",
        "Stylesheet" => "stylesheet",
        "Image" => "image",
        "Media" => "media",
        "Font" => "font",
        "Script" => "script",
        "XHR" => "xhr",
        "Fetch" => "fetch",
        "EventSource" => "event_source",
        "WebSocket" => "websocket",
        "Manifest" => "manifest",
        "Ping" => "ping",
        "Preflight" => "preflight",
        _ => return None,
    })
}

fn redact_json_keys(value: &mut Value, depth: usize) {
    if depth > MAX_REDACT_DEPTH {
        *value = json!(REDACTED);
        return;
    }
    match value {
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| redact_json_keys(item, depth + 1)),
        Value::Object(map) => {
            for (key, item) in map.iter_mut() {
                if SENSITIVE_KEY_NAME.is_match(key) {
                    *item = json!(REDACTED);
                } else {
                    redact_json_keys(item, depth + 1);
                }
            }
        }
        _ => {}
    }
}

/// The start of a text payload, scrubbed: every value under a sensitive key of a JSON payload is
/// replaced at any depth, other text ends at its first sensitive key, then key=value pairs, bearer and
/// basic credentials, JWTs and the static secret rules are applied.
pub(crate) fn scrub_preview(payload: &str) -> Preview {
    let starts_json = payload.trim_start().starts_with(['{', '[']);
    let parsed = (starts_json && payload.len() <= MAX_PREVIEW_PARSE_BYTES)
        .then(|| serde_json::from_str::<Value>(payload).ok())
        .flatten();
    let max = PREVIEW_CHARS + PREVIEW_LOOKAHEAD;
    let (head, cut) = match parsed {
        Some(mut value) => {
            redact_json_keys(&mut value, 0);
            let whole = value.to_string();
            let head = chars_prefix(&whole, max);
            (head.to_owned(), head.len() < whole.len())
        }
        None => {
            let head = chars_prefix(payload, max);
            match SENSITIVE_MARKER.find(head) {
                Some(found) => (format!("{}{REDACTED}", &head[..found.end()]), false),
                None => (head.to_owned(), head.len() < payload.len()),
            }
        }
    };
    let out = SENSITIVE_PAIR.replace_all(&head, format!("${{1}}{REDACTED}"));
    let out = BEARER.replace_all(&out, format!("${{1}} {REDACTED}"));
    let out = JWT.replace_all(&out, REDACTED);
    Preview {
        text: crate::secrets::redact::redact_text(&out),
        cut,
    }
}

pub(crate) fn same_origin(a: &str, b: &str) -> bool {
    match (url::Url::parse(a), url::Url::parse(b)) {
        (Ok(a), Ok(b)) => a.origin().is_tuple() && a.origin() == b.origin(),
        _ => false,
    }
}

fn without_fragment(url: &str) -> &str {
    url.split('#').next().unwrap_or(url)
}

fn header_value<'a>(params: &'a Value, name: &str) -> Option<&'a str> {
    params
        .pointer("/request/headers")
        .and_then(Value::as_object)?
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .and_then(|(_, v)| v.as_str())
}

fn is_background_worker_or_prefetch(params: &Value) -> bool {
    if header_value(params, "service-worker").is_some() {
        return true;
    }
    if header_value(params, "sec-fetch-dest").is_some_and(|dest| {
        let dest = dest.trim();
        dest.eq_ignore_ascii_case("serviceworker")
            || dest.eq_ignore_ascii_case("sharedworker")
            || dest.eq_ignore_ascii_case("worker")
    }) {
        return true;
    }
    if header_value(params, "purpose").is_some_and(|p| p.trim().eq_ignore_ascii_case("prefetch")) {
        return true;
    }
    if header_value(params, "sec-purpose").is_some_and(|p| {
        let lower = p.to_ascii_lowercase();
        lower.contains("prefetch") || lower.contains("prerender")
    }) {
        return true;
    }
    false
}

/// Whether a request holds networkIdle back: a page load or data request of the main frame or a
/// same-origin child frame. Background workers, unrelated OOPIFs/cross-origin iframes, streams,
/// media, pings, preflights and speculative prefetches are excluded.
fn counts_for_idle(params: &Value, page: &PageFacts<'_>) -> bool {
    let Some(frame) =
        text(params, "/frameId").filter(|f| !f.is_empty() && !page.frame_sessions.contains_key(*f))
    else {
        return false;
    };
    let Some(url) = text(params, "/request/url")
        .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
    else {
        return false;
    };
    if matches!(
        text(params, "/type"),
        Some("EventSource" | "WebSocket" | "Media" | "Ping" | "Preflight" | "CSPViolationReport")
    ) {
        return false;
    }
    if is_background_worker_or_prefetch(params) {
        return false;
    }
    let main_frame = if page.external && page.main_frame_id == super::tab::UNRESOLVED_MAIN_FRAME {
        text(params, "/documentURL")
            .is_some_and(|d| without_fragment(d) == without_fragment(page.url))
    } else {
        frame == page.main_frame_id
    };
    if main_frame {
        return true;
    }
    let doc_ok = text(params, "/documentURL").is_none_or(|doc| {
        matches!(doc, "about:blank" | "about:srcdoc") || same_origin(doc, page.url)
    });
    doc_ok && same_origin(url, page.url)
}

/// Whether a request's report shows that a page of this computer made it. What is reported under its own address does
/// not: what the browser sends for a page (a prefetch, fetchLater), whose loader is the request itself, or a preflight.
/// Only a worker's script does, because only its own origin can load it.
fn reported_local(id: &str, params: &Value) -> Option<bool> {
    let tells = match text(params, "/loaderId").unwrap_or_default() {
        "" => text(params, "/type") == Some("Script"),
        loader => loader != id,
    };
    let document = text(params, "/documentURL").filter(|_| tells)?;
    Some(super::fetch_fence::is_explicit_loopback_http_url(document))
}

impl NetworkRecorder {
    pub(crate) fn http(&self) -> impl Iterator<Item = &HttpEntry> {
        self.http.iter()
    }

    pub(crate) fn ws(&self) -> impl Iterator<Item = &WsEntry> {
        self.ws.iter()
    }

    /// Entries that fell out of the HTTP and WebSocket rings.
    pub(crate) fn dropped(&self) -> (u64, u64) {
        (self.http_dropped, self.ws_dropped)
    }

    /// The newest recorded type of a URL (already scrubbed).
    pub(crate) fn mime_of(&self, scrubbed_url: &str) -> Option<&str> {
        self.http
            .iter()
            .rev()
            .find(|e| e.url == scrubbed_url)
            .and_then(|e| e.mime_type.as_deref())
    }

    /// Whether no counted request is open and none started or ended for the quiet window.
    pub(crate) fn is_quiet(&self, now: Instant) -> bool {
        !self.tracked.values().any(|t| t.counted)
            && self
                .last_activity
                .is_none_or(|at| now.saturating_duration_since(at) >= QUIET_WINDOW)
    }

    /// Restarts the quiet window (the agent acted, or the page moved).
    pub(crate) fn touch(&mut self, now: Instant) {
        self.last_activity = Some(now);
    }

    /// Every cookie the tab sent or received as (name, value), current or not.
    pub(crate) fn cookies(&self) -> impl Iterator<Item = &(String, String)> {
        self.cookies.iter()
    }

    pub(crate) fn recorded_since(&self) -> Option<i64> {
        self.recorded_since
    }

    /// The extension passes an attached Chrome tab's events on from now.
    pub(crate) fn recording_started(&mut self, at: i64, now: Instant) {
        if self.recorded_since.is_none() {
            self.recorded_since = Some(at);
            self.touch(now);
        }
    }

    pub(crate) fn want_at_next_document(&mut self) {
        self.wanted = true;
    }

    pub(crate) fn take_wanted(&mut self) -> bool {
        std::mem::take(&mut self.wanted)
    }

    /// The frame runs in a process of its own now, or is gone: the tab's session never hears how the
    /// requests it made here end.
    pub(crate) fn frame_left(&mut self, frame_id: &str) {
        for tracked in self.tracked.values_mut() {
            if tracked.frame_id == frame_id {
                tracked.counted = false;
            }
        }
    }

    /// The main frame shows a new document, or the session ended (None): requests of older documents
    /// stop counting (the browser may drop them without an event).
    pub(crate) fn document_changed(&mut self, loader_id: Option<&str>, now: Instant) {
        for tracked in self.tracked.values_mut() {
            if Some(tracked.loader_id.as_str()) != loader_id {
                tracked.counted = false;
            }
        }
        self.touch(now);
    }

    fn next_seq(&mut self) -> u64 {
        self.last_seq += 1;
        self.last_seq
    }

    fn entry_mut(&mut self, seq: u64) -> Option<&mut HttpEntry> {
        let at = self.http.binary_search_by_key(&seq, |e| e.seq).ok()?;
        self.http.get_mut(at)
    }

    /// Ends a request: its duration is set and it stops counting.
    fn finish(&mut self, id: &str, params: &Value, now: Instant) -> Option<&mut HttpEntry> {
        let tracked = self.tracked.remove(id)?;
        if tracked.counted {
            self.touch(now);
        }
        let ended = params.get("timestamp").and_then(Value::as_f64);
        let entry = self.entry_mut(tracked.seq)?;
        if let (Some(end), Some(start)) = (ended, tracked.start_mono) {
            entry.duration_ms = Some(((end - start) * 1000.0).round().max(0.0) as u64);
        }
        Some(entry)
    }

    /// The request whose report tells who made request `id`.
    fn told_by<'a>(&'a self, id: &'a str) -> &'a str {
        let cause = self.tracked.get(id).and_then(|t| t.cause.as_deref());
        cause.unwrap_or(id)
    }

    /// The frame and document (CDP loader id) of a request under way.
    pub(crate) fn document_of(&self, id: &str) -> Option<(&str, &str)> {
        let tracked = self.tracked.get(self.told_by(id))?;
        Some((&tracked.frame_id, &tracked.loader_id))
    }

    /// Resolves when the document of request `id` is named. None when too many wait already.
    pub(crate) fn named(&mut self, id: &str) -> Option<oneshot::Receiver<()>> {
        self.unnamed.retain(|(_, waiter)| !waiter.is_closed());
        if self.unnamed.len() >= MAX_UNNAMED {
            return None;
        }
        let (waiter, named) = oneshot::channel();
        self.unnamed.push((self.told_by(id).to_owned(), waiter));
        Some(named)
    }

    /// Whether a page of this computer made request `id`: None until the request is reported, Some(None) when its
    /// report does not tell.
    pub(crate) fn asked_by_local(&self, id: &str) -> Option<Option<bool>> {
        self.tracked.get(self.told_by(id)).map(|t| t.local)
    }

    /// The frame may show another document soon, whose requests can come before its commit is reported.
    pub(crate) fn frame_leaves(&mut self, frame_id: &str, loader_id: &str, history: bool) {
        let known = self.leaving.get(frame_id);
        if known.is_some_and(|w| w.iter().any(|(loader, _)| loader == loader_id)) {
            return;
        }
        let full = known.map_or(self.leaving.len() >= MAX_LEAVING_FRAMES, |w| {
            w.len() >= MAX_LEAVING
        });
        if full {
            self.leaving_overflow = true;
            return;
        }
        let under_way = self.leaving.entry(frame_id.to_owned()).or_default();
        under_way.push((loader_id.to_owned(), history));
    }

    /// The frame shows a new document: its navigation and those before it are over. A page restored from the history
    /// has a loader of its own, which its navigation did not name. A new page of the tab ends the frames of the old one.
    pub(crate) fn frame_shows(
        &mut self,
        frame_id: &str,
        loader_id: &str,
        restored: bool,
        page: bool,
    ) {
        self.leaving.retain(|frame, under_way| {
            if frame != frame_id {
                return restored || !page;
            }
            let over = under_way
                .iter()
                .position(|(loader, history)| loader == loader_id || (restored && *history));
            under_way.drain(..over.map_or(0, |at| at + 1));
            !under_way.is_empty()
        });
    }

    /// A navigation ended without a document (a download, no content, stopped).
    pub(crate) fn navigation_failed(&mut self, loader_id: &str) {
        self.leaving.retain(|_, under_way| {
            under_way.retain(|(loader, _)| loader != loader_id);
            !under_way.is_empty()
        });
    }

    /// The frame is gone.
    pub(crate) fn frame_gone(&mut self, frame_id: &str) {
        self.leaving.remove(frame_id);
    }

    /// Whether a navigation of the frame other than `own` is under way.
    pub(crate) fn is_leaving(&self, frame_id: &str, own: Option<&str>) -> bool {
        self.leaving_overflow
            || self
                .leaving
                .get(frame_id)
                .is_some_and(|w| w.iter().any(|(loader, _)| Some(loader.as_str()) != own))
    }

    fn track(&mut self, id: &str, tracked: Tracked) {
        if self.tracked.len() >= MAX_TRACKED
            && let Some(oldest) = self
                .tracked
                .iter()
                .min_by_key(|(_, t)| t.seq)
                .map(|(id, _)| id.clone())
        {
            self.tracked.remove(&oldest);
        }
        let cause = tracked.cause.clone();
        self.tracked.insert(id.to_owned(), tracked);
        // A preflight and the request it is for are reported in no fixed order.
        if let Some(cause) = cause.filter(|cause| !self.tracked.contains_key(cause)) {
            for (waiting, _) in self.unnamed.iter_mut().filter(|(w, _)| w == id) {
                waiting.clone_from(&cause);
            }
        }
        for (_, waiter) in self.unnamed.extract_if(.., |(waiting, _)| waiting == id) {
            let _ = waiter.send(());
        }
    }

    /// Records one Network event of the tab's own session. `at` is the wall clock in epoch
    /// milliseconds.
    pub(crate) fn record(
        &mut self,
        method: &str,
        params: &Value,
        page: &PageFacts<'_>,
        at: i64,
        now: Instant,
    ) {
        let Some(id) = text(params, "/requestId") else {
            return;
        };
        match method {
            "Network.requestWillBeSent" => self.request_started(id, params, page, at, now),
            "Network.responseReceived" => {
                let Some(seq) = self.tracked.get(id).map(|t| t.seq) else {
                    return;
                };
                let Some(entry) = self.entry_mut(seq) else {
                    return;
                };
                let response = &params["response"];
                entry.status = count(&response["status"]);
                entry.mime_type = response["mimeType"]
                    .as_str()
                    .filter(|m| !m.is_empty() && m.chars().count() <= MAX_MIME_CHARS)
                    .map(crate::secrets::redact::redact_text);
                entry.from_cache = response["fromDiskCache"] == json!(true)
                    || response["fromServiceWorker"] == json!(true);
                entry.response_headers = Some(safe_headers(&response["headers"]));
                if let Some(kind) = resource_type(text(params, "/type")) {
                    entry.resource_type = kind;
                }
            }
            "Network.loadingFinished" => {
                if let Some(entry) = self.finish(id, params, now) {
                    entry.encoded_bytes = count(&params["encodedDataLength"]);
                }
            }
            "Network.loadingFailed" => {
                let reason = text(params, "/errorText").unwrap_or("failed");
                let reason = chars_prefix(
                    &crate::secrets::redact::redact_text(reason),
                    MAX_ERROR_CHARS,
                )
                .to_owned();
                let canceled = params["canceled"] == json!(true);
                if let Some(entry) = self.finish(id, params, now) {
                    entry.failed = Some(reason);
                    entry.canceled = canceled;
                }
            }
            "Network.requestWillBeSentExtraInfo" => {
                for sent in params["associatedCookies"].as_array().into_iter().flatten() {
                    self.remember_cookie(
                        text(sent, "/cookie/name").unwrap_or_default(),
                        text(sent, "/cookie/value").unwrap_or_default(),
                    );
                }
            }
            "Network.responseReceivedExtraInfo" => {
                let headers = params["headers"].as_object();
                for (_, value) in headers
                    .into_iter()
                    .flatten()
                    .filter(|(name, _)| name.eq_ignore_ascii_case("set-cookie"))
                {
                    // One header line per cookie: name=value; attributes.
                    for line in value.as_str().unwrap_or_default().lines() {
                        let pair = line.split(';').next().unwrap_or_default();
                        let (name, value) = pair.split_once('=').unwrap_or_default();
                        self.remember_cookie(name.trim(), value.trim());
                    }
                }
            }
            _ => self.record_socket(method, id, params, at),
        }
    }

    fn remember_cookie(&mut self, name: &str, value: &str) {
        if !COOKIE_VALUE_BYTES.contains(&value.len())
            || self.cookies.iter().any(|(n, v)| n == name && v == value)
        {
            return;
        }
        self.cookies.push_back((name.to_owned(), value.to_owned()));
        let mut bytes: usize = self.cookies.iter().map(|(n, v)| n.len() + v.len()).sum();
        while bytes > MAX_COOKIE_BYTES || self.cookies.len() > MAX_COOKIE_VALUES {
            let oldest = self.cookies.pop_front();
            bytes -= oldest.map_or(bytes, |(n, v)| n.len() + v.len());
        }
    }

    fn request_started(
        &mut self,
        id: &str,
        params: &Value,
        page: &PageFacts<'_>,
        at: i64,
        now: Instant,
    ) {
        // A redirect reuses the request id: the hop before it ends here.
        if let Some(redirect) = params.get("redirectResponse").filter(|r| r.is_object())
            && let Some(previous) = self.finish(id, params, now)
        {
            previous.status = count(&redirect["status"]);
            previous.response_headers = Some(safe_headers(&redirect["headers"]));
        }
        let Some(url) = text(params, "/request/url").and_then(recordable_url) else {
            return;
        };
        let verb = text(params, "/request/method")
            .unwrap_or("GET")
            .to_ascii_uppercase();
        let seq = self.next_seq();
        self.http.push_back(HttpEntry {
            seq,
            url,
            method: HTTP_METHODS
                .iter()
                .find(|m| **m == verb)
                .copied()
                .unwrap_or("OTHER"),
            resource_type: resource_type(text(params, "/type")).unwrap_or("other"),
            started_at: at,
            status: None,
            mime_type: None,
            from_cache: false,
            failed: None,
            canceled: false,
            duration_ms: None,
            encoded_bytes: None,
            request_headers: safe_headers(&params["request"]["headers"]),
            response_headers: None,
        });
        if self.http.len() > RING_LIMIT {
            self.http.pop_front();
            self.http_dropped += 1;
        }
        let counted = counts_for_idle(params, page);
        if counted {
            self.touch(now);
        }
        self.track(
            id,
            Tracked {
                seq,
                start_mono: params.get("timestamp").and_then(Value::as_f64),
                loader_id: text(params, "/loaderId").unwrap_or_default().to_owned(),
                frame_id: text(params, "/frameId").unwrap_or_default().to_owned(),
                local: reported_local(id, params),
                cause: text(params, "/initiator/requestId")
                    .filter(|_| text(params, "/initiator/type") == Some("preflight"))
                    .map(str::to_owned),
                counted,
            },
        );
    }

    fn record_socket(&mut self, method: &str, id: &str, params: &Value, at: i64) {
        if method == "Network.webSocketCreated" {
            let Some(url) = text(params, "/url").and_then(recordable_url) else {
                return;
            };
            if self.sockets.len() >= MAX_SOCKETS {
                self.sockets.pop_front();
            }
            self.sockets.push_back((id.to_owned(), url));
        }
        let Some(at_socket) = self.sockets.iter().position(|(known, _)| known == id) else {
            return;
        };
        let mut entry = WsEntry {
            seq: 0,
            url: self.sockets[at_socket].1.clone(),
            kind: "open",
            at,
            direction: None,
            opcode: None,
            size: None,
            preview: None,
            status: None,
            error: None,
        };
        match method {
            "Network.webSocketCreated" => {}
            "Network.webSocketHandshakeResponseReceived" => {
                entry.kind = "handshake";
                entry.status = params.pointer("/response/status").and_then(count);
            }
            "Network.webSocketFrameSent" | "Network.webSocketFrameReceived" => {
                entry.kind = "frame";
                entry.direction = Some(if method == "Network.webSocketFrameSent" {
                    "sent"
                } else {
                    "received"
                });
                let payload = text(params, "/response/payloadData").unwrap_or_default();
                entry.opcode = params.pointer("/response/opcode").and_then(count);
                let is_text = entry.opcode == Some(1);
                // Binary payloads arrive in base64.
                entry.size = Some(if is_text {
                    payload.len() as u64
                } else {
                    payload.len() as u64 * 3 / 4
                });
                entry.preview = (is_text && !payload.is_empty()).then(|| scrub_preview(payload));
            }
            "Network.webSocketFrameError" => {
                entry.kind = "error";
                let message = text(params, "/errorMessage").unwrap_or("error");
                entry.error = Some(
                    chars_prefix(
                        &crate::secrets::redact::redact_text(message),
                        MAX_ERROR_CHARS,
                    )
                    .to_owned(),
                );
            }
            "Network.webSocketClosed" => {
                entry.kind = "closed";
                self.sockets.remove(at_socket);
            }
            _ => return,
        }
        entry.seq = self.next_seq();
        self.ws.push_back(entry);
        if self.ws.len() > RING_LIMIT {
            self.ws.pop_front();
            self.ws_dropped += 1;
        }
    }
}

impl SafeHeaders {
    /// `{values, names}` with every value passed through `mask`.
    pub(crate) fn to_json(&self, mask: &dyn Fn(&str) -> String) -> Value {
        let values: Map<String, Value> = self
            .values
            .iter()
            .map(|(name, value)| (name.clone(), json!(mask(value))))
            .collect();
        json!({"values": values, "names": self.names})
    }
}

#[cfg(test)]
#[path = "network_record_tests.rs"]
mod tests;
