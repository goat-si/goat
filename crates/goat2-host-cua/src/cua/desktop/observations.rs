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

/// v1 ScreenElementRef.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElementRef {
    pub id: String,
    pub target_id: String,
    pub observation_id: String,
    pub surface_generation: u64,
}

/// v1 ScreenPointRef.
#[derive(Debug, Clone, PartialEq)]
pub struct PointRef {
    pub observation_id: String,
    pub region_id: String,
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegionKind {
    Window,
    Viewport,
    Document,
    Element,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RegionBounds {
    pub kind: Option<RegionKind>,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub pixel_width: Option<f64>,
    pub pixel_height: Option<f64>,
    pub scale: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Region {
    kind: Option<RegionKind>,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    pixel_width: f64,
    pixel_height: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedPoint<'a> {
    pub target_id: &'a str,
    pub x: f64,
    pub y: f64,
    pub document: bool,
}

const MAX_OBSERVATION_TARGETS: usize = 32;
const MAX_OBSERVATION_PAGES: usize = 32;

#[derive(Debug)]
struct IndexEntry {
    observation_id: String,
    /// Later pages of the same read, by the ref ids each one issued.
    page_of: HashMap<String, String>,
    surface_generation: u64,
    tokens: HashMap<String, String>,
    editable: HashSet<String>,
    /// In insertion order, as v1's Map.
    regions: Vec<(String, Region)>,
    pages: VecDeque<(String, Vec<String>)>,
    last_used: AtomicU64,
    last_access: Mutex<Instant>,
}

impl Default for IndexEntry {
    fn default() -> Self {
        Self {
            observation_id: String::new(),
            page_of: HashMap::new(),
            surface_generation: 0,
            tokens: HashMap::new(),
            editable: HashSet::new(),
            regions: Vec::new(),
            pages: VecDeque::new(),
            last_used: AtomicU64::new(0),
            last_access: Mutex::new(Instant::now()),
        }
    }
}

/// v1 ObservationIndex. Targets keep JavaScript Map order: a target set again keeps its place.
#[derive(Debug, Default)]
pub struct ObservationIndex {
    by_target: Vec<(String, IndexEntry)>,
    clock: AtomicU64,
}

impl ObservationIndex {
    fn touch(&self, entry: &IndexEntry) {
        entry.last_used.fetch_max(
            self.clock.fetch_add(1, Ordering::Relaxed),
            Ordering::Relaxed,
        );
        *entry.last_access.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
    }
    fn entry(&self, target_id: &str) -> Option<&IndexEntry> {
        self.by_target
            .iter()
            .find(|(id, _)| id == target_id)
            .map(|(_, e)| {
                self.touch(e);
                e
            })
    }
    fn entry_mut(&mut self, target_id: &str) -> Option<&mut IndexEntry> {
        let tick = self.clock.fetch_add(1, Ordering::Relaxed);
        self.by_target
            .iter_mut()
            .find(|(id, _)| id == target_id)
            .map(|(_, e)| {
                e.last_used.store(tick, Ordering::Relaxed);
                *e.last_access.get_mut().unwrap_or_else(|e| e.into_inner()) = Instant::now();
                e
            })
    }

    pub fn put(
        &mut self,
        target_id: &str,
        observation_id: &str,
        surface_generation: u64,
        tokens: HashMap<String, String>,
        editable: HashSet<String>,
    ) {
        let tick = self.clock.fetch_add(1, Ordering::Relaxed);
        let entry = IndexEntry {
            observation_id: observation_id.to_owned(),
            surface_generation,
            tokens,
            editable,
            last_used: AtomicU64::new(tick),
            ..IndexEntry::default()
        };
        match self.by_target.iter_mut().find(|(id, _)| id == target_id) {
            Some((_, existing)) => *existing = entry,
            None => self.by_target.push((target_id.to_owned(), entry)),
        }
        if self.by_target.len() > MAX_OBSERVATION_TARGETS {
            let oldest = self
                .by_target
                .iter()
                .enumerate()
                .min_by_key(|(_, (_, e))| e.last_used.load(Ordering::Relaxed))
                .map(|(i, _)| i)
                .expect("nonempty");
            self.by_target.remove(oldest);
        }
    }

    /// Adds a later page of the target's current read; false when that read is no longer current.
    pub fn add_page(
        &mut self,
        target_id: &str,
        base_observation_id: &str,
        observation_id: &str,
        tokens: &HashMap<String, String>,
        editable: &HashSet<String>,
    ) -> bool {
        let Some(entry) = self.entry_mut(target_id) else {
            return false;
        };
        if entry.observation_id != base_observation_id {
            return false;
        }
        for (id, token) in tokens {
            entry.tokens.insert(id.clone(), token.clone());
            entry.page_of.insert(id.clone(), observation_id.to_owned());
            entry.editable.remove(id);
        }
        entry.editable.extend(
            editable
                .iter()
                .filter(|id| tokens.contains_key(*id))
                .cloned(),
        );
        entry
            .pages
            .push_back((observation_id.to_owned(), tokens.keys().cloned().collect()));
        while entry.pages.len() > MAX_OBSERVATION_PAGES {
            let (page, ids) = entry.pages.pop_front().expect("page exists");
            for id in ids {
                if entry.page_of.get(&id) == Some(&page)
                    && !entry.pages.iter().any(|(_, ids)| ids.contains(&id))
                {
                    entry.page_of.remove(&id);
                    entry.tokens.remove(&id);
                    entry.editable.remove(&id);
                }
            }
        }
        true
    }

    /// The entry when the ref was issued by that observation: the read, or the page that carried it.
    fn current(&self, element: &ElementRef) -> Option<&IndexEntry> {
        let entry = self.entry(&element.target_id)?;
        let issued_by = entry
            .page_of
            .get(&element.id)
            .unwrap_or(&entry.observation_id);
        (*issued_by == element.observation_id
            && entry.surface_generation == element.surface_generation)
            .then_some(entry)
    }

    pub fn resolve_element(&self, element: &ElementRef) -> Option<&str> {
        self.current(element)?
            .tokens
            .get(&element.id)
            .map(String::as_str)
    }

    pub fn is_editable(&self, element: &ElementRef) -> bool {
        self.current(element)
            .is_some_and(|e| e.editable.contains(&element.id))
    }

    pub fn put_region(
        &mut self,
        target_id: &str,
        observation_id: &str,
        region_id: &str,
        bounds: RegionBounds,
    ) -> bool {
        let Some(entry) = self.entry_mut(target_id) else {
            return false;
        };
        if entry.observation_id != observation_id
            || ![bounds.x, bounds.y, bounds.width, bounds.height]
                .iter()
                .all(|v| v.is_finite())
            || bounds.width <= 0.0
            || bounds.height <= 0.0
        {
            return false;
        }
        let scale = bounds.scale.unwrap_or(1.0);
        let region = Region {
            kind: bounds.kind,
            x: bounds.x,
            y: bounds.y,
            width: bounds.width,
            height: bounds.height,
            pixel_width: bounds.pixel_width.unwrap_or(bounds.width * scale),
            pixel_height: bounds.pixel_height.unwrap_or(bounds.height * scale),
        };
        match entry.regions.iter_mut().find(|(id, _)| id == region_id) {
            Some((_, existing)) => *existing = region,
            None => entry.regions.push((region_id.to_owned(), region)),
        }
        true
    }

    pub fn resolve_point(&self, point: &PointRef) -> Option<ResolvedPoint<'_>> {
        if !point.x.is_finite() || !point.y.is_finite() {
            return None;
        }
        for (target_id, entry) in &self.by_target {
            if entry.observation_id != point.observation_id {
                continue;
            }
            let (_, bounds) = entry
                .regions
                .iter()
                .find(|(id, _)| *id == point.region_id)?;
            if point.x < 0.0
                || point.y < 0.0
                || point.x >= bounds.pixel_width
                || point.y >= bounds.pixel_height
            {
                return None;
            }
            self.touch(entry);
            return Some(ResolvedPoint {
                target_id,
                x: bounds.x + (point.x * bounds.width) / bounds.pixel_width,
                y: bounds.y + (point.y * bounds.height) / bounds.pixel_height,
                document: bounds.kind == Some(RegionKind::Document),
            });
        }
        None
    }

    pub fn invalidate_target(&mut self, target_id: &str) {
        self.by_target.retain(|(id, _)| id != target_id);
    }

    /// Screenshot points name pixels, which any input can scroll or replace; element refs remain.
    pub fn invalidate_points(&mut self, target_id: &str) {
        if let Some(entry) = self.entry_mut(target_id) {
            entry.regions.clear();
        }
    }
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

static ACTIONS_LIST: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r" actions=\[[^\]]*\]").expect("valid regex"));
static PREDIFF_MARKER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([+~]) \[([0-9]+)\] ").expect("valid regex"));
static ROW_MARKER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"^([{JS_S}]*- )\[([0-9]+)\] ")).expect("valid regex"));

/// v1 ScreenObservations, for app targets.
pub struct ScreenObservations {
    pub index: ObservationIndex,
    previous: HashMap<String, Previous>,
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

impl ScreenObservations {
    /// With an id source of its own (tests use 36-character counters, as long as a UUID).
    pub fn with_ids(next_id: impl FnMut() -> String + Send + 'static) -> Self {
        Self {
            index: ObservationIndex::default(),
            previous: HashMap::new(),
            next_id: Box::new(next_id),
        }
    }

    pub fn evict_target(&mut self, target_id: &str) {
        self.index.invalidate_target(target_id);
        self.previous.remove(target_id);
    }

    #[allow(dead_code)] // Wired in Wave 3B.
    pub(crate) fn evict_stale(&mut self, active: &HashSet<String>, now: Instant, ttl: Duration) {
        self.index.by_target.retain(|(id, entry)| {
            active.contains(id)
                && now.saturating_duration_since(
                    *entry.last_access.lock().unwrap_or_else(|e| e.into_inner()),
                ) < ttl
        });
        self.previous
            .retain(|id, _| self.index.by_target.iter().any(|(target, _)| target == id));
    }

    pub fn render_observation(&mut self, input: RenderInput) -> Result<Value, RenderError> {
        let draft = &input.draft;
        let old = self.previous.get(&draft.target_id);
        let mut mode = input.mode;
        let mut reset_reason = input.reset_reason.clone();
        let scope = input.scope.clone().unwrap_or_else(|| "window".to_owned());
        // An app query or page arrives already filtered by the host.
        let selected = &draft.elements;
        let rendered_text = draft.indexed_text.as_str();
        // A diff against a read of another scope would report filtered rows as removed.
        if mode == Mode::Diff && !input.prediffed && old.is_some_and(|o| o.scope != scope) {
            mode = Mode::Full;
            reset_reason = Some("scope_changed".to_owned());
        }
        if mode == Mode::Diff && !input.prediffed {
            let valid = old.is_some_and(|old| {
                Some(&old.observation_id) == input.base_observation_id.as_ref()
                    && old.complete
                    && !old.truncated
                    && draft.complete
                    && !draft.truncated
                    && old.draft.lineage == draft.lineage
                    && old.draft.target_generation == draft.target_generation
                    && old.draft.surface_generation == draft.surface_generation
            });
            // Unreachable from v1's app callers (see the module note): a valid base would take
            // v1's tab diff, which app reads never use.
            reset_reason = Some(
                if valid {
                    "ambiguous_rows"
                } else {
                    "lineage_or_completeness_changed"
                }
                .to_owned(),
            );
            mode = Mode::Full;
        }
        let observation_id = (self.next_id)();
        let next_id = &mut self.next_id;
        let mut tokens: HashMap<String, String> = HashMap::new();
        let mut editable: HashSet<String> = HashSet::new();
        let mut elements: Vec<Rendered> = selected
            .iter()
            .take(4096)
            .enumerate()
            .map(|(position, element)| {
                let id = next_id();
                tokens.insert(id.clone(), element.driver_token.clone());
                if editable_role(&element.role) {
                    editable.insert(id.clone());
                }
                let index = element.index.unwrap_or(position);
                let role = utf16_prefix(&element.role, 200).to_owned();
                let name = utf16_prefix(&element.name, 1024).to_owned();
                let mut json = Map::new();
                json.insert("index".into(), json!(index));
                json.insert("role".into(), json!(role));
                json.insert("name".into(), json!(name));
                if let Some(text) = &element.text {
                    json.insert("text".into(), json!(clip_middle(text, 4096)));
                }
                if let Some(actions) = &element.actions {
                    let actions: Vec<&str> = actions
                        .iter()
                        .take(16)
                        .map(|a| utf16_prefix(a, 80))
                        .collect();
                    json.insert("actions".into(), json!(actions));
                }
                for (key, value) in [
                    ("enabled", element.enabled),
                    ("selected", element.selected),
                    ("focused", element.focused),
                ] {
                    if let Some(value) = value {
                        json.insert(key.into(), json!(value));
                    }
                }
                if let Some(text) = &element.selected_text {
                    json.insert("selectedText".into(), json!(utf16_prefix(text, 4096)));
                }
                if let Some((location, length)) = element.selected_text_range {
                    json.insert(
                        "selectedTextRange".into(),
                        json!({"location": js_number(location), "length": js_number(length)}),
                    );
                }
                if let Some(text) = &element.value_description {
                    json.insert("valueDescription".into(), json!(utf16_prefix(text, 1024)));
                }
                if let Some(url) = &element.url {
                    json.insert("url".into(), json!(utf16_prefix(url, 8192)));
                }
                if let Some(frame) = &element.frame {
                    json.insert("frame".into(), frame.clone());
                }
                if let Some(range) = &element.range {
                    json.insert("range".into(), range.clone());
                }
                if let Some(parent) = element.parent {
                    json.insert("parent".into(), json!(parent));
                }
                if let Some(ax) = &element.id {
                    json.insert("id".into(), json!(utf16_prefix(ax, 400)));
                }
                json.insert(
                    "ref".into(),
                    json!({
                        "id": id,
                        "targetId": draft.target_id,
                        "observationId": observation_id,
                        "surfaceGeneration": draft.surface_generation,
                    }),
                );
                let frame = element.frame.as_ref().and_then(|f| {
                    Some(Viewport {
                        x: f.get("x")?.as_f64()?,
                        y: f.get("y")?.as_f64()?,
                        width: f.get("width")?.as_f64()?,
                        height: f.get("height")?.as_f64()?,
                    })
                });
                let json_bytes = json_len(&json);
                Rendered {
                    index,
                    parent: element.parent,
                    ref_id: id,
                    budget: Placed {
                        index,
                        role,
                        name,
                        actions: element.actions.clone(),
                        frame,
                    },
                    json,
                    json_bytes,
                }
            })
            .collect();
        let tree_budget = input.tree_bytes.min(128 * 1024);
        let full_text = rendered_text.to_owned();
        let mut text = cut_utf8(&full_text, tree_budget);
        let mut title = draft
            .title
            .as_deref()
            .map(|t| utf16_prefix(t, 1024).to_owned());
        let mut url = draft
            .url
            .as_deref()
            .map(|u| utf16_prefix(u, 8192).to_owned());
        let mut truncated = draft.truncated
            || utf16_len(&text) != utf16_len(&full_text)
            || elements.len() != selected.len();
        let mut dropped: Vec<usize> = Vec::new();
        let draft_has_budget_omission = draft
            .omitted
            .iter()
            .any(|o| o.get("kind").and_then(Value::as_str) == Some("budget"));
        let build = |text: &str,
                     title: &Option<String>,
                     url: &Option<String>,
                     truncated: bool,
                     dropped: &[usize],
                     elements: &[Rendered]|
         -> Value {
            let mut omitted: Vec<Value> = draft.omitted.clone();
            if !dropped.is_empty() {
                let next = dropped.iter().copied().min();
                omitted
                    .push(json!({"kind": "budget", "detail": budget::cut_detail(dropped, next)}));
            }
            if truncated && !draft_has_budget_omission && dropped.is_empty() {
                omitted.push(json!({"kind": "budget"}));
            }
            omitted.truncate(16);
            let mut out = Map::new();
            out.insert("observationId".into(), json!(observation_id));
            out.insert("targetRef".into(), draft.target_ref.clone());
            out.insert("targetGeneration".into(), json!(draft.target_generation));
            out.insert("surfaceGeneration".into(), json!(draft.surface_generation));
            out.insert("mode".into(), json!(mode.as_str()));
            if mode == Mode::Diff
                && let Some(base) = input.base_observation_id.as_ref().filter(|b| !b.is_empty())
            {
                out.insert("baseObservationId".into(), json!(base));
            }
            if let Some(reason) = reset_reason.as_ref().filter(|r| !r.is_empty()) {
                out.insert("resetReason".into(), json!(reason));
            }
            out.insert("scope".into(), json!(scope));
            if !omitted.is_empty() {
                out.insert("omitted".into(), Value::Array(omitted));
            }
            if mode == Mode::Query {
                out.insert(
                    "incompleteSearch".into(),
                    json!(!draft.complete || truncated),
                );
            }
            if let Some(roles) = &draft.roles_present {
                out.insert("rolesPresent".into(), json!(roles));
            }
            out.insert("complete".into(), json!(draft.complete && !truncated));
            out.insert("loading".into(), json!(draft.loading));
            if let Some(title) = title {
                out.insert("title".into(), json!(title));
            }
            if let Some(url) = url {
                out.insert("url".into(), json!(url));
            }
            out.insert("truncated".into(), json!(truncated));
            out.insert("indexedText".into(), json!(text));
            out.insert(
                "elements".into(),
                Value::Array(
                    elements
                        .iter()
                        .map(|e| Value::Object(e.json.clone()))
                        .collect(),
                ),
            );
            Value::Object(out)
        };
        // The metadata is independent of the elements and text. Count cached element JSON
        // lengths and escaped text separately instead of serializing the whole tree repeatedly.
        let size = |text: &str,
                    title: &Option<String>,
                    url: &Option<String>,
                    truncated: bool,
                    dropped: &[usize],
                    elements: &[Rendered]| {
            let metadata = json_len(&build("", title, url, truncated, dropped, &[]));
            let length = metadata
                .saturating_add(json_string_content_len(text))
                .saturating_add(elements.iter().map(|e| e.json_bytes).sum::<usize>())
                .saturating_add(elements.len().saturating_sub(1));
            #[cfg(test)]
            {
                let reference = json_len(&build(text, title, url, truncated, dropped, elements));
                if REFERENCE_BUDGET.get() {
                    return reference;
                }
                assert_eq!(length, reference);
            }
            length
        };
        // An app read over budget gives up its url and title, then elements in the order
        // desktopCutOrder plans (chrome outlasts table body, visible outlasts off-window).
        if size(&text, &title, &url, truncated, &dropped, &elements) > tree_budget && url.is_some()
        {
            url = None;
            truncated = true;
        }
        if size(&text, &title, &url, truncated, &dropped, &elements) > tree_budget
            && title.is_some()
        {
            title = None;
            truncated = true;
        }
        if size(&text, &title, &url, truncated, &dropped, &elements) > tree_budget {
            let plain = ACTIONS_LIST
                .replace_all(rendered_text, "")
                .replace(" []", "");
            text = cut_utf8(&plain, tree_budget);
            let placed: Vec<Placed> = elements.iter().map(|e| e.budget.clone()).collect();
            let plan = budget::desktop_cut_order(
                &placed,
                &draft.indexed_text,
                draft.viewport,
                draft.screen_frames.as_ref(),
            );
            let sizes: HashMap<usize, usize> = elements
                .iter()
                .map(|e| (e.index, e.json_bytes + 1))
                .collect();
            let parents: HashMap<usize, usize> = elements
                .iter()
                .filter_map(|e| e.parent.map(|p| (e.index, p)))
                .collect();
            let words: HashMap<usize, String> = elements
                .iter()
                .map(|e| {
                    let name = e.json.get("name").and_then(Value::as_str).unwrap_or("");
                    let text = e.json.get("text").and_then(Value::as_str).unwrap_or("");
                    (
                        e.index,
                        if name.is_empty() { text } else { name }.to_owned(),
                    )
                })
                .collect();
            let compact: HashSet<usize> = plan.compact_rows.iter().copied().collect();
            let mut gone: HashSet<usize> = HashSet::new();
            let mut next = 0;
            // Elements may use what the text leaves, keeping at most 40% of the budget for the
            // text; the text is trimmed after, so elements are never all spent on a long text.
            let text_share = text.len().min(tree_budget * 2 / 5);
            let without_text = |title: &Option<String>,
                                url: &Option<String>,
                                truncated: bool,
                                dropped: &[usize],
                                elements: &[Rendered]| {
                size("", title, url, truncated, dropped, elements)
            };
            while without_text(&title, &url, truncated, &dropped, &elements)
                > tree_budget.saturating_sub(text_share)
                && next < plan.order.len()
            {
                let mut need = without_text(&title, &url, truncated, &dropped, &elements) as i64
                    - tree_budget.saturating_sub(text_share) as i64;
                while need > 0 && next < plan.order.len() {
                    let index = plan.order[next];
                    next += 1;
                    gone.insert(index);
                    need -= sizes.get(&index).copied().unwrap_or(0) as i64;
                }
                let mut at = elements.len();
                while at > 0 {
                    at -= 1;
                    if !gone.contains(&elements[at].index) {
                        continue;
                    }
                    let element = elements.remove(at);
                    tokens.remove(&element.ref_id);
                    editable.remove(&element.ref_id);
                    dropped.push(element.index);
                }
                // A kept element whose parent went points at its nearest kept ancestor. The
                // driver's parent_index is untrusted: a cycle among given-up elements ends the
                // walk with no parent instead of looping (4a review P1; v1
                // ScreenObservations.ts:680-683 walks without a bound).
                for element in &mut elements {
                    let parent = nearest_kept_ancestor(element.parent, &gone, &parents);
                    if parent != element.parent {
                        element.parent = parent;
                        match parent {
                            Some(p) => element.json.insert("parent".into(), json!(p)),
                            None => element.json.remove("parent"),
                        };
                        element.json_bytes = json_len(&element.json);
                    }
                }
                text = cut_utf8(
                    &if input.prediffed {
                        plain.clone()
                    } else {
                        budget::cut_tree_text(&plain, &gone, &compact, |i| {
                            words.get(&i).cloned().unwrap_or_default()
                        })
                    },
                    tree_budget,
                );
                truncated = true;
            }
        }
        // For an app read, text over budget is trimmed below instead of costing elements; any
        // element still given up loses its number from the text.
        while size("", &title, &url, truncated, &dropped, &elements) > tree_budget
            && let Some(removed) = elements.pop()
        {
            tokens.remove(&removed.ref_id);
            editable.remove(&removed.ref_id);
            dropped.insert(0, removed.index);
            truncated = true;
        }
        let carried: HashSet<usize> = elements.iter().map(|e| e.index).collect();
        let marker_at: &Regex = if input.prediffed {
            &PREDIFF_MARKER
        } else {
            &ROW_MARKER
        };
        let mut renumbered = String::with_capacity(text.len());
        let mut copied = 0;
        for marker in line_start_markers(&text, marker_at) {
            renumbered.push_str(&text[copied..marker.start]);
            if carried.contains(&number(marker.digits)) {
                renumbered.push_str(&text[marker.start..marker.end]);
            } else {
                renumbered.push_str(marker.head);
                if input.prediffed {
                    renumbered.push(' ');
                }
            }
            copied = marker.end;
        }
        renumbered.push_str(&text[copied..]);
        text = renumbered;
        while size(&text, &title, &url, truncated, &dropped, &elements) > tree_budget
            && !text.is_empty()
        {
            text = utf16_prefix(&text, utf16_len(&text).saturating_sub(256)).to_owned();
            truncated = true;
        }
        if size(&text, &title, &url, truncated, &dropped, &elements) > tree_budget && url.is_some()
        {
            url = None;
            truncated = true;
        }
        if size(&text, &title, &url, truncated, &dropped, &elements) > tree_budget
            && title.is_some()
        {
            title = None;
            truncated = true;
        }
        let observation = build(&text, &title, &url, truncated, &dropped, &elements);
        if json_len(&observation) > tree_budget {
            return Err(RenderError::MetadataOverBudget);
        }
        if mode == Mode::Diff && !input.prediffed && truncated {
            return self.render_observation(RenderInput {
                mode: Mode::Full,
                reset_reason: Some("diff_exceeds_budget".to_owned()),
                ..input
            });
        }
        if let Some(page) = &input.page {
            if !self
                .index
                .add_page(&draft.target_id, page, &observation_id, &tokens, &editable)
            {
                return Err(RenderError::PageOutlivedRead);
            }
            return Ok(observation);
        }
        self.index.put(
            &draft.target_id,
            &observation_id,
            draft.surface_generation,
            tokens,
            editable,
        );
        self.previous
            .retain(|id, _| self.index.by_target.iter().any(|(target, _)| target == id));
        self.previous.insert(
            draft.target_id.clone(),
            Previous {
                observation_id,
                scope,
                complete: draft.complete && !truncated,
                truncated,
                draft: input.draft.clone(),
            },
        );
        Ok(observation)
    }
}

/// The nearest ancestor of an element that the budget kept, starting at `parent` (v1
/// ScreenObservations.ts:680-683). The driver's parent_index is untrusted: a cycle among given-up
/// elements ends the walk with no parent instead of looping (4a review P1; v1 walks unbounded).
fn nearest_kept_ancestor(
    parent: Option<usize>,
    gone: &HashSet<usize>,
    parents: &HashMap<usize, usize>,
) -> Option<usize> {
    let mut parent = parent;
    let mut seen = HashSet::new();
    while let Some(p) = parent.filter(|p| gone.contains(p)) {
        if !seen.insert(p) {
            return None;
        }
        parent = parents.get(&p).copied();
    }
    parent
}

#[cfg(test)]
mod ancestor_tests {
    use super::*;

    #[test]
    fn stale_eviction_removes_index_and_previous() {
        let mut observations = ScreenObservations::default();
        for target in ["active", "inactive", "expired"] {
            observations
                .render_observation(RenderInput {
                    draft: ObservationDraft {
                        target_id: target.into(),
                        complete: true,
                        ..Default::default()
                    },
                    mode: Mode::Full,
                    base_observation_id: None,
                    prediffed: false,
                    reset_reason: None,
                    scope: None,
                    page: None,
                    tree_bytes: 131072,
                })
                .unwrap();
        }
        let now = Instant::now();
        *observations
            .index
            .entry("expired")
            .unwrap()
            .last_access
            .lock()
            .unwrap() = now - Duration::from_secs(100);
        observations.evict_stale(
            &HashSet::from(["active".into(), "expired".into()]),
            now,
            Duration::from_secs(60),
        );
        assert_eq!(observations.index.by_target.len(), 1);
        assert!(observations.previous.contains_key("active"));
        assert!(!observations.previous.contains_key("inactive"));
        assert!(!observations.previous.contains_key("expired"));
    }

    #[test]
    fn incremental_sizes_match_serialization_during_budget_cuts() {
        for count in [0usize, 1, 8, 30] {
            for budget in [0, 200, 400, 800, 1024, 4096, 131072] {
                let elements = (0..count)
                    .map(|i| DraftElement {
                        role: "AXButton".into(),
                        name: format!("name {i} \"\\\né😀\u{0001}"),
                        text: Some("é😀\n\\\"".repeat(10)),
                        parent: i.checked_sub(1),
                        driver_token: i.to_string(),
                        ..Default::default()
                    })
                    .collect();
                let draft = ObservationDraft {
                    target_id: "target".into(),
                    target_ref: json!({"text": "\\\"é😀"}),
                    complete: true,
                    title: Some("Title \"é".into()),
                    url: Some("https://example.test/\\".into()),
                    indexed_text: (0..count)
                        .map(|i| format!("- [{i}] AXButton é😀\\\"\n"))
                        .collect(),
                    elements,
                    ..Default::default()
                };
                let input = RenderInput {
                    draft,
                    mode: Mode::Full,
                    base_observation_id: None,
                    prediffed: false,
                    reset_reason: None,
                    scope: None,
                    page: None,
                    tree_bytes: budget,
                };
                let render = |reference| {
                    REFERENCE_BUDGET.set(reference);
                    let mut id = 0;
                    let mut observations = ScreenObservations::with_ids(move || {
                        id += 1;
                        id.to_string()
                    });
                    observations
                        .render_observation(input.clone())
                        .map(|v| serde_json::to_vec(&v).unwrap())
                };
                let incremental = render(false);
                let reference = render(true);
                REFERENCE_BUDGET.set(false);
                assert_eq!(incremental, reference, "count={count}, budget={budget}");
            }
        }
    }

    #[test]
    fn exact_budget_matches_reference() {
        let input = RenderInput {
            draft: ObservationDraft {
                target_id: "t".into(),
                complete: true,
                indexed_text: "é\n\"\\😀".into(),
                ..Default::default()
            },
            mode: Mode::Full,
            base_observation_id: None,
            prediffed: false,
            reset_reason: None,
            scope: None,
            page: None,
            tree_bytes: 131072,
        };
        let render = |input: RenderInput, reference| {
            REFERENCE_BUDGET.set(reference);
            let mut observations = ScreenObservations::with_ids(|| "fixed".into());
            observations
                .render_observation(input)
                .map(|v| serde_json::to_vec(&v).unwrap())
        };
        let length = render(input.clone(), false).unwrap().len();
        for tree_bytes in [length - 1, length, length + 1] {
            let item = RenderInput {
                tree_bytes,
                ..input.clone()
            };
            assert_eq!(render(item.clone(), false), render(item, true));
        }
        REFERENCE_BUDGET.set(false);
    }

    #[test]
    fn targets_are_evicted_in_access_order_with_previous_state() {
        let mut counter = 0;
        let mut observations = ScreenObservations::with_ids(move || {
            counter += 1;
            counter.to_string()
        });
        let render = |observations: &mut ScreenObservations, target: &str| {
            observations
                .render_observation(RenderInput {
                    draft: ObservationDraft {
                        target_id: target.into(),
                        complete: true,
                        elements: vec![DraftElement {
                            role: "textbox".into(),
                            driver_token: target.into(),
                            ..Default::default()
                        }],
                        ..Default::default()
                    },
                    mode: Mode::Full,
                    base_observation_id: None,
                    prediffed: false,
                    reset_reason: None,
                    scope: None,
                    page: None,
                    tree_bytes: 131072,
                })
                .unwrap()
        };
        let first = render(&mut observations, "0");
        let second = render(&mut observations, "1");
        let point = PointRef {
            observation_id: second["observationId"].as_str().unwrap().into(),
            region_id: "region".into(),
            x: 1.0,
            y: 1.0,
        };
        assert!(observations.index.put_region(
            "1",
            &point.observation_id,
            "region",
            RegionBounds {
                kind: None,
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
                pixel_width: None,
                pixel_height: None,
                scale: None
            }
        ));
        for i in 2..32 {
            render(&mut observations, &i.to_string());
        }
        let element = &first["elements"][0]["ref"];
        let reference = ElementRef {
            id: element["id"].as_str().unwrap().into(),
            target_id: "0".into(),
            observation_id: element["observationId"].as_str().unwrap().into(),
            surface_generation: 0,
        };
        assert_eq!(observations.index.resolve_element(&reference), Some("0"));
        render(&mut observations, "32");
        assert!(observations.index.entry("0").is_some());
        assert!(observations.previous.contains_key("0"));
        assert!(observations.index.entry("1").is_none());
        assert!(!observations.previous.contains_key("1"));
        assert!(observations.index.resolve_point(&point).is_none());
        assert_eq!(observations.index.by_target.len(), 32);
    }

    #[test]
    fn page_eviction_preserves_reissued_ids_and_cleans_old_entries() {
        let mut index = ObservationIndex::default();
        index.put("t", "base", 1, HashMap::new(), HashSet::new());
        for i in 0..40 {
            let tokens = HashMap::from([
                (format!("id{i}"), format!("token{i}")),
                ("shared".into(), format!("shared{i}")),
            ]);
            let editable = if i == 0 {
                HashSet::from(["shared".into(), "id0".into()])
            } else {
                HashSet::new()
            };
            assert!(index.add_page("t", "base", &format!("p{i}"), &tokens, &editable));
        }
        let entry = index.entry("t").unwrap();
        assert!(!entry.tokens.contains_key("id0"));
        assert!(!entry.page_of.contains_key("id0"));
        assert!(!entry.editable.contains("id0"));
        assert_eq!(
            entry.tokens.get("shared").map(String::as_str),
            Some("shared39")
        );
        assert_eq!(entry.page_of.get("shared").map(String::as_str), Some("p39"));
        assert!(!entry.editable.contains("shared"));
    }

    #[test]
    fn a_kept_element_points_at_its_nearest_kept_ancestor() {
        let gone: HashSet<usize> = [2, 3].into();
        let parents: HashMap<usize, usize> = [(2, 3), (3, 1)].into();
        assert_eq!(nearest_kept_ancestor(Some(2), &gone, &parents), Some(1));
        assert_eq!(nearest_kept_ancestor(Some(5), &gone, &parents), Some(5));
        assert_eq!(nearest_kept_ancestor(None, &gone, &parents), None);
        let rootless: HashMap<usize, usize> = [(2, 3)].into();
        assert_eq!(nearest_kept_ancestor(Some(2), &gone, &rootless), None);
    }

    #[test]
    fn a_parent_cycle_among_given_up_elements_ends_without_a_parent() {
        // 2 -> 3 -> 2 and 4 -> 4: the walk would never end without the visited set.
        let gone: HashSet<usize> = [2, 3, 4].into();
        let parents: HashMap<usize, usize> = [(2, 3), (3, 2), (4, 4)].into();
        assert_eq!(nearest_kept_ancestor(Some(2), &gone, &parents), None);
        assert_eq!(nearest_kept_ancestor(Some(4), &gone, &parents), None);
    }
}
