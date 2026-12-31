//! logs: a headless tab's console messages, uncaught exceptions and failed requests
//! (the retired Node helper's tabHandle.ts wireManagedTabPageEvents, observation.ts finalizeLogs).
//!
//! Entries are recorded raw from the tab session's Runtime and Network events into a bounded ring
//! and redacted when read: URLs keep only their query keys, data URLs lose their payload, the
//! static secret rules run, and every value the masking knows for the tab (cookies and sensitive
//! field values) is masked too, which the helper does not do (it applies the static rules only).
//! A read that cannot learn those values is refused.

use super::dynamic_secrets::DynamicSecretRedactor;
use super::outcome::{fits_value_budget, ok_value, refused};
use super::tab::TabHandle;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap, VecDeque};

#[path = "ops_logs_browser.rs"]
mod browser_messages;
pub(crate) use browser_messages::record as record_browser_message;
#[path = "ops_logs_console.rs"]
mod console;
use console::Unjudged;
pub(crate) use console::{
    Covered, HISTORY_SCRIPT, enable as enable_console, enable_if_wanted, is_available, is_off,
    leave_site, read_history, unjudged, withhold_orphan,
};

/// Entries kept per tab (observation.ts LOG_BUFFER_LIMIT); older ones are dropped and counted.
pub(crate) const LOG_BUFFER_LIMIT: usize = 600;
const MAX_ENTRIES: usize = 100;
const MAX_TEXT_UNITS: usize = 24_000;
const MAX_ENTRY_UNITS: usize = 2048;
const MAX_URL_UNITS: usize = 2048;
/// In-flight requests remembered for their method and URL (a failure event carries neither).
const MAX_TRACKED_REQUESTS: usize = 1024;
const TRUNCATION_MARKER: &str = "…[truncated]";
const HTTP_METHODS: &[&str] = &[
    "GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS", "CONNECT", "TRACE",
];
/// The largest integer JavaScript represents exactly (`since` is a safe integer).
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;
/// Bytes of one entry's text kept (the answer shows at most 2048 UTF-16 units of it), so a page
/// logging huge strings cannot grow host memory past about 600 x 16 KiB per tab.
const MAX_STORED_TEXT_BYTES: usize = 16 * 1024;
const MAX_STORED_URL_BYTES: usize = 8 * 1024;
/// How long one background secret sweep may take.
const SWEEP_BUDGET: std::time::Duration = std::time::Duration::from_secs(2);

fn capped(mut text: String, max: usize) -> String {
    if text.len() > max {
        let mut cut = max;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
        text.shrink_to_fit();
    }
    text
}

#[derive(Clone)]
struct NetworkInfo {
    method: String,
    status: Option<u64>,
    url: String,
}

#[derive(Clone)]
struct LogEntry {
    seq: u64,
    timestamp: u64,
    kind: &'static str,
    text: String,
    network: Option<NetworkInfo>,
    /// The child frame whose field values must be known to mask it (None: the tab's own).
    child: Option<String>,
    /// Set until a read has found whose request this is.
    unjudged: Option<Unjudged>,
    /// Set on a message from before the console was on, until a read has settled whether it can be masked.
    replayed: Option<Replayed>,
}

#[derive(Clone)]
struct Replayed {
    logged_at: f64,
    /// The document (CDP loader id) shown when it arrived.
    document: Option<String>,
}

/// Where a Runtime or Network event came from.
#[derive(Default)]
pub(crate) struct LogOrigin<'a> {
    pub(crate) session: &'a str,
    pub(crate) of_child_session: bool,
    /// The child frame it belongs to; the end of a request keeps the one of its start.
    pub(crate) child: Option<&'a str>,
    pub(crate) unjudged: Option<Unjudged>,
    pub(crate) document: Option<String>,
}

/// Whose request it is, as told by its start.
#[derive(Clone, Default)]
struct RequestOwner {
    child: Option<String>,
    unjudged: Option<Unjudged>,
}

/// One tab's recorded log entries (no Debug: entries may hold page secrets until read).
#[derive(Default)]
pub(crate) struct LogBuffer {
    entries: VecDeque<LogEntry>,
    last_seq: u64,
    dropped: u64,
    requests: TrackedRequests,
    console: console::Console,
}

/// The method, URL and child frame of requests in flight by request id, at most [MAX_TRACKED_REQUESTS]: a new one
/// past the cap drops the one tracked longest.
#[derive(Default)]
struct TrackedRequests {
    by_id: HashMap<String, (u64, String, String, RequestOwner)>,
    order: BTreeMap<u64, String>,
    next: u64,
}

impl TrackedRequests {
    fn insert(&mut self, id: &str, method: &str, url: &str, owner: RequestOwner) {
        self.remove(id);
        while self.by_id.len() >= MAX_TRACKED_REQUESTS {
            let Some((_, oldest)) = self.order.pop_first() else {
                break;
            };
            self.by_id.remove(&oldest);
        }
        self.order.insert(self.next, id.to_owned());
        self.by_id.insert(
            id.to_owned(),
            (self.next, method.to_owned(), url.to_owned(), owner),
        );
        self.next += 1;
    }

    fn get(&self, id: &str) -> Option<(&str, &str)> {
        self.by_id
            .get(id)
            .map(|(_, method, url, _)| (method.as_str(), url.as_str()))
    }

    fn remove(&mut self, id: &str) -> Option<(String, String, RequestOwner)> {
        let (at, method, url, owner) = self.by_id.remove(id)?;
        self.order.remove(&at);
        Some((method, url, owner))
    }
}

impl LogBuffer {
    /// A child frame was removed.
    pub(crate) fn frame_left(&mut self, frame: &str) {
        self.console.frame_left(frame);
    }

    /// Console errors and uncaught exceptions among the entries kept.
    pub(crate) fn error_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| matches!(e.kind, "console.error" | "exception"))
            .count()
    }

    fn push(
        &mut self,
        owner: RequestOwner,
        kind: &'static str,
        text: String,
        network: Option<NetworkInfo>,
        logged: Option<(f64, Option<Replayed>)>,
    ) {
        self.last_seq += 1;
        let text = capped(text, MAX_STORED_TEXT_BYTES);
        let network = network.map(|mut n| {
            n.url = capped(n.url, MAX_STORED_URL_BYTES);
            n
        });
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        // A replayed message is older than its arrival.
        let (timestamp, replayed) = match logged {
            Some((at, replayed)) if at > 0.0 => ((at.ceil() as u64).min(timestamp), replayed),
            _ => (timestamp, None),
        };
        self.entries.push_back(LogEntry {
            seq: self.last_seq,
            timestamp,
            kind,
            text,
            network,
            child: owner.child,
            unjudged: owner.unjudged,
            replayed,
        });
        if self.entries.len() > LOG_BUFFER_LIMIT {
            self.entries.pop_front();
            self.dropped += 1;
        }
    }

    /// The child frame and text of every entry.
    #[cfg(test)]
    pub(crate) fn texts_by_child(&self) -> Vec<(Option<String>, String)> {
        let entries = self.entries.iter();
        entries.map(|e| (e.child.clone(), e.text.clone())).collect()
    }

    /// Records one Runtime or Network event of the tab's own session.
    #[cfg(test)]
    pub(crate) fn record(&mut self, method: &str, params: &Value) {
        self.record_from(&LogOrigin::default(), method, params);
    }

    /// Records one Runtime or Network event.
    pub(crate) fn record_from(&mut self, from: &LogOrigin<'_>, method: &str, params: &Value) {
        // Request ids are only unique within one session.
        let request_key = |id: &str| match from.of_child_session {
            true => format!("{}:{id}", from.session),
            false => id.to_owned(),
        };
        let owner = RequestOwner {
            child: from.child.map(str::to_owned),
            unjudged: from.unjudged.clone(),
        };
        // The page's time of a console message, or None when the ring already holds it.
        let logged = if method.starts_with("Runtime.") {
            let at = params["timestamp"].as_f64().unwrap_or(0.0);
            let Some(replayed) = self.console.admit(from.session, from.child, at) else {
                return;
            };
            let document = from.document.clone();
            let replayed = replayed.then_some(Replayed {
                logged_at: at,
                document,
            });
            Some((at, replayed))
        } else {
            None
        };
        let text_at = |pointer: &str| params.pointer(pointer).and_then(Value::as_str);
        match method {
            "Runtime.consoleAPICalled" => {
                let kind = match text_at("/type") {
                    Some("warning" | "warn") => "console.warn",
                    Some("error" | "assert") => "console.error",
                    Some("info") => "console.info",
                    Some("debug" | "trace") => "console.debug",
                    _ => "console.log",
                };
                let args = params["args"].as_array().map(Vec::as_slice).unwrap_or(&[]);
                let text = args
                    .iter()
                    .map(remote_object_text)
                    .collect::<Vec<_>>()
                    .join(" ");
                self.push(owner, kind, text, None, logged);
            }
            "Runtime.exceptionThrown" => {
                let details = &params["exceptionDetails"];
                self.push(owner, "exception", exception_message(details), None, logged);
            }
            "Network.requestWillBeSent" => {
                if let (Some(id), Some(method), Some(url)) = (
                    text_at("/requestId"),
                    text_at("/request/method"),
                    text_at("/request/url"),
                ) {
                    self.requests.insert(&request_key(id), method, url, owner);
                }
            }
            "Network.responseReceived" => {
                let status = params.pointer("/response/status").and_then(Value::as_f64);
                if let (Some(id), Some(status)) = (text_at("/requestId"), status)
                    && status >= 400.0
                {
                    let url = text_at("/response/url").map(str::to_owned);
                    let method = self
                        .requests
                        .get(&request_key(id))
                        .map(|(m, _)| m.to_owned());
                    let status = status as u64;
                    let url = url.or_else(|| {
                        self.requests
                            .get(&request_key(id))
                            .map(|(_, u)| u.to_owned())
                    });
                    self.push(
                        owner,
                        "network_failed",
                        format!("HTTP {status}"),
                        Some(NetworkInfo {
                            method: method.unwrap_or_default(),
                            status: Some(status),
                            url: url.unwrap_or_default(),
                        }),
                        None,
                    );
                }
            }
            "Network.loadingFailed" => {
                if let Some(id) = text_at("/requestId")
                    && let Some((method, url, owner)) = self.requests.remove(&request_key(id))
                    // The page gave the request up itself (a navigation, an aborted fetch).
                    && params["canceled"] != Value::Bool(true)
                {
                    let reason = text_at("/errorText").unwrap_or("request_failed").to_owned();
                    self.push(
                        owner,
                        "network_failed",
                        reason,
                        Some(NetworkInfo {
                            method,
                            status: None,
                            url,
                        }),
                        None,
                    );
                }
            }
            "Network.loadingFinished" => {
                if let Some(id) = text_at("/requestId") {
                    self.requests.remove(&request_key(id));
                }
            }
            _ => {}
        }
    }
}

/// The text of one console argument, as Playwright's ConsoleMessage.text() shows it.
fn remote_object_text(arg: &Value) -> String {
    match arg.get("value") {
        Some(Value::String(s)) => return s.clone(),
        Some(Value::Null) if arg["subtype"] == "null" => return "null".to_owned(),
        Some(value) if !value.is_null() => return value.to_string(),
        _ => {}
    }
    if arg["type"] == "undefined" {
        return "undefined".to_owned();
    }
    ["unserializableValue", "description", "className", "type"]
        .iter()
        .find_map(|key| arg.get(*key).and_then(Value::as_str))
        .unwrap_or("")
        .to_owned()
}

/// An uncaught exception's message (the Error message, without its class name or stack).
fn exception_message(details: &Value) -> String {
    let exception = &details["exception"];
    if let Some(Value::String(thrown)) = exception.get("value") {
        return thrown.clone();
    }
    if let Some(description) = exception["description"].as_str() {
        let first = description.lines().next().unwrap_or("");
        let class = exception["className"].as_str().unwrap_or("");
        return first
            .strip_prefix(class)
            .and_then(|rest| rest.strip_prefix(": "))
            .unwrap_or(first)
            .to_owned();
    }
    details["text"].as_str().unwrap_or("").to_owned()
}

/// Sweeps the tab's sensitive field values in the background after the page logged something, so
/// a value it logs and clears afterwards is still masked when logs are read (ops.rs field_secrets
/// remembers what it sees). Sweeps on one tab coalesce.
pub(crate) fn sweep_after_log(browser: &std::sync::Arc<super::browser::Browser>, tab_id: &str) {
    let start = browser
        .with_tab(tab_id, |t| {
            if t.sweep.0 {
                t.sweep.1 = true;
                None
            } else {
                t.sweep = (true, false);
                Some((t.session_id.clone(), t.external_tab_id))
            }
        })
        .flatten();
    let Some((session_id, external_tab_id)) = start else {
        return;
    };
    let browser = browser.clone();
    let tab_id = tab_id.to_owned();
    tokio::spawn(async move {
        loop {
            let handle = TabHandle {
                browser: browser.clone(),
                tab_id: tab_id.clone(),
                session_id: session_id.clone(),
                external_tab_id,
                request_id: String::new(),
                deadline: tokio::time::Instant::now() + SWEEP_BUDGET,
                frame: None,
            };
            let _ = super::ops::field_secrets(&handle).await;
            let again = browser.with_tab(&tab_id, |t| {
                if t.sweep.1 {
                    t.sweep.1 = false;
                    true
                } else {
                    t.sweep.0 = false;
                    false
                }
            });
            if again != Some(true) {
                break;
            }
        }
    });
}

/// Serves logs.
pub(crate) async fn run(handle: &TabHandle, request: &Map<String, Value>) -> Value {
    let safe = |value: &Value| value.as_u64().filter(|n| *n <= MAX_SAFE_INTEGER);
    let since = match request.get("since") {
        None => 0,
        Some(value) => match safe(value) {
            Some(n) => n,
            None => return refused("params_not_allowed"),
        },
    };
    let since_time = match request.get("sinceTimestampMs") {
        None | Some(Value::Null) => 0,
        Some(value) => match safe(value) {
            Some(n) => n,
            None => return refused("params_not_allowed"),
        },
    };
    console::enable(handle).await;
    let Some(mut secrets) = super::ops::known_secrets(handle).await else {
        return refused("redaction_refused");
    };
    let covered = console::read_history(handle).await;
    console::judge_requests(handle);
    // A child frame's lines are only shown when its own field values are known too.
    let has_child_entries = handle.with_tab(|t| t.logs.entries.iter().any(|e| e.child.is_some()));
    let swept = if has_child_entries == Some(true) {
        super::oopif::sweep_secrets(handle).await
    } else {
        HashMap::new()
    };
    console::settle_replayed(handle, covered.as_ref(), &swept);
    // Values the page held earlier (and may have cleared since) stay masked in what it logged then.
    let Some(seen) = super::ops::seen_secrets(handle) else {
        return refused("redaction_refused");
    };
    secrets.sensitive_values.extend(seen);
    let held = handle.with_tab(|t| t.logs.console.secrets().map(<[String]>::to_vec));
    let Some(held) = held.flatten() else {
        return refused("redaction_refused");
    };
    secrets.sensitive_values.extend(held);
    let redactor = DynamicSecretRedactor::new(&secrets);
    let Some((mut entries, dropped, tab_ref)) = handle.with_tab(|t| {
        let kept: Vec<LogEntry> = t
            .logs
            .entries
            .iter()
            // One that arrived after the settling above waits for the next read.
            .filter(|e| e.unjudged.is_none() && e.replayed.is_none())
            .filter(|e| {
                e.child
                    .as_ref()
                    .is_none_or(|child| swept.contains_key(child))
            })
            .cloned()
            .collect();
        let withheld = (t.logs.entries.len() - kept.len()) as u64;
        (kept, t.logs.dropped + withheld, t.tab_ref())
    }) else {
        return refused("tab_closed");
    };
    entries.retain(|e| e.timestamp >= since_time);
    let mut logs = finalize(&entries, dropped, since, tab_ref, redactor.as_ref());
    if !console::is_available(handle) {
        logs["consoleUnavailable"] = Value::Bool(true);
    }
    if !fits_value_budget(&logs) {
        return refused("unavailable");
    }
    let truncated = logs["truncated"] == Value::Bool(true);
    ok_value(logs, truncated)
}

struct Budget {
    remaining: usize,
    cut: bool,
}

/// The finalized logs of `buffer` after `since`, without dynamic secrets (tests).
#[cfg(test)]
pub(crate) fn finalize_buffer(buffer: &LogBuffer, since: u64) -> Value {
    let entries: Vec<LogEntry> = buffer.entries.iter().cloned().collect();
    finalize(&entries, buffer.dropped, since, json!({"tabId": "t"}), None)
}

/// Cuts `text` to `max_slot` UTF-16 units, then to what is left of the budget (clampText).
fn clamp_text(text: String, max_slot: usize, budget: &mut Budget) -> String {
    let mut out = text;
    if out.encode_utf16().count() > max_slot {
        out = format!("{}{TRUNCATION_MARKER}", utf16_prefix(&out, max_slot));
        budget.cut = true;
    }
    let units = out.encode_utf16().count();
    if units > budget.remaining {
        if budget.remaining == 0 {
            budget.cut = true;
            return String::new();
        }
        out = format!(
            "{}{TRUNCATION_MARKER}",
            utf16_prefix(&out, budget.remaining)
        );
        budget.cut = true;
        budget.remaining = 0;
    } else {
        budget.remaining -= units;
    }
    out
}

fn utf16_prefix(text: &str, max: usize) -> &str {
    let mut units = 0;
    for (at, c) in text.char_indices() {
        units += c.len_utf16();
        if units > max {
            return &text[..at];
        }
    }
    text
}

fn finalize(
    entries: &[LogEntry],
    dropped: u64,
    since: u64,
    tab_ref: Value,
    redactor: Option<&DynamicSecretRedactor>,
) -> Value {
    let skip = entries.len().saturating_sub(LOG_BUFFER_LIMIT);
    let buffer = &entries[skip..];
    let mut fresh: Vec<&LogEntry> = buffer.iter().filter(|e| e.seq > since).collect();
    fresh.sort_by_key(|e| e.seq);
    let picked = &fresh[..fresh.len().min(MAX_ENTRIES)];
    let mut omitted = fresh.len() - picked.len();
    let mut budget = Budget {
        remaining: MAX_TEXT_UNITS,
        cut: false,
    };
    let mut kept = Vec::new();
    let mut last = None;
    for entry in picked {
        if budget.remaining == 0 {
            omitted += 1;
            budget.cut = true;
            continue;
        }
        let text = clamp_text(
            scrub_text(&entry.text, redactor),
            MAX_ENTRY_UNITS,
            &mut budget,
        );
        let mut out = json!({"seq": entry.seq, "timestamp": entry.timestamp, "kind": entry.kind, "text": text});
        if let Some(network) = &entry.network {
            let upper = network.method.to_uppercase();
            let method = if HTTP_METHODS.contains(&upper.as_str()) {
                upper
            } else {
                "OTHER".to_owned()
            };
            let url = clamp_text(
                scrub_log_url(&network.url, redactor),
                MAX_URL_UNITS,
                &mut budget,
            );
            let mut net = json!({"method": method, "url": url});
            if let Some(status) = network.status {
                net["status"] = json!(status);
            }
            out["network"] = net;
        }
        last = Some(entry.seq);
        kept.push(out);
    }
    json!({
        "version": 1,
        "ref": tab_ref,
        "entries": kept,
        "next": last.unwrap_or(since),
        "truncated": budget.cut || omitted > 0,
        "dropped": dropped + skip as u64,
        "omitted": omitted,
    })
}

/// The static secret rules, then the tab's known values.
fn redact_tokens(text: &str, redactor: Option<&DynamicSecretRedactor>) -> String {
    super::redact::redact_layers(text, redactor, &|text| {
        crate::secrets::redact::redact_text(&strip_data_urls(text))
    })
}

/// A log URL without credentials, query values or fragment; empty when it does not parse or is
/// longer than the URL slot (observation.ts scrubLogUrl).
pub(crate) fn scrub_log_url(raw: &str, redactor: Option<&DynamicSecretRedactor>) -> String {
    if raw.encode_utf16().count() > MAX_URL_UNITS {
        return String::new();
    }
    let Ok(mut parsed) = url::Url::parse(raw) else {
        return String::new();
    };
    let _ = parsed.set_username("");
    let _ = parsed.set_password(None);
    parsed.set_fragment(None);
    let keys: Vec<String> = parsed.query_pairs().map(|(k, _)| k.into_owned()).collect();
    parsed.set_query(None);
    let mut out = parsed.to_string();
    if !keys.is_empty() {
        let query: Vec<String> = keys
            .iter()
            .map(|k| {
                let encoded: String = url::form_urlencoded::byte_serialize(k.as_bytes()).collect();
                format!("{}=", encoded.replace('+', "%20"))
            })
            .collect();
        out = format!("{out}?{}", query.join("&"));
    }
    redact_tokens(&out, redactor)
}

fn is_scheme_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-')
}

fn ends_url(c: char) -> bool {
    c.is_whitespace() || matches!(c, '(' | ')' | '<' | '>' | '"' | '\'' | '\u{60}')
}

/// Every `scheme://...` in `text` scrubbed like a log URL (a trailing `:line[:col]` kept), then
/// the secret rules over the whole text (observation.ts scrubUrlsInText).
pub(crate) fn scrub_text(text: &str, redactor: Option<&DynamicSecretRedactor>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(sep) = rest.find("://") {
        // The scheme: letters, digits, + . - back to a non-scheme char, starting with a letter.
        let mut start = sep;
        for (i, c) in rest[..sep].char_indices().rev() {
            if is_scheme_char(c) {
                start = i;
            } else {
                break;
            }
        }
        while start < sep && !rest[start..].starts_with(|c: char| c.is_ascii_alphabetic()) {
            start += rest[start..].chars().next().map_or(1, char::len_utf8);
        }
        let boundary_ok = start == 0
            || !rest[..start]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric() || c == '_');
        if start == sep || !boundary_ok {
            out.push_str(&rest[..sep + 3]);
            rest = &rest[sep + 3..];
            continue;
        }
        let end = rest[sep + 3..]
            .find(ends_url)
            .map_or(rest.len(), |i| sep + 3 + i);
        if end == sep + 3 {
            out.push_str(&rest[..end]);
            rest = &rest[end..];
            continue;
        }
        let found = &rest[start..end];
        let location = line_col_suffix(found);
        let location = if !location.is_empty()
            && !found[..found.len() - location.len()].contains(['?', '#'])
        {
            location
        } else {
            ""
        };
        let base = &found[..found.len() - location.len()];
        let clean = scrub_log_url(base, None);
        out.push_str(&rest[..start]);
        out.push_str(if clean.is_empty() { "[url]" } else { &clean });
        out.push_str(location);
        rest = &rest[end..];
    }
    out.push_str(rest);
    redact_tokens(&out, redactor)
}

/// A trailing `:<digits>` or `:<digits>:<digits>` (LINE_COL_RE).
fn line_col_suffix(s: &str) -> &str {
    let mut at = s.len();
    for _ in 0..2 {
        let head = &s[..at];
        let digits = head.len() - head.trim_end_matches(|c: char| c.is_ascii_digit()).len();
        if digits == 0 || !head[..head.len() - digits].ends_with(':') {
            break;
        }
        at = head.len() - digits - 1;
    }
    &s[at..]
}

/// `data:<mime>,…` for every data URL (observation.ts stripDataUrls).
fn strip_data_urls(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while let Some(found) = lower[at..].find("data:") {
        let start = at + found;
        out.push_str(&text[at..start]);
        let body = &text[start + 5..];
        let end = body
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | ')'))
            .unwrap_or(body.len());
        let token = &body[..end];
        let is_mime_char = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | '+' | '-');
        let mime = token
            .split_once('/')
            .filter(|(kind, sub)| {
                !kind.is_empty() && kind.chars().all(is_mime_char) && sub.starts_with(is_mime_char)
            })
            .map(|(kind, sub)| {
                let sub_len = sub.find(|c: char| !is_mime_char(c)).unwrap_or(sub.len());
                format!("{kind}/{}", &sub[..sub_len])
            })
            .unwrap_or_default();
        out.push_str(&format!("data:{mime},…"));
        at = start + 5 + end;
    }
    out.push_str(&text[at..]);
    out
}

#[cfg(test)]
#[path = "ops_logs_console_tests.rs"]
mod console_tests;
