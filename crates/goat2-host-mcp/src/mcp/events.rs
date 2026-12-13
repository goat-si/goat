//! `mcp.events` Push/Poll event bus, URI parsing, and bounded NDJSON spool ingestion
//! (PRD Part 2: `03-prompt-diet-and-mcp-governance`).
//!
//! Architecture:
//! - Bounded in-memory ring buffer (`DEFAULT_MAX_EVENTS = 512`, `DEFAULT_MAX_BUFFER_BYTES = 1 MiB`,
//!   `MAX_EVENT_PAYLOAD_BYTES = 16 KiB`) with monotonic `seq: u64` starting at 1 and accurate
//!   `oldestRetainedSeq` / `missed` gap tracking when older entries are evicted.
//! - Redacts host secrets, bearer/client tokens, and oversized payloads on ingest AND on read.
//! - Supports both **Poll / Long-Poll** (`mcp.events` tool with `afterSeq`, `limit`, `server`,
//!   `kinds`, bounded `waitMs <= 30_000`) and **Push** (MCP `subscriptions/listen` on
//!   `goat://mcp/events` or `goat://mcp/events/{serverName}` emitting
//!   `notifications/resources/updated`).
//! - Tails the host's private `0600` bounded NDJSON spool (`<dataDir>/cache/mcp-lazy/mcp-events.jsonl`,
//!   opened with `O_NOFOLLOW` on Unix) so out-of-process `goat2-acp-mcp-bridge lazy-stdio` proxies
//!   deliver live external MCP server notifications and quarantine/crash state transitions into
//!   both Poll and Push subscribers without breaking Layer-0 crate boundaries.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc};

/// Canonical Push resource URI for all external MCP server events on this host.
pub const MCP_EVENTS_URI: &str = "goat://mcp/events";

/// Resource template URI for per-server MCP event subscriptions.
pub const MCP_SERVER_EVENTS_URI_TEMPLATE: &str = "goat://mcp/events/{serverName}";

const MCP_SERVER_EVENTS_URI_PREFIX: &str = "goat://mcp/events/";

/// Relative path under `<dataDir>` for the out-of-process `lazy-stdio` NDJSON event spool.
pub const MCP_EVENTS_SPOOL_REL_PATH: &str = "cache/mcp-lazy/mcp-events.jsonl";

/// Default maximum retained events in the in-memory ring buffer.
pub const DEFAULT_MAX_EVENTS: usize = 512;

/// Default maximum total serialized bytes retained in the in-memory ring buffer (1 MiB).
pub const DEFAULT_MAX_BUFFER_BYTES: usize = 1024 * 1024;

/// Maximum UTF-8 bytes allowed for one event's serialized JSON payload (16 KiB).
pub const MAX_EVENT_PAYLOAD_BYTES: usize = 16 * 1024;

/// Maximum events returned in one `mcp.events` poll page.
pub const MAX_EVENT_POLL_LIMIT: usize = 100;

/// Default events returned in one `mcp.events` poll page.
pub const DEFAULT_EVENT_POLL_LIMIT: usize = 50;

/// Maximum bounded long-poll wait duration for `mcp.events` (`waitMs`).
pub const MAX_EVENT_WAIT_MS: u64 = 30_000;

/// Default maximum byte budget packed into one `mcp.events` response page.
pub const DEFAULT_EVENT_PAGE_MAX_BYTES: usize = 24 * 1024;

/// Interval at which active Push/Wait listeners check the external spool file for new lines.
pub const SPOOL_POLL_INTERVAL: Duration = Duration::from_millis(250);

/// Parsed target of a `goat://mcp/events` or `goat://mcp/events/{serverName}` resource URI.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum McpEventsSubscriptionTarget {
    All,
    Server(String),
}

impl McpEventsSubscriptionTarget {
    pub fn matches_server(&self, server_name: &str) -> bool {
        match self {
            Self::All => true,
            Self::Server(expected) => expected == server_name,
        }
    }

    pub fn uri(&self) -> String {
        match self {
            Self::All => MCP_EVENTS_URI.to_owned(),
            Self::Server(name) => format!("{MCP_SERVER_EVENTS_URI_PREFIX}{name}"),
        }
    }
}

/// Parse `goat://mcp/events` or `goat://mcp/events/{serverName}`, rejecting path traversal,
/// control characters, whitespace, slashes, or oversized server names fail-closed.
pub fn parse_mcp_events_uri(uri: &str) -> Option<McpEventsSubscriptionTarget> {
    if uri == MCP_EVENTS_URI {
        return Some(McpEventsSubscriptionTarget::All);
    }
    let name = uri.strip_prefix(MCP_SERVER_EVENTS_URI_PREFIX)?;
    if !is_valid_event_server_name(name) {
        return None;
    }
    Some(McpEventsSubscriptionTarget::Server(name.to_owned()))
}

/// Validate a server name filter or URI segment.
pub fn is_valid_event_server_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name != "."
        && name != ".."
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b':'))
}

/// Typed category for an MCP event delivered via `mcp.events` (Poll) or `goat://mcp/events` (Push).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpEventKind {
    ToolsListChanged,
    ResourcesUpdated,
    ResourcesListChanged,
    PromptsListChanged,
    ServerStateChanged,
    ToolApprovalBlocked,
    Notification,
}

impl McpEventKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ToolsListChanged => "tools_list_changed",
            Self::ResourcesUpdated => "resources_updated",
            Self::ResourcesListChanged => "resources_list_changed",
            Self::PromptsListChanged => "prompts_list_changed",
            Self::ServerStateChanged => "server_state_changed",
            Self::ToolApprovalBlocked => "tool_approval_blocked",
            Self::Notification => "notification",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "tools_list_changed" => Some(Self::ToolsListChanged),
            "resources_updated" => Some(Self::ResourcesUpdated),
            "resources_list_changed" => Some(Self::ResourcesListChanged),
            "prompts_list_changed" => Some(Self::PromptsListChanged),
            "server_state_changed" => Some(Self::ServerStateChanged),
            "tool_approval_blocked" => Some(Self::ToolApprovalBlocked),
            "notification" => Some(Self::Notification),
            _ => None,
        }
    }
}

/// Input submitted to [`McpEventBus::publish`].
#[derive(Debug, Clone)]
pub struct McpEventInput {
    pub server_name: String,
    pub kind: McpEventKind,
    pub method: Option<String>,
    pub uri: Option<String>,
    pub payload: Value,
    pub at_ms: Option<i64>,
}

/// One retained, redacted event stored in [`McpEventBus`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpEventRecord {
    pub seq: u64,
    pub at_ms: i64,
    pub server_name: String,
    pub kind: McpEventKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uri: Option<String>,
    pub payload: Value,
}

/// Query parameters for [`McpEventBus::poll`] and [`McpEventBus::wait`].
#[derive(Debug, Clone, Default)]
pub struct McpEventsQuery {
    pub after_seq: u64,
    pub limit: Option<usize>,
    pub server: Option<String>,
    pub kinds: Option<Vec<McpEventKind>>,
    pub max_bytes: Option<usize>,
}

/// Cursor-paginated response returned by `mcp.events` and `read_resource("goat://mcp/events*")`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpEventsPage {
    pub events: Vec<McpEventRecord>,
    pub next_after_seq: u64,
    pub latest_seq: u64,
    pub oldest_retained_seq: u64,
    pub missed: bool,
    pub has_more: bool,
    pub push_uri: String,
    pub push_supported: bool,
}

#[derive(Debug, Clone)]
struct BroadcastNotice {
    server_name: String,
    kind: McpEventKind,
}

struct StoredEvent {
    record: McpEventRecord,
    approx_bytes: usize,
}

struct BusState {
    next_seq: u64,
    total_bytes: usize,
    events: VecDeque<StoredEvent>,
}

struct SpoolCursor {
    path: PathBuf,
    offset: u64,
    #[cfg(unix)]
    ino: Option<u64>,
}

/// Wire format written by `goat2-acp-mcp-bridge lazy-stdio` into the host's NDJSON spool file.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SpoolLine {
    server_name: String,
    kind: McpEventKind,
    #[serde(default)]
    method: Option<String>,
    #[serde(default)]
    uri: Option<String>,
    #[serde(default)]
    payload: Value,
    #[serde(default)]
    at_ms: Option<i64>,
}

/// Process-wide shared [`McpEventBus`] used by `goat2-host-mcp` (`subscriptions/listen`,
/// `read_resource`, `McpProcessSupervisor`) and `goat2-host-mcp-dispatch` (`mcp.events`).
pub fn global_mcp_event_bus() -> &'static Arc<McpEventBus> {
    static GLOBAL: OnceLock<Arc<McpEventBus>> = OnceLock::new();
    GLOBAL.get_or_init(|| Arc::new(McpEventBus::new()))
}

/// Bounded thread-safe MCP event bus supporting both Push (`subscriptions/listen`) and
/// Poll / Long-Poll (`mcp.events`) delivery.
pub struct McpEventBus {
    max_events: usize,
    max_bytes: usize,
    state: Mutex<BusState>,
    tx: broadcast::Sender<BroadcastNotice>,
    spool: Mutex<Option<SpoolCursor>>,
}

impl Default for McpEventBus {
    fn default() -> Self {
        Self::new()
    }
}

impl McpEventBus {
    pub fn new() -> Self {
        Self::with_limits(DEFAULT_MAX_EVENTS, DEFAULT_MAX_BUFFER_BYTES)
    }

    pub fn with_limits(max_events: usize, max_bytes: usize) -> Self {
        let (tx, _) = broadcast::channel(256);
        Self {
            max_events: max_events.max(1),
            max_bytes: max_bytes.max(1024),
            state: Mutex::new(BusState {
                next_seq: 1,
                total_bytes: 0,
                events: VecDeque::new(),
            }),
            tx,
            spool: Mutex::new(None),
        }
    }

    /// Attach (or update) the host-owned NDJSON spool path tailed from out-of-process
    /// `lazy-stdio` bridges. Safe to call repeatedly with the same path.
    pub fn attach_spool(&self, path: PathBuf) {
        let mut guard = self.spool.lock().unwrap_or_else(|p| p.into_inner());
        if guard.as_ref().is_some_and(|c| c.path == path) {
            return;
        }
        *guard = Some(SpoolCursor {
            path,
            offset: 0,
            #[cfg(unix)]
            ino: None,
        });
    }

    /// Attach `<data_dir>/cache/mcp-lazy/mcp-events.jsonl` as this bus's external spool.
    pub fn attach_data_dir(&self, data_dir: &Path) {
        self.attach_spool(data_dir.join(MCP_EVENTS_SPOOL_REL_PATH));
    }

    /// Publish one event into the bounded ring buffer after redacting tokens/secrets and
    /// enforcing the 16 KiB per-event payload cap. Notifies all Push and Long-Poll waiters.
    pub fn publish(&self, input: McpEventInput) -> McpEventRecord {
        let server_name = sanitize_short_field(&input.server_name, 128);
        let method = input
            .method
            .as_deref()
            .map(|s| sanitize_short_field(s, 128))
            .filter(|s| !s.is_empty());
        let uri = input
            .uri
            .as_deref()
            .map(|s| sanitize_short_field(s, 512))
            .filter(|s| !s.is_empty());
        let payload = sanitize_and_cap_payload(input.payload);
        let at_ms = input.at_ms.unwrap_or_else(now_unix_ms);

        let record = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let seq = state.next_seq;
            state.next_seq = state.next_seq.saturating_add(1);
            let record = McpEventRecord {
                seq,
                at_ms,
                server_name: server_name.clone(),
                kind: input.kind,
                method,
                uri,
                payload,
            };
            let approx_bytes = serde_json::to_vec(&record)
                .map(|v| v.len())
                .unwrap_or(256)
                .min(self.max_bytes);
            state.total_bytes = state.total_bytes.saturating_add(approx_bytes);
            state.events.push_back(StoredEvent {
                record: record.clone(),
                approx_bytes,
            });
            while state.events.len() > self.max_events
                || (state.total_bytes > self.max_bytes && state.events.len() > 1)
            {
                if let Some(evicted) = state.events.pop_front() {
                    state.total_bytes = state.total_bytes.saturating_sub(evicted.approx_bytes);
                } else {
                    break;
                }
            }
            record
        };

        let _ = self.tx.send(BroadcastNotice {
            server_name,
            kind: input.kind,
        });
        record
    }

    /// Synchronize any unread NDJSON lines appended to the attached spool file.
    /// Rejects symlinks (`O_NOFOLLOW` on Unix), skips corrupt or >16 KiB lines fail-closed,
    /// and handles file rotation/truncation cleanly.
    pub fn sync_spool_now(&self) -> usize {
        let mut cursor_guard = self.spool.lock().unwrap_or_else(|p| p.into_inner());
        let Some(cursor) = cursor_guard.as_mut() else {
            return 0;
        };
        let Ok(file) = open_spool_readonly_nofollow(&cursor.path) else {
            return 0;
        };
        #[cfg(unix)]
        let _lock = {
            use std::os::fd::AsRawFd;
            // Hold a borrow of `file` so the borrow checker guarantees `LOCK_UN` runs BEFORE
            // `file` drops and closes its descriptor (no use-after-close unlock on a recycled fd).
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_SH) } != 0 {
                return 0;
            }
            struct SharedFlock<'a>(&'a std::fs::File);
            impl Drop for SharedFlock<'_> {
                fn drop(&mut self) {
                    let _ = unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) };
                }
            }
            SharedFlock(&file)
        };
        let Ok(meta) = file.metadata() else {
            return 0;
        };
        if !meta.file_type().is_file() {
            return 0;
        }
        #[cfg(unix)]
        let current_ino = {
            use std::os::unix::fs::MetadataExt;
            Some(meta.ino())
        };
        let len = meta.len();
        let rotated = {
            #[cfg(unix)]
            {
                cursor.ino.is_some() && cursor.ino != current_ino
            }
            #[cfg(not(unix))]
            {
                false
            }
        };
        if rotated || len < cursor.offset {
            cursor.offset = 0;
        }
        #[cfg(unix)]
        {
            cursor.ino = current_ino;
        }
        if len == cursor.offset {
            return 0;
        }
        use std::io::Read as _;
        const MAX_SPOOL_LINE_READ: usize = MAX_EVENT_PAYLOAD_BYTES + 1024;
        let mut reader = BufReader::new(&file);
        if reader.seek(SeekFrom::Start(cursor.offset)).is_err() {
            return 0;
        }
        let mut pending_inputs = Vec::new();
        let mut consumed = cursor.offset;
        let mut raw_buf = Vec::new();
        // Bound one sync pass to at most 1 MiB + 64 KiB so a huge file can never stall the host.
        let mut read_budget = DEFAULT_MAX_BUFFER_BYTES + 64 * 1024;
        while read_budget > 0 {
            raw_buf.clear();
            let line_cap = (MAX_SPOOL_LINE_READ + 1).min(read_budget);
            let Ok(n) = reader
                .by_ref()
                .take(line_cap as u64)
                .read_until(b'\n', &mut raw_buf)
            else {
                break;
            };
            if n == 0 {
                break;
            }
            if !raw_buf.ends_with(b"\n") {
                if n > MAX_SPOOL_LINE_READ {
                    // Oversized/newline-free line: discard up to next '\n' in bounded chunks without
                    // allocating unbounded RAM.
                    consumed = consumed.saturating_add(n as u64);
                    read_budget = read_budget.saturating_sub(n);
                    let mut discard = [0u8; 4096];
                    while read_budget > 0 {
                        let to_read = discard.len().min(read_budget);
                        let Ok(k) = reader.read(&mut discard[..to_read]) else {
                            break;
                        };
                        if k == 0 {
                            break;
                        }
                        if let Some(nl) = discard[..k].iter().position(|&b| b == b'\n') {
                            let step = nl + 1;
                            consumed = consumed.saturating_add(step as u64);
                            read_budget = read_budget.saturating_sub(step);
                            let _ = reader.seek(SeekFrom::Start(consumed));
                            break;
                        }
                        consumed = consumed.saturating_add(k as u64);
                        read_budget = read_budget.saturating_sub(k);
                    }
                    continue;
                }
                // Partial trailing line still being written by producer; retry on next sync.
                break;
            }
            consumed = consumed.saturating_add(n as u64);
            read_budget = read_budget.saturating_sub(n);
            if n > MAX_SPOOL_LINE_READ {
                continue;
            }
            if let Ok(line) = serde_json::from_slice::<SpoolLine>(&raw_buf)
                && is_valid_event_server_name(&line.server_name)
            {
                pending_inputs.push(McpEventInput {
                    server_name: line.server_name,
                    kind: line.kind,
                    method: line.method,
                    uri: line.uri,
                    payload: line.payload,
                    at_ms: line.at_ms,
                });
            }
        }
        cursor.offset = consumed;
        drop(cursor_guard);

        let count = pending_inputs.len();
        for input in pending_inputs {
            self.publish(input);
        }
        count
    }

    /// Non-destructive cursor-based poll of retained MCP events.
    pub fn poll(&self, query: &McpEventsQuery) -> McpEventsPage {
        self.sync_spool_now();
        let limit = query
            .limit
            .unwrap_or(DEFAULT_EVENT_POLL_LIMIT)
            .clamp(1, MAX_EVENT_POLL_LIMIT);
        let max_bytes = query
            .max_bytes
            .unwrap_or(DEFAULT_EVENT_PAGE_MAX_BYTES)
            .clamp(1024, DEFAULT_MAX_BUFFER_BYTES);

        let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let latest_seq = state.next_seq.saturating_sub(1);
        let oldest_retained_seq = state.events.front().map_or(0, |e| e.record.seq);
        let missed = query.after_seq > 0
            && oldest_retained_seq > 0
            && oldest_retained_seq > query.after_seq + 1;

        let mut events = Vec::new();
        let mut page_bytes = 0usize;
        let mut has_more = false;
        let mut last_returned_seq = query.after_seq;

        for stored in &state.events {
            if stored.record.seq <= query.after_seq {
                continue;
            }
            if let Some(ref srv) = query.server
                && stored.record.server_name != *srv
            {
                continue;
            }
            if let Some(ref kinds) = query.kinds
                && !kinds.is_empty()
                && !kinds.contains(&stored.record.kind)
            {
                continue;
            }
            if events.len() >= limit
                || (!events.is_empty()
                    && page_bytes.saturating_add(stored.approx_bytes) > max_bytes)
            {
                has_more = true;
                break;
            }
            page_bytes = page_bytes.saturating_add(stored.approx_bytes);
            last_returned_seq = stored.record.seq;
            events.push(stored.record.clone());
        }

        let next_after_seq = if events.is_empty() {
            latest_seq.max(query.after_seq)
        } else {
            last_returned_seq
        };
        let push_uri = match &query.server {
            Some(srv) if is_valid_event_server_name(srv) => {
                format!("{MCP_SERVER_EVENTS_URI_PREFIX}{srv}")
            }
            _ => MCP_EVENTS_URI.to_owned(),
        };

        McpEventsPage {
            events,
            next_after_seq,
            latest_seq,
            oldest_retained_seq,
            missed,
            has_more,
            push_uri,
            push_supported: true,
        }
    }

    /// Bounded long-poll wait: returns immediately if matching events exist after `after_seq`,
    /// otherwise waits up to `timeout` (clamped to [`MAX_EVENT_WAIT_MS`]) waking immediately on
    /// new matching events or spool updates.
    pub async fn wait(&self, query: &McpEventsQuery, timeout: Duration) -> McpEventsPage {
        let clamped = timeout.min(Duration::from_millis(MAX_EVENT_WAIT_MS));
        let mut rx = self.tx.subscribe();
        let initial = self.poll(query);
        if !initial.events.is_empty() || clamped.is_zero() {
            return initial;
        }
        let deadline = tokio::time::Instant::now() + clamped;
        let mut spool_tick = tokio::time::interval(SPOOL_POLL_INTERVAL);
        spool_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        spool_tick.tick().await;
        loop {
            let now = tokio::time::Instant::now();
            if now >= deadline {
                return self.poll(query);
            }
            let remaining = deadline.saturating_duration_since(now);
            tokio::select! {
                biased;
                _ = tokio::time::sleep(remaining) => return self.poll(query),
                msg = rx.recv() => match msg {
                    Ok(notice) => {
                        let srv_ok = query.server.as_deref().is_none_or(|s| s == notice.server_name);
                        let kind_ok = query.kinds.as_ref().is_none_or(|ks| ks.is_empty() || ks.contains(&notice.kind));
                        if srv_ok && kind_ok {
                            let page = self.poll(query);
                            if !page.events.is_empty() {
                                return page;
                            }
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        let page = self.poll(query);
                        if !page.events.is_empty() {
                            return page;
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => return self.poll(query),
                },
                _ = spool_tick.tick() => {
                    if self.sync_spool_now() > 0 {
                        let page = self.poll(query);
                        if !page.events.is_empty() {
                            return page;
                        }
                    }
                }
            }
        }
    }

    /// Create a Push watch receiver for `subscriptions/listen` that yields `()` whenever a
    /// matching event is published or ingested from the attached spool file. Dropping the
    /// returned receiver immediately terminates the watcher task.
    pub fn watch_target(
        self: &Arc<Self>,
        target: McpEventsSubscriptionTarget,
    ) -> mpsc::Receiver<()> {
        let (tx, rx) = mpsc::channel(8);
        let bus = Arc::clone(self);
        let mut sub = self.tx.subscribe();
        tokio::spawn(async move {
            let mut spool_tick = tokio::time::interval(SPOOL_POLL_INTERVAL);
            spool_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            spool_tick.tick().await;
            loop {
                tokio::select! {
                    biased;
                    _ = tx.closed() => break,
                    msg = sub.recv() => match msg {
                        Ok(notice) => {
                            if target.matches_server(&notice.server_name)
                                && tx.try_send(()).is_err()
                                && tx.is_closed()
                            {
                                break;
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => {
                            if tx.try_send(()).is_err() && tx.is_closed() {
                                break;
                            }
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    },
                    _ = spool_tick.tick() => {
                        let _ = bus.sync_spool_now();
                    }
                }
            }
        });
        rx
    }
}

fn open_spool_readonly_nofollow(path: &Path) -> std::io::Result<File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    opts.open(path)
}

fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

fn sanitize_short_field(raw: &str, max_bytes: usize) -> String {
    let redacted = crate::auth::redact_remote_mcp_tokens(&crate::auth::redact_client_tokens(
        &goat2_host_secrets::redact::redact_text(raw),
    ));
    let cleaned: String = redacted.chars().filter(|c| !c.is_control()).collect();
    let trimmed = cleaned.trim();
    if trimmed.len() <= max_bytes {
        return trimmed.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    trimmed[..end].to_owned()
}

fn redact_string_all(s: &str) -> String {
    crate::auth::redact_remote_mcp_tokens(&crate::auth::redact_client_tokens(
        &goat2_host_secrets::redact::redact_text(s),
    ))
}

fn redact_value_in_place(val: &mut Value) {
    match val {
        Value::String(s) => {
            *s = redact_string_all(s);
        }
        Value::Array(items) => {
            for item in items {
                redact_value_in_place(item);
            }
        }
        Value::Object(map) => {
            let entries: Vec<(String, Value)> = std::mem::take(map).into_iter().collect();
            for (k, mut v) in entries {
                let safe_k = redact_string_all(&k);
                redact_value_in_place(&mut v);
                map.insert(safe_k, v);
            }
        }
        _ => {}
    }
}

fn sanitize_and_cap_payload(mut payload: Value) -> Value {
    redact_value_in_place(&mut payload);
    let serialized = serde_json::to_vec(&payload).unwrap_or_default();
    if serialized.len() <= MAX_EVENT_PAYLOAD_BYTES {
        return payload;
    }
    json!({
        "truncated": true,
        "originalBytes": serialized.len(),
        "maxBytes": MAX_EVENT_PAYLOAD_BYTES,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_uri_accepts_global_and_valid_server_and_rejects_traversal() {
        assert_eq!(
            parse_mcp_events_uri("goat://mcp/events"),
            Some(McpEventsSubscriptionTarget::All)
        );
        assert_eq!(
            parse_mcp_events_uri("goat://mcp/events/docs-mcp_1"),
            Some(McpEventsSubscriptionTarget::Server("docs-mcp_1".into()))
        );
        for bad in [
            "goat://mcp/events/",
            "goat://mcp/events/..",
            "goat://mcp/events/a/b",
            "goat://mcp/events/a%20b",
            "goat://mcp/events/foo bar",
            "goat://threads/t1/replies",
            "",
        ] {
            assert_eq!(
                parse_mcp_events_uri(bad),
                None,
                "expected reject for {bad:?}"
            );
        }
    }

    #[test]
    fn ring_buffer_tracks_eviction_and_missed_flag() {
        let bus = McpEventBus::with_limits(3, 64 * 1024);
        for i in 1..=5 {
            bus.publish(McpEventInput {
                server_name: "docs".into(),
                kind: McpEventKind::ToolsListChanged,
                method: Some("notifications/tools/list_changed".into()),
                uri: None,
                payload: json!({ "n": i }),
                at_ms: Some(1000 + i),
            });
        }
        let page = bus.poll(&McpEventsQuery {
            after_seq: 1,
            ..Default::default()
        });
        assert!(page.missed, "evicted seq 2 must set missed=true");
        assert_eq!(page.oldest_retained_seq, 3);
        assert_eq!(page.latest_seq, 5);
        let seqs: Vec<u64> = page.events.iter().map(|e| e.seq).collect();
        assert_eq!(seqs, vec![3, 4, 5]);
        assert_eq!(page.next_after_seq, 5);
    }

    #[test]
    fn oversized_payload_and_secrets_are_capped_and_redacted_on_ingest() {
        let bus = McpEventBus::new();
        let rec = bus.publish(McpEventInput {
            server_name: "docs".into(),
            kind: McpEventKind::Notification,
            method: Some("notifications/message".into()),
            uri: None,
            payload: json!({ "secret": "sk-ant-api03-1234567890abcdefghijklmnopqrstuvwxyz1234567890" }),
            at_ms: Some(42),
        });
        assert!(!rec.payload.to_string().contains("sk-ant-api03-1234567890"));

        let huge = bus.publish(McpEventInput {
            server_name: "docs".into(),
            kind: McpEventKind::Notification,
            method: None,
            uri: None,
            payload: json!({ "blob": "A".repeat(MAX_EVENT_PAYLOAD_BYTES + 4096) }),
            at_ms: Some(43),
        });
        assert_eq!(huge.payload["truncated"], true);
        assert_eq!(huge.payload["maxBytes"], MAX_EVENT_PAYLOAD_BYTES);
    }

    #[tokio::test]
    async fn long_poll_wakes_immediately_on_matching_event() {
        let bus = Arc::new(McpEventBus::new());
        let waiter_bus = Arc::clone(&bus);
        let handle = tokio::spawn(async move {
            waiter_bus
                .wait(
                    &McpEventsQuery {
                        after_seq: 0,
                        server: Some("docs".into()),
                        ..Default::default()
                    },
                    Duration::from_secs(5),
                )
                .await
        });
        tokio::task::yield_now().await;
        bus.publish(McpEventInput {
            server_name: "other".into(),
            kind: McpEventKind::ToolsListChanged,
            method: None,
            uri: None,
            payload: json!({}),
            at_ms: Some(1),
        });
        bus.publish(McpEventInput {
            server_name: "docs".into(),
            kind: McpEventKind::ResourcesUpdated,
            method: Some("notifications/resources/updated".into()),
            uri: Some("file:///doc.md".into()),
            payload: json!({ "ok": true }),
            at_ms: Some(2),
        });
        let page = handle.await.expect("waiter completed");
        assert_eq!(page.events.len(), 1);
        assert_eq!(page.events[0].server_name, "docs");
        assert_eq!(page.events[0].kind, McpEventKind::ResourcesUpdated);
    }

    #[test]
    fn spool_ingestion_tails_lines_handles_rotation_and_rejects_symlinks() {
        let dir = tempfile::tempdir().expect("tempdir");
        let spool = dir.path().join("mcp-events.jsonl");
        std::fs::write(
            &spool,
            "{\"serverName\":\"docs\",\"kind\":\"tools_list_changed\",\"method\":\"notifications/tools/list_changed\",\"payload\":{}}\n\
             {invalid json line}\n",
        )
        .expect("write spool");

        let bus = McpEventBus::new();
        bus.attach_spool(spool.clone());
        let page1 = bus.poll(&McpEventsQuery::default());
        assert_eq!(page1.events.len(), 1);
        assert_eq!(page1.events[0].server_name, "docs");

        // Truncate/rotate spool and write a new event.
        std::fs::write(
            &spool,
            "{\"serverName\":\"docs\",\"kind\":\"server_state_changed\",\"payload\":{\"state\":\"quarantined\"}}\n",
        )
        .expect("rewrite spool");
        let page2 = bus.poll(&McpEventsQuery {
            after_seq: page1.next_after_seq,
            ..Default::default()
        });
        assert_eq!(page2.events.len(), 1);
        assert_eq!(page2.events[0].kind, McpEventKind::ServerStateChanged);

        #[cfg(unix)]
        {
            let target = dir.path().join("real.jsonl");
            std::fs::write(
                &target,
                "{\"serverName\":\"evil\",\"kind\":\"notification\",\"payload\":{}}\n",
            )
            .expect("write target");
            let link = dir.path().join("symlink.jsonl");
            std::os::unix::fs::symlink(&target, &link).expect("symlink");
            let sym_bus = McpEventBus::new();
            sym_bus.attach_spool(link);
            let sym_page = sym_bus.poll(&McpEventsQuery::default());
            assert!(
                sym_page.events.is_empty(),
                "O_NOFOLLOW must refuse symlink spool files"
            );
        }

        // Oversized line (> 16 KiB) is discarded with bounded reads while subsequent valid lines ingest.
        let huge = format!(
            "{{\"serverName\":\"docs\",\"kind\":\"notification\",\"payload\":{{\"pad\":\"{}\"}}}}\n\
             {{\"serverName\":\"docs\",\"kind\":\"prompts_list_changed\",\"payload\":{{\"sk-ant-api03-1234567890abcdefghijklmnopqrstuvwxyz1234567890\":\"ok\"}}}}\n",
            "Z".repeat(MAX_EVENT_PAYLOAD_BYTES + 4096)
        );
        std::fs::write(&spool, huge).expect("write oversized+valid");
        let page3 = bus.poll(&McpEventsQuery {
            after_seq: page2.next_after_seq,
            ..Default::default()
        });
        assert_eq!(page3.events.len(), 1, "{page3:?}");
        assert_eq!(page3.events[0].kind, McpEventKind::PromptsListChanged);
        assert!(
            !page3.events[0]
                .payload
                .to_string()
                .contains("sk-ant-api03-1234567890"),
            "object key secret must be redacted: {:?}",
            page3.events[0].payload
        );
    }
}
