//! Replays the shared fleet frames (`tests/fixtures/fleet-projector.json`) through [FleetDeltaProjector]. The same file
//! runs through `packages/goat2-client/src/fleet.ts` in `packages/goat2-client/src/fleetGolden.test.ts`.

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use goat2_client_core::{FleetCounts, FleetDeltaProjector, FleetMachineEntry};
use serde_json::{Map, Value, json};

#[path = "support/golden.rs"]
mod golden;
use golden::text;

fn digest(value: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// A wire summary as the phone's decoder hands it to the projector: presentation fields as one digest, without the
/// readings that change all the time (goat2-client-ffi fleet_ffi.rs `machine_entry`).
fn entry(summary: &Value) -> FleetMachineEntry {
    let count = |key: &str| {
        summary[key]
            .as_u64()
            .map(|n| u32::try_from(n).expect("count"))
    };
    let metadata: BTreeMap<&String, String> = summary
        .as_object()
        .expect("summary")
        .iter()
        .filter(|(key, _)| !matches!(key.as_str(), "lastSeenAt" | "readings"))
        .map(|(key, value)| (key, value.to_string()))
        .collect();
    FleetMachineEntry {
        node_id: text(&summary["machine"], "nodeId").to_owned(),
        state: text(summary, "state").to_owned(),
        counts: FleetCounts {
            running: count("running"),
            waiting: count("waiting"),
            threads: count("threads"),
            agents: count("agents"),
        },
        live_heads_hash: digest(&summary["liveHeads"].to_string()),
        metadata_hash: digest(&format!("{metadata:?}")),
        hidden: summary["hidden"] == true,
        enabled: summary["enabled"] != false,
        cached: summary["cached"] == true,
    }
}

fn entries(list: &Value) -> Vec<FleetMachineEntry> {
    list.as_array()
        .map(|items| items.iter().map(entry).collect())
        .unwrap_or_default()
}

/// Applies each frame and drains it into a copy, so the answer is what a client sees that only takes changes.
fn replay_frames(input: &Value) -> Value {
    let mut fleet = FleetDeltaProjector::new();
    let mut copy: BTreeMap<String, FleetMachineEntry> = BTreeMap::new();
    let mut revision = 0;
    let mut answers = Vec::new();
    for frame in input["frames"].as_array().expect("frames") {
        if text(frame, "type") == "fleet_summary" {
            fleet.apply_summary(entries(&frame["machines"]));
        } else {
            let removed: Vec<&str> = frame["removed"]
                .as_array()
                .map(|ids| ids.iter().map(|id| id.as_str().expect("id")).collect())
                .unwrap_or_default();
            fleet.apply_delta_frame(entries(&frame["updated"]), removed, true);
        }
        let (mut changed, mut removed) = (Vec::new(), Vec::new());
        for change in fleet.drain_dirty(usize::MAX) {
            revision += 1;
            assert_eq!(change.revision, revision, "revisions count every change");
            assert_ne!(change.mask, 0, "a change says what changed");
            match change.entry {
                Some(entry) => {
                    changed.push(change.node_id.clone());
                    copy.insert(change.node_id, entry);
                }
                // A machine added and removed between two drains was never shown.
                None => {
                    if copy.remove(&change.node_id).is_some() {
                        removed.push(change.node_id);
                    }
                }
            }
        }
        changed.sort();
        removed.sort();
        assert_eq!(
            copy.len(),
            fleet.machine_count(),
            "the drained copy is complete"
        );
        let work: Map<String, Value> = copy
            .iter()
            .map(|(id, entry)| {
                let known = entry.counts.running.or(entry.counts.waiting).is_some();
                let counts =
                    [entry.counts.running, entry.counts.waiting].map(Option::unwrap_or_default);
                (id.clone(), if known { json!(counts) } else { Value::Null })
            })
            .collect();
        let node_ids: Vec<&String> = copy.keys().collect();
        answers.push(
            json!({ "nodeIds": node_ids, "changed": changed, "removed": removed, "work": work }),
        );
    }
    Value::Array(answers)
}

#[test]
fn rust_projector_gives_the_answers_of_the_typescript_reducer() {
    golden::replay(
        include_str!("fixtures/fleet-projector.json"),
        &[("frames", replay_frames)],
    );
}
