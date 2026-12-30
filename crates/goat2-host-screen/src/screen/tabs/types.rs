//! Shared state types, call context, and framing/budget constants for screen-cell tab calls.

use super::ref_guard;
use super::shot_map::ShotMap;
use goat2_contracts::AgentCursorPoint;
use goat2_contracts::screen_relay::ScreenTabRef;
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use tokio::time::Instant;

use crate::cursor::ScreenCursorPhases;

pub(super) const DEFAULT_CURSOR_VIEWPORT: (f64, f64) = (1280.0, 800.0);

pub(super) const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// Upper ceiling on `totalChars` forwarded to desktop `observe()` / `read_page()`, leaving room
/// for JSON envelope overhead, element refs, JSON escaping, and multi-byte UTF-8 (CJK/emoji).
pub(super) const MAX_OBSERVE_TOTAL_CHARS: u32 = 24_000;

/// Upper ceiling on `elements` forwarded to desktop `observe()`. Each element entry carries its
/// host target and observation refs, so larger counts cannot fit in the default 64 KiB cell limit.
pub(super) const MAX_OBSERVE_ELEMENTS: u32 = 512;

/// Minimum JSON bytes budgeted per element entry when deriving a forwarding cap from `return_bytes`.
pub(super) const BYTES_PER_OBSERVE_ELEMENT: usize = 160;

/// Suffix appended when host-side observation truncation cuts text or trailing elements.
pub(super) const OBSERVATION_TRUNCATION_MARKER: &str = "…[truncated]";

/// Cap on duplicated `elements[i].name` JSON bytes during host-side truncation (`indexedText`
/// carries the remaining text up to the cell return budget).
pub(super) const TRUNCATED_ELEMENT_NAME_MAX_JSON_BYTES: usize = 256;

/// Byte overhead of the `{"v":...}` result wrapper checked by the screen cell against `return_bytes`.
pub(super) const RESULT_WRAPPER_BYTES: usize = r#"{"v":}"#.len();

/// Bounded per-attempt response timeout for `list_tabs` so a stalled preview relay never hangs
/// until the 30s outer cell deadline (`DF-804`).
pub(super) const LIST_TABS_ATTEMPT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(4);
/// Maximum attempts for read-only `list_tabs` (initial attempt + 1 clean recovery retry).
pub(super) const LIST_TABS_MAX_ATTEMPTS: usize = 2;
/// Minimum remaining cell budget required to attempt a `list_tabs` recovery retry.
pub(super) const LIST_TABS_RETRY_MIN_REMAINING: std::time::Duration =
    std::time::Duration::from_millis(250);
/// Outer backstop grace past an RPC deadline in case a `TabPort` implementation hangs.
pub(super) const RELAY_TIMEOUT_GRACE: std::time::Duration = std::time::Duration::from_millis(50);

/// One rendered element row retained from a tab's latest observation for safe diffing.
#[derive(Clone)]
pub(super) struct StoredTabObservationRow {
    pub(super) index: usize,
    pub(super) key: (Option<String>, u64),
    /// Where the row's body is in the snapshot's text.
    pub(super) body: std::ops::Range<usize>,
    pub(super) metadata_sig: String,
    /// What the row says besides its words.
    pub(super) state: String,
    /// Whether the agent has been shown the row; false for one the host cut from a long page.
    pub(super) shown: bool,
}

/// A row whose words no diff can compare: the backend cut them or stopped before it. It keeps its number.
#[derive(Clone)]
pub(super) struct PartialRow {
    pub(super) index: usize,
    pub(super) key: (Option<String>, u64),
    pub(super) state: String,
    pub(super) shown: bool,
}

/// Snapshot of a tab's latest observation used to compute `+`/`~`/`-` diffs safely.
#[derive(Clone)]
pub(super) struct StoredTabObservation {
    pub(super) generation: u64,
    pub(super) guard: Option<ref_guard::RefGuard>,
    pub(super) observation_id: String,
    pub(super) surface_generation: Option<u64>,
    pub(super) url: Option<String>,
    pub(super) interactive_only: bool,
    pub(super) full_page: bool,
    pub(super) scope: Option<String>,
    pub(super) frames: BTreeSet<Option<String>>,
    pub(super) frame_list: Option<Value>,
    pub(super) scroll_line: Option<String>,
    /// The numbered rows, one per line. Shared, so keeping or copying a snapshot copies no row.
    pub(super) text: Arc<String>,
    pub(super) rows: Vec<StoredTabObservationRow>,
    pub(super) partial_rows: Vec<PartialRow>,
    pub(super) next_index: usize,
    /// The backend stopped before the end of the page or shortened a text.
    pub(super) cut: bool,
    /// The backend cut the page without saying where, or none of it could be shown: the rows cannot be a diff base.
    pub(super) truncated: bool,
}

impl StoredTabObservation {
    pub(super) fn body(&self, row: &StoredTabObservationRow) -> &str {
        &self.text[row.body.clone()]
    }
}

/// A tab targetRef the host minted for an open or select, and the desktop tab it names.
pub(in crate::screen) type ElementRect = (f64, f64, f64, f64);

pub(in crate::screen) struct StoredTab {
    pub(super) minted: Value,
    pub(super) tab: ScreenTabRef,
    pub(super) last_url: Option<String>,
    /// A call that may have moved the page returned no URL, so last_url may name an earlier page (Part 4-2).
    pub(super) url_stale: bool,
    pub(super) viewport: Option<(f64, f64)>,
    pub(super) screenshot_viewport: Option<(u64, f64, f64)>,
    /// The pictures delivered to this binding, newest last: how their pixels map to the page.
    pub(super) shots: std::collections::VecDeque<ShotMap>,
    pub(super) element_centers: HashMap<(Option<String>, u64), (f64, f64)>,
    pub(super) element_bounds: HashMap<(Option<String>, u64), ElementRect>,
    pub(super) last_point: Option<AgentCursorPoint>,
    pub(super) last_observation: Option<StoredTabObservation>,
    pub(super) staged_uploads: Vec<super::super::upload_guard::StagedUploadDir>,
}

pub(super) fn first_arg(frame: &Value) -> Value {
    frame["args"]
        .as_array()
        .and_then(|a| a.first())
        .cloned()
        .unwrap_or_else(|| json!({}))
}

/// Whether a call names a tab target (in the frame or its argument).
pub(in crate::screen) fn is_tab_target(frame: &Value) -> bool {
    let kind =
        |v: Option<&Value>| v.and_then(|r| r.get("kind")).and_then(Value::as_str) == Some("tab");
    kind(frame.get("targetRef")) || kind(first_arg(frame).get("targetRef"))
}

pub(in crate::screen) struct TabCallCtx<'a> {
    pub thread: &'a str,
    pub run_id: &'a str,
    pub turn_id: &'a str,
    pub cell_id: &'a str,
    pub call_id: u64,
    pub deadline: Instant,
    pub return_bytes: usize,
    pub image_bytes: usize,
    pub cursor_phases: Option<&'a ScreenCursorPhases>,
    pub secret_requests: Option<&'a crate::secrets::SecretRequests>,
    pub binding_hints: &'a super::super::ScreenBindingHints,
    pub upload_roots: &'a [std::path::PathBuf],
    pub site_notes: Option<&'a super::super::site_notes::SiteNotesStore>,
    /// The person's live agent browser policy; checked before anything else in `call_impl`.
    pub browser_policy: &'a dyn super::super::browser_policy::BrowserPolicySource,
}

/// Reply from a host tab call, including any reserved `(thread, origin)` site-note deliveries
/// that the frame sender must roll back if sending the reply frame fails.
pub(in crate::screen) struct TabCallReply<'a> {
    pub(in crate::screen) mutation: Option<ref_guard::PendingMutation<'a>>,
    pub(in crate::screen) body: Value,
    pub(in crate::screen) may_have_landed: bool,
    pub(in crate::screen) delivered_site_note_origins: Vec<String>,
}

/// Pre-dispatch clipboard ownership check for tab paste chords.
pub(in crate::screen) enum TabClipboardPaste<'a> {
    NotPaste,
    Paste(Option<&'a dyn super::super::app_port::AppEngine>),
}

pub(super) struct CallDelivery<'a> {
    pub(super) mutation: ref_guard::PendingMutation<'a>,
    pub(super) clipboard_paste: TabClipboardPaste<'a>,
    pub(super) delivered_site_note_origins: Vec<String>,
}
