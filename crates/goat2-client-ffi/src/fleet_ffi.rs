//! One synchronous projector per fleet subscription. Forward snapshots intact
//! and filter redundant machine updates only after the feed has answered.

use goat2_client_core::{FleetCounts, FleetDeltaProjector, FleetMachineEntry};
use serde_json::Value;
use std::collections::BTreeSet;
use std::io::{self, Write};
use std::sync::{Arc, Mutex};

pub const MAX_FLEET_FRAME_JSON_BYTES: usize = 4 * 1024 * 1024;
/// Upper bound on tracked machines; beyond this, fail open (never suppress) so RAM stays bounded.
pub const MAX_TRACKED_FLEET_MACHINES: usize = 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct FfiFleetApplyOutcome {
    pub handled: bool,
    pub suppressed: bool,
    pub changed_count: u32,
    pub total_machines: u32,
    pub filtered_json: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Record)]
pub struct FfiFleetProjectorStats {
    pub frames_in: u64,
    pub frames_suppressed: u64,
    pub machines_tracked: u64,
    pub dirty_emitted: u64,
}

// Stream canonical JSON into FNV-1a without allocating a second copy.
struct Digest(u64);

impl Default for Digest {
    fn default() -> Self {
        Self(0xcbf29ce484222325)
    }
}

impl Write for Digest {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        for byte in bytes {
            self.0 = (self.0 ^ u64::from(*byte)).wrapping_mul(0x100000001b3);
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

// Stream canonical sorted-key JSON into FNV-1a without mutating or reallocating the source Value.
fn hash_canonical(digest: &mut Digest, value: &Value) -> Option<()> {
    match value {
        Value::Object(map) => {
            digest.write_all(b"{").ok()?;
            let mut keys: Vec<&str> = map.keys().map(String::as_str).collect();
            keys.sort_unstable();
            for (idx, key) in keys.into_iter().enumerate() {
                if idx > 0 {
                    digest.write_all(b",").ok()?;
                }
                serde_json::to_writer(&mut *digest, key).ok()?;
                digest.write_all(b":").ok()?;
                if let Some(child) = map.get(key) {
                    hash_canonical(digest, child)?;
                }
            }
            digest.write_all(b"}").ok()?;
            Some(())
        }
        Value::Array(items) => {
            digest.write_all(b"[").ok()?;
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    digest.write_all(b",").ok()?;
                }
                hash_canonical(digest, item)?;
            }
            digest.write_all(b"]").ok()?;
            Some(())
        }
        primitive => serde_json::to_writer(digest, primitive).ok(),
    }
}

fn count(value: &Value) -> Option<u32> {
    u32::try_from(value.as_u64()?).ok()
}

fn machine_entry(value: &Value) -> Option<FleetMachineEntry> {
    let node_id = value.get("machine")?.get("nodeId")?.as_str()?;
    let map = value.as_object()?;
    let mut keys: Vec<&str> = map
        .keys()
        .map(String::as_str)
        .filter(|key| !matches!(*key, "lastSeenAt" | "readings"))
        .collect();
    keys.sort_unstable();
    let mut metadata = Digest::default();
    for key in keys {
        serde_json::to_writer(&mut metadata, key).ok()?;
        metadata.write_all(b":").ok()?;
        if let Some(field) = map.get(key) {
            hash_canonical(&mut metadata, field)?;
        }
        metadata.write_all(b";").ok()?;
    }
    let mut heads = Digest::default();
    if let Some(field) = value.get("liveHeads") {
        hash_canonical(&mut heads, field)?;
    }
    Some(FleetMachineEntry {
        node_id: node_id.to_owned(),
        state: value["state"].as_str().unwrap_or_default().to_owned(),
        counts: FleetCounts {
            running: count(&value["running"]),
            waiting: count(&value["waiting"]),
            threads: count(&value["threads"]),
            agents: count(&value["agents"]),
        },
        live_heads_hash: heads.0,
        metadata_hash: metadata.0,
        hidden: value["hidden"] == true,
        enabled: value["enabled"] != false,
        cached: value["cached"] == true,
    })
}

struct Frame<'a> {
    summary: bool,
    entries: Vec<FleetMachineEntry>,
    removed: Vec<&'a str>,
    alert_count: Option<u32>,
    sub_id: Option<&'a str>,
}

impl<'a> Frame<'a> {
    fn decode(value: &'a Value) -> Option<Self> {
        let summary = match value.get("type")?.as_str()? {
            "fleet_summary" => true,
            "fleet_delta" => false,
            _ => return None,
        };
        let machines = if summary {
            Some(value.get("machines")?)
        } else {
            value.get("updated")
        };
        let entries = match machines {
            Some(items) => items
                .as_array()?
                .iter()
                .map(machine_entry)
                .collect::<Option<_>>()?,
            None => Vec::new(),
        };
        let removed = match value.get("removed") {
            Some(ids) if !summary => ids
                .as_array()?
                .iter()
                .map(Value::as_str)
                .collect::<Option<_>>()?,
            _ => Vec::new(),
        };
        let alert_count = match value.get("alertCount") {
            Some(v) => Some(count(v)?),
            None => None,
        };
        let sub_id = match value.get("subId") {
            Some(v) => Some(v.as_str()?),
            None => None,
        };
        Some(Self {
            summary,
            entries,
            removed,
            alert_count,
            sub_id,
        })
    }
}

#[derive(Default)]
struct FleetState {
    projector: FleetDeltaProjector,
    answered: bool,
    alert_count: Option<u32>,
    sub_id: Option<String>,
}

#[derive(uniffi::Object)]
pub struct FleetProjectorHandle {
    inner: Mutex<FleetState>,
}

#[uniffi::export]
impl FleetProjectorHandle {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::default(),
        })
    }

    pub fn apply_frame_json(&self, frame_json: String) -> FfiFleetApplyOutcome {
        if frame_json.len() > MAX_FLEET_FRAME_JSON_BYTES {
            // An oversized fleet frame is forwarded unhandled to JS; reset local state so later
            // deltas cannot be compared against a stale pre-bypass projection.
            self.reset();
            return FfiFleetApplyOutcome::default();
        }
        let Ok(mut value) = serde_json::from_str::<Value>(&frame_json) else {
            // Fail closed against stale state if a malformed frame was routed here.
            self.reset();
            return FfiFleetApplyOutcome::default();
        };
        let is_fleet_type = matches!(
            value.get("type").and_then(Value::as_str),
            Some("fleet_summary" | "fleet_delta")
        );
        let Some(frame) = Frame::decode(&value) else {
            if is_fleet_type {
                self.reset();
            }
            return FfiFleetApplyOutcome::default();
        };
        let Ok(mut state) = self.inner.lock() else {
            return FfiFleetApplyOutcome::default();
        };
        if frame.entries.len() > MAX_TRACKED_FLEET_MACHINES
            || (!frame.summary
                && state
                    .projector
                    .machine_count()
                    .saturating_add(frame.entries.len())
                    > MAX_TRACKED_FLEET_MACHINES)
        {
            *state = FleetState::default();
            return FfiFleetApplyOutcome::default();
        }
        let update_count = frame.entries.len();
        let filter;
        let suppressed;
        if frame.summary {
            state.projector.apply_summary(frame.entries);
            state.answered = true;
            state.sub_id = frame.sub_id.map(str::to_owned);
            state.alert_count = frame.alert_count;
            suppressed = false;
            filter = false;
        } else {
            if state
                .sub_id
                .as_deref()
                .zip(frame.sub_id)
                .is_some_and(|(a, b)| a != b)
            {
                state.answered = false;
            }
            let alerts_changed =
                frame.alert_count.is_some() && state.alert_count != frame.alert_count;
            state.alert_count = frame.alert_count.or(state.alert_count);
            filter = state.answered;
            suppressed = state.projector.apply_delta_frame(
                frame.entries,
                frame.removed,
                filter && !alerts_changed,
            );
        }
        let changes = state.projector.drain_dirty(usize::MAX);
        let total_machines = state.projector.machine_count() as u32;
        drop(state);

        let filtered_json = if suppressed {
            None
        } else if filter && update_count > 1 && !changes.is_empty() {
            let dirty: BTreeSet<_> = changes
                .iter()
                .map(|change| change.node_id.as_str())
                .collect();
            Some(filter_updates(&mut value, &dirty).unwrap_or(frame_json))
        } else {
            Some(frame_json)
        };
        FfiFleetApplyOutcome {
            handled: true,
            suppressed,
            changed_count: changes.len() as u32,
            total_machines,
            filtered_json,
        }
    }

    pub fn reset(&self) {
        let mut state = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *state = FleetState::default();
        self.inner.clear_poison();
    }

    pub fn stats(&self) -> FfiFleetProjectorStats {
        let Ok(state) = self.inner.lock() else {
            return FfiFleetProjectorStats::default();
        };
        let stats = state.projector.stats();
        FfiFleetProjectorStats {
            frames_in: stats.frames_in,
            frames_suppressed: stats.frames_suppressed,
            machines_tracked: stats.machines_tracked,
            dirty_emitted: stats.dirty_emitted,
        }
    }
}

fn filter_updates(value: &mut Value, dirty: &BTreeSet<&str>) -> Option<String> {
    let items = value.get_mut("updated")?.as_array_mut()?;
    let original = items.len();
    items.retain(|item| {
        item["machine"]["nodeId"]
            .as_str()
            .is_some_and(|id| dirty.contains(id))
    });
    if items.is_empty() || items.len() == original {
        return None;
    }
    serde_json::to_string(value).ok()
}
