//! Port of the app half of v1 apps/server/src/screenCode/ScreenObservations.ts @ 916b5ccc1b2: the
//! host-owned index that mints observation and element ids for app reads, resolves an element ref
//! back to its driver token and a screenshot point back to window coordinates, and renders a
//! draft into the wire observation within the tree budget (an over-budget app read gives up its
//! url, its title, then elements in DesktopObservationBudget's order).
//!
//! Left to the tab side (lane P3-S): normalizeTabSnapshot, the tab query filter, Playwright ref
//! numbering, tab generations and droppedDetail. v1's app callers always pass a diff as
//! prediffed with its base (DesktopObserveLatency.ts:812-814), so the TabObservationDiff path a
//! non-prediffed diff would take is not reachable for apps; here it resets to a full read.
//!
//! Sizes are measured as v1 measures them: the byte length of the JSON text, with whole numbers
//! written without a fraction (js_number), and text cut at a UTF-8 byte boundary the way Node's
//! Buffer cut decodes it (a split character becomes U+FFFD).

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::{Map, Value, json};

use super::observation_budget::{self as budget, Placed, Viewport};
use super::tree_text::{JS_S, line_start_markers, number};
use crate::cua::js::{utf16_len, utf16_prefix};

mod index;
mod screen_observations;
mod snapshot_delta;
#[allow(unused_imports, reason = "the parent re-exports what index defines")]
pub use index::*;
#[allow(
    unused_imports,
    reason = "the parent re-exports what screen_observations defines"
)]
use screen_observations::*;

/// A JavaScript number as JSON.stringify writes it: whole numbers without a fraction.
pub fn js_number(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 9_007_199_254_740_992.0 {
        json!(value as i64)
    } else {
        json!(value)
    }
}

/// Text over max UTF-16 units keeps its start and its end, where a field's newest text is.
pub fn clip_middle(text: &str, max: usize) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    if units.len() <= max {
        return text.to_owned();
    }
    let kept = max as i64 - utf16_len(&format!("…[{} characters omitted]…", units.len())) as i64;
    let mut head = (kept as f64 / 2.0).ceil() as i64;
    let mut tail = units.len() as i64 - (kept - head);
    // Never split a surrogate pair.
    let unit = |at: i64| {
        usize::try_from(at)
            .ok()
            .and_then(|at| units.get(at).copied())
    };
    if unit(head - 1).is_some_and(|u| (0xD800..=0xDBFF).contains(&u)) {
        head -= 1;
    }
    if unit(tail).is_some_and(|u| (0xDC00..=0xDFFF).contains(&u)) {
        tail += 1;
    }
    let slice = |from: i64, to: i64| {
        let len = units.len() as i64;
        let clamp = |v: i64| if v < 0 { (len + v).max(0) } else { v.min(len) } as usize;
        let (from, to) = (clamp(from), clamp(to));
        if from >= to {
            String::new()
        } else {
            String::from_utf16_lossy(&units[from..to])
        }
    };
    let cut = slice(head, tail);
    let pairs = cut
        .encode_utf16()
        .collect::<Vec<_>>()
        .windows(2)
        .filter(|w| (0xD800..=0xDBFF).contains(&w[0]) && (0xDC00..=0xDFFF).contains(&w[1]))
        .count();
    let omitted = utf16_len(&cut) - pairs;
    format!(
        "{}…[{omitted} characters omitted]…{}",
        slice(0, head),
        slice(tail, units.len() as i64)
    )
}

/// The state of a switch, checkbox or toggle button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Toggled {
    On,
    Off,
    /// Mixed, not reported, or reported in two ways that disagree.
    Unclear,
}

/// One element of an app read before ids are minted (v1 ScreenObservationDraft elements).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DraftElement {
    pub role: String,
    pub name: String,
    pub text: Option<String>,
    pub driver_token: String,
    /// The number the tree text shows for this element; its position when absent.
    pub index: Option<usize>,
    pub actions: Option<Vec<String>>,
    pub enabled: Option<bool>,
    pub selected: Option<bool>,
    /// None for an element that is not a toggle. The read's text shows it; no field carries it.
    pub toggled: Option<Toggled>,
    pub focused: Option<bool>,
    pub selected_text: Option<String>,
    /// (location, length)
    pub selected_text_range: Option<(f64, f64)>,
    pub value_description: Option<String>,
    pub url: Option<String>,
    /// The element's frame in window points ({x, y, width, height}), passed through as read.
    pub frame: Option<Value>,
    pub range: Option<Value>,
    pub parent: Option<usize>,
    pub id: Option<String>,
    /// v1 DesktopRow extras the renderer never shows: the title a label pairing took, whether the
    /// name was lifted from text under the element, and the driver's raw action names.
    pub pairing_title: Option<String>,
    pub lifted: bool,
    pub raw_actions: Option<Vec<String>>,
}

/// v1 ScreenObservationDraft for an app target.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ObservationDraft {
    /// The wire ScreenTargetRef, as the observation repeats it.
    pub target_ref: Value,
    pub target_id: String,
    pub target_generation: u64,
    pub surface_generation: u64,
    pub indexed_text: String,
    pub complete: bool,
    pub truncated: bool,
    pub loading: bool,
    pub title: Option<String>,
    pub url: Option<String>,
    pub lineage: Option<String>,
    /// Regions the source left out ({kind, detail?} records).
    pub omitted: Vec<Value>,
    pub roles_present: Option<Vec<String>>,
    /// The window's screen bounds: elements outside them go before visible ones.
    pub viewport: Option<Viewport>,
    /// Each element's screen frame by index, for that cut; the elements' own frames are window points.
    pub screen_frames: Option<HashMap<usize, Viewport>>,
    pub elements: Vec<DraftElement>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Full,
    Diff,
    Query,
}

impl Mode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Diff => "diff",
            Self::Query => "query",
        }
    }
}

#[derive(Debug, Clone)]
pub struct RenderInput {
    pub draft: ObservationDraft,
    pub mode: Mode,
    pub base_observation_id: Option<String>,
    /// The draft is already a diff against base_observation_id, made by the driver.
    pub prediffed: bool,
    /// Why a read the caller asked to diff came back full.
    pub reset_reason: Option<String>,
    /// What the read covered; None means the whole window.
    pub scope: Option<String>,
    /// The observation this one continues as a later page of the same read.
    pub page: Option<String>,
    pub tree_bytes: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RenderError {
    #[error("Screen observation metadata exceeds tree budget")]
    MetadataOverBudget,
    #[error("Screen observation page outlived its read")]
    PageOutlivedRead,
}

#[derive(Debug, Clone)]
struct Previous {
    observation_id: String,
    scope: String,
    complete: bool,
    truncated: bool,
    draft: ObservationDraft,
}

/// A rendered element and what the budget loop needs from it.
struct Rendered {
    index: usize,
    parent: Option<usize>,
    ref_id: String,
    json: Map<String, Value>,
    json_bytes: usize,
    budget: Placed,
}

fn json_len(value: &impl serde::Serialize) -> usize {
    serde_json::to_vec(value).map_or(usize::MAX, |b| b.len())
}

fn json_string_content_len(value: &str) -> usize {
    value
        .bytes()
        .map(|byte| match byte {
            b'"' | b'\\' | b'\n' | b'\r' | b'\t' | 8 | 12 => 2,
            0..=31 => 6,
            _ => 1,
        })
        .sum()
}

#[cfg(test)]
thread_local! {
    static REFERENCE_BUDGET: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Buffer.from(value).subarray(0, bytes).toString(): a cut through a character decodes as U+FFFD.
fn cut_utf8(value: &str, bytes: usize) -> String {
    let bytes = bytes.min(value.len());
    String::from_utf8_lossy(&value.as_bytes()[..bytes]).into_owned()
}

fn editable_role(role: &str) -> bool {
    matches!(
        role.to_ascii_lowercase().as_str(),
        "textbox" | "searchbox" | "combobox" | "spinbutton" | "slider"
    )
}

#[allow(
    clippy::expect_used,
    reason = "literal pattern; literal_pattern_tests forces it to compile"
)]
static ACTIONS_LIST: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r" actions=\[[^\]]*\]").expect("valid regex"));
#[allow(
    clippy::expect_used,
    reason = "literal pattern; literal_pattern_tests forces it to compile"
)]
static PREDIFF_MARKER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([+~]) \[([0-9]+)\] ").expect("valid regex"));
#[allow(
    clippy::expect_used,
    reason = "literal pattern; literal_pattern_tests forces it to compile"
)]
static ROW_MARKER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"^([{JS_S}]*- )\[([0-9]+)\] ")).expect("valid regex"));

/// v1 ScreenObservations, for app targets.
pub struct ScreenObservations {
    pub index: ObservationIndex,
    previous: HashMap<String, Previous>,
    snapshots: snapshot_delta::SnapshotStore,
    /// Mints observation and element ids (v1 NodeCrypto.randomUUID).
    next_id: Box<dyn FnMut() -> String + Send>,
}

impl Default for ScreenObservations {
    fn default() -> Self {
        Self::with_ids(|| uuid::Uuid::new_v4().to_string())
    }
}

impl std::fmt::Debug for ScreenObservations {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScreenObservations")
            .field("index", &self.index)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod ancestor_tests;

#[cfg(test)]
mod literal_pattern_tests {
    #[test]
    fn literal_patterns_compile() {
        std::sync::LazyLock::force(&super::ACTIONS_LIST);
        std::sync::LazyLock::force(&super::PREDIFF_MARKER);
        std::sync::LazyLock::force(&super::ROW_MARKER);
    }
}
