//! Records and enums that exist only at the FFI boundary.

use goat2_client_core::{
    CHANGE_OVERHEAD_BYTES, DEFAULT_LINE_WINDOW, LogEvent, StreamLane, TextAppendInput,
    TextSnapshot, ThreadCursor, ToolOutputSnapshot,
};

/// Most frames one `ingest_batch` call may carry (`EngineConfig::max_ingest_frames` upper bound).
pub const MAX_INGEST_FRAMES: u32 = 65_536;
/// Upper bound for `max_drain_bytes` and `max_snapshot_bytes` (the wire's 8 MiB frame cap).
pub const MAX_BUDGET_BYTES: u64 = 8 * 1024 * 1024;
/// Upper bound for `activity_interval_ms`: well under the 60 s loopback and 90 s wire silence timeouts
/// (`packages/client-runtime/src/goat2/wire.ts` `HOST_SILENCE_TIMEOUT_MS`).
pub const MAX_ACTIVITY_INTERVAL_MS: u64 = 15_000;
/// Upper bound for `max_listeners`.
pub const MAX_LISTENERS: u32 = 64;
/// Subscriptions one engine routes at once (`route_subscription`); a phone socket holds a few dozen.
pub const MAX_ROUTES: u32 = 4096;

/// Limits of one engine. `default_engine_config()` gives the values below.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct EngineConfig {
    /// Log lines held per thread (600; at least 1).
    pub line_window: u64,
    /// Frames one `ingest_batch` call may carry (1024; 1..=65536).
    pub max_ingest_frames: u32,
    /// Ceiling for one `drain_changes` byte budget (256 KiB; 64 B..=8 MiB).
    pub max_drain_bytes: u64,
    /// Ceiling for one `snapshot_window` byte budget (4 MiB; 64 B..=8 MiB).
    pub max_snapshot_bytes: u64,
    /// Least time between two `on_transport_activity` calls (1000 ms; 0..=15000).
    pub activity_interval_ms: u64,
    /// Heartbeat listeners held at once (8; 1..=64).
    pub max_listeners: u32,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            line_window: DEFAULT_LINE_WINDOW,
            max_ingest_frames: 1024,
            max_drain_bytes: 256 * 1024,
            max_snapshot_bytes: 4 * 1024 * 1024,
            activity_interval_ms: 1000,
            max_listeners: 8,
        }
    }
}

impl EngineConfig {
    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.line_window == 0 {
            return Err("line_window must be at least 1".to_owned());
        }
        if !(1..=MAX_INGEST_FRAMES).contains(&self.max_ingest_frames) {
            return Err(format!("max_ingest_frames must be 1..={MAX_INGEST_FRAMES}"));
        }
        for (name, value) in [
            ("max_drain_bytes", self.max_drain_bytes),
            ("max_snapshot_bytes", self.max_snapshot_bytes),
        ] {
            if !(CHANGE_OVERHEAD_BYTES..=MAX_BUDGET_BYTES).contains(&value) {
                return Err(format!(
                    "{name} must be {CHANGE_OVERHEAD_BYTES}..={MAX_BUDGET_BYTES}"
                ));
            }
        }
        if self.activity_interval_ms > MAX_ACTIVITY_INTERVAL_MS {
            return Err(format!(
                "activity_interval_ms must be at most {MAX_ACTIVITY_INTERVAL_MS}"
            ));
        }
        if !(1..=MAX_LISTENERS).contains(&self.max_listeners) {
            return Err(format!("max_listeners must be 1..={MAX_LISTENERS}"));
        }
        Ok(())
    }
}

/// One host frame for `ingest_batch`, in the order it arrived.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum IngestFrame {
    /// The thread's cursor; a new epoch drops what the scope held for the thread.
    Cursor {
        source_thread: String,
        cursor: ThreadCursor,
    },
    /// One log line of the thread.
    Log {
        source_thread: String,
        event: LogEvent,
    },
    /// One `text_append` frame.
    TextAppend { frame: TextAppendInput },
    /// The item's (or, without `item_id`, every) unfinished tool output ended under `run_id`.
    FinishToolOutputs {
        source_thread: String,
        run_id: String,
        item_id: Option<String>,
    },
    /// Forget the thread's lines, live text and tool outputs.
    ResetSource { source_thread: String },
}

impl IngestFrame {
    /// UTF-8 bytes of streamed text the frame carries (the heartbeat's byte count).
    pub(crate) fn text_bytes(&self) -> u64 {
        match self {
            Self::TextAppend { frame } => frame.text.len() as u64,
            _ => 0,
        }
    }
}

/// What one `ingest_batch` call did.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct IngestReport {
    /// Frames in the batch.
    pub frames: u64,
    /// Frames the scope took.
    pub applied: u64,
    /// Frames for a scope the engine does not hold, or a thread outside it.
    pub ignored: u64,
    /// `text_append` frames that need a `resync_item` (each also queues `ResyncNeeded`).
    pub resyncs: u64,
    /// Cursors that started a new epoch (each also queues `SourceReset`).
    pub epoch_changes: u64,
    /// The revision of the latest queued change after the batch.
    pub revision: u64,
    /// Changes queued and not yet drained after the batch.
    pub pending_changes: u64,
}

/// A wake-up: changes are queued. Call `drain_changes` (from any thread) until `has_more` is false.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ChangeSignal {
    pub revision: u64,
    pub pending_changes: u64,
}

/// Frames the native side took off the socket since the last signal, so the JavaScript wire can count the
/// socket as alive (`watchdog.touch()` in wire.ts, `touchGovernorLease()` in penSocket.ts) while Rust consumes
/// the deltas.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TransportActivity {
    /// 1 for the first signal, then +1 per signal.
    pub sequence: u64,
    /// Frames and streamed text bytes since the previous signal.
    pub frames: u64,
    pub bytes: u64,
    /// Frames and bytes since the engine was built.
    pub total_frames: u64,
    pub total_bytes: u64,
}

/// One page request for `snapshot_window`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct WindowRequest {
    /// One source thread, or every source thread the scope holds state for.
    pub source_thread: Option<String>,
    /// Return entries after this key (`next` of the previous page; `None` for the first page).
    pub after: Option<WindowCursor>,
    /// Bytes of text to return at most (each entry also costs 64); clamped to `max_snapshot_bytes`. An entry larger
    /// than the budget comes alone on its page.
    pub byte_budget: u64,
}

/// The key of one window entry. Pages list entries in `(source_thread, lane, item_id)` order and continue after a
/// key, never at a position, so an item added or removed between pages never shifts another item off a page.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, uniffi::Record)]
pub struct WindowCursor {
    pub source_thread: String,
    pub lane: StreamLane,
    pub item_id: String,
}

/// A held value of one item.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum WindowEntry {
    Text { snapshot: TextSnapshot },
    ToolOutput { snapshot: ToolOutputSnapshot },
}

impl WindowEntry {
    pub(crate) fn cursor(&self) -> WindowCursor {
        let (item, lane) = match self {
            Self::Text { snapshot } => (&snapshot.item, StreamLane::Text),
            Self::ToolOutput { snapshot } => (&snapshot.item, StreamLane::ToolOutput),
        };
        WindowCursor {
            source_thread: item.source_thread.clone(),
            lane,
            item_id: item.item_id.clone(),
        }
    }

    pub(crate) fn cost(&self) -> u64 {
        let text = match self {
            Self::Text { snapshot } => snapshot.text.len(),
            Self::ToolOutput { snapshot } => snapshot.text.len(),
        };
        text as u64 + CHANGE_OVERHEAD_BYTES
    }
}

/// A source thread the window covers.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SourceWindow {
    pub source_thread: String,
    pub newest_run_id: Option<String>,
}

/// One page of what a scope holds, taken under one lock at `revision`. Pages of one window may come from different
/// revisions; each holds its own entries as they were at its revision.
///
/// Changes queued before a page and not drained yet still come out of `drain_changes`. Apply them, once the last page
/// is in, as follows and the held state equals the engine's once a drained batch reaches the last page's `revision`:
/// `TextAppended` appends only the UTF-16 units past the held end (`offset` past the held end, or an item not
/// held: skip it, a later reset or replace of that item is queued), `ItemCleared` and `ToolOutputFinished` of an
/// item not held are no-ops, every other change applies as usual.
/// Every entry carries its base (`TextSnapshot::base_utf16`, `ToolOutputSnapshot::base`): the held end the rule above
/// compares offsets with is `base + utf16 length of text`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ScopeWindow {
    pub revision: u64,
    pub sources: Vec<SourceWindow>,
    pub entries: Vec<WindowEntry>,
    /// `after` for the next page, `None` on the last page.
    pub next: Option<WindowCursor>,
}

/// Counters for diagnostics.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct EngineStats {
    pub revision: u64,
    pub pending_changes: u64,
    pub scopes: u64,
    /// A change listener is set.
    pub change_listener: bool,
    pub activity_listeners: u64,
    /// Listener calls that panicked or threw (each is caught and skipped).
    pub listener_failures: u64,
    /// Subscriptions routed to a scope (`route_subscription`).
    pub routes: u64,
    /// Items of routed subscriptions whose text stays with JavaScript (they started before the route).
    pub js_items: u64,
    /// Raw frames `classify_and_ingest_raw` kept from JavaScript (`Consumed`).
    pub raw_consumed: u64,
    /// Raw frames of a routed subscription that were malformed (passed on to JavaScript untouched).
    pub raw_rejected: u64,
}

/// What `ClientCoreEngine::trim_memory` left held.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct EngineTrimReport {
    /// Scopes still held (a trim removes none: every held scope has a route or an explicit owner).
    pub scopes: u64,
    /// Subscriptions still routed.
    pub routes: u64,
    /// Changes still queued for the drainer (a trim drops none).
    pub pending_changes: u64,
}

/// Where a raw frame goes after `classify_and_ingest_raw`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum RawIngestAction {
    /// Rust applied it; do not pass it to JavaScript (a routed `text_append`).
    Consumed,
    /// Rust did not take it; pass it to JavaScript as today.
    Passthrough,
    /// Rust applied it and JavaScript needs it too (routed log lines, resets and cursors).
    ConsumedAndPassthrough,
}

impl RawIngestAction {
    /// True when the frame still goes to JavaScript.
    pub fn delivers_to_js(self) -> bool {
        !matches!(self, Self::Consumed)
    }
}

/// What `classify_and_ingest_raw` decided for one frame.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RawIngestDecision {
    pub action: RawIngestAction,
    /// A consumed `text_append` the reducer could not place (a gap or a mismatch): send `resync_needed.frame` on the
    /// same socket, since JavaScript never saw the frame and will not ask.
    pub resync_needed: Option<ResyncRequest>,
}

impl RawIngestDecision {
    /// Pass the frame on untouched.
    pub fn passthrough() -> Self {
        Self {
            action: RawIngestAction::Passthrough,
            resync_needed: None,
        }
    }
}

/// The item a consumed `text_append` needs again from the host.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ResyncRequest {
    pub sub_id: String,
    pub thread_id: String,
    pub item_id: String,
    /// The `resync_item` client frame to send, as JSON text.
    pub frame: String,
}
