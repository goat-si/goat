//! Cross-origin iframes: which ones an agent may see, how their elements join the tab's observation,
//! and how an op on one of those elements reaches the frame.
//!
//! A frame of another site usually runs in a process of its own (an OOPIF) and has its own CDP
//! session. Chromium keeps other cross-origin frames in the page's process: another host of the same
//! site, a sandboxed frame, or any frame where site isolation is off, as in some headless builds. No
//! session is announced for those. They are found in the frame tree and served by the page's session.
//!
//! A frame is admitted only when its own URL and every frame between it and the tab's main frame
//! are ordinary http(s) pages: sign-in, consent, payment, CAPTCHA, password-manager and blocked
//! origins stay the `cross_origin` omission they were (is_fenced_frame_url). The check runs again
//! before every op, against the browser's current frame tree. Anything that cannot be read or
//! proven leaves that one frame omitted and never fails the tab's own observation.

use super::dynamic_secrets::{DynamicSecrets, merge};
use super::pierce::is_sensitive_origin;
use super::redact::{has_sensitive_host_label, is_sensitive_subframe_url};
use super::tab::{FrameScope, OpError, TabHandle};
use futures_util::future::join_all;
use goat2_secret_redaction::sensitive_surfaces;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use tokio::time::Instant;

/// Element ids of admitted frames start here, above the walker's own ids and the closed-shadow ids.
pub(crate) const OOPIF_ID_OFFSET: u64 = 2_000_000_000;
/// Ids per frame document: `OOPIF_ID_OFFSET + slot * SLOT_SPAN + the walker's id in that frame`.
const SLOT_SPAN: u64 = 1_000_000;
/// Frames read in one observation.
const MAX_FRAMES: usize = 16;
/// What an observation calls a child frame: this and its slot number. The browser's own frame id is 32
/// hexadecimal characters, and about one in a hundred holds digits that pass for a card number, which
/// the redaction would mask.
const CHILD_FRAME_PREFIX: &str = "child-";
/// Frame levels below the main frame, as in observe.js.
const MAX_FRAME_DEPTH: usize = 5;
/// Child sessions whose frame tree is read at all; a page with more keeps the rest omitted.
const MAX_SESSIONS: usize = 64;
/// Frames smaller than this on screen (tracking pixels) are not read.
const MIN_EDGE: f64 = 10.0;
/// How long one observation may spend on child frames, so a hung frame cannot hold the tab.
const COLLECT_BUDGET: Duration = Duration::from_secs(4);
/// How long one child session may take to answer its frame tree.
const TREE_BUDGET: Duration = Duration::from_secs(1);

#[path = "oopif_gateways.rs"]
mod gateways;
pub(crate) use gateways::{CardGateway, card_gateways};
#[path = "oopif_logs.rs"]
mod logs;
pub(crate) use logs::{ChildContexts, LogSource, log_source, sweep_after_child_log, sweep_secrets};

/// Whether a child frame at `url` stays closed to agents.
pub(crate) fn is_fenced_frame_url(url: &str, blocked_hosts: &[String]) -> bool {
    if is_sensitive_origin(url, blocked_hosts) || is_sensitive_subframe_url(url) {
        return true;
    }
    let Ok(parsed) = url::Url::parse(url) else {
        return true;
    };
    let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
    // Every label counts here except the last one: "id" is a country's domain there.
    if host.rsplit('.').skip(1).any(has_sensitive_host_label) {
        return true;
    }
    let sensitive_path = parsed.path().split('/').any(|part| {
        let stem = part.split('.').next().unwrap_or_default();
        sensitive_surfaces()
            .path_parts
            .iter()
            .any(|listed| stem.eq_ignore_ascii_case(listed))
    });
    let has = |wanted: &str| parsed.query_pairs().any(|(key, _)| key == wanted);
    sensitive_path || (has("client_id") && has("response_type"))
}

/// A frame without an address of its own; it runs with its parent's origin.
pub(crate) fn inherits_parent(url: &str) -> bool {
    url.is_empty() || url.starts_with("about:blank") || url.starts_with("about:srcdoc")
}

/// One observed frame document.
#[derive(Debug)]
struct Slot {
    scope: FrameScope,
    /// The walker's ids of the elements an op may address; sensitive fields are never among them.
    admitted: HashSet<u64>,
}

/// The child frames of a tab whose elements were handed out.
#[derive(Debug, Default)]
pub(crate) struct OopifFrames {
    /// Slot numbers are never reused on a tab, so an old element id cannot name a newer element.
    next_slot: u64,
    slots: HashMap<u64, Slot>,
    /// Child frames a background read runs for (sweep_after_child_log), and whether another read was
    /// asked for meanwhile.
    pub(super) sweeps: HashMap<String, bool>,
}

impl OopifFrames {
    /// The page changed: no element id handed out before is valid any more.
    pub(crate) fn clear(&mut self) {
        self.slots.clear();
    }

    fn slot_for(&mut self, scope: &FrameScope) -> u64 {
        if let Some((slot, _)) = self.slots.iter().find(|(_, s)| s.scope == *scope) {
            return *slot;
        }
        // A frame that swapped its document or session keeps no older slot.
        self.slots.retain(|_, s| s.scope.frame_id != scope.frame_id);
        let slot = self.next_slot;
        self.next_slot += 1;
        self.slots.insert(
            slot,
            Slot {
                scope: scope.clone(),
                admitted: HashSet::new(),
            },
        );
        slot
    }
}

struct FrameNode {
    parent: Option<String>,
    url: String,
    loader: String,
    /// The origin the browser gave the document ("://" for one of its own, as in a sandbox).
    origin: String,
    /// Root frame of the child session this document belongs to; None for the tab's own session.
    session_root: Option<String>,
}

/// The tab's frame tree as the browser reports it now, across the tab's own and child sessions.
struct FrameMap {
    main: String,
    nodes: HashMap<String, FrameNode>,
    /// Frames whose document the frame around them cannot read, and so is read on its own -> the
    /// session that serves it.
    sessions: HashMap<String, String>,
}

fn is_opaque_origin(origin: &str) -> bool {
    matches!(origin, "://" | "null")
}

fn add_tree(
    nodes: &mut HashMap<String, FrameNode>,
    tree: &Value,
    session_root: Option<&str>,
) -> Option<String> {
    let mut stack = vec![tree];
    let mut root = None;
    while let Some(node) = stack.pop() {
        let frame = &node["frame"];
        let Some(id) = frame["id"].as_str() else {
            continue;
        };
        root.get_or_insert_with(|| id.to_owned());
        nodes.insert(
            id.to_owned(),
            FrameNode {
                parent: frame["parentId"].as_str().map(str::to_owned),
                url: frame["url"].as_str().unwrap_or_default().to_owned(),
                loader: frame["loaderId"].as_str().unwrap_or_default().to_owned(),
                origin: frame["securityOrigin"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                session_root: session_root.map(str::to_owned),
            },
        );
        stack.extend(node["childFrames"].as_array().into_iter().flatten());
    }
    root
}

impl FrameMap {
    async fn read(handle: &TabHandle) -> Option<Self> {
        let (frame_sessions, tab_session) =
            handle.with_tab(|t| (t.frame_sessions.clone(), t.session_id.clone()))?;
        let mut roots: Vec<(String, String)> = frame_sessions.into_iter().collect();
        roots.sort_unstable();
        roots.truncate(MAX_SESSIONS);
        let main_tree = handle.cdp("Page.getFrameTree", json!({})).await.ok()?;
        let child_trees = join_all(roots.iter().map(|(frame, _)| async move {
            // A hung frame is left out; it must not cost the frames that answer.
            let tree = handle.cdp_frame(frame, "Page.getFrameTree", json!({}));
            tokio::time::timeout(TREE_BUDGET, tree).await.ok()?.ok()
        }))
        .await;
        let mut nodes = HashMap::new();
        let main = add_tree(&mut nodes, &main_tree["frameTree"], None)?;
        let mut sessions = HashMap::new();
        for ((frame, session), tree) in roots.into_iter().zip(child_trees) {
            let Some(tree) = tree else { continue };
            if add_tree(&mut nodes, &tree["frameTree"], Some(&frame)).as_deref()
                == Some(frame.as_str())
            {
                sessions.insert(frame, session);
            }
        }
        {
            let state = handle
                .browser
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            for frame in sessions.keys() {
                if let Some(node) = nodes.get_mut(frame)
                    && node.parent.is_none()
                {
                    node.parent = state.frames.parent.get(frame).cloned();
                }
            }
        }
        let in_process: Vec<(String, String)> = nodes
            .iter()
            .filter(|(id, _)| **id != main && !sessions.contains_key(*id))
            .filter_map(|(id, node)| {
                let around = nodes.get(node.parent.as_ref()?)?;
                if node.origin == around.origin && !is_opaque_origin(&node.origin) {
                    return None;
                }
                let session = match &node.session_root {
                    Some(root) => sessions.get(root)?,
                    None => &tab_session,
                };
                Some((id.clone(), session.clone()))
            })
            .collect();
        sessions.extend(in_process);
        Some(Self {
            main,
            nodes,
            sessions,
        })
    }

    /// The scope for ops in the child frame `frame`, or None when it or a frame above it is fenced,
    /// unknown or too deep.
    fn admit(&self, frame: &str, blocked_hosts: &[String]) -> Option<FrameScope> {
        let session_id = self.sessions.get(frame)?.clone();
        let own = self.nodes.get(frame)?;
        if is_fenced_frame_url(&own.url, blocked_hosts) {
            return None;
        }
        let mut current = own.parent.as_deref()?;
        for _ in 0..MAX_FRAME_DEPTH {
            if current == self.main {
                return Some(FrameScope {
                    frame_id: frame.to_owned(),
                    session_id,
                    loader_id: own.loader.clone(),
                    card_gateway: false,
                });
            }
            let node = self.nodes.get(current)?;
            if !inherits_parent(&node.url) && is_fenced_frame_url(&node.url, blocked_hosts) {
                return None;
            }
            current = node.parent.as_deref()?;
        }
        None
    }

    /// The frame whose walk covers the `<iframe>` element of `frame` (None: the tab's own walk).
    fn holder(&self, frame: &str) -> Option<Option<String>> {
        let mut current = self.nodes.get(frame)?.parent.as_deref()?;
        for _ in 0..=2 * MAX_FRAME_DEPTH {
            if current == self.main {
                return Some(None);
            }
            if self.sessions.contains_key(current) {
                return Some(Some(current.to_owned()));
            }
            current = self.nodes.get(current)?.parent.as_deref()?;
        }
        None
    }
}

/// Where an `<iframe>` element shows its document, measured in the walk that covers the element.
/// `this` is the element; same-origin frames around it are followed up to that walk's viewport.
/// Null when it is gone, hidden, or scaled unevenly (its content cannot be placed then).
pub(crate) const FRAME_BOX_FN: &str = "function () { \
var reg = globalThis.__goat2_isolated_reg__; \
var id = reg && reg.elToId instanceof WeakMap ? reg.elToId.get(this) : undefined; \
if (id === undefined || !this.isConnected) return null; \
function box(el) { \
  var win = el.ownerDocument && el.ownerDocument.defaultView; \
  if (!win) return null; \
  var style = win.getComputedStyle(el); \
  if (style.display === 'none' || style.visibility === 'hidden' || style.visibility === 'collapse' || parseFloat(style.opacity || '1') === 0) return null; \
  var r = el.getBoundingClientRect(); \
  if (!el.offsetWidth || !el.offsetHeight) return null; \
  var sx = r.width / el.offsetWidth, sy = r.height / el.offsetHeight; \
  if (Math.abs(sx - sy) > 0.02) return null; \
  var pl = parseFloat(style.paddingLeft) || 0, pt = parseFloat(style.paddingTop) || 0; \
  var pr = parseFloat(style.paddingRight) || 0, pb = parseFloat(style.paddingBottom) || 0; \
  return { win: win, scale: sx, x: r.left + (el.clientLeft + pl) * sx, y: r.top + (el.clientTop + pt) * sx, width: (el.clientWidth - pl - pr) * sx, height: (el.clientHeight - pt - pb) * sx }; \
} \
var b = box(this); \
if (!b) return null; \
var clip = { left: b.x, top: b.y, right: b.x + b.width, bottom: b.y + b.height }; \
var win = b.win, x = b.x, y = b.y, scale = b.scale, width = b.width, height = b.height; \
for (var depth = 0; depth < 8; depth += 1) { \
  clip = { left: Math.max(clip.left, 0), top: Math.max(clip.top, 0), right: Math.min(clip.right, win.innerWidth), bottom: Math.min(clip.bottom, win.innerHeight) }; \
  var outer = null; \
  try { outer = win.frameElement; } catch (e) { outer = null; } \
  if (!outer) return { id: id, x: x, y: y, scale: scale, width: width, height: height, clip: clip }; \
  var o = box(outer); \
  if (!o) return null; \
  x = o.x + x * o.scale; y = o.y + y * o.scale; scale *= o.scale; width *= o.scale; height *= o.scale; \
  clip = { left: o.x + clip.left * o.scale, top: o.y + clip.top * o.scale, right: o.x + clip.right * o.scale, bottom: o.y + clip.bottom * o.scale }; \
  win = o.win; \
} \
return null; }";

/// Maps a frame document's viewport onto the tab's.
#[derive(Clone, Copy, Debug)]
struct Placement {
    x: f64,
    y: f64,
    scale: f64,
    /// left, top, right, bottom of the visible part, in tab viewport pixels.
    clip: Option<[f64; 4]>,
}

const MAIN_PLACEMENT: Placement = Placement {
    x: 0.0,
    y: 0.0,
    scale: 1.0,
    clip: None,
};

impl Placement {
    /// The placement of a frame whose [FRAME_BOX_FN] answer was measured inside `self`.
    fn inner(&self, measured: &Value) -> Option<Self> {
        let at = |pointer: &str| {
            measured
                .pointer(pointer)
                .and_then(Value::as_f64)
                .filter(|n| n.is_finite())
        };
        let (width, height) = (at("/width")? * self.scale, at("/height")? * self.scale);
        if width < MIN_EDGE || height < MIN_EDGE {
            return None;
        }
        let mut clip = [
            self.x + at("/clip/left")? * self.scale,
            self.y + at("/clip/top")? * self.scale,
            self.x + at("/clip/right")? * self.scale,
            self.y + at("/clip/bottom")? * self.scale,
        ];
        if let Some(outer) = self.clip {
            clip = [
                clip[0].max(outer[0]),
                clip[1].max(outer[1]),
                clip[2].min(outer[2]),
                clip[3].min(outer[3]),
            ];
        }
        Some(Self {
            x: self.x + at("/x")? * self.scale,
            y: self.y + at("/y")? * self.scale,
            scale: at("/scale")? * self.scale,
            clip: Some(clip),
        })
    }
}

/// A frame whose document is already part of the observation.
struct Observed {
    handle: TabHandle,
    placement: Placement,
    /// Walker id of an `<iframe>` element in this walk -> its index in the observation's frames.
    owners: HashMap<u64, usize>,
}

fn owners_of(frames: &[Value], offset: usize) -> HashMap<u64, usize> {
    frames
        .iter()
        .enumerate()
        .filter_map(|(i, f)| Some((f["ownerBackendNodeId"].as_u64()?, offset + i)))
        .collect()
}

/// The answer of function, such as [FRAME_BOX_FN], for the `<iframe>` element of `frame_id`, asked where the element is.
async fn measure(on: &TabHandle, frame_id: &str, function: &str) -> Option<Value> {
    let owner = on
        .cdp("DOM.getFrameOwner", json!({"frameId": frame_id}))
        .await
        .ok()?;
    let context = on.world().await.ok()?;
    let resolved = on
        .cdp(
            "DOM.resolveNode",
            json!({"backendNodeId": owner["backendNodeId"], "executionContextId": context}),
        )
        .await
        .ok()?;
    let object = resolved["object"]["objectId"].as_str()?;
    let measured = on
        .cdp(
            "Runtime.callFunctionOn",
            json!({"objectId": object, "functionDeclaration": function, "returnByValue": true}),
        )
        .await;
    let _ = on
        .cdp("Runtime.releaseObject", json!({"objectId": object}))
        .await;
    Some(measured.ok()?["result"]["value"].take()).filter(Value::is_object)
}

/// Finds the frame's `<iframe>` element in `parent`: its frames index and placement.
async fn locate(parent: &Observed, frame_id: &str) -> Option<(usize, Placement)> {
    let measured = measure(&parent.handle, frame_id, FRAME_BOX_FN).await?;
    let index = *parent.owners.get(&measured["id"].as_u64()?)?;
    Some((index, parent.placement.inner(&measured)?))
}

/// The point (x, y) of the viewport of the frame `on` is scoped to, in the viewport its CDP session
/// takes input in. A frame in its parent's process shares the parent's session, so the point is moved
/// out through each such frame. None when a frame on the way does not show the point: the input would
/// hit something else.
pub(crate) async fn session_point(on: &TabHandle, x: f64, y: f64) -> Option<(f64, f64)> {
    let Some(scope) = &on.frame else {
        return Some((x, y));
    };
    let has_own_session =
        |frame: &str| on.with_tab(|t| t.frame_sessions.contains_key(frame)) == Some(true);
    if has_own_session(&scope.frame_id) {
        return Some((x, y));
    }
    let tab = TabHandle {
        frame: None,
        ..on.clone()
    };
    let map = FrameMap::read(&tab).await?;
    let blocked_hosts = (tab.browser.policy)().blocked_hosts;
    let (mut x, mut y) = (x, y);
    let mut current = scope.frame_id.clone();
    for _ in 0..=MAX_FRAME_DEPTH {
        let holder = map.holder(&current)?;
        let around = match &holder {
            Some(frame) => tab.scoped(map.admit(frame, &blocked_hosts)?),
            None => tab.clone(),
        };
        let shown = measure(&around, &current, FRAME_BOX_FN).await?;
        let at = |pointer: &str| shown.pointer(pointer).and_then(Value::as_f64);
        let scale = at("/scale")?;
        x = at("/x")? + x * scale;
        y = at("/y")? + y * scale;
        let visible = x >= at("/clip/left")?
            && x < at("/clip/right")?
            && y >= at("/clip/top")?
            && y < at("/clip/bottom")?;
        if !visible {
            return None;
        }
        match holder {
            Some(frame) if !has_own_session(&frame) => current = frame,
            _ => return Some((x.round(), y.round())),
        }
    }
    None
}

/// Every sensitive value the frame's document (and its same-origin frames) holds, plus its cookies
/// when the browser is external. None when the list may be incomplete.
async fn frame_secrets(on: &TabHandle) -> Option<DynamicSecrets> {
    let swept = on
        .call_world(super::scripts::SENSITIVE_VALUES_FN, &[])
        .await
        .ok()?;
    let sensitive_values: Vec<String> = swept["values"]
        .as_array()?
        .iter()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    if swept["complete"] != true {
        // Not enough to call the session read, but what is known still masks later lines.
        on.with_tab(|t| super::ops::remember_secrets(t, &sensitive_values));
        return None;
    }
    // A headless tab's cookies are read for its whole browser context, which its frames share.
    let cookies = if on.external_tab_id.is_some() {
        super::ops::cookie_values(on).await?
    } else {
        Vec::new()
    };
    Some(DynamicSecrets {
        cookies,
        sensitive_values,
    })
}

struct FrameRead {
    raw: Value,
    secrets: DynamicSecrets,
}

async fn read_frame(
    on: &TabHandle,
    name: &str,
    placement: Placement,
    query: Option<&Value>,
    max_elements: usize,
    blocked_hosts: &[String],
) -> Option<FrameRead> {
    let mut opts = json!({
        "maxElements": max_elements,
        "frameId": name,
        "offsetX": placement.x,
        "offsetY": placement.y,
        "scale": placement.scale,
    });
    if let Some([left, top, right, bottom]) = placement.clip {
        opts["clip"] = json!({"left": left, "top": top, "right": right, "bottom": bottom});
    }
    if let Some(query) = query {
        opts["query"] = query.clone();
    }
    let mut raw = on
        .call_world(super::scripts::OBSERVE_FN, &[opts])
        .await
        .ok()?;
    // The document that answered decides: the frame may have navigated since it was admitted.
    if is_fenced_frame_url(raw["url"].as_str()?, blocked_hosts) {
        return None;
    }
    withhold_fenced_subframes(&mut raw, blocked_hosts);
    let mut secrets = frame_secrets(on).await?;
    let dotted = Box::pin(super::pierce::closed_slot_secrets(on)).await?;
    secrets.sensitive_values.extend(dotted);
    // The values must come from the document that was walked, not from one that replaced it since.
    scope_is_open(on, on.frame.as_ref()?).ok()?;
    Some(FrameRead { raw, secrets })
}

/// Turns every fenced frame inside a child walk, and the frames below it, into an omission without
/// content. Sharing the origin of an ordinary page does not make its checkout or sign-in page one.
fn withhold_fenced_subframes(raw: &mut Value, blocked_hosts: &[String]) {
    let mut withheld: HashSet<String> = HashSet::new();
    // The walk lists a frame before the frames inside it.
    for frame in raw["frames"].as_array_mut().into_iter().flatten().skip(1) {
        let under_withheld = frame["parentFrameId"]
            .as_str()
            .is_some_and(|parent| withheld.contains(parent));
        let fenced = frame["url"]
            .as_str()
            .is_some_and(|url| !inherits_parent(url) && is_fenced_frame_url(url, blocked_hosts));
        if !(under_withheld || fenced) {
            continue;
        }
        if let Some(id) = frame["frameId"].as_str() {
            withheld.insert(id.to_owned());
        }
        *frame = json!({
            "frameId": frame["frameId"],
            "parentFrameId": frame["parentFrameId"],
            "omitted": "cross_origin",
        });
    }
    if withheld.is_empty() {
        return;
    }
    if let Some(elements) = raw["elements"].as_array_mut() {
        elements.retain(|e| {
            e["frameId"]
                .as_str()
                .is_some_and(|frame| !withheld.contains(frame))
        });
    }
}

/// The addresses of the document an element is in and of the same-origin frames around it, innermost
/// first; null when the element is gone.
pub(crate) const ELEMENT_ADDRESSES_FN: &str = "(function (id) { \
var reg = globalThis.__goat2_isolated_reg__; \
var ref = reg && reg.idToEl instanceof Map ? reg.idToEl.get(id) : null; \
var el = ref && typeof WeakRef === 'function' && ref instanceof WeakRef ? ref.deref() : ref; \
var win = el && el.isConnected && el.ownerDocument ? el.ownerDocument.defaultView : null; \
if (!win) return null; \
var out = []; \
for (var depth = 0; win && depth < 16; depth += 1) { \
  out.push(String(win.location.href)); \
  var host = null; \
  try { host = win.frameElement; } catch (e) { host = null; } \
  if (!host) return out; \
  win = host.ownerDocument.defaultView; \
} \
return null; })";

/// Whether the element is still in a document agents may act on. A page can move a frame to its
/// checkout address without loading a new document, so the walk's verdict does not last.
async fn element_is_open(on: &TabHandle, local: u64, blocked_hosts: &[String]) -> bool {
    let Ok(Value::Array(addresses)) = on.call_world(ELEMENT_ADDRESSES_FN, &[json!(local)]).await
    else {
        return false;
    };
    addresses
        .iter()
        .filter_map(Value::as_str)
        .all(|url| inherits_parent(url) || !is_fenced_frame_url(url, blocked_hosts))
}

/// Rewrites one frame's elements to tab-wide ids and admits the non-sensitive ones for ops.
fn publish_ids(handle: &TabHandle, scope: &FrameScope, elements: &mut Vec<Value>) {
    let slot = handle.with_tab(|t| {
        let slot = t.oopif.slot_for(scope);
        if let Some(entry) = t.oopif.slots.get_mut(&slot) {
            for element in elements.iter() {
                let Some(local) = element["backendNodeId"].as_u64() else {
                    continue;
                };
                if element["sensitive"] == true || local >= SLOT_SPAN {
                    entry.admitted.remove(&local);
                } else {
                    entry.admitted.insert(local);
                }
            }
        }
        slot
    });
    let Some(slot) = slot else {
        elements.clear();
        return;
    };
    elements.retain_mut(|element| {
        let public = |value: &Value| {
            value
                .as_u64()
                .filter(|local| *local < SLOT_SPAN)
                .map(|local| OOPIF_ID_OFFSET + slot * SLOT_SPAN + local)
        };
        let Some(id) = public(&element["backendNodeId"]) else {
            return false;
        };
        element["parentBackendNodeId"] = json!(public(&element["parentBackendNodeId"]));
        element["backendNodeId"] = json!(id);
        true
    });
}

/// Adds the elements of every admitted child frame to `raw` (the main frame's walk) and answers the
/// secret values those frames hold. Frames that are fenced, tiny, hidden or unreadable keep their
/// `cross_origin` entry. `max_elements` is the budget all frames share.
pub(crate) async fn merge_frames(
    handle: &TabHandle,
    raw: &mut Value,
    query: Option<&Value>,
    max_elements: usize,
) -> DynamicSecrets {
    let mut secrets = DynamicSecrets::default();
    // The walk marks each frame it could not enter.
    let is_closed = |frame: &Value| frame["omitted"] == "cross_origin";
    if !raw["frames"]
        .as_array()
        .is_some_and(|frames| frames.iter().any(is_closed))
    {
        return secrets;
    }
    let until = handle.deadline.min(Instant::now() + COLLECT_BUDGET);
    let Ok(Some(map)) = tokio::time::timeout_at(until, FrameMap::read(handle)).await else {
        return secrets;
    };
    let blocked_hosts = (handle.browser.policy)().blocked_hosts;
    let mut waiting: Vec<(FrameScope, Option<String>)> = map
        .sessions
        .keys()
        .filter_map(|frame| Some((map.admit(frame, &blocked_hosts)?, map.holder(frame)?)))
        .collect();
    let mut observed: HashMap<Option<String>, Observed> = HashMap::new();
    let main_frames = raw["frames"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    observed.insert(
        None,
        Observed {
            handle: handle.clone(),
            placement: MAIN_PLACEMENT,
            owners: owners_of(main_frames, 0),
        },
    );
    let mut frames_left = MAX_FRAMES;
    // One pass per frame level: a frame can be placed once the session holding its element is.
    for _ in 0..MAX_FRAME_DEPTH {
        let (ready, later): (Vec<_>, Vec<_>) = waiting
            .into_iter()
            .partition(|(_, owner)| observed.contains_key(owner));
        waiting = later;
        if ready.is_empty() || frames_left == 0 {
            break;
        }
        let mut found: Vec<(FrameScope, usize, Placement)> =
            join_all(ready.into_iter().map(|(scope, owner)| {
                let parent = &observed[&owner];
                async move {
                    let (index, placement) =
                        tokio::time::timeout_at(until, locate(parent, &scope.frame_id))
                            .await
                            .ok()??;
                    Some((scope, index, placement))
                }
            }))
            .await
            .into_iter()
            .flatten()
            // Two origins that set the same document.domain read each other: the walk has it already.
            .filter(|(_, index, _)| is_closed(&raw["frames"][*index]))
            .collect();
        // Document order, so the frame and element limits cut the same frames every time.
        found.sort_by_key(|(_, index, _)| *index);
        found.truncate(frames_left);
        frames_left -= found.len();
        let used = raw["elements"].as_array().map_or(0, Vec::len);
        let budget = max_elements.saturating_sub(used).max(1);
        let reads = join_all(found.into_iter().map(|(scope, index, placement)| {
            let on = handle.scoped(scope.clone());
            let blocked_hosts = &blocked_hosts;
            async move {
                let slot = handle.with_tab(|t| t.oopif.slot_for(&scope))?;
                let name = format!("{CHILD_FRAME_PREFIX}{slot}");
                let read = tokio::time::timeout_at(
                    until,
                    read_frame(&on, &name, placement, query, budget, blocked_hosts),
                )
                .await
                .ok()??;
                Some((on, scope, name, index, placement, read))
            }
        }))
        .await;
        for (on, scope, name, index, placement, read) in reads.into_iter().flatten() {
            let FrameRead {
                raw: mut child,
                secrets: values,
            } = read;
            handle.with_tab(|t| super::ops::remember_secrets(t, &values.secret_values()));
            secrets = merge(&secrets, &values);
            let mut elements = match child["elements"].take() {
                Value::Array(elements) => elements,
                _ => Vec::new(),
            };
            let child_frames = match child["frames"].take() {
                Value::Array(frames) => frames,
                _ => Vec::new(),
            };
            if let Some(generation) = child["domGeneration"].as_u64() {
                raw["frameGenerations"][&name] = json!(generation);
            }
            let unseen = [&*raw, &child].map(|doc| doc["unseenChanges"].as_u64().unwrap_or(0));
            raw["unseenChanges"] = json!(unseen[0] + unseen[1]);
            raw["hasTicked"] = json!(raw["hasTicked"] == true || child["hasTicked"] == true);
            publish_ids(handle, &scope, &mut elements);
            let mut dropped = child["omittedCap"].as_u64().unwrap_or(0);
            let Some(all) = raw["elements"].as_array_mut() else {
                return secrets;
            };
            let room = max_elements.saturating_sub(all.len());
            dropped += elements.len().saturating_sub(room) as u64;
            all.extend(elements.into_iter().take(room));
            raw["omittedCap"] = json!(raw["omittedCap"].as_u64().unwrap_or(0) + dropped);
            let Some(frames) = raw["frames"].as_array_mut() else {
                return secrets;
            };
            if let Some(entry) = frames.get_mut(index) {
                *entry = json!({
                    "frameId": name,
                    "parentFrameId": entry["parentFrameId"],
                    "url": child["url"],
                });
            }
            // The child's first entry is the frame itself.
            let nested = child_frames.get(1..).unwrap_or_default();
            let owners = owners_of(nested, frames.len());
            frames.extend(nested.iter().cloned());
            observed.insert(
                Some(scope.frame_id),
                Observed {
                    handle: on,
                    placement,
                    owners,
                },
            );
        }
    }
    secrets
}

fn refused_target() -> Value {
    super::outcome::refused("field_mismatch")
}

/// The handle and element id an op on `id` uses: the tab itself for its own elements, the frame's
/// session for an element of an admitted child frame. The frame is checked again against the
/// browser's current frame tree, so a frame that navigated, detached or became fenced since the
/// observation is refused before anything is sent to it.
pub(crate) async fn localize(handle: &TabHandle, id: u64) -> Result<(TabHandle, u64), Value> {
    localize_with(handle, id, false).await
}

/// [localize] for an op that only puts the focus on a field or fills a saved credential into it: it
/// may also name a sensitive field, which every other op in a child frame leaves alone.
pub(crate) async fn localize_field(handle: &TabHandle, id: u64) -> Result<(TabHandle, u64), Value> {
    localize_with(handle, id, true).await
}

async fn localize_with(
    handle: &TabHandle,
    id: u64,
    sensitive: bool,
) -> Result<(TabHandle, u64), Value> {
    let Some(at) = id.checked_sub(OOPIF_ID_OFFSET) else {
        return Ok((handle.clone(), id));
    };
    let (slot, local) = (at / SLOT_SPAN, at % SLOT_SPAN);
    let known = handle
        .with_tab(|t| {
            t.oopif
                .slots
                .get(&slot)
                .filter(|s| sensitive || s.admitted.contains(&local))
                .map(|s| s.scope.clone())
        })
        .flatten()
        .ok_or_else(refused_target)?;
    let map = FrameMap::read(handle).await.ok_or_else(refused_target)?;
    let blocked_hosts = (handle.browser.policy)().blocked_hosts;
    match map.admit(&known.frame_id, &blocked_hosts) {
        Some(current) if current == known => {
            let on = handle.scoped(known);
            if element_is_open(&on, local, &blocked_hosts).await {
                Ok((on, local))
            } else {
                Err(refused_target())
            }
        }
        Some(_) => Err(refused_target()),
        None if map.sessions.contains_key(&known.frame_id) => {
            Err(super::outcome::refused("redaction_refused"))
        }
        None => Err(refused_target()),
    }
}

/// Whether `frame_id` names a cross-origin child frame, as an observation does or as the browser does.
pub(crate) fn is_child_frame(handle: &TabHandle, frame_id: &str) -> bool {
    // A same-origin frame inside a child frame is named after it (observe.js framePrefix).
    let frame = frame_id.split('/').next().unwrap_or_default();
    if frame.starts_with(CHILD_FRAME_PREFIX) {
        return true;
    }
    let state = handle
        .browser
        .state
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    state.frames.parent.contains_key(frame)
        || state
            .tabs
            .get(&handle.tab_id)
            .is_some_and(|t| t.frame_sessions.contains_key(frame))
}

/// Whether a ref target names a child frame but not one of that frame's own element ids. The number
/// would otherwise be looked up in the main document and hit an unrelated element.
pub(crate) fn names_foreign_element(handle: &TabHandle, request: &Map<String, Value>) -> bool {
    ["target", "from", "to"].iter().any(|key| {
        let Some(element) = request.get(*key).and_then(|t| t.get("elementRef")) else {
            return false;
        };
        let (Some(frame), Some(id)) = (
            element["frameId"].as_str(),
            element["backendNodeId"].as_u64(),
        ) else {
            return false;
        };
        id < OOPIF_ID_OFFSET && is_child_frame(handle, frame)
    })
}

/// Whether the browser's latest word on a scoped frame still allows talking to it.
pub(crate) fn scope_is_open(handle: &TabHandle, scope: &FrameScope) -> Result<(), OpError> {
    let blocked_hosts = (handle.browser.policy)().blocked_hosts;
    let state = handle
        .browser
        .state
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if !state.sessions.contains_key(&scope.session_id) {
        return Err(OpError::Failed);
    }
    // Another document took the frame since it was admitted. A document its parent's session reported
    // is older than the frame's own session and proves nothing.
    if state
        .frames
        .loader
        .get(&scope.frame_id)
        .is_some_and(|(session, loader)| *session == scope.session_id && *loader != scope.loader_id)
    {
        return Err(OpError::Failed);
    }
    match state.frames.url.get(&scope.frame_id) {
        Some(url) if scope.card_gateway => gateways::is_card_gateway(url, &blocked_hosts)
            .then_some(())
            .ok_or(OpError::Failed),
        Some(url) if is_fenced_frame_url(url, &blocked_hosts) => Err(OpError::Failed),
        _ => Ok(()),
    }
}

/// Admitted cross-origin child frame with its tab-viewport placement for in-page waits.
pub(crate) struct AdmittedWaitFrame {
    pub(crate) frame_id: String,
    pub(crate) handle: TabHandle,
    pub(crate) origin: String,
    pub(crate) url: String,
    pub(crate) admitted_subframes: Vec<super::scripts::PageWaitFrameRule>,
    pub(crate) offset_x: f64,
    pub(crate) offset_y: f64,
    pub(crate) scale: f64,
    pub(crate) clip: Option<[f64; 4]>,
}

/// Admitted cross-origin child frames policy-checked via `FrameMap::admit` for `ops_wait`.
pub(crate) async fn admitted_wait_frames(handle: &TabHandle) -> Vec<AdmittedWaitFrame> {
    let until = handle.deadline.min(Instant::now() + TREE_BUDGET);
    let Ok(Some(map)) = tokio::time::timeout_at(until, FrameMap::read(handle)).await else { return Vec::new(); };
    if map.sessions.is_empty() { return Vec::new(); }
    let metrics = handle.cdp("Page.getLayoutMetrics", json!({})).await.ok();
    let vp = |a, b| metrics.as_ref().and_then(|m| m.pointer(a).or_else(|| m.pointer(b))).and_then(Value::as_f64).filter(|v| v.is_finite() && *v > 0.0);
    let (vw, vh) = (vp("/cssLayoutViewport/clientWidth", "/layoutViewport/clientWidth"), vp("/cssLayoutViewport/clientHeight", "/layoutViewport/clientHeight"));
    let blocked_hosts = (handle.browser.policy)().blocked_hosts;
    let mut out = Vec::new();
    for frame_id in map.sessions.keys() {
        if out.len() >= MAX_FRAMES { break; }
        let (Some(scope), Some(node)) = (map.admit(frame_id, &blocked_hosts), map.nodes.get(frame_id)) else { continue; };
        let Ok(parsed) = url::Url::parse(&node.url) else { continue; };
        if !matches!(parsed.scheme(), "http" | "https") { continue; }
        let Some(bid) = handle.cdp("DOM.getFrameOwner", json!({"frameId": frame_id})).await.ok().and_then(|v| v["backendNodeId"].as_u64()) else { continue; };
        let Ok(model) = handle.cdp("DOM.getBoxModel", json!({"backendNodeId": bid})).await else { continue; };
        let Some(q) = model["model"]["content"].as_array().filter(|q| q.len() >= 8) else { continue; };
        let xs: Vec<f64> = [0, 2, 4, 6].iter().filter_map(|&i| q[i].as_f64()).collect();
        let ys: Vec<f64> = [1, 3, 5, 7].iter().filter_map(|&i| q[i].as_f64()).collect();
        if xs.len() != 4 || ys.len() != 4 { continue; }
        let (l, r) = (xs.iter().copied().fold(f64::INFINITY, f64::min), xs.iter().copied().fold(f64::NEG_INFINITY, f64::max));
        let (t, b) = (ys.iter().copied().fold(f64::INFINITY, f64::min), ys.iter().copied().fold(f64::NEG_INFINITY, f64::max));
        if r - l < MIN_EDGE || b - t < MIN_EDGE { continue; }
        let scale = model["model"]["width"].as_f64().filter(|&w| w > 0.0).map_or(1.0, |w| (r - l) / w);
        let clip = match (vw, vh) { (Some(w), Some(h)) => Some([l.max(0.0), t.max(0.0), r.min(w), b.min(h)]), _ => Some([l, t, r, b]) };
        let origin = parsed.origin().ascii_serialization();
        let admitted_subframes = map.nodes.iter().filter_map(|(cid, cn)| {
            if cid == frame_id || cn.session_root.as_deref() != Some(frame_id.as_str()) || map.sessions.contains_key(cid) { return None; }
            let mut cur = Some(cid.as_str());
            for _ in 0..MAX_FRAME_DEPTH {
                let id = cur?;
                if id == frame_id { return Some(super::scripts::PageWaitFrameRule { origin: Some(origin.clone()), src: Some(cn.url.clone()) }); }
                let n = map.nodes.get(id)?;
                if !inherits_parent(&n.url) && is_fenced_frame_url(&n.url, &blocked_hosts) { return None; }
                cur = n.parent.as_deref();
            }
            None
        }).collect();
        out.push(AdmittedWaitFrame { frame_id: frame_id.clone(), handle: handle.scoped(scope), origin, url: node.url.clone(), admitted_subframes, offset_x: l, offset_y: t, scale, clip });
    }
    out
}

#[cfg(test)]
#[path = "oopif_tests.rs"]
mod tests;
