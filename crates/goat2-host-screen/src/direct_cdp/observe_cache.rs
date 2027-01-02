//! Bounded max-age no-op page-change detector for repeated `observe()` calls on the same tab.
//!
//! Before running a full isolated-world DOM walk + redaction + closed-shadow/OOPIF snapshot, this
//! module checks whether the tab is demonstrably unchanged across:
//! - URL, title, and tab/document/surface generations,
//! - focused-element state and bounded form-field / scroll / DOM-generation state across the main
//!   document, open shadow roots, and same-origin iframes,
//! - an in-page isolated-world probe nonce (detects document reloads or isolated-world resets),
//! - CDP `Performance.getMetrics` (`LayoutCount`, `RecalcStyleCount`),
//! - dynamic cookie and filled-secret fingerprints and challenge state.
//!
//! Any mismatch, missing metric, active dialog, OOPIF, closed-shadow root, external MV3 tab,
//! effecting op, mid-walk drift, or expired max-age window fails closed and forces a fresh rebuild.

use super::super::browser::Browser;
use super::super::redact::ObserveLimits;
use super::super::tab::{Controller, OpError, TabHandle};
use super::{ObserveFilters, challenge, cookie_values, race_with_dialog};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, LazyLock, Mutex, Weak};
use std::time::Duration;
use tokio::time::Instant;

/// Maximum age during which a verified unchanged observation may be reused without rebuilding.
pub(crate) const OBSERVE_CACHE_MAX_AGE: Duration = Duration::from_secs(5);
const MAX_CACHED_TABS: usize = 64;
const MAX_PERF_SESSIONS: usize = MAX_CACHED_TABS * 2;
const PROBE_BUDGET: Duration = Duration::from_secs(2);

/// Read-only isolated-world probe comparing URL, title, focused-element state, probe nonce,
/// MutationObserver `domGeneration`, scroll/viewport, and a delimiter-separated bounded form-field
/// hash across the main document, open shadow roots, and same-origin iframes (never returning raw
/// field values).
///
/// Mode argument:
/// - `"before"`: captures pre-walk state even if `__goat2_isolated_reg__` is not yet initialized.
/// - `"store"`: requires `__goat2_isolated_reg__` and stamps `probeNonce` if absent.
/// - `"check"`: requires `__goat2_isolated_reg__` with an existing `probeNonce`.
pub(crate) const OBSERVE_NOOP_PROBE_FN: &str = r#"(function(mode) {
  var reg = globalThis.__goat2_isolated_reg__;
  var hasReg = Boolean(reg && (reg.elToId instanceof WeakMap));
  if (!hasReg && mode !== "before") return null;
  var nonce = null;
  if (hasReg) {
    if (!reg.probeNonce) {
      if (mode === "check") return null;
      if (mode === "store") {
        var rand = (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function")
          ? crypto.randomUUID()
          : (String(Math.random()).slice(2) + "-" + String(Date.now()));
        reg.probeNonce = rand;
      }
    }
    if (reg.probeNonce) nonce = String(reg.probeNonce);
    if (!(reg.focusIds instanceof WeakMap)) {
      reg.focusIds = new WeakMap();
      reg.nextFocusId = 1;
    }
  }
  function hashFeed(h, s) {
    h = Math.imul(h ^ 31, 16777619) >>> 0;
    h = Math.imul(h ^ s.length, 16777619) >>> 0;
    for (var i = 0; i < s.length; i += 1) {
      h = Math.imul(h ^ s.charCodeAt(i), 16777619) >>> 0;
    }
    return h;
  }
  function hashStr(s) {
    return hashFeed(2166136261 >>> 0, s);
  }
  function sameOriginDoc(el) {
    try {
      var doc = el.contentDocument;
      if (!doc || doc.nodeType !== 9) return null;
      var win = doc.defaultView;
      if (win && typeof window !== "undefined" && window.origin && window.origin !== "null" && win.origin !== window.origin) {
        return null;
      }
      void doc.documentElement;
      return doc;
    } catch (_) {
      return null;
    }
  }
  function deepActive() {
    var active = document.activeElement;
    for (var d = 0; active && d < 16; d += 1) {
      if (active.shadowRoot && active.shadowRoot.activeElement) {
        active = active.shadowRoot.activeElement;
        continue;
      }
      if (active.tagName === "IFRAME" || active.tagName === "FRAME") {
        var doc = sameOriginDoc(active);
        if (doc && doc.activeElement) {
          active = doc.activeElement;
          continue;
        }
      }
      break;
    }
    return active;
  }
  var active = deepActive();
  var focused = null;
  if (active) {
    var id = hasReg ? reg.elToId.get(active) : undefined;
    var focusId = null;
    if (hasReg) {
      focusId = reg.focusIds.get(active);
      if (focusId === undefined) {
        focusId = reg.nextFocusId;
        reg.nextFocusId += 1;
        reg.focusIds.set(active, focusId);
      }
    }
    var selStart = null;
    var selEnd = null;
    try {
      if (typeof active.selectionStart === "number") selStart = active.selectionStart;
      if (typeof active.selectionEnd === "number") selEnd = active.selectionEnd;
    } catch (_) {}
    var valHash = null;
    try {
      if ("value" in active && active.value !== undefined && active.value !== null) {
        valHash = hashStr(String(active.value));
      }
    } catch (_) {}
    focused = {
      id: id === undefined ? null : id,
      focusId: focusId,
      tag: active.tagName || "",
      checked: typeof active.checked === "boolean" ? active.checked : null,
      valueHash: valHash,
      selectionStart: selStart,
      selectionEnd: selEnd,
      ariaExpanded: typeof active.getAttribute === "function" ? active.getAttribute("aria-expanded") : null
    };
  }
  var MAX_ROOTS = 64;
  var MAX_SCAN = 4096;
  var MAX_FIELDS = 256;
  var MAX_DEPTH = 5;
  var scanned = 0;
  var rootsSeen = 0;
  var fieldCount = 0;
  var frameCount = 0;
  var fieldsCapped = false;
  var fieldsHash = 2166136261 >>> 0;
  var visited = typeof WeakSet === "function" ? new WeakSet() : null;
  function hashRoot(root, depth) {
    if (!root || fieldsCapped) return;
    if (visited && visited.has(root)) return;
    if (visited) visited.add(root);
    rootsSeen += 1;
    if (rootsSeen > MAX_ROOTS) { fieldsCapped = true; return; }
    var owner = root.nodeType === 9 ? root : (root.ownerDocument || document);
    var walker;
    try {
      walker = (owner && typeof owner.createTreeWalker === "function" ? owner : document).createTreeWalker(root, 1);
    } catch (_) {
      fieldsCapped = true;
      return;
    }
    for (var el = root.nodeType === 1 ? root : walker.nextNode(); el; el = walker.nextNode()) {
      scanned += 1;
      if (scanned > MAX_SCAN) { fieldsCapped = true; return; }
      var tag = el.tagName || "";
      if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || tag === "OPTION") {
        fieldCount += 1;
        if (fieldCount > MAX_FIELDS) { fieldsCapped = true; return; }
        var val = "";
        try { val = el.value === undefined || el.value === null ? "" : String(el.value); } catch (_) { fieldsCapped = true; return; }
        var flags = (el.checked ? "1" : "0") + (el.indeterminate ? "1" : "0") + (el.selected ? "1" : "0");
        fieldsHash = hashFeed(fieldsHash, tag);
        fieldsHash = hashFeed(fieldsHash, flags);
        fieldsHash = hashFeed(fieldsHash, val);
      }
      if (el.shadowRoot) {
        hashRoot(el.shadowRoot, depth);
        if (fieldsCapped) return;
      }
      if (tag === "IFRAME" || tag === "FRAME") {
        frameCount += 1;
        if (depth >= MAX_DEPTH) { fieldsCapped = true; return; }
        var childDoc = sameOriginDoc(el);
        if (childDoc) {
          hashRoot(childDoc, depth + 1);
          if (fieldsCapped) return;
        }
      }
    }
  }
  hashRoot(document, 0);
  return {
    nonce: nonce,
    url: String(location.href || ""),
    title: String(document.title || ""),
    readyState: String(document.readyState || ""),
    visibilityState: String(document.visibilityState || ""),
    scrollX: Math.round(window.scrollX || 0),
    scrollY: Math.round(window.scrollY || 0),
    innerWidth: window.innerWidth || 0,
    innerHeight: window.innerHeight || 0,
    domGeneration: hasReg && typeof reg.generation === "number" ? reg.generation : null,
    frameCount: frameCount,
    fieldsCapped: fieldsCapped,
    fieldsHash: fieldsHash,
    focused: focused
  };
})"#;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ObserveRequestKey {
    max_elements: usize,
    max_text_chars: usize,
    max_frames: usize,
    max_selected: usize,
    max_name_chars: usize,
    max_run_chars: usize,
    max_url_chars: usize,
    interactive_only: bool,
    viewport_only: bool,
    scope: Option<String>,
    query: Option<Value>,
}

impl ObserveRequestKey {
    pub(super) fn from_request(
        limits: &ObserveLimits,
        query: Option<&Value>,
        filters: &ObserveFilters<'_>,
    ) -> Self {
        Self {
            max_elements: limits.max_elements,
            max_text_chars: limits.max_text_chars,
            max_frames: limits.max_frames,
            max_selected: limits.max_selected,
            max_name_chars: limits.max_name_chars,
            max_run_chars: limits.max_run_chars,
            max_url_chars: limits.max_url_chars,
            interactive_only: filters.interactive_only,
            viewport_only: filters.viewport_only,
            scope: filters.scope.map(str::to_owned),
            query: query.cloned(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PerformanceMetrics {
    layout_count: u64,
    recalc_style_count: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FocusedState {
    id: Option<u64>,
    focus_id: Option<u64>,
    tag: String,
    checked: Option<bool>,
    value_hash: Option<u64>,
    selection_start: Option<u64>,
    selection_end: Option<u64>,
    aria_expanded: Option<String>,
}

impl FocusedState {
    /// Compares focused state across a walk (allowing `id`/`focus_id` to become populated on the
    /// first observe when `__goat2_isolated_reg__` did not exist beforehand).
    fn matches_across_walk(&self, after: &Self) -> bool {
        self.tag == after.tag
            && self.checked == after.checked
            && self.value_hash == after.value_hash
            && self.selection_start == after.selection_start
            && self.selection_end == after.selection_end
            && self.aria_expanded == after.aria_expanded
            && (self.id.is_none() || self.id == after.id)
            && (self.focus_id.is_none() || self.focus_id == after.focus_id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PageProbe {
    nonce: String,
    url: String,
    title: String,
    ready_state: String,
    visibility_state: String,
    scroll_x: i64,
    scroll_y: i64,
    inner_width: i64,
    inner_height: i64,
    dom_generation: u64,
    frame_count: u64,
    fields_hash: u64,
    focused: Option<FocusedState>,
}

#[derive(Clone, Debug)]
struct PreWalkProbe {
    url: String,
    title: String,
    ready_state: String,
    visibility_state: String,
    scroll_x: i64,
    scroll_y: i64,
    inner_width: i64,
    inner_height: i64,
    dom_generation: Option<u64>,
    frame_count: u64,
    fields_hash: u64,
    focused: Option<FocusedState>,
}

impl PreWalkProbe {
    fn matches_after(&self, after: &PageProbe) -> bool {
        let dom_ok = match self.dom_generation {
            Some(before_gen) => after.dom_generation == before_gen,
            None => after.dom_generation == 0,
        };
        let focused_ok = match (&self.focused, &after.focused) {
            (None, None) => true,
            (Some(a), Some(b)) => a.matches_across_walk(b),
            _ => false,
        };
        dom_ok
            && focused_ok
            && self.url == after.url
            && self.title == after.title
            && self.ready_state == after.ready_state
            && self.visibility_state == after.visibility_state
            && self.scroll_x == after.scroll_x
            && self.scroll_y == after.scroll_y
            && self.inner_width == after.inner_width
            && self.inner_height == after.inner_height
            && self.frame_count == after.frame_count
            && self.fields_hash == after.fields_hash
    }
}

#[derive(Clone, Debug, PartialEq)]
struct TabInvariants {
    session_id: String,
    doc_generation: u64,
    surface_generation: u64,
    loader_id: Option<String>,
    tab_url: String,
    tab_title: String,
    emulation: Option<Map<String, Value>>,
    seen_secrets_len: usize,
}

impl TabInvariants {
    /// Across the first observe of a page, `seen_secrets_len` may grow as existing fields are
    /// swept for the first time; all structural tab invariants must stay identical.
    fn same_document_state(&self, other: &Self) -> bool {
        self.session_id == other.session_id
            && self.doc_generation == other.doc_generation
            && self.surface_generation == other.surface_generation
            && self.loader_id == other.loader_id
            && self.tab_url == other.tab_url
            && self.tab_title == other.tab_title
            && self.emulation == other.emulation
    }
}

/// Pre-walk snapshot captured before `observe_value_filtered()` so `store()` can prove nothing
/// drifted while the DOM walk was in flight (eliminates baseline TOCTOU).
pub(super) struct PreObserveBaseline {
    invariants: TabInvariants,
    secrets_fingerprint: u64,
    probe: PreWalkProbe,
}

#[derive(Clone)]
struct CacheEntry {
    browser: Weak<Browser>,
    key: ObserveRequestKey,
    captured_at: Instant,
    invariants: TabInvariants,
    secrets_fingerprint: u64,
    metrics: PerformanceMetrics,
    probe: PageProbe,
    challenge: Value,
    observation: Value,
    truncated: bool,
}

type CacheSlotKey = (usize, String);

struct CacheStore {
    entries: HashMap<CacheSlotKey, CacheEntry>,
    perf_enabled: HashMap<CacheSlotKey, (Weak<Browser>, String)>,
}

static STORE: LazyLock<Mutex<CacheStore>> = LazyLock::new(|| {
    Mutex::new(CacheStore {
        entries: HashMap::new(),
        perf_enabled: HashMap::new(),
    })
});

fn slot_key(handle: &TabHandle) -> CacheSlotKey {
    (Arc::as_ptr(&handle.browser) as usize, handle.tab_id.clone())
}

fn same_browser(weak: &Weak<Browser>, browser: &Arc<Browser>) -> bool {
    weak.strong_count() > 0 && std::ptr::eq(weak.as_ptr(), Arc::as_ptr(browser))
}

fn prune_store(store: &mut CacheStore, now: Instant) {
    store.entries.retain(|_, entry| {
        entry.browser.strong_count() > 0
            && now.saturating_duration_since(entry.captured_at) <= OBSERVE_CACHE_MAX_AGE
    });
    store
        .perf_enabled
        .retain(|_, (browser, _)| browser.strong_count() > 0);
}

/// Drops any cached observation for this tab (called after state-changing ops).
pub(super) fn invalidate(handle: &TabHandle) {
    let key = slot_key(handle);
    if let Ok(mut store) = STORE.lock() {
        store.entries.remove(&key);
    }
}

/// Drops both cached observation and `Performance.enable` bookkeeping when a tab closes.
pub(super) fn forget_tab(handle: &TabHandle) {
    let key = slot_key(handle);
    if let Ok(mut store) = STORE.lock() {
        store.entries.remove(&key);
        store.perf_enabled.remove(&key);
    }
}

/// Whether `op` is guaranteed not to mutate tab DOM/state and therefore preserves the cache.
pub(super) fn preserves_observe_cache(op: &str) -> bool {
    matches!(
        op,
        "observe"
            | "read_page"
            | "status"
            | "logs"
            | "network"
            | "ws_frames"
            | "analyze"
            | "export_har"
            | "live_frame"
            | "verify_state"
            | "dom_settle"
    )
}

fn read_tab_invariants(handle: &TabHandle) -> Option<TabInvariants> {
    if handle.external_tab_id.is_some() || handle.frame.is_some() {
        return None;
    }
    handle
        .with_tab(|t| {
            let eligible = t.external_tab_id.is_none()
                && t.dialog.is_none()
                && t.nav_phase == "loaded"
                && t.controller == Controller::Agent
                && !t.needs_fresh_observe
                && !t.must_look_again
                && !t.unknown_effect
                && t.frame_sessions.is_empty()
                && t.pierced_closed_nodes.is_empty()
                && !t.seen_overflow;
            eligible.then(|| TabInvariants {
                session_id: t.session_id.clone(),
                doc_generation: t.doc_generation,
                surface_generation: t.surface_generation,
                loader_id: t.loader_id.clone(),
                tab_url: t.url.clone(),
                tab_title: t.title.clone(),
                emulation: t.emulation.clone(),
                seen_secrets_len: t.seen_secrets.len(),
            })
        })
        .flatten()
}

fn has_omitted_or_cross_origin_frames(observation: &Value) -> bool {
    observation["frames"]
        .as_array()
        .is_some_and(|frames| frames.iter().any(|f| f.get("omitted").is_some()))
}

async fn secrets_fingerprint(handle: &TabHandle) -> Option<u64> {
    let cookies = cookie_values(handle).await?;
    let thread = handle.with_tab(|t| t.thread_key.clone())?;
    let fills = handle.browser.fills.secrets(&thread);
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    cookies.len().hash(&mut hasher);
    for (name, value) in &cookies {
        name.hash(&mut hasher);
        value.hash(&mut hasher);
    }
    fills.len().hash(&mut hasher);
    for secret in &fills {
        secret.hash(&mut hasher);
    }
    Some(hasher.finish())
}

fn parse_performance_metrics(value: &Value) -> Option<PerformanceMetrics> {
    let arr = value.get("metrics")?.as_array()?;
    let mut layout_count = None;
    let mut recalc_style_count = None;
    for entry in arr {
        let Some(name) = entry.get("name").and_then(Value::as_str) else {
            continue;
        };
        let Some(val) = entry
            .get("value")
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite() && *n >= 0.0)
            .map(|n| n.round() as u64)
        else {
            continue;
        };
        match name {
            "LayoutCount" => layout_count = Some(val),
            "RecalcStyleCount" => recalc_style_count = Some(val),
            _ => {}
        }
    }
    Some(PerformanceMetrics {
        layout_count: layout_count?,
        recalc_style_count: recalc_style_count?,
    })
}

async fn ensure_performance_enabled(handle: &TabHandle, session_id: &str) -> Result<bool, OpError> {
    let key = slot_key(handle);
    let already_enabled = STORE
        .lock()
        .ok()
        .map(|mut s| {
            prune_store(&mut s, Instant::now());
            s.perf_enabled
                .get(&key)
                .is_some_and(|(weak, sid)| same_browser(weak, &handle.browser) && sid == session_id)
        })
        .unwrap_or(false);
    if already_enabled {
        return Ok(true);
    }
    let until = Instant::now() + PROBE_BUDGET;
    match race_with_dialog(
        handle,
        handle.cdp_until(
            "Performance.enable",
            json!({"timeDomain": "timeTicks"}),
            until,
        ),
    )
    .await?
    {
        Some(_) => {
            if let Ok(mut store) = STORE.lock() {
                prune_store(&mut store, Instant::now());
                if store.perf_enabled.len() >= MAX_PERF_SESSIONS
                    && !store.perf_enabled.contains_key(&key)
                {
                    store.perf_enabled.clear();
                }
                store.perf_enabled.insert(
                    key,
                    (Arc::downgrade(&handle.browser), session_id.to_owned()),
                );
            }
            Ok(true)
        }
        None => Ok(false),
    }
}

async fn read_performance_metrics(
    handle: &TabHandle,
    session_id: &str,
) -> Result<Option<PerformanceMetrics>, OpError> {
    if !ensure_performance_enabled(handle, session_id).await? {
        return Ok(None);
    }
    let until = Instant::now() + PROBE_BUDGET;
    let Some(raw) = race_with_dialog(
        handle,
        handle.cdp_until("Performance.getMetrics", json!({}), until),
    )
    .await?
    else {
        return Ok(None);
    };
    Ok(parse_performance_metrics(&raw))
}

fn parse_focused(raw: Option<&Value>) -> Result<Option<FocusedState>, ()> {
    match raw {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(f)) => Ok(Some(FocusedState {
            id: f.get("id").and_then(Value::as_u64),
            focus_id: f.get("focusId").and_then(Value::as_u64),
            tag: f.get("tag").and_then(Value::as_str).ok_or(())?.to_owned(),
            checked: f.get("checked").and_then(Value::as_bool),
            value_hash: f.get("valueHash").and_then(Value::as_u64),
            selection_start: f.get("selectionStart").and_then(Value::as_u64),
            selection_end: f.get("selectionEnd").and_then(Value::as_u64),
            aria_expanded: f
                .get("ariaExpanded")
                .and_then(Value::as_str)
                .map(str::to_owned),
        })),
        Some(_) => Err(()),
    }
}

fn parse_pre_walk_probe(raw: &Value) -> Option<PreWalkProbe> {
    let obj = raw.as_object()?;
    if obj.get("fieldsCapped").and_then(Value::as_bool) != Some(false) {
        return None;
    }
    Some(PreWalkProbe {
        url: obj.get("url")?.as_str()?.to_owned(),
        title: obj.get("title")?.as_str()?.to_owned(),
        ready_state: obj.get("readyState")?.as_str()?.to_owned(),
        visibility_state: obj.get("visibilityState")?.as_str()?.to_owned(),
        scroll_x: obj.get("scrollX")?.as_i64()?,
        scroll_y: obj.get("scrollY")?.as_i64()?,
        inner_width: obj.get("innerWidth")?.as_i64()?,
        inner_height: obj.get("innerHeight")?.as_i64()?,
        dom_generation: obj.get("domGeneration").and_then(Value::as_u64),
        frame_count: obj.get("frameCount")?.as_u64()?,
        fields_hash: obj.get("fieldsHash")?.as_u64()?,
        focused: parse_focused(obj.get("focused")).ok()?,
    })
}

fn parse_probe(raw: &Value) -> Option<PageProbe> {
    let obj = raw.as_object()?;
    if obj.get("fieldsCapped").and_then(Value::as_bool) != Some(false) {
        return None;
    }
    let nonce = obj
        .get("nonce")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() <= 128)?
        .to_owned();
    let dom_generation = obj.get("domGeneration")?.as_u64()?;
    Some(PageProbe {
        nonce,
        url: obj.get("url")?.as_str()?.to_owned(),
        title: obj.get("title")?.as_str()?.to_owned(),
        ready_state: obj.get("readyState")?.as_str()?.to_owned(),
        visibility_state: obj.get("visibilityState")?.as_str()?.to_owned(),
        scroll_x: obj.get("scrollX")?.as_i64()?,
        scroll_y: obj.get("scrollY")?.as_i64()?,
        inner_width: obj.get("innerWidth")?.as_i64()?,
        inner_height: obj.get("innerHeight")?.as_i64()?,
        dom_generation,
        frame_count: obj.get("frameCount")?.as_u64()?,
        fields_hash: obj.get("fieldsHash")?.as_u64()?,
        focused: parse_focused(obj.get("focused")).ok()?,
    })
}

async fn run_noop_probe(handle: &TabHandle, mode: &str) -> Result<Option<Value>, OpError> {
    race_with_dialog(
        handle,
        handle.call_world(OBSERVE_NOOP_PROBE_FN, &[json!(mode)]),
    )
    .await
}

/// Captures a pre-walk baseline immediately before `observe_value_filtered()` runs so `store()`
/// can verify the page did not drift during the snapshot walk.
pub(super) async fn capture_before(handle: &TabHandle) -> Option<PreObserveBaseline> {
    let invariants = read_tab_invariants(handle)?;
    let secrets_fp = secrets_fingerprint(handle).await?;
    let raw = run_noop_probe(handle, "before").await.ok().flatten()?;
    let probe = parse_pre_walk_probe(&raw)?;
    Some(PreObserveBaseline {
        invariants,
        secrets_fingerprint: secrets_fp,
        probe,
    })
}

/// Attempts to reuse a cached observation when URL, title, focused-element state, probe nonce,
/// dynamic secrets, challenge state, and CDP `Performance.getMetrics` (`LayoutCount`,
/// `RecalcStyleCount`) are all unchanged within `OBSERVE_CACHE_MAX_AGE`. Fails closed (`Ok(None)`)
/// on any uncertainty.
pub(super) async fn try_hit(
    handle: &TabHandle,
    key: &ObserveRequestKey,
) -> Result<Option<(Value, bool)>, OpError> {
    let slot = slot_key(handle);
    let now = Instant::now();
    let cached = {
        let Ok(mut store) = STORE.lock() else {
            return Ok(None);
        };
        prune_store(&mut store, now);
        store
            .entries
            .get(&slot)
            .filter(|e| same_browser(&e.browser, &handle.browser))
            .cloned()
    };
    let Some(cached) = cached else {
        return Ok(None);
    };
    if cached.key != *key
        || now.saturating_duration_since(cached.captured_at) > OBSERVE_CACHE_MAX_AGE
    {
        invalidate(handle);
        return Ok(None);
    }
    let Some(before) = read_tab_invariants(handle) else {
        invalidate(handle);
        return Ok(None);
    };
    if before != cached.invariants {
        invalidate(handle);
        return Ok(None);
    }
    let Some(secrets_fp) = secrets_fingerprint(handle).await else {
        invalidate(handle);
        return Ok(None);
    };
    if secrets_fp != cached.secrets_fingerprint {
        invalidate(handle);
        return Ok(None);
    }
    let metrics = match read_performance_metrics(handle, &before.session_id).await {
        Ok(Some(m)) => m,
        Ok(None) | Err(OpError::Failed) => {
            invalidate(handle);
            return Ok(None);
        }
        Err(err) => return Err(err),
    };
    if metrics != cached.metrics {
        invalidate(handle);
        return Ok(None);
    }
    let probe = match run_noop_probe(handle, "check").await {
        Ok(Some(raw)) => match parse_probe(&raw) {
            Some(p) => p,
            None => {
                invalidate(handle);
                return Ok(None);
            }
        },
        Ok(None) | Err(OpError::Failed) => {
            invalidate(handle);
            return Ok(None);
        }
        Err(err) => return Err(err),
    };
    if probe != cached.probe {
        invalidate(handle);
        return Ok(None);
    }
    let current_challenge = match challenge::visible(handle).await {
        Ok(shown) => shown.unwrap_or(Value::Bool(false)),
        Err(_) => {
            invalidate(handle);
            return Ok(None);
        }
    };
    if current_challenge != cached.challenge {
        invalidate(handle);
        return Ok(None);
    }
    // Re-verify tab invariants and secrets after awaits to close any concurrent TOCTOU window.
    if read_tab_invariants(handle).as_ref() != Some(&cached.invariants)
        || secrets_fingerprint(handle).await != Some(cached.secrets_fingerprint)
    {
        invalidate(handle);
        return Ok(None);
    }
    Ok(Some((cached.observation, cached.truncated)))
}

/// Records a freshly built observation only when post-walk state matches `before` (zero mid-walk
/// drift), no closed shadow roots or cross-origin/omitted frames were seen, `challenge::visible`
/// succeeded, and baseline `Performance.getMetrics` + in-page probe nonce were captured cleanly.
pub(super) async fn store(
    handle: &TabHandle,
    key: ObserveRequestKey,
    before: Option<PreObserveBaseline>,
    observation: &Value,
    truncated: bool,
    had_closed_shadow: bool,
    challenge_value: Option<Value>,
) {
    let (Some(before), Some(challenge_val)) = (before, challenge_value) else {
        invalidate(handle);
        return;
    };
    if had_closed_shadow || has_omitted_or_cross_origin_frames(observation) {
        invalidate(handle);
        return;
    }
    let Some(after_invariants) = read_tab_invariants(handle) else {
        invalidate(handle);
        return;
    };
    if !before.invariants.same_document_state(&after_invariants) {
        invalidate(handle);
        return;
    }
    let Some(secrets_fp) = secrets_fingerprint(handle).await else {
        invalidate(handle);
        return;
    };
    if secrets_fp != before.secrets_fingerprint {
        invalidate(handle);
        return;
    }
    let Ok(Some(raw_probe)) = run_noop_probe(handle, "store").await else {
        invalidate(handle);
        return;
    };
    let Some(probe) = parse_probe(&raw_probe) else {
        invalidate(handle);
        return;
    };
    if !before.probe.matches_after(&probe) {
        invalidate(handle);
        return;
    }
    let Ok(Some(metrics)) = read_performance_metrics(handle, &after_invariants.session_id).await
    else {
        invalidate(handle);
        return;
    };
    if read_tab_invariants(handle).as_ref() != Some(&after_invariants)
        || secrets_fingerprint(handle).await != Some(secrets_fp)
    {
        invalidate(handle);
        return;
    }
    let now = Instant::now();
    let slot = slot_key(handle);
    if let Ok(mut store) = STORE.lock() {
        prune_store(&mut store, now);
        if store.entries.len() >= MAX_CACHED_TABS
            && !store.entries.contains_key(&slot)
            && let Some(oldest) = store
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.captured_at)
                .map(|(k, _)| k.clone())
        {
            store.entries.remove(&oldest);
        }
        store.entries.insert(
            slot,
            CacheEntry {
                browser: Arc::downgrade(&handle.browser),
                key,
                captured_at: now,
                invariants: after_invariants,
                secrets_fingerprint: secrets_fp,
                metrics,
                probe,
                challenge: challenge_val,
                observation: observation.clone(),
                truncated,
            },
        );
    }
}

#[cfg(test)]
pub(super) fn backdate_for_test(handle: &TabHandle, age: Duration) {
    let slot = slot_key(handle);
    if let Ok(mut store) = STORE.lock()
        && let Some(entry) = store.entries.get_mut(&slot)
        && let Some(earlier) = Instant::now().checked_sub(age)
    {
        entry.captured_at = earlier;
    }
}

#[cfg(test)]
#[path = "observe_cache_tests.rs"]
mod tests;
