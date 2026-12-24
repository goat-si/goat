//! `host.status { compact: true }`: one short record per host with what decides where the next thread goes.
//! It is made from the finished full answer, so both forms show the same hosts in the same order.

use serde_json::{Map, Value, json};

use super::host_status_budget::{insert_counts, insert_headroom, rounded, trim_placement};
use crate::api::SurfaceResult;

const NOTE: &str = "Left out when nothing is wrong: pressure (ok; unknown is not reported), drain (active), compatibility (compatible), running, waiting and needsYou (0). countsUnknown: thread counts not reported. lastKnown: numbers from before the host stopped answering.";

const COUNTS: [&str; 3] = ["running", "waiting", "needsYou"];

/// Replaces the hosts of a full answer with their compact records and trims a placement ranking to its
/// recommendation and top five. Errors pass through.
pub fn compact_answer(result: &mut SurfaceResult) {
    let SurfaceResult::Ok { value, .. } = result else {
        return;
    };
    let Some(answer) = value.as_object_mut() else {
        return;
    };
    if let Some(hosts) = answer.get_mut("hosts").and_then(Value::as_array_mut) {
        for host in hosts {
            *host = record(host);
        }
    }
    answer.insert("compact".into(), json!(true));
    answer.insert("note".into(), json!(NOTE));
    trim_placement(result);
}

fn record(entry: &Value) -> Value {
    let mut out = Map::new();
    out.insert("host".into(), entry["host"].clone());
    let name = entry
        .get("hostLabel")
        .or_else(|| entry.pointer("/machine/name"));
    if let Some(name) = name.filter(|name| **name != entry["host"]) {
        out.insert("name".into(), name.clone());
    }
    let reachability = &entry["reachability"];
    out.insert("reachability".into(), reachability.clone());
    if entry["lastKnown"] == true {
        out.insert("lastKnown".into(), json!(true));
    }
    // An incompatible machine may look idle and still take no work.
    let compat = entry.get("compatibility");
    if let Some(compat) = compat.filter(|c| **c != "compatible") {
        out.insert("compatibility".into(), compat.clone());
    }
    match entry.pointer("/pressure/level") {
        Some(level) if level == "ok" => {}
        Some(level) => drop(out.insert("pressure".into(), level.clone())),
        None => drop(out.insert("pressure".into(), json!("unknown"))),
    }
    if let Some(drain) = entry.get("drainState").filter(|d| **d != "active") {
        out.insert("drain".into(), drain.clone());
    }
    let mut headroom = Map::new();
    insert_headroom(entry, &mut headroom);
    if let Some(load) = headroom.remove("loadPerCore") {
        out.insert("loadPerCore".into(), load);
    }
    let bytes = |key: &str| {
        entry
            .pointer("/metrics/capacity")
            .and_then(|c| c[key].as_u64())
    };
    if let (Some(total), Some(used)) = (bytes("memoryTotalBytes"), bytes("memoryUsedBytes"))
        && total > 0
    {
        let free = total.saturating_sub(used) as f64 / 1e9;
        out.insert("memAvailableGb".into(), rounded(free, 1));
    }
    out.append(&mut headroom);
    insert_counts(entry, &mut out);
    out.retain(|key, value| !(COUNTS.contains(&key.as_str()) && value.as_u64() == Some(0)));
    Value::Object(out)
}

/// A compact record in the shape the size budget cuts further
/// ([super::host_status_budget::compact_host_status]): it reads the level under `pressure`, the name as
/// `hostLabel` and a missing count as unknown.
pub(super) fn for_budget(record: &Value) -> Value {
    let mut entry = record.clone();
    let Some(out) = entry.as_object_mut() else {
        return entry;
    };
    if let Some(name) = record.get("name") {
        out.insert("hostLabel".into(), name.clone());
    }
    if let Some(level) = record.get("pressure") {
        out.insert("pressure".into(), json!({ "level": level }));
    }
    if record["countsUnknown"] != true {
        for key in COUNTS {
            out.entry(key).or_insert(json!(0));
        }
    }
    entry
}

#[cfg(test)]
#[path = "host_status_compact_tests.rs"]
mod tests;
