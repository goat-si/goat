//! The host.status outbound byte budget (docs/lanes/goat2_fleet_scale_100.md H10, devlog
//! docs/design/devlog/2026-12-08-r4-fleet-h10-host-status-scale.md): a multi-host fan-out is fitted into the caller's
//! MCP cap by giving each entry a detail tier in answer order (the host ranks the answer: local first, then the
//! placement pick or the machines with work), so the top machines keep the most detail and every machine stays listed.

use serde_json::{Map, Value, json};

use crate::api::SurfaceResult;

/// Shown once on a compacted host.status fan-out (v1 hostStatusBudget.ts OMITTED_METRICS_NOTICE, given once per answer
/// instead of per host so 100 hosts fit).
const HOST_STATUS_OMITTED_METRICS: &str = "Per-host metrics omitted to fit the response budget; call host.status with host (or local:true) for one host's full metrics.";

/// Shown when some entries carry only the host id.
const HOST_STATUS_IDS_ONLY: &str = "a host given as a plain id string has no running, waiting or needsYou threads and is reachable, or, at index notQueriedFrom or later, listed from its last known status without a live query; in an object entry reachability absent means reachable, countsUnknown true means its thread counts were not reported, and otherwise running/waiting/needsYou absent means 0";

/// Shown when even id-only entries do not fit and the lowest-ranked hosts are left out (`omittedHosts` counts them).
const HOST_STATUS_OMITTED_HOSTS: &str = "The lowest-ranked hosts were left out to fit the response budget; call host.status with host to query one.";

/// How much of a host entry is kept. Declared richest first, so a smaller tier is a richer one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Tier {
    /// The entry as the handler built it.
    Full,
    /// The entry without its protocol capability list (a count instead) and relay telemetry.
    Detail,
    /// host, machine, reachability, versions, drain, pressure level, message, running/waiting, freeGb, loadPerCore.
    Summary,
    /// host, machine name, reachability, running/waiting, freeGb, loadPerCore.
    Minimal,
    /// The host id, with reachability and running/waiting/needsYou only where they are not "reachable" and zero;
    /// a host known to be idle that is reachable (or listed inside the not-queried tail) is the bare id string.
    Id,
}

const TIERS: [Tier; 5] = [
    Tier::Full,
    Tier::Detail,
    Tier::Summary,
    Tier::Minimal,
    Tier::Id,
];

/// The top of the answer (the local host and the next three) gets [Tier::Detail] before the rest get summaries.
const DETAIL_HEAD: usize = 4;

fn tier_index(tier: Tier) -> usize {
    tier as usize
}

pub(super) fn rounded(x: f64, places: i32) -> Value {
    let scale = 10f64.powi(places);
    json!((x * scale).round() / scale)
}

/// Running, waiting (admission queue) and needsYou (threads waiting on a person) counts from a listed entry's top
/// level or a queried entry's metrics; a count that is not reported is left out (unknown, never zero).
pub(super) fn insert_counts(entry: &Value, out: &mut Map<String, Value>) {
    let admission = entry.pointer("/metrics/admission");
    let threads = entry.pointer("/metrics/threads");
    let sources = [
        ("running", "running", "running"),
        ("waiting", "waiting", "queued"),
        ("needsYou", "", "waiting"),
    ];
    for (key, admission_key, threads_key) in sources {
        let n = entry
            .get(key)
            .or_else(|| admission.and_then(|a| a.get(admission_key)))
            .or_else(|| threads.and_then(|t| t.get(threads_key)))
            .filter(|n| n.is_u64());
        if let Some(n) = n {
            out.insert(key.into(), n.clone());
        }
    }
    // Without both running and needsYou reported, an absent count would read as 0 (idle): say it is unknown.
    if !(out.contains_key("running") && out.contains_key("needsYou")) {
        out.insert("countsUnknown".into(), json!(true));
    }
}

/// Free disk in GB (decimal, one place) and load per core (two places), the numbers "which host is free" needs.
pub(super) fn insert_headroom(entry: &Value, out: &mut Map<String, Value>) {
    let free_gb = entry
        .get("freeGb")
        .filter(|v| v.is_number())
        .cloned()
        .or_else(|| {
            entry
                .pointer("/metrics/capacity/disk/availableBytes")
                .and_then(Value::as_u64)
                .map(|bytes| rounded(bytes as f64 / 1e9, 1))
        });
    if let Some(v) = free_gb {
        out.insert("freeGb".into(), v);
    }
    let load = entry
        .get("loadPerCore")
        .or_else(|| entry.pointer("/metrics/capacity/loadPerCore"))
        .or_else(|| entry.pointer("/pressure/loadPerCore"))
        .and_then(Value::as_f64);
    if let Some(load) = load {
        out.insert("loadPerCore".into(), rounded(load, 2));
    }
}

/// in_listed_tail: the entry sits in the contiguous run of not-queried entries that ends the answer (notQueriedFrom).
fn render(entry: &Value, tier: Tier, in_listed_tail: bool) -> Value {
    let mut out = Map::new();
    match tier {
        Tier::Full => return entry.clone(),
        Tier::Detail => {
            let mut detail = entry.clone();
            if let Some(obj) = detail.as_object_mut() {
                obj.remove("relayTelemetry");
                if let Some(protocol) = obj.get_mut("protocol").and_then(Value::as_object_mut)
                    && let Some(caps) = protocol.remove("capabilities")
                {
                    let count = caps.as_array().map_or(0, Vec::len);
                    protocol.insert("capabilityCount".into(), json!(count));
                }
                let mut headroom = Map::new();
                insert_headroom(entry, &mut headroom);
                obj.extend(headroom);
            }
            return detail;
        }
        Tier::Summary => {
            for key in [
                "host",
                "hostLabel",
                "alias",
                "machine",
                "reachability",
                "lastKnown",
                "serverVersion",
                "compatibility",
                "drainState",
                "reportedDrainState",
                "message",
            ] {
                if let Some(v) = entry.get(key) {
                    out.insert(key.into(), v.clone());
                }
            }
            if let Some(level) = entry.pointer("/pressure/level") {
                out.insert("pressure".into(), json!({ "level": level }));
            }
            insert_counts(entry, &mut out);
            insert_headroom(entry, &mut out);
        }
        Tier::Minimal => {
            for key in ["host", "reachability"] {
                if let Some(v) = entry.get(key) {
                    out.insert(key.into(), v.clone());
                }
            }
            if let Some(name) = entry
                .get("hostLabel")
                .or_else(|| entry.pointer("/machine/name"))
            {
                out.insert("name".into(), name.clone());
            }
            insert_counts(entry, &mut out);
            insert_headroom(entry, &mut out);
        }
        Tier::Id => {
            if let Some(v) = entry.get("host") {
                out.insert("host".into(), v.clone());
            }
            if let Some(r) = entry.get("reachability").filter(|r| *r != "reachable") {
                out.insert("reachability".into(), r.clone());
            }
            let mut work = Map::new();
            insert_counts(entry, &mut work);
            let known_idle =
                !work.contains_key("countsUnknown") && work.values().all(|n| n.as_u64() == Some(0));
            for (key, n) in work {
                if n.as_u64() != Some(0) {
                    out.insert(key, n);
                }
            }
            let bare_reachability = match out.get("reachability") {
                None => true,
                Some(r) => in_listed_tail && *r == "not_queried",
            };
            if known_idle
                && bare_reachability
                && let Some(Value::String(id)) = out.get("host")
            {
                return Value::String(id.clone());
            }
        }
    }
    Value::Object(out)
}

fn byte_len(v: &impl serde::Serialize) -> usize {
    serde_json::to_vec(v).map_or(usize::MAX, |b| b.len())
}

fn ok_value(result: &mut SurfaceResult) -> Option<&mut Value> {
    match result {
        SurfaceResult::Ok { value, .. } => Some(value),
        _ => None,
    }
}

/// Writes the hosts at the chosen tiers and the notices those tiers need.
fn apply(result: &mut SurfaceResult, rendered: &[[Value; 5]], chosen: &[Tier]) {
    let Some(value) = ok_value(result) else {
        return;
    };
    let hosts: Vec<Value> = rendered
        .iter()
        .zip(chosen)
        .map(|(r, t)| r[tier_index(*t)].clone())
        .collect();
    value["hosts"] = Value::Array(hosts);
    let Some(obj) = value.as_object_mut() else {
        return;
    };
    if chosen.iter().any(|t| *t != Tier::Full) {
        obj.insert("omittedMetrics".into(), json!(HOST_STATUS_OMITTED_METRICS));
    } else {
        obj.remove("omittedMetrics");
    }
    if chosen.contains(&Tier::Id) {
        obj.insert("hostsCompact".into(), json!(HOST_STATUS_IDS_ONLY));
    } else {
        obj.remove("hostsCompact");
    }
}

/// The placement ranking keeps its recommendation and top 5, with totals for the rest.
pub(super) fn trim_placement(result: &mut SurfaceResult) {
    let Some(placement) = ok_value(result)
        .and_then(|v| v.get_mut("placement"))
        .and_then(Value::as_object_mut)
    else {
        return;
    };
    if let Some(eligible) = placement.get("eligible").and_then(Value::as_array).cloned() {
        placement.insert("eligibleTotal".into(), json!(eligible.len()));
        placement.insert(
            "eligible".into(),
            Value::Array(eligible.into_iter().take(5).collect()),
        );
    }
    if let Some(skipped) = placement
        .remove("skipped")
        .and_then(|s| s.as_array().map(Vec::len))
    {
        placement.insert("skippedTotal".into(), json!(skipped));
    }
}

/// Fits a multi-host host.status fan-out into the caller's outbound cap (ported from v1
/// apps/server/src/mcp/hostStatusBudget.ts compactHostStatusForBudget, tiered by rank):
/// 1. the richest tier every host fits at (summary, then minimal, then id; at id the placement ranking is trimmed
///    to its recommendation and top 5);
/// 2. then hosts are upgraded in answer order while the answer still fits: every host to minimal (name, work, free
///    disk, load), the top four to detail (the full entry without the capability list and relay telemetry), every
///    host to summary, then detail, then full; a pass stops at the first host that does not fit, so detail never
///    increases down the list;
/// 3. if id-only entries for every host still do not fit, the lowest-ranked hosts are left out and counted in
///    `omittedHosts`.
///
/// A single-host answer is never compacted.
pub fn compact_host_status(result: &mut SurfaceResult, max_bytes: usize) {
    if byte_len(result) <= max_bytes {
        return;
    }
    let Some(hosts) = ok_value(result)
        .and_then(|v| v.get("hosts"))
        .and_then(Value::as_array)
        .cloned()
    else {
        return;
    };
    if hosts.len() <= 1 {
        return;
    }
    let n = hosts.len();
    // The answer lists not-queried members last; when they form one run that ends the answer, its start is given
    // once (notQueriedFrom) and its idle members can be bare ids without losing that they were not asked live.
    let listed_from = hosts
        .iter()
        .rposition(|h| h.get("reachability") != Some(&json!("not_queried")))
        .map_or(0, |last_other| last_other + 1);
    let listed_tail = listed_from < n
        && !hosts[..listed_from]
            .iter()
            .any(|h| h.get("reachability") == Some(&json!("not_queried")));
    // A compact answer (host.status compact) starts from short records, read here as full entries are. Its
    // richest tier stays the record itself.
    let compact = ok_value(result).is_some_and(|v| v["compact"] == true);
    let rendered: Vec<[Value; 5]> = hosts
        .iter()
        .enumerate()
        .map(|(i, host)| {
            let in_tail = listed_tail && i >= listed_from;
            if !compact {
                return TIERS.map(|tier| render(host, tier, in_tail));
            }
            let entry = super::host_status_compact::for_budget(host);
            TIERS.map(|tier| match tier {
                Tier::Full | Tier::Detail | Tier::Summary => host.clone(),
                Tier::Minimal | Tier::Id => {
                    let mut out = render(&entry, tier, in_tail);
                    // A host that should get no work says so at every size.
                    for key in ["pressure", "compatibility", "drain"] {
                        if let Some(why) = host.get(key).filter(|why| **why != "unknown") {
                            if out.is_string() {
                                out = json!({ "host": out });
                            }
                            out[key] = why.clone();
                        }
                    }
                    out
                }
            })
        })
        .collect();
    if listed_tail && let Some(obj) = ok_value(result).and_then(Value::as_object_mut) {
        obj.insert("notQueriedFrom".into(), json!(listed_from));
    }
    let sizes: Vec<[usize; 5]> = rendered
        .iter()
        .map(|r| r.each_ref().map(byte_len))
        .collect();

    let mut base = None;
    for tier in [Tier::Summary, Tier::Minimal, Tier::Id] {
        apply(result, &rendered, &vec![tier; n]);
        if byte_len(result) <= max_bytes {
            base = Some(tier);
            break;
        }
    }
    let base = base.unwrap_or(Tier::Id);
    if base == Tier::Id {
        // At id tier the hosts list carries the ranking (the eligible hosts follow the local host in rank order), so
        // the placement block keeps its recommendation and top 5 and the room goes to names and headroom.
        trim_placement(result);
        if byte_len(result) > max_bytes {
            omit_tail(result, max_bytes);
            return;
        }
    }

    // The base answer already carries every notice the base tier needs; an upgrade only changes one array element
    // (compact JSON elements serialize independently) or drops a notice, so these sums never under-count.
    let mut total = byte_len(result);
    let mut chosen = vec![base; n];
    let passes = [
        (Tier::Minimal, n),
        (Tier::Detail, DETAIL_HEAD),
        (Tier::Summary, n),
        (Tier::Detail, n),
        (Tier::Full, n),
    ];
    for (target, limit) in passes {
        for (i, tier) in chosen.iter_mut().enumerate().take(limit) {
            if *tier <= target {
                continue;
            }
            let grown =
                (total + sizes[i][tier_index(target)]).saturating_sub(sizes[i][tier_index(*tier)]);
            if grown > max_bytes {
                break;
            }
            total = grown;
            *tier = target;
        }
    }
    apply(result, &rendered, &chosen);
    // Defensive: should the measure disagree, give back upgrades from the tail until the answer fits.
    for i in (0..n).rev() {
        if byte_len(result) <= max_bytes {
            return;
        }
        chosen[i] = base;
        apply(result, &rendered, &chosen);
    }
}

/// Every host is at id tier and the placement ranking trimmed, and it still does not fit: leave out the
/// lowest-ranked hosts (the end of the answer) and count them, keeping at least the first.
fn omit_tail(result: &mut SurfaceResult, max_bytes: usize) {
    let Some(value) = ok_value(result) else {
        return;
    };
    let Some(total) = value.get("hosts").and_then(Value::as_array).map(Vec::len) else {
        return;
    };
    value["omittedHosts"] = json!(0);
    value["omittedHostsNote"] = json!(HOST_STATUS_OMITTED_HOSTS);
    let mut kept = total;
    while kept > 1 && byte_len(result) > max_bytes {
        kept -= 1;
        let Some(value) = ok_value(result) else {
            return;
        };
        if let Some(hosts) = value.get_mut("hosts").and_then(Value::as_array_mut) {
            hosts.truncate(kept);
        }
        value["omittedHosts"] = json!(total - kept);
        if value
            .get("notQueriedFrom")
            .and_then(Value::as_u64)
            .is_some_and(|from| from >= kept as u64)
            && let Some(obj) = value.as_object_mut()
        {
            obj.remove("notQueriedFrom");
        }
    }
}

#[cfg(test)]
#[path = "host_status_budget_tests.rs"]
mod tests;
