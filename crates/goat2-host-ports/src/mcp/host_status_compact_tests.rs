use super::super::host_status_budget::compact_host_status;
use super::*;
use crate::mcp::outbound::ANTIGRAVITY_MCP_RESULT_MAX_BYTES;

fn id(i: usize) -> String {
    format!("eca5abcc-30ff-421f-a2d7-73f3767f7{i:03}")
}

/// A live entry as host.status builds it.
fn live(i: usize) -> Value {
    let capabilities: Vec<String> = (0..140).map(|c| format!("ui_remote_{c}/1")).collect();
    let providers: Vec<Value> = (0..11)
        .map(|p| json!({"instanceId": format!("provider-{p}"), "driver": "codex", "enabled": true, "status": "ready", "installed": true,
            "usage": {"accountLabel": "b\u{2022}\u{2022}\u{2022}@example.com", "windows": [{"id": "weekly", "usedPercent": 99.2}]}}))
        .collect();
    json!({
        "host": if i == 0 { Value::Null } else { json!(id(i)) },
        "machine": {"nodeId": id(i), "name": format!("cc-{i:02}")}, "hostLabel": format!("cc-{i:02}"),
        "reachability": "reachable", "serverVersion": "goat2-v0.1.0-nightly.20261224.2", "drainState": "active",
        "protocol": {"protocolVersion": 1, "minProtocolVersion": 1, "capabilities": capabilities},
        "pressure": {"level": if i == 3 { "critical" } else { "ok" }, "reasons": [], "loadPerCore": 0.44},
        "metrics": {
            "collectedAt": "2026-12-24T15:19:13.069Z", "platform": {"os": "linux", "arch": "x86_64"},
            "capacity": {"cpuPercent": 51, "memoryUsedBytes": 12_124_659_712_u64, "memoryTotalBytes": 15_706_865_664_u64,
                "loadPerCore": 0.4444, "disk": {"level": "ok", "availableBytes": 197_752_115_200_u64, "totalBytes": 271_966_183_424_u64}},
            "admission": {"running": i % 4, "waiting": usize::from(i == 3), "maxRuns": null},
            "threads": {"running": i % 4, "waiting": usize::from(i == 5), "queued": 0, "subagentsRunning": 0},
            "providers": providers,
        },
    })
}

fn answer(hosts: Vec<Value>) -> SurfaceResult {
    SurfaceResult::ok(json!({ "hosts": hosts }))
}

fn value(result: &SurfaceResult) -> &Value {
    match result {
        SurfaceResult::Ok { value, .. } => value,
        other => panic!("{other:?}"),
    }
}

fn size(result: &SurfaceResult) -> usize {
    serde_json::to_vec(result).unwrap().len()
}

#[test]
fn twenty_hosts_fit_in_three_and_a_half_kilobytes() {
    let mut result = answer((0..20).map(live).collect());
    let before = size(&result);
    compact_answer(&mut result);
    let after = size(&result);
    eprintln!("host.status for 20 hosts: {before} bytes, compact {after} bytes");
    assert!(after <= 3584, "{after}: {}", value(&result));
    assert_eq!(value(&result)["hosts"].as_array().unwrap().len(), 20);
}

#[test]
fn a_record_says_what_placement_needs_and_leaves_the_usual_out() {
    let mut result = answer(vec![live(0), live(3), live(5)]);
    compact_answer(&mut result);
    let hosts = &value(&result)["hosts"];
    assert_eq!(
        hosts[0],
        json!({"host": null, "name": "cc-00", "reachability": "reachable", "loadPerCore": 0.44, "memAvailableGb": 3.6, "freeGb": 197.8})
    );
    assert_eq!(
        hosts[1],
        json!({"host": id(3), "name": "cc-03", "reachability": "reachable", "pressure": "critical", "loadPerCore": 0.44,
            "memAvailableGb": 3.6, "freeGb": 197.8, "running": 3, "waiting": 1})
    );
    assert_eq!(
        (&hosts[2]["running"], &hosts[2]["needsYou"]),
        (&json!(1), &json!(1))
    );
    assert_eq!(value(&result)["compact"], true);
}

/// What is not known is never shown as fine: old numbers are marked, and an unreported level or count says so.
#[test]
fn old_and_missing_numbers_are_marked() {
    let mut gone = live(1);
    gone["reachability"] = json!("unreachable");
    gone["lastKnown"] = json!(true);
    gone.as_object_mut().unwrap().remove("pressure");
    let mut old = live(2);
    old.as_object_mut().unwrap().remove("pressure");
    old["drainState"] = json!("cordoned");
    old["compatibility"] = json!("incompatible");
    let metrics = old["metrics"].as_object_mut().unwrap();
    metrics.remove("admission");
    metrics.remove("threads");
    let never = json!({"host": "n", "reachability": "unreachable", "message": "no answer"});
    let mut result = answer(vec![gone, old, never]);
    compact_answer(&mut result);
    let hosts = &value(&result)["hosts"];
    assert_eq!(hosts[0]["lastKnown"], true);
    assert_eq!(hosts[0]["pressure"], "unknown");
    assert_eq!(hosts[1]["pressure"], "unknown");
    assert_eq!(hosts[1]["drain"], "cordoned");
    assert_eq!(hosts[1]["compatibility"], "incompatible");
    assert_eq!(hosts[1]["countsUnknown"], true);
    assert_eq!(
        hosts[2],
        json!({"host": "n", "reachability": "unreachable", "pressure": "unknown", "countsUnknown": true})
    );
}

#[test]
fn placement_keeps_its_pick_and_errors_pass_through() {
    let eligible: Vec<Value> = (0..9)
        .map(|i| json!({"rank": i + 1, "host": id(i)}))
        .collect();
    let mut result = SurfaceResult::ok(json!({
        "hosts": [live(1)],
        "placement": {"recommended": id(1), "eligible": eligible, "skipped": [{"host": id(9), "reasons": ["cordoned"]}]},
    }));
    compact_answer(&mut result);
    let placement = &value(&result)["placement"];
    assert_eq!(placement["recommended"], id(1));
    assert_eq!(placement["eligible"].as_array().unwrap().len(), 5);
    assert_eq!(
        (&placement["eligibleTotal"], &placement["skippedTotal"]),
        (&json!(9), &json!(1))
    );

    let refused = || {
        SurfaceResult::err(
            crate::api::ErrorCode::NotFound,
            "machine_not_found",
            "none",
            false,
        )
    };
    let mut error = refused();
    compact_answer(&mut error);
    assert_eq!(
        serde_json::to_value(error).unwrap(),
        serde_json::to_value(refused()).unwrap()
    );
}

/// A compact answer over a tight cap is cut like a full one: every host stays, an idle host does not turn into
/// one with unknown counts, and an overloaded one keeps its level while there is room.
#[test]
fn a_compact_answer_over_the_cap_is_cut_without_losing_meaning() {
    let mut hosts: Vec<Value> = (0..60).map(live).collect();
    hosts[4]["compatibility"] = json!("incompatible");
    hosts[8]["compatibility"] = json!("compatible");
    let mut result = answer(hosts);
    compact_answer(&mut result);
    assert!(size(&result) > ANTIGRAVITY_MCP_RESULT_MAX_BYTES);
    compact_host_status(&mut result, ANTIGRAVITY_MCP_RESULT_MAX_BYTES);
    assert!(size(&result) <= ANTIGRAVITY_MCP_RESULT_MAX_BYTES);
    let hosts = value(&result)["hosts"].as_array().unwrap();
    assert_eq!(hosts.len(), 60);
    assert!(
        hosts.iter().all(|h| h.get("countsUnknown").is_none()),
        "{hosts:?}"
    );
    assert_eq!(hosts[0]["name"], "cc-00");
    assert_eq!(hosts[3]["pressure"], "critical", "{}", hosts[3]);
    assert_eq!(hosts[3]["running"], 3);
    assert_eq!(hosts[4]["compatibility"], "incompatible", "{}", hosts[4]);
    assert!(hosts[8].get("compatibility").is_none(), "{}", hosts[8]);
}
