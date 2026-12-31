//! network, ws_frames, analyze and export_har: reads of a tab's redacted record
//! ([super::network_record]).
//!
//! Every string that came from the page or a server is masked again with the values the tab holds now
//! or held before. A read that cannot learn those values is refused, and filters see only masked URLs,
//! so a filter never tells whether a hidden value is there.

use super::browser::Browser;
use super::dynamic_secrets::{DynamicSecretRedactor, DynamicSecrets, forms};
use super::network_record::{HttpEntry, PREVIEW_CHARS, Preview, SafeHeaders, WsEntry};
use super::outcome::{fits_value_budget, ok_value, refused};
use super::scripts::SITE_PROBE_FN;
use super::tab::TabHandle;
use super::transport::CdpTarget;
use goat2_contracts::screen_relay::{
    ScreenTabHarQuery, ScreenTabNetworkQuery, ScreenTabWsDirection, ScreenTabWsQuery,
};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;

const DEFAULT_LIMIT: usize = 50;
const MAX_LIMIT: usize = 200;
const MAX_HOSTS: usize = 20;
const MAX_PATHS_PER_HOST: usize = 20;
const MAX_FAILURE_SAMPLES: usize = 10;
const MAX_QUERY_NAMES: usize = 64;
const MAX_TITLE_CHARS: usize = 256;
/// The shortest beginning of a known value that is masked at the end of a cut text.
const MIN_CUT_CHARS: usize = 4;
const HAR_REDACTED: &str = "[redacted]";

/// How long a read lets an attached Chrome tab take to turn its network events on (a busy page is slow).
pub(crate) const RECORD_BUDGET: Duration = Duration::from_secs(5);

/// An attached Chrome tab passes its network events on only after this, and only until its debugger
/// detaches, so every read and every networkIdle wait asks again. A headless tab always records.
pub(crate) async fn ensure_recording(handle: &TabHandle, budget: Duration) -> Result<(), Value> {
    let Some(external) = handle.external_tab_id else {
        return Ok(());
    };
    let until = (Instant::now() + budget).min(handle.deadline);
    match start_recording(&handle.browser, &handle.tab_id, external, until).await {
        true => Ok(()),
        false => Err(refused("unavailable")),
    }
}

async fn start_recording(browser: &Browser, tab_id: &str, external: i64, until: Instant) -> bool {
    // No response body is ever buffered.
    let buffers = json!({"maxTotalBufferSize": 0, "maxResourceBufferSize": 0});
    let page = CdpTarget::chrome_tab(external, None);
    let started = browser
        .call_target(&page, "Network.enable", buffers, until)
        .await
        .is_ok();
    if started {
        let at = chrono::Utc::now().timestamp_millis();
        browser.with_tab(tab_id, |t| t.network.recording_started(at, Instant::now()));
    }
    started
}

/// The same for a caller that cannot wait: the page the agent navigated to has just been committed.
pub(crate) fn record_soon(browser: &Arc<Browser>, tab_id: &str, external: i64) {
    let (browser, tab_id) = (browser.clone(), tab_id.to_owned());
    tokio::spawn(async move {
        start_recording(&browser, &tab_id, external, Instant::now() + RECORD_BUDGET).await
    });
}

/// Masks reply text with every value the tab holds now (cookies and sensitive fields) or held before.
pub(crate) struct ReplyMask {
    redactor: Option<DynamicSecretRedactor>,
    /// Every spelling of every value, for texts that were cut.
    spellings: Vec<String>,
}

impl ReplyMask {
    /// None when those values cannot be read completely: the caller refuses.
    pub(crate) async fn read(handle: &TabHandle) -> Option<Self> {
        let mut secrets = super::ops::known_and_seen_secrets(handle).await?;
        // A cookie may have been replaced since an entry that echoes it was recorded.
        secrets
            .cookies
            .extend(handle.with_tab(|t| t.network.cookies().cloned().collect::<Vec<_>>())?);
        Some(Self::new(&secrets))
    }

    pub(crate) fn new(secrets: &DynamicSecrets) -> Self {
        let mut spellings: Vec<String> = secrets
            .secret_values()
            .iter()
            .filter(|v| v.trim().chars().count() >= MIN_CUT_CHARS)
            .flat_map(|v| forms(v))
            .collect();
        spellings.sort();
        spellings.dedup();
        Self {
            redactor: DynamicSecretRedactor::new(secrets),
            spellings,
        }
    }

    pub(crate) fn text(&self, text: &str) -> String {
        match &self.redactor {
            Some(redactor) => redactor.redact_text(text),
            None => text.to_owned(),
        }
    }

    /// Text read from the page just now: the known values and the static rules in the order that hides both.
    fn page_text(&self, text: &str) -> String {
        super::redact::redact_observed_with(text, self.redactor.as_ref())
    }

    /// A preview cut to what a reply shows. A known value that starts before the recorded text ends
    /// is masked too: cut in the middle, it no longer reads as that value.
    pub(crate) fn preview(&self, preview: &Preview) -> String {
        let text = preview.text.as_str();
        let end = if preview.cut {
            text.char_indices()
                .map(|(at, _)| at)
                .filter(|at| text[*at..].chars().take(MIN_CUT_CHARS).count() == MIN_CUT_CHARS)
                .find(|at| self.spellings.iter().any(|s| s.starts_with(&text[*at..])))
        } else {
            None
        };
        let masked = match end {
            Some(at) => format!(
                "{}{}",
                self.text(&text[..at]),
                crate::secrets::redact::replacement()
            ),
            None => self.text(text),
        };
        masked.chars().take(PREVIEW_CHARS).collect()
    }
}

/// Serves one record read.
pub(crate) async fn run(handle: &TabHandle, op: &str, request: &Map<String, Value>) -> Value {
    let query = request.get("query").cloned().unwrap_or_else(|| json!({}));
    if let Err(refusal) = ensure_recording(handle, RECORD_BUDGET).await {
        return refusal;
    }
    let Some(mask) = ReplyMask::read(handle).await else {
        // A dialog blocks the page, so its fields cannot be read: nothing can be masked.
        return refused("redaction_refused");
    };
    let Some(record) = Record::read(handle, &mask) else {
        return refused("tab_closed");
    };
    match op {
        "network" => match serde_json::from_value::<ScreenTabNetworkQuery>(query) {
            Ok(query) => network(&record, &query, &mask),
            Err(_) => refused("params_not_allowed"),
        },
        "ws_frames" => match serde_json::from_value::<ScreenTabWsQuery>(query) {
            Ok(query) => ws_frames(&record, &query, &mask),
            Err(_) => refused("params_not_allowed"),
        },
        "export_har" => match serde_json::from_value::<ScreenTabHarQuery>(query) {
            Ok(query) => export_har(&record, &query, &mask),
            Err(_) => refused("params_not_allowed"),
        },
        "analyze" => analyze(handle, &record, &mask).await,
        _ => refused("unsupported_op"),
    }
}

/// A copy of the tab's record whose URLs are already masked.
struct Record {
    http: Vec<HttpEntry>,
    ws: Vec<WsEntry>,
    dropped: (u64, u64),
    /// Set for an attached Chrome tab: what came before is not in the record.
    since: Option<i64>,
}

impl Record {
    fn read(handle: &TabHandle, mask: &ReplyMask) -> Option<Self> {
        let mut record = handle.with_tab(|t| Self {
            http: t.network.http().cloned().collect(),
            ws: t.network.ws().cloned().collect(),
            dropped: t.network.dropped(),
            since: t.network.recorded_since(),
        })?;
        for entry in &mut record.http {
            entry.url = mask.text(&entry.url);
        }
        for entry in &mut record.ws {
            entry.url = mask.text(&entry.url);
        }
        Some(record)
    }
}

/// The newest `limit` entries `matches` picks, and how many it picked.
fn newest<T>(
    entries: &[T],
    limit: Option<u16>,
    default: usize,
    matches: impl Fn(&T) -> bool,
) -> (Vec<&T>, usize) {
    let picked: Vec<&T> = entries.iter().filter(|e| matches(e)).collect();
    let limit = limit.map_or(default, usize::from).clamp(1, MAX_LIMIT);
    let matched = picked.len();
    (picked[matched.saturating_sub(limit)..].to_vec(), matched)
}

/// Builds the reply with fewer of the oldest entries until it fits; `build` gets the entries and
/// whether some were left out.
fn fit(mut entries: Vec<Value>, build: impl Fn(&[Value], bool) -> Value) -> Value {
    let mut cut = false;
    loop {
        let value = build(&entries, cut);
        if fits_value_budget(&value) {
            return ok_value(value, cut);
        }
        if entries.is_empty() {
            return refused("unavailable");
        }
        entries.drain(..entries.len().div_ceil(8));
        cut = true;
    }
}

fn url_matches(url: &str, wanted: Option<&str>) -> bool {
    wanted.is_none_or(|w| url.contains(w))
}

fn network(record: &Record, query: &ScreenTabNetworkQuery, mask: &ReplyMask) -> Value {
    let method = query.method.as_ref().map(|m| m.as_str().to_uppercase());
    let kind = query
        .resource_type
        .and_then(|k| serde_json::to_value(k).ok())
        .and_then(|k| k.as_str().map(str::to_owned));
    let (picked, matched) = newest(&record.http, query.limit, DEFAULT_LIMIT, |e| {
        url_matches(&e.url, query.url.as_ref().map(|u| u.as_str()))
            && method.as_deref().is_none_or(|m| e.method == m)
            && query.status.is_none_or(|s| e.status == Some(u64::from(s)))
            && kind.as_deref().is_none_or(|k| e.resource_type == k)
            && (query.failed_only != Some(true) || e.is_failure())
    });
    let entries = picked.iter().map(|e| http_json(e, mask)).collect();
    fit(entries, |entries, cut| {
        listing(entries, matched, record.dropped.0, cut, record.since)
    })
}

fn ws_frames(record: &Record, query: &ScreenTabWsQuery, mask: &ReplyMask) -> Value {
    let direction = query.direction.map(|d| match d {
        ScreenTabWsDirection::Sent => "sent",
        ScreenTabWsDirection::Received => "received",
    });
    let (picked, matched) = newest(&record.ws, query.limit, DEFAULT_LIMIT, |e| {
        url_matches(&e.url, query.url.as_ref().map(|u| u.as_str()))
            && direction.is_none_or(|d| e.direction == Some(d))
    });
    let entries = picked.iter().map(|e| ws_json(e, mask)).collect();
    fit(entries, |entries, cut| {
        listing(entries, matched, record.dropped.1, cut, record.since)
    })
}

fn listing(
    entries: &[Value],
    matched: usize,
    dropped: u64,
    cut: bool,
    since: Option<i64>,
) -> Value {
    let mut out =
        json!({"entries": entries, "matched": matched, "dropped": dropped, "truncated": cut});
    put(&mut out, "recordedSince", since.map(Value::from));
    out
}

fn put(out: &mut Value, key: &str, value: Option<Value>) {
    if let Some(value) = value {
        out[key] = value;
    }
}

fn http_json(entry: &HttpEntry, mask: &ReplyMask) -> Value {
    let mask_text = |text: &str| mask.text(text);
    let mut out = json!({
        "seq": entry.seq,
        "url": entry.url,
        "method": entry.method,
        "resourceType": entry.resource_type,
        "startedAt": entry.started_at,
        "requestHeaders": entry.request_headers.to_json(&mask_text),
    });
    put(&mut out, "status", entry.status.map(Value::from));
    let mime = entry.mime_type.as_deref();
    put(&mut out, "mimeType", mime.map(|m| json!(mask.text(m))));
    put(
        &mut out,
        "fromCache",
        entry.from_cache.then_some(json!(true)),
    );
    let failed = entry.failed.as_deref();
    put(&mut out, "failed", failed.map(|f| json!(mask.text(f))));
    put(&mut out, "canceled", entry.canceled.then_some(json!(true)));
    put(&mut out, "durationMs", entry.duration_ms.map(Value::from));
    put(
        &mut out,
        "encodedBytes",
        entry.encoded_bytes.map(Value::from),
    );
    let response = entry.response_headers.as_ref();
    put(
        &mut out,
        "responseHeaders",
        response.map(|h| h.to_json(&mask_text)),
    );
    out
}

fn ws_json(entry: &WsEntry, mask: &ReplyMask) -> Value {
    let mut out = json!({"seq": entry.seq, "url": entry.url, "kind": entry.kind, "at": entry.at});
    put(&mut out, "direction", entry.direction.map(Value::from));
    put(&mut out, "opcode", entry.opcode.map(Value::from));
    put(&mut out, "size", entry.size.map(Value::from));
    let preview = entry.preview.as_ref();
    put(&mut out, "preview", preview.map(|p| json!(mask.preview(p))));
    put(&mut out, "status", entry.status.map(Value::from));
    let error = entry.error.as_deref();
    put(&mut out, "error", error.map(|e| json!(mask.text(e))));
    out
}

fn export_har(record: &Record, query: &ScreenTabHarQuery, mask: &ReplyMask) -> Value {
    let limit = query.limit.map(|l| l.get());
    let (picked, matched) = newest(&record.http, limit, MAX_LIMIT, |e| {
        url_matches(&e.url, query.url.as_ref().map(|u| u.as_str()))
    });
    let entries = picked.iter().map(|e| har_entry(e, mask)).collect();
    fit(entries, |entries, cut| {
        let mut out = json!({
            "har": {"log": {
                "version": "1.2",
                "creator": {"name": "GOAT", "version": env!("CARGO_PKG_VERSION")},
                "pages": [],
                "comment": "Recorded by GOAT's browser: query values, cookies, bodies and non-allowlisted header values are removed.",
                "entries": entries,
            }},
            "matched": matched,
            "dropped": record.dropped.0,
            "truncated": cut,
        });
        put(&mut out, "recordedSince", record.since.map(Value::from));
        out
    })
}

fn har_headers(headers: Option<&SafeHeaders>, mask: &ReplyMask) -> Vec<Value> {
    let Some(headers) = headers else {
        return Vec::new();
    };
    let shown = headers
        .values
        .iter()
        .map(|(name, value)| json!({"name": name, "value": mask.text(value)}));
    let hidden = headers
        .names
        .iter()
        .map(|name| json!({"name": name, "value": HAR_REDACTED}));
    shown.chain(hidden).collect()
}

fn har_entry(entry: &HttpEntry, mask: &ReplyMask) -> Value {
    let duration = entry.duration_ms.unwrap_or(0);
    let started = chrono::DateTime::from_timestamp_millis(entry.started_at)
        .unwrap_or_default()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let query: Vec<Value> = url::Url::parse(&entry.url)
        .map(|url| {
            url.query_pairs()
                .take(MAX_QUERY_NAMES)
                .map(|(name, _)| json!({"name": name, "value": ""}))
                .collect()
        })
        .unwrap_or_default();
    let mut out = json!({
        "startedDateTime": started,
        "time": duration,
        "request": {
            "method": entry.method, "url": entry.url, "httpVersion": "HTTP/1.1", "cookies": [],
            "headers": har_headers(Some(&entry.request_headers), mask),
            "queryString": query, "headersSize": -1, "bodySize": -1,
        },
        "response": {
            "status": entry.status.unwrap_or(0), "statusText": "", "httpVersion": "HTTP/1.1", "cookies": [],
            "headers": har_headers(entry.response_headers.as_ref(), mask),
            "content": {
                "size": entry.encoded_bytes.unwrap_or(0),
                "mimeType": entry.mime_type.as_deref().map(|m| mask.text(m)).unwrap_or_default(),
                "comment": "body not recorded",
            },
            "redirectURL": "", "headersSize": -1,
            "bodySize": entry.encoded_bytes.map_or(json!(-1), Value::from),
        },
        "cache": {},
        "timings": {"send": 0, "wait": duration, "receive": 0},
        "_resourceType": entry.resource_type,
    });
    put(
        &mut out,
        "_fromCache",
        entry.from_cache.then_some(json!(true)),
    );
    let failed = entry.failed.as_deref();
    put(&mut out, "_failed", failed.map(|f| json!(mask.text(f))));
    out
}

/// A path whose id-like segments read `:id`, so /users/42 and /users/43 are one endpoint.
fn endpoint_path(path: &str) -> String {
    let is_id = |segment: &str| {
        let hex = |s: &str| s.bytes().all(|b| b.is_ascii_hexdigit());
        let digits = !segment.is_empty() && segment.bytes().all(|b| b.is_ascii_digit());
        let groups: Vec<&str> = segment.split('-').collect();
        let uuid = groups.iter().map(|g| g.len()).eq([8, 4, 4, 4, 12])
            && groups.iter().all(|group| hex(group));
        let token = segment.len() >= 24
            && segment
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'));
        digits || uuid || (segment.len() >= 16 && hex(segment)) || token
    };
    path.split('/')
        .map(|segment| if is_id(segment) { ":id" } else { segment })
        .collect::<Vec<_>>()
        .join("/")
}

#[derive(Default)]
struct Endpoint {
    methods: BTreeSet<&'static str>,
    statuses: BTreeSet<u64>,
    count: usize,
    failed: usize,
}

/// API requests grouped by host and path, only GraphQL ones or only the others.
fn endpoints(entries: &[HttpEntry], graphql: bool) -> Vec<Value> {
    let mut hosts: BTreeMap<String, BTreeMap<String, Endpoint>> = BTreeMap::new();
    for entry in entries {
        if !matches!(
            entry.resource_type,
            "xhr" | "fetch" | "event_source" | "preflight"
        ) {
            continue;
        }
        let Ok(url) = url::Url::parse(&entry.url) else {
            continue;
        };
        let Some(host) = url.host_str() else {
            continue;
        };
        if url.path().to_ascii_lowercase().contains("graphql") != graphql {
            continue;
        }
        let host = url
            .port()
            .map_or_else(|| host.to_owned(), |port| format!("{host}:{port}"));
        if hosts.len() >= MAX_HOSTS && !hosts.contains_key(&host) {
            continue;
        }
        let paths = hosts.entry(host).or_default();
        let path = endpoint_path(url.path());
        if paths.len() >= MAX_PATHS_PER_HOST && !paths.contains_key(&path) {
            continue;
        }
        let endpoint = paths.entry(path).or_default();
        endpoint.count += 1;
        endpoint.methods.insert(entry.method);
        endpoint.statuses.extend(entry.status);
        endpoint.failed += usize::from(entry.is_failure());
    }
    hosts
        .into_iter()
        .map(|(host, paths)| {
            let paths: Vec<Value> = paths
                .into_iter()
                .map(|(path, e)| {
                    let mut out = json!({"path": path, "methods": e.methods, "statuses": e.statuses, "count": e.count});
                    put(&mut out, "failed", (e.failed > 0).then(|| json!(e.failed)));
                    out
                })
                .collect();
            json!({"host": host, "paths": paths})
        })
        .collect()
}

fn sockets(entries: &[WsEntry]) -> Vec<Value> {
    let mut sockets: BTreeMap<&str, (u64, u64, bool)> = BTreeMap::new();
    for entry in entries {
        let socket = sockets.entry(&entry.url).or_default();
        match (entry.kind, entry.direction) {
            ("open" | "handshake", _) => socket.2 = true,
            ("closed", _) => socket.2 = false,
            (_, Some("sent")) => socket.0 += 1,
            (_, Some(_)) => socket.1 += 1,
            _ => {}
        }
    }
    sockets
        .into_iter()
        .take(MAX_HOSTS)
        .map(|(url, (sent, received, open))| {
            json!({"url": url, "sent": sent, "received": received, "open": open})
        })
        .collect()
}

/// Page, timing, endpoints, failures, totals, DOM counts, storage key names and emulation in one read.
async fn analyze(handle: &TabHandle, record: &Record, mask: &ReplyMask) -> Value {
    super::ops_logs::enable_console(handle).await;
    let Some((raw_url, tab_title, console_errors, emulation, dialog)) = handle.with_tab(|t| {
        (
            t.url.clone(),
            t.title.clone(),
            t.logs.error_count(),
            t.emulation.clone().unwrap_or_default(),
            t.dialog.is_some(),
        )
    }) else {
        return refused("tab_closed");
    };
    let probe = if dialog {
        Err("dialog_open")
    } else {
        match handle.call_world(SITE_PROBE_FN, &[]).await {
            Ok(probe) if probe.is_object() => Ok(probe),
            _ => Err("unavailable"),
        }
    };
    let url = super::network_record::recordable_url(&raw_url)
        .map(|url| mask.text(&url))
        .unwrap_or_default();
    let origin = url::Url::parse(&url)
        .ok()
        .map(|u| u.origin())
        .filter(url::Origin::is_tuple)
        .map(|o| o.ascii_serialization());
    let part = |key: &str| {
        probe
            .as_ref()
            .ok()
            .and_then(|p| p.get(key))
            .cloned()
            .unwrap_or(Value::Null)
    };
    let title: String = mask
        .page_text(part("title").as_str().unwrap_or(&tab_title))
        .chars()
        .take(MAX_TITLE_CHARS)
        .collect();
    let mut storage = part("storage");
    for area in ["local", "session"] {
        let keys = storage.pointer_mut(&format!("/{area}/keys"));
        for key in keys.and_then(Value::as_array_mut).into_iter().flatten() {
            *key = json!(mask.page_text(key.as_str().unwrap_or_default()));
        }
    }
    let mut by_type: BTreeMap<&str, usize> = BTreeMap::new();
    for entry in &record.http {
        *by_type.entry(entry.resource_type).or_default() += 1;
    }
    let failures: Vec<&HttpEntry> = record.http.iter().filter(|e| e.is_failure()).collect();
    let samples: Vec<Value> = failures[failures.len().saturating_sub(MAX_FAILURE_SAMPLES)..]
        .iter()
        .map(|e| {
            let mut out = json!({"method": e.method, "url": e.url});
            put(&mut out, "status", e.status.map(Value::from));
            let error = e.failed.as_deref();
            put(&mut out, "error", error.map(|f| json!(mask.text(f))));
            out
        })
        .collect();
    let mut value = json!({
        "page": {"url": url, "origin": origin, "title": title},
        "timing": part("timing"),
        "endpoints": {
            "rest": endpoints(&record.http, false),
            "graphql": endpoints(&record.http, true),
            "websocket": sockets(&record.ws),
        },
        "requests": {
            "recorded": record.http.len(),
            "dropped": record.dropped.0,
            "byType": by_type,
            "encodedBytes": record.http.iter().filter_map(|e| e.encoded_bytes).sum::<u64>(),
        },
        "failures": {"count": failures.len(), "samples": samples},
        "consoleErrors": console_errors,
        "dom": part("dom"),
        "storageKeys": storage,
        "emulation": emulation,
    });
    let is_blind = !super::ops_logs::is_available(handle);
    put(
        &mut value,
        "consoleUnavailable",
        is_blind.then_some(true.into()),
    );
    put(&mut value, "probeSkipped", probe.err().map(Value::from));
    put(&mut value, "recordedSince", record.since.map(Value::from));
    if !fits_value_budget(&value) {
        return refused("unavailable");
    }
    ok_value(value, false)
}

#[cfg(test)]
#[path = "ops_network_tests.rs"]
mod tests;
