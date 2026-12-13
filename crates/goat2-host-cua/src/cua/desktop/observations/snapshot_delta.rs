//! In-memory baselines for `observe({ since: snapshot_id })`.
//!
//! A baseline stores path, role, ref and a digest. Secure and password fields are neither hashed
//! nor emitted. A refmap over 1 MiB is not cached; the next `since` falls back to a full snapshot.
//! Baselines expire after `GOAT2_CUA_SNAPSHOT_TTL_SECS` (default 300) and are pruned when the
//! store is full.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use goat2_contracts::{
    SNAPSHOT_MISS_EXPIRED, SNAPSHOT_MISS_PRUNED, SNAPSHOT_MISS_UNKNOWN, SNAPSHOT_NOT_FOUND,
    SNAPSHOT_TTL_DEFAULT_SECS, SNAPSHOT_TTL_ENV,
};

use crate::cua::screen_error::{ScreenRunError, fail};

const REFMAP_MAX_BYTES: usize = 1024 * 1024;
const MAX_BASELINES: usize = 64;
const MAX_PRUNED: usize = 256;

#[derive(Clone)]
struct Node {
    path: String,
    role: String,
    node_ref: String,
    digest: [u8; 32],
}

#[derive(Clone)]
struct Baseline {
    stored_at: Instant,
    partial: bool,
    nodes: Vec<Node>,
}

enum Slot {
    Kept(Baseline),
    Oversize { stored_at: Instant },
}

pub struct SnapshotStore {
    ttl: Duration,
    slots: HashMap<String, Slot>,
    order: VecDeque<String>,
    pruned: VecDeque<String>,
}

impl super::ScreenObservations {
    pub fn remember_snapshot(
        &mut self,
        id: &str,
        elements: &[Map<String, Value>],
        partial: bool,
        now: Instant,
    ) {
        self.snapshots.remember(id, elements, partial, now);
    }

    pub fn diff_snapshot(
        &mut self,
        since: &str,
        snapshot_id: &str,
        elements: &[Map<String, Value>],
        partial: bool,
        now: Instant,
    ) -> Result<Value, Box<ScreenRunError>> {
        self.snapshots
            .diff(since, snapshot_id, elements, partial, now)
    }
}

impl SnapshotStore {
    pub fn from_env() -> Self {
        Self::with_ttl(ttl_from_env())
    }

    pub fn with_ttl(ttl: Duration) -> Self {
        Self {
            ttl,
            slots: HashMap::new(),
            order: VecDeque::new(),
            pruned: VecDeque::new(),
        }
    }

    pub fn remember(
        &mut self,
        id: &str,
        elements: &[Map<String, Value>],
        partial: bool,
        now: Instant,
    ) {
        self.forget(id);
        let nodes = nodes_of(elements);
        let bytes = nodes.iter().map(Node::bytes).sum::<usize>();
        let slot = if bytes > REFMAP_MAX_BYTES {
            Slot::Oversize { stored_at: now }
        } else {
            Slot::Kept(Baseline {
                stored_at: now,
                partial,
                nodes,
            })
        };
        self.slots.insert(id.to_owned(), slot);
        self.order.push_back(id.to_owned());
        while self.order.len() > MAX_BASELINES {
            if let Some(old) = self.order.pop_front() {
                self.slots.remove(&old);
                self.note_pruned(old);
            }
        }
    }

    pub fn diff(
        &mut self,
        since: &str,
        snapshot_id: &str,
        elements: &[Map<String, Value>],
        partial: bool,
        now: Instant,
    ) -> Result<Value, Box<ScreenRunError>> {
        let current = nodes_of(elements);
        let slot = self.slots.get(since);
        if slot.is_none() {
            let reason = if self.pruned.iter().any(|id| id == since) {
                SNAPSHOT_MISS_PRUNED
            } else {
                SNAPSHOT_MISS_UNKNOWN
            };
            return Err(Box::new(miss(reason)));
        }
        let expired = match slot {
            Some(Slot::Kept(base)) => now.saturating_duration_since(base.stored_at) > self.ttl,
            Some(Slot::Oversize { stored_at }) => {
                now.saturating_duration_since(*stored_at) > self.ttl
            }
            None => false,
        };
        if expired {
            self.forget(since);
            return Err(Box::new(miss(SNAPSHOT_MISS_EXPIRED)));
        }
        if matches!(slot, Some(Slot::Oversize { .. })) {
            return Ok(
                json!({"fallback": "full", "snapshotId": snapshot_id, "baseSnapshotId": since}),
            );
        }
        let Some(Slot::Kept(base)) = self.slots.get(since) else {
            return Err(Box::new(miss(SNAPSHOT_MISS_UNKNOWN)));
        };
        let partial = partial || base.partial;
        Ok(render(snapshot_id, since, &base.nodes, &current, partial))
    }

    fn forget(&mut self, id: &str) {
        self.slots.remove(id);
        self.order.retain(|kept| kept != id);
    }

    fn note_pruned(&mut self, id: String) {
        self.pruned.push_back(id);
        while self.pruned.len() > MAX_PRUNED {
            self.pruned.pop_front();
        }
    }
}

impl Default for SnapshotStore {
    fn default() -> Self {
        Self::from_env()
    }
}

fn ttl_from_env() -> Duration {
    std::env::var(SNAPSHOT_TTL_ENV)
        .ok()
        .and_then(|raw| raw.parse::<u64>().ok())
        .filter(|secs| (1..=86_400).contains(secs))
        .unwrap_or(SNAPSHOT_TTL_DEFAULT_SECS)
        .pipe(Duration::from_secs)
}

trait Pipe: Sized {
    fn pipe<T>(self, f: impl FnOnce(Self) -> T) -> T {
        f(self)
    }
}
impl<T> Pipe for T {}

fn miss(reason: &str) -> ScreenRunError {
    let mut error = fail(
        SNAPSHOT_NOT_FOUND,
        "That snapshot is gone. Observe again without since.",
    );
    error.detail = Some(reason.to_owned());
    error.public_message = Some("That snapshot is not available.");
    error
}

impl Node {
    fn bytes(&self) -> usize {
        self.path.len() + self.role.len() + self.node_ref.len() + self.digest.len()
    }

    fn key(&self) -> String {
        if self.node_ref.is_empty() {
            self.path.clone()
        } else {
            self.node_ref.clone()
        }
    }

    fn json(&self) -> Value {
        json!({"path": self.path, "role": self.role, "ref": self.node_ref})
    }
}

fn nodes_of(elements: &[Map<String, Value>]) -> Vec<Node> {
    elements
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| node_of(entry, index))
        .collect()
}

fn node_of(entry: &Map<String, Value>, index: usize) -> Option<Node> {
    let role = text(entry, "role");
    let subrole = text(entry, "subrole");
    if is_secure(&role, &subrole, entry) {
        return None;
    }
    let node_ref = text(entry, "element_token");
    let node_ref = if node_ref.is_empty() {
        text(entry, "ref")
    } else {
        node_ref
    };
    let path = {
        let given = text(entry, "path");
        if given.is_empty() {
            index.to_string()
        } else {
            given
        }
    };
    Some(Node {
        digest: digest(entry, &path, &node_ref, &role),
        path,
        role,
        node_ref,
    })
}

fn is_secure(role: &str, subrole: &str, entry: &Map<String, Value>) -> bool {
    if crate::cua::private_mode::is_secure_role_or_subrole(role, subrole) {
        return true;
    }
    ["is_password", "isPassword", "secure"]
        .iter()
        .any(|key| entry.get(*key).and_then(Value::as_bool) == Some(true))
}

fn text(entry: &Map<String, Value>, key: &str) -> String {
    entry
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

fn digest(entry: &Map<String, Value>, path: &str, node_ref: &str, role: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    for part in [
        path,
        role,
        node_ref,
        text(entry, "label").as_str(),
        text(entry, "name").as_str(),
        text(entry, "value").as_str(),
    ] {
        hasher.update(part.as_bytes());
        hasher.update([0]);
    }
    for key in ["enabled", "selected", "focused"] {
        let flag = entry.get(key) == Some(&Value::Bool(true));
        hasher.update([u8::from(flag)]);
    }
    hasher.finalize().into()
}

fn render(
    snapshot_id: &str,
    base: &str,
    previous: &[Node],
    current: &[Node],
    partial: bool,
) -> Value {
    let old: HashMap<String, &Node> = previous.iter().map(|node| (node.key(), node)).collect();
    let new: HashMap<String, &Node> = current.iter().map(|node| (node.key(), node)).collect();
    let mut added = Vec::new();
    let mut updated = Vec::new();
    for node in current {
        match old.get(&node.key()) {
            None => added.push(node.json()),
            Some(prev) if prev.digest != node.digest => updated.push(node.json()),
            Some(_) => {}
        }
    }
    let mut removed = Vec::new();
    if !partial {
        for node in previous {
            if !new.contains_key(&node.key()) {
                removed.push(node.json());
            }
        }
    }
    let unchanged = !partial && added.is_empty() && updated.is_empty() && removed.is_empty();
    let mut out = Map::new();
    out.insert("snapshotId".into(), json!(snapshot_id));
    out.insert("baseSnapshotId".into(), json!(base));
    if partial {
        out.insert("added".into(), Value::Array(added));
        out.insert("updated".into(), Value::Array(updated));
        out.insert("partial".into(), Value::Bool(true));
    } else if unchanged {
        out.insert("unchanged".into(), Value::Bool(true));
    } else {
        out.insert("unchanged".into(), Value::Bool(false));
        out.insert("added".into(), Value::Array(added));
        out.insert("updated".into(), Value::Array(updated));
        out.insert("removed".into(), Value::Array(removed));
    }
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn el(role: &str, token: &str, value: &str) -> Map<String, Value> {
        json!({"role": role, "element_token": token, "value": value, "label": role})
            .as_object()
            .unwrap()
            .clone()
    }

    #[test]
    fn delta_reports_added_updated_removed_and_skips_secure_fields() {
        let mut store = SnapshotStore::with_ttl(Duration::from_secs(300));
        let now = Instant::now();
        let base = vec![
            el("AXButton", "a", "Go"),
            el("AXSecureTextField", "pw", "hunter2"),
        ];
        store.remember("snap-1", &base, false, now);
        let next = vec![
            el("AXButton", "a", "Stop"),
            el("AXStaticText", "b", "Hi"),
            el("AXSecureTextField", "pw", "new"),
        ];
        assert!(node_of(&el("secure_text_field", "pw2", "hunter2"), 0).is_none());
        let mut flagged = el("AXTextField", "pw3", "secret");
        flagged.insert("isPassword".into(), Value::Bool(true));
        assert!(node_of(&flagged, 0).is_none());
        let delta = store.diff("snap-1", "snap-2", &next, false, now).unwrap();
        assert_eq!(delta["unchanged"], false);
        assert_eq!(delta["added"][0]["ref"], "b");
        assert_eq!(delta["updated"][0]["ref"], "a");
        assert!(delta["removed"].as_array().unwrap().is_empty());
        assert!(!delta.to_string().contains("hunter2"));
        assert!(!delta.to_string().contains("new"));
    }

    #[test]
    fn unchanged_omits_removed_on_a_partial_read_and_misses_are_typed() {
        let mut store = SnapshotStore::with_ttl(Duration::from_secs(300));
        let now = Instant::now();
        let base = vec![el("AXButton", "a", "Go")];
        store.remember("snap-1", &base, false, now);
        let same = store.diff("snap-1", "snap-2", &base, false, now).unwrap();
        assert_eq!(same["unchanged"], true);
        assert!(same.get("removed").is_none());
        let partial = store.diff("snap-1", "snap-2", &base, true, now).unwrap();
        assert!(partial.get("unchanged").is_none());
        assert!(partial.get("removed").is_none());
        assert_eq!(partial["partial"], true);
        let missing = store.diff("nope", "snap-2", &base, false, now).unwrap_err();
        assert_eq!(missing.code, SNAPSHOT_NOT_FOUND);
        assert_eq!(missing.detail.as_deref(), Some(SNAPSHOT_MISS_UNKNOWN));
        let later = now + Duration::from_secs(301);
        let expired = store
            .diff("snap-1", "snap-2", &base, false, later)
            .unwrap_err();
        assert_eq!(expired.detail.as_deref(), Some(SNAPSHOT_MISS_EXPIRED));
    }
}
