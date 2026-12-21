use serde_json::{Value, json};

use super::*;
use crate::mcp::outbound::{ANTIGRAVITY_MCP_RESULT_MAX_BYTES, DEFAULT_MCP_RESULT_MAX_BYTES};

/// Fleet of 100 (docs/lanes/goat2_fleet_scale_100.md H10): a host.status fan-out over 100 hosts fits the default
/// 32 KiB cap with every host kept (no outbound truncation envelope), the placement ranking intact; a single host
/// is never compacted.
#[test]
fn host_status_fan_out_of_100_hosts_fits_the_cap_without_dropping_a_host() {
    let host = |i: usize| {
        json!({
            "host": format!("{i:08x}-d38d-412d-847f-fa77111a861f"),
            "machine": {"nodeId": format!("{i:08x}-d38d-412d-847f-fa77111a861f"), "name": format!("Worker {i:03}")},
            "reachability": "reachable",
            "serverVersion": "goat2-v0.1.0-nightly.20261204.8",
            "drainState": "active",
            "protocol": {"protocolVersion": 1, "minProtocolVersion": 1, "capabilities": ["cards", "host_status", "usage", "remote_dispatch/1", "mux/1"]},
            "compatibility": "compatible",
            "pressure": {"level": "ok", "since": "2026-12-05T00:00:00Z", "reasons": [], "loadPerCore": 0.4},
            "metrics": {
                "collectedAt": "2026-12-05T00:00:00Z",
                "platform": {"os": "linux", "arch": "x86_64"},
                "capacity": {"cpuPercent": 12, "memoryUsedBytes": 1u64 << 33, "memoryTotalBytes": 1u64 << 34, "loadPerCore": 0.4,
                    "disk": {"level": "ok", "availableBytes": 1u64 << 38, "totalBytes": 1u64 << 39}},
                "admission": {"running": i % 3, "waiting": i % 2, "maxRuns": 4},
                "threads": {"running": i % 3, "waiting": i % 2, "queued": 0, "subagentsRunning": 0},
                "providers": [{"instanceId": "codex", "driver": "codex", "enabled": true, "status": "ready", "installed": true}],
            },
        })
    };
    let placement = json!({"recommended": "00000007-d38d-412d-847f-fa77111a861f", "eligible": [{"rank": 1, "host": "00000007-d38d-412d-847f-fa77111a861f", "score": 0.9}], "skipped": []});
    let mut result = SurfaceResult::ok(json!({
        "hosts": (0..100).map(host).collect::<Vec<_>>(),
        "placement": placement.clone(),
    }));
    let mut tight = SurfaceResult::ok(json!({
        "hosts": (0..100).map(host).collect::<Vec<_>>(),
        "placement": placement.clone(),
    }));
    compact_host_status(&mut tight, ANTIGRAVITY_MCP_RESULT_MAX_BYTES);
    let SurfaceResult::Ok {
        value: tight_value, ..
    } = &tight
    else {
        panic!()
    };
    assert_eq!(tight_value["hosts"].as_array().unwrap().len(), 100);
    eprintln!(
        "host.status 100 hosts at the 8 KiB cap: {} bytes (ids only)",
        serde_json::to_vec(&tight).unwrap().len()
    );
    assert!(serde_json::to_vec(&tight).unwrap().len() <= ANTIGRAVITY_MCP_RESULT_MAX_BYTES);
    assert_eq!(tight_value["hosts"][5]["running"], 2);
    assert!(
        tight_value["hosts"][6]
            .get("running")
            .is_none_or(|r| r == 0)
    );
    let before = serde_json::to_vec(&result).unwrap().len();
    compact_host_status(&mut result, DEFAULT_MCP_RESULT_MAX_BYTES);
    let after = serde_json::to_vec(&result).unwrap().len();
    eprintln!("host.status 100 hosts: {before} bytes -> {after} bytes");
    assert!(before > DEFAULT_MCP_RESULT_MAX_BYTES);
    assert!(after <= DEFAULT_MCP_RESULT_MAX_BYTES, "{after}");
    let SurfaceResult::Ok { value, .. } = &result else {
        panic!()
    };
    let hosts = value["hosts"].as_array().unwrap();
    assert_eq!(hosts.len(), 100);
    assert_eq!(hosts[5]["machine"]["name"], "Worker 005");
    assert_eq!(hosts[5]["running"], 2);
    assert_eq!(hosts[5]["waiting"], 1);
    assert_eq!(value["placement"], placement);

    let mut single = SurfaceResult::ok(json!({"hosts": [host(1)], "pad": "x".repeat(40_000)}));
    let untouched = serde_json::to_value(&single).unwrap();
    compact_host_status(&mut single, DEFAULT_MCP_RESULT_MAX_BYTES);
    assert_eq!(serde_json::to_value(&single).unwrap(), untouched);
}
/// Review r2: the real fan-out shape (the local host, 32 queried, 67 listed not_queried, UUID ids) with a full
/// placement ranking still fits the 8 KiB cap, every host kept and the recommendation intact.
#[test]
fn host_status_real_fan_out_shape_fits_the_tight_cap() {
    let id = |i: usize| format!("{i:08x}-d38d-412d-847f-fa77111a861f");
    let mut hosts = vec![
        json!({"host": null, "machine": {"nodeId": "local", "name": "Local"}, "reachability": "reachable",
        "metrics": {"admission": {"running": 1, "waiting": 0, "maxRuns": 4}, "threads": {"running": 1, "waiting": 0, "queued": 0}}}),
    ];
    for i in 0..32 {
        hosts.push(json!({"host": id(i), "machine": {"nodeId": id(i), "name": format!("Worker {i:03}")}, "reachability": "reachable",
            "serverVersion": "goat2-v0.1.0-nightly.20261204.8", "compatibility": "compatible",
            "metrics": {"admission": {"running": i % 2, "waiting": 0, "maxRuns": 4},
                "threads": {"running": i % 2, "waiting": 0, "queued": 0}, "providers": [{"instanceId": "codex"}]}}));
    }
    for i in 32..99 {
        hosts.push(json!({"host": id(i), "machine": {"nodeId": id(i), "name": format!("Worker {i:03}")}, "reachability": "not_queried",
            "message": "not queried in this fan-out; call host.status with host to query it", "lastKnown": true, "running": 0, "waiting": 0, "needsYou": 0}));
    }
    let eligible: Vec<Value> = (0..33)
        .map(|i| json!({"rank": i + 1, "host": id(i), "score": 0.5, "pressure": "ok", "loadPerCore": 0.3, "running": 0, "relayed": false}))
        .collect();
    let mut result = SurfaceResult::ok(json!({
        "hosts": hosts,
        "notQueriedHosts": 67,
        "placement": {"recommended": id(3), "eligible": eligible, "skipped": [{"host": id(40), "reasons": ["unreachable"]}]},
    }));
    compact_host_status(&mut result, ANTIGRAVITY_MCP_RESULT_MAX_BYTES);
    let bytes = serde_json::to_vec(&result).unwrap().len();
    eprintln!("host.status real fan-out shape at the 8 KiB cap: {bytes} bytes");
    assert!(bytes <= ANTIGRAVITY_MCP_RESULT_MAX_BYTES, "{bytes}");
    let SurfaceResult::Ok { value, .. } = &result else {
        panic!()
    };
    assert_eq!(value["hosts"].as_array().unwrap().len(), 100);
    let listed = &value["hosts"][50];
    assert!(
        *listed == json!(id(49)) || listed["reachability"] == "not_queried",
        "{listed}"
    );
    assert_eq!(value["placement"]["recommended"], id(3));
    assert_eq!(value["placement"]["eligibleTotal"], 33);
}

fn id(i: usize) -> String {
    format!("{i:08x}-d38d-412d-847f-fa77111a861f")
}

/// A live entry as host.status builds it, with a protocol capability list the size of the real one (64 names).
fn live_entry(host: Option<String>, name: &str, running: u32, free_bytes: u64, load: f64) -> Value {
    let caps: Vec<String> = (0..64)
        .map(|c| format!("remote_capability_{c:02}/v1"))
        .collect();
    json!({
        "host": host,
        "machine": {"nodeId": host.clone().unwrap_or_else(|| "local".into()), "name": name},
        "reachability": "reachable",
        "serverVersion": "goat2-v0.1.0-nightly.20261204.8",
        "drainState": "active",
        "protocol": {"protocolVersion": 3, "minProtocolVersion": 1, "capabilities": caps},
        "compatibility": "compatible",
        "pressure": {"level": "ok", "since": "2026-12-05T00:00:00Z", "reasons": [], "loadPerCore": load},
        "metrics": {
            "collectedAt": "2026-12-05T00:00:00Z",
            "platform": {"os": "linux", "arch": "x86_64"},
            "capacity": {"cpuPercent": 12, "memoryUsedBytes": 1u64 << 33, "memoryTotalBytes": 1u64 << 34, "loadPerCore": load,
                "disk": {"level": "ok", "availableBytes": free_bytes, "totalBytes": 1u64 << 40}},
            "admission": {"running": running, "waiting": 0, "maxRuns": 4},
            "threads": {"running": running, "waiting": 0, "queued": 0, "subagentsRunning": 0},
            "providers": [{"instanceId": "codex", "driver": "codex", "enabled": true, "status": "ready", "installed": true}],
        },
    })
}

/// The real fan-out of 100 in answer order: the local host, 32 queried live (the first 8 with work), 67 listed from
/// their last known status with free disk and load, and a placement ranking over the queried ones.
fn fleet_of_100() -> SurfaceResult {
    let mut hosts = vec![live_entry(None, "Local", 1, 500_000_000_000, 0.31)];
    for i in 0..32 {
        let running = if i < 8 { 3 } else { 0 };
        hosts.push(live_entry(
            Some(id(i)),
            &format!("Worker {i:03}"),
            running,
            (100 + i as u64) * 1_000_000_000,
            0.2,
        ));
    }
    for i in 32..99 {
        hosts.push(json!({"host": id(i), "machine": {"nodeId": id(i), "name": format!("Worker {i:03}")}, "reachability": "not_queried",
            "message": "not queried in this fan-out; call host.status with host to query it", "lastKnown": true,
            "running": 0, "waiting": 0, "needsYou": 0, "serverVersion": "goat2-v0.1.0-nightly.20261204.8", "freeGb": 250.5, "loadPerCore": 0.1}));
    }
    let eligible: Vec<Value> = (0..32)
        .map(|i| json!({"rank": i + 1, "host": id(i), "score": 0.5, "pressure": "ok", "loadPerCore": 0.2, "running": 0, "relayed": false}))
        .collect();
    SurfaceResult::ok(json!({
        "hosts": hosts,
        "notQueriedHosts": 67,
        "placement": {"recommended": id(0), "eligible": eligible, "skipped": []},
    }))
}

/// 0 full, 1 detail, 2 summary, 3 minimal, 4 id only.
fn tier_of(entry: &Value) -> u8 {
    if entry.pointer("/protocol/capabilities").is_some() {
        0
    } else if entry.get("metrics").is_some() || entry.get("protocol").is_some() {
        1
    } else if entry.get("machine").is_some() {
        2
    } else if entry.get("name").is_some() {
        3
    } else {
        4
    }
}

/// The host id of an object entry or a bare id string.
fn host_id(entry: &Value) -> &str {
    entry
        .as_str()
        .or_else(|| entry["host"].as_str())
        .unwrap_or_default()
}

fn hosts_of(result: &SurfaceResult) -> &Vec<Value> {
    let SurfaceResult::Ok { value, .. } = result else {
        panic!("host.status answers ok")
    };
    value["hosts"].as_array().unwrap()
}

/// H10 (R4-FLEET-H10): under the 8 KiB cap the old compaction cut every one of 100 hosts, the local host and the
/// placement pick included, to its id (no name, no free disk, no load). Now the top of the ranked answer keeps
/// name, work, free disk and load, every host stays listed and detail never grows down the list.
#[test]
fn at_8_kib_the_top_ranked_hosts_keep_name_and_headroom_and_every_host_stays() {
    let mut result = fleet_of_100();
    let before = serde_json::to_vec(&result).unwrap().len();
    compact_host_status(&mut result, ANTIGRAVITY_MCP_RESULT_MAX_BYTES);
    let bytes = serde_json::to_vec(&result).unwrap().len();
    let hosts = hosts_of(&result);
    let tiers: Vec<u8> = hosts.iter().map(tier_of).collect();
    let detailed = tiers.iter().filter(|t| **t < 4).count();
    eprintln!(
        "host.status 100 hosts at 8 KiB: {before} B -> {bytes} B, {detailed} hosts with name and headroom"
    );
    assert!(bytes <= ANTIGRAVITY_MCP_RESULT_MAX_BYTES, "{bytes}");
    assert_eq!(hosts.len(), 100);
    assert!(
        tiers.windows(2).all(|w| w[0] <= w[1]),
        "detail never grows down the list: {tiers:?}"
    );
    for (i, entry) in hosts.iter().take(10).enumerate() {
        assert!(
            entry.get("freeGb").is_some(),
            "host {i} keeps free disk: {entry}"
        );
        assert!(
            entry.get("loadPerCore").is_some(),
            "host {i} keeps load: {entry}"
        );
        assert!(tier_of(entry) <= 3, "host {i} keeps its name: {entry}");
    }
    assert_eq!(hosts[0]["freeGb"], 500.0);
    assert_eq!(hosts[1]["freeGb"], 100.0);
    assert_eq!(hosts[1]["running"], 3);
    assert_eq!(
        hosts[99],
        id(98),
        "an idle listed host at the tail is its bare id"
    );
    let SurfaceResult::Ok { value, .. } = &result else {
        panic!()
    };
    assert_eq!(value["placement"]["recommended"], id(0));
    assert!(value.get("omittedHosts").is_none());
}

/// Under the 32 KiB cap every host keeps free disk and load and the top four keep their metrics (detail tier).
#[test]
fn at_32_kib_the_top_four_keep_metrics_and_every_host_keeps_headroom() {
    let mut result = fleet_of_100();
    compact_host_status(&mut result, DEFAULT_MCP_RESULT_MAX_BYTES);
    let bytes = serde_json::to_vec(&result).unwrap().len();
    let hosts = hosts_of(&result);
    let tiers: Vec<u8> = hosts.iter().map(tier_of).collect();
    eprintln!("host.status 100 hosts at 32 KiB: {bytes} B, tiers {tiers:?}");
    assert!(bytes <= DEFAULT_MCP_RESULT_MAX_BYTES, "{bytes}");
    assert_eq!(hosts.len(), 100);
    assert!(
        tiers[..4].iter().all(|t| *t <= 1),
        "top four keep metrics: {tiers:?}"
    );
    assert_eq!(hosts[0]["protocol"]["capabilityCount"], 64);
    assert!(hosts[0]["metrics"]["capacity"]["disk"]["availableBytes"].is_u64());
    assert!(tiers.windows(2).all(|w| w[0] <= w[1]), "{tiers:?}");
    assert!(
        hosts
            .iter()
            .all(|h| h.get("freeGb").is_some() && h.get("loadPerCore").is_some())
    );
}

/// Past what id-only entries can carry (300 hosts under 8 KiB), the lowest-ranked hosts are left out and counted,
/// never replaced by a generic truncation of the whole answer.
#[test]
fn past_the_id_budget_the_tail_is_left_out_and_counted() {
    let hosts: Vec<Value> = (0..300)
        .map(|i| json!({"host": id(i), "machine": {"nodeId": id(i), "name": format!("Worker {i:03}")}, "reachability": "reachable"}))
        .collect();
    let mut result = SurfaceResult::ok(json!({ "hosts": hosts }));
    compact_host_status(&mut result, ANTIGRAVITY_MCP_RESULT_MAX_BYTES);
    let bytes = serde_json::to_vec(&result).unwrap().len();
    let SurfaceResult::Ok { value, .. } = &result else {
        panic!()
    };
    let kept = value["hosts"].as_array().unwrap().len();
    eprintln!("host.status 300 hosts at 8 KiB: {kept} kept, {bytes} B");
    assert!(bytes <= ANTIGRAVITY_MCP_RESULT_MAX_BYTES, "{bytes}");
    assert!(kept > 100, "{kept}");
    assert_eq!(value["omittedHosts"], 300 - kept);
    assert_eq!(host_id(&value["hosts"][0]), id(0));
    assert_eq!(host_id(&value["hosts"][kept - 1]), id(kept - 1));
}

/// Review r1 (P1): a host whose only work is a person waiting (metrics.threads.waiting) or whose counts are unknown is
/// never a bare id (which says idle); needs-you is kept at every compact tier.
#[test]
fn needs_you_and_unknown_counts_never_collapse_to_a_bare_id() {
    let waiting_on_a_person = json!({"host": id(1), "reachability": "reachable",
        "metrics": {"admission": {"running": 0, "waiting": 0, "maxRuns": 4},
            "threads": {"running": 0, "waiting": 2, "queued": 0, "subagentsRunning": 0}}});
    let unknown = json!({"host": id(2), "reachability": "reachable"});
    let idle = json!({"host": id(3), "reachability": "reachable",
        "metrics": {"admission": {"running": 0, "waiting": 0}, "threads": {"running": 0, "waiting": 0, "queued": 0}}});
    let needs_you_unreported = json!({"host": id(5), "reachability": "reachable", "metrics": {"admission": {"running": 0, "waiting": 0}}});
    let never_seen = json!({"host": id(6), "reachability": "not_queried", "lastKnown": false});
    let unreachable = json!({"host": id(7), "reachability": "unreachable", "message": "timeout"});
    assert_eq!(
        render(&waiting_on_a_person, Tier::Id, false),
        json!({"host": id(1), "needsYou": 2})
    );
    assert_eq!(
        render(&waiting_on_a_person, Tier::Minimal, false)["needsYou"],
        2
    );
    assert_eq!(
        render(&waiting_on_a_person, Tier::Summary, false)["needsYou"],
        2
    );
    assert_eq!(
        render(&unknown, Tier::Id, false),
        json!({"host": id(2), "countsUnknown": true})
    );
    assert_eq!(
        render(&needs_you_unreported, Tier::Id, false),
        json!({"host": id(5), "countsUnknown": true}),
        "running 0 without needsYou is not idle"
    );
    assert_eq!(
        render(&never_seen, Tier::Id, true),
        json!({"host": id(6), "reachability": "not_queried", "countsUnknown": true})
    );
    assert_eq!(
        render(&unreachable, Tier::Id, false),
        json!({"host": id(7), "reachability": "unreachable", "countsUnknown": true})
    );
    assert_eq!(
        render(&never_seen, Tier::Minimal, true)["countsUnknown"],
        true
    );
    assert_eq!(
        render(&unreachable, Tier::Summary, false)["countsUnknown"],
        true
    );
    assert_eq!(render(&idle, Tier::Id, false), json!(id(3)));
    let listed = json!({"host": id(4), "reachability": "not_queried", "lastKnown": true, "running": 0, "waiting": 0, "needsYou": 0});
    assert_eq!(render(&listed, Tier::Id, true), json!(id(4)));
    assert_eq!(
        render(&listed, Tier::Id, false),
        json!({"host": id(4), "reachability": "not_queried"}),
        "outside the listed tail a not-queried host keeps its reachability"
    );
}

/// Review r1 (P1): live and listed hosts stay distinguishable when compacted (notQueriedFrom marks where the listed
/// tail starts) and that marker stays true when the tail is cut.
#[test]
fn not_queried_from_marks_the_listed_tail_and_survives_omission() {
    let mut result = fleet_of_100();
    compact_host_status(&mut result, ANTIGRAVITY_MCP_RESULT_MAX_BYTES);
    let SurfaceResult::Ok { value, .. } = &result else {
        panic!()
    };
    assert_eq!(
        value["notQueriedFrom"], 33,
        "local + 32 queried, then the listed ones"
    );

    let mut hosts: Vec<Value> = (0..150)
        .map(|i| json!({"host": id(i), "reachability": "reachable", "metrics": {"admission": {"running": 0, "waiting": 0}}}))
        .collect();
    hosts.extend((150..300).map(|i| json!({"host": id(i), "reachability": "not_queried", "lastKnown": true, "running": 0, "waiting": 0})));
    let mut result = SurfaceResult::ok(json!({ "hosts": hosts, "notQueriedHosts": 150 }));
    compact_host_status(&mut result, ANTIGRAVITY_MCP_RESULT_MAX_BYTES);
    let SurfaceResult::Ok { value, .. } = &result else {
        panic!()
    };
    let kept = value["hosts"].as_array().unwrap().len();
    assert!(kept < 300 && kept > 1, "{kept}");
    assert_eq!(value["omittedHosts"], 300 - kept);
    match value.get("notQueriedFrom") {
        Some(from) => assert!(from.as_u64().unwrap() < kept as u64 && from == 150),
        None => assert!(
            kept <= 150,
            "the marker is dropped only when the whole listed tail was cut"
        ),
    }

    // Not-queried hosts that are not one closing run give no marker and keep their reachability.
    let mixed: Vec<Value> = (0..120)
        .map(|i| {
            let reachability = if i % 2 == 0 { "reachable" } else { "not_queried" };
            json!({"host": id(i), "reachability": reachability, "running": 0, "waiting": 0, "needsYou": 0})
        })
        .collect();
    let mut result = SurfaceResult::ok(json!({ "hosts": mixed }));
    compact_host_status(&mut result, ANTIGRAVITY_MCP_RESULT_MAX_BYTES);
    let SurfaceResult::Ok { value, .. } = &result else {
        panic!()
    };
    assert!(value.get("notQueriedFrom").is_none());
    for entry in value["hosts"].as_array().unwrap() {
        let n: usize = usize::from_str_radix(&host_id(entry)[..8], 16).unwrap();
        if n % 2 == 1 {
            assert!(
                entry.is_object() && entry["reachability"] == "not_queried",
                "{entry}"
            );
        }
    }
}

#[test]
fn summary_and_minimal_compaction_preserve_unique_host_label() {
    let entry = json!({
        "host": id(7),
        "hostLabel": "cc-07",
        "alias": "cc-07",
        "machine": { "nodeId": id(7), "name": "cursor" },
        "reachability": "reachable",
        "metrics": { "admission": { "running": 1, "waiting": 0 } }
    });
    let summary = render(&entry, Tier::Summary, false);
    assert_eq!(summary["hostLabel"], json!("cc-07"));
    assert_eq!(summary["alias"], json!("cc-07"));
    assert_eq!(summary["machine"]["name"], json!("cursor"));

    let minimal = render(&entry, Tier::Minimal, false);
    assert_eq!(minimal["name"], json!("cc-07"));
}
