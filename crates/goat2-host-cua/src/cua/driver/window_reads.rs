//! Optional ways a newer driver may answer: a second socket for control calls, pictures through the shared
//! frame file, and trees as a difference to an earlier read.
//!
//! PROVISIONAL: the pinned driver advertises none of them, and its contract does not define them. The names
//! and shapes here are the host's proposal. Check them against the driver before a pin that turns one on.
//!
//! Each is used only when advertised, can only be turned off by its environment variable, and falls back
//! to the ordinary call. A window read may be made again, because it changes nothing in the app. A control
//! call is sent again only when the first connection was never made.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use base64::Engine as _;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::envelope::{EnvelopeReply, SizedImage, image_size};
use crate::cua::live_frames::shm_ring::{FrameRef, ShmRing};

pub(super) const TWO_LANE: &str = "two_lane/1";
pub(super) const SHM_RING: &str = "shm_ring_8mib/1";
pub(super) const DSL_DIFF: &str = "ax_dsl_diff/1";
const TWO_LANE_ENV: &str = "CUA_DRIVER_TWO_LANE";
const SHM_ENV: &str = "CUA_DRIVER_SHM_FRAMES";
const DSL_DIFF_ENV: &str = "CUA_DRIVER_AX_DSL_DIFF";
/// Calls that must not wait behind a large read.
const CONTROL_TOOLS: &[&str] = &[
    "wait_for_window_settle",
    "move_cursor",
    "set_agent_cursor_enabled",
    "set_agent_cursor_motion",
    "set_agent_cursor_theme",
    "set_agent_cursor_badge",
];
/// Trees kept to compare with, newest last.
const MAX_BASES: usize = 4;

fn switched_on(name: &str) -> bool {
    !std::env::var(name).is_ok_and(|v| v.trim() == "0")
}

pub(super) fn is_control_tool(tool: &str) -> bool {
    CONTROL_TOOLS.contains(&tool)
}

/// The control endpoint beside the verified data endpoint. The driver cannot name another one.
pub(super) fn control_endpoint(endpoint: &str) -> String {
    format!("{endpoint}.ctl")
}

/// A whole tree the driver sent, and the request it answered.
struct Base {
    request: Map<String, Value>,
    snapshot: String,
    state: Map<String, Value>,
}

/// What one daemon advertised, and the state its optional answers need.
pub(super) struct WindowReads {
    pub(super) two_lane: bool,
    pub(super) dsl_diff: bool,
    shm: AtomicBool,
    ring: Mutex<Option<ShmRing>>,
    bases: Mutex<Vec<Base>>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl WindowReads {
    pub(super) fn new(advertised: &[String], state_dir: &std::path::Path) -> Self {
        let has = |name: &str| advertised.iter().any(|a| a == name);
        let ring = (has(SHM_RING) && switched_on(SHM_ENV))
            .then(|| ShmRing::open(state_dir))
            .and_then(|opened| {
                opened
                    .inspect_err(|e| tracing::warn!(target: "goat2_host::cua", "{e}; pictures use the socket"))
                    .ok()
            });
        Self {
            two_lane: has(TWO_LANE) && switched_on(TWO_LANE_ENV),
            dsl_diff: has(DSL_DIFF) && switched_on(DSL_DIFF_ENV),
            shm: AtomicBool::new(ring.is_some()),
            ring: Mutex::new(ring),
            bases: Mutex::default(),
        }
    }

    pub(super) fn shm(&self) -> bool {
        self.shm.load(Ordering::Acquire)
    }

    /// The request with the optional answers it may get, or None to send it as it is.
    pub(super) fn ask(&self, args: &Value, dsl_diff: bool) -> Option<Value> {
        let request = args.as_object()?;
        let mut asked = request.clone();
        if self.shm() && request.get("include_screenshot") == Some(&Value::Bool(true)) {
            asked.insert("frame_transport".into(), json!("shm"));
        }
        if dsl_diff && whole_tree(request) {
            let since = lock(&self.bases)
                .iter()
                .find(|base| &base.request == request)
                .map(|base| base.snapshot.clone());
            if let Some(since) = since {
                asked.insert("ax_dsl_diff".into(), json!(true));
                asked.insert("since_snapshot_id".into(), json!(since));
            }
        }
        (asked.len() > request.len()).then_some(Value::Object(asked))
    }

    /// The ordinary answer an optional one stands for, or None when it cannot be trusted and the read
    /// must be made again in the ordinary way.
    pub(super) fn expand(&self, args: &Value, mut reply: EnvelopeReply) -> Option<EnvelopeReply> {
        let state = reply
            .envelope
            .get_mut("result")
            .and_then(|r| r.get_mut("structuredContent"))
            .and_then(Value::as_object_mut);
        let Some(state) = state else {
            return Some(reply);
        };
        let frame = state.remove("shm_frame");
        if let Some(diff) = state.remove("ax_dsl_diff") {
            let request = args.as_object()?;
            let mut bases = lock(&self.bases);
            let at = bases.iter().position(|base| &base.request == request)?;
            let base = bases.remove(at);
            drop(bases);
            apply_diff(&base, &diff, state)?;
        }
        if let Some(frame) = frame {
            let mime_type = frame.get("mime_type")?.as_str()?.to_owned();
            let read = serde_json::from_value::<FrameRef>(frame)
                .ok()
                .and_then(|frame| lock(&self.ring).as_ref()?.read(frame).ok());
            let Some((picture, (width, height))) =
                read.and_then(|p| image_size(&p).map(|s| (p, s)))
            else {
                self.shm.store(false, Ordering::Release);
                tracing::warn!(target: "goat2_host::cua", "a shared frame was unusable; pictures use the socket");
                return None;
            };
            reply.images.push(SizedImage {
                mime_type,
                data_base64: base64::engine::general_purpose::STANDARD.encode(picture),
                width,
                height,
            });
        }
        Some(reply)
    }

    /// Keeps a whole tree to compare the next same read with.
    pub(super) fn remember(&self, args: &Value, reply: &EnvelopeReply) {
        let state = reply
            .envelope
            .get("result")
            .filter(|r| r.get("isError") != Some(&Value::Bool(true)))
            .and_then(|r| r.get("structuredContent"))
            .and_then(Value::as_object);
        let (Some(request), Some(state)) = (args.as_object().filter(|r| whole_tree(r)), state)
        else {
            return;
        };
        let mut bases = lock(&self.bases);
        bases.retain(|base| &base.request != request);
        let partial = ["degraded", "truncated"]
            .iter()
            .any(|k| state.get(*k) == Some(&Value::Bool(true)))
            || state.get("elements_complete") == Some(&Value::Bool(false));
        let Some(snapshot) = state
            .get("snapshot_id")
            .and_then(Value::as_str)
            .filter(|_| !partial)
        else {
            return;
        };
        if bases.len() >= MAX_BASES {
            bases.remove(0);
        }
        bases.push(Base {
            request: request.clone(),
            snapshot: snapshot.to_owned(),
            state: state.clone(),
        });
    }
}

/// A read of the whole tree alone, the only kind a difference may stand for.
fn whole_tree(request: &Map<String, Value>) -> bool {
    request.get("include_accessibility_tree") == Some(&Value::Bool(true))
        && request.get("include_screenshot") != Some(&Value::Bool(true))
        && ["query", "query_role", "since", "within", "after"]
            .iter()
            .all(|key| !request.contains_key(*key))
}

/// Applies edits [{at, remove, insert}] to base. at counts in base; edits are in order and apart.
fn edited(base: &[Value], edits: &Value) -> Option<Vec<Value>> {
    let mut out = Vec::with_capacity(base.len());
    let mut next = 0usize;
    for edit in edits.as_array()? {
        let number = |key: &str| {
            edit.get(key)?
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
        };
        let (at, remove) = (number("at")?, number("remove")?);
        out.extend_from_slice(base.get(next..at)?);
        next = at.checked_add(remove).filter(|end| *end <= base.len())?;
        out.extend_from_slice(edit.get("insert")?.as_array()?);
    }
    out.extend_from_slice(base.get(next..)?);
    Some(out)
}

/// Fills state with the whole tree diff stands for. The tree's hash must be the driver's own.
fn apply_diff(base: &Base, diff: &Value, state: &mut Map<String, Value>) -> Option<()> {
    if diff.get("since")?.as_str()? != base.snapshot
        || ["pid", "window_id"]
            .iter()
            .any(|key| state.get(*key).is_none() || state.get(*key) != base.state.get(*key))
    {
        return None;
    }
    let lines: Vec<Value> = base
        .state
        .get("tree_markdown")?
        .as_str()?
        .split('\n')
        .map(Value::from)
        .collect();
    let lines = edited(&lines, diff.get("lines")?)?;
    let tree = lines
        .iter()
        .map(Value::as_str)
        .collect::<Option<Vec<_>>>()?
        .join("\n");
    let elements = edited(
        base.state.get("elements")?.as_array()?,
        diff.get("elements")?,
    )?;
    let mut hash = Sha256::new();
    hash.update(tree.as_bytes());
    hash.update([0]);
    hash.update(serde_json::to_vec(&elements).ok()?);
    let digest: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if diff.get("sha256")?.as_str()? != digest {
        return None;
    }
    state.insert("tree_markdown".into(), Value::String(tree));
    state.insert("elements".into(), Value::Array(elements));
    Some(())
}

#[cfg(test)]
#[path = "window_reads_tests.rs"]
mod tests;
