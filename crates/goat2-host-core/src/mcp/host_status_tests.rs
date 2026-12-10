use super::*;

#[tokio::test]
async fn local_status_uses_cached_metrics_before_machine_identity_is_ready() {
    use std::sync::Arc;
    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn crate::store::ThreadStore> =
        Arc::new(crate::store::LaneAStore::open(dir.path()).unwrap().0);
    let opts = crate::core::HostOptions::new(
        dir.path().to_owned(),
        1,
        "ui-token".into(),
        dir.path().display().to_string(),
    );
    let host = Host::open(
        opts,
        store,
        Arc::new(crate::engine::fake::FakeEngine::new(
            crate::engine::fake::FakeScript::default(),
        )),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.pressure_reading(&crate::pressure::Sample {
        cpu_utilization: Some(0.25),
        memory_available_bytes: Some(75),
        memory_total_bytes: Some(100),
        ..Default::default()
    });
    let status = build_local_status(&host).await;
    let sample = status.sample.expect("cached metrics");
    assert_eq!(sample.cpu_percent, 25);
    assert_eq!(sample.memory_used_bytes, 25);
}

/// heavySlots is the scheduler's live heavy work: running runs, runs parked on a child wait and workspace
/// preparations, back to 0 when they end.
#[tokio::test]
async fn local_heavy_slots_count_runs_parked_runs_and_preparations() {
    use crate::core::sched::Priority;
    use std::sync::Arc;
    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn crate::store::ThreadStore> =
        Arc::new(crate::store::LaneAStore::open(dir.path()).unwrap().0);
    let opts = crate::core::HostOptions::new(
        dir.path().to_owned(),
        1,
        "ui-token".into(),
        dir.path().display().to_string(),
    );
    let host = Host::open(
        opts,
        store,
        Arc::new(crate::engine::fake::FakeEngine::new(
            crate::engine::fake::FakeScript::default(),
        )),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.pressure_reading(&crate::pressure::Sample {
        cpu_utilization: Some(0.25),
        memory_available_bytes: Some(75),
        memory_total_bytes: Some(100),
        ..Default::default()
    });
    let heavy = |status: PeerHostStatus| {
        let sample = status.sample.expect("sample");
        (sample.admission.running, sample.heavy_slots)
    };
    assert_eq!(heavy(build_local_status(&host).await), (0, 0));

    let running = host
        .inner
        .sched
        .acquire(Priority::Human)
        .await
        .expect("run slot");
    let waiting_on_child = host
        .inner
        .sched
        .acquire(Priority::Human)
        .await
        .expect("run slot");
    let parked = waiting_on_child.slot().park();
    let preparing = host.scheduler().preparation_activity();
    // One running run; the parked run and the preparation still hold heavy slots.
    assert_eq!(heavy(build_local_status(&host).await), (1, 3));

    drop(preparing);
    drop(waiting_on_child);
    drop(running);
    drop(parked);
    assert_eq!(heavy(build_local_status(&host).await), (0, 0));
    host.shutdown().await;
}

fn members(n: usize) -> Vec<Member> {
    (0..n)
        .map(|i| {
            (
                format!("pen-{i:03}"),
                format!("m{i:03}"),
                format!("Worker {i:03}"),
            )
        })
        .collect()
}

/// m090..m099 run or wait on work, m050 was never seen, m000..m039 are idle but the placement ranker skips them
/// (offline, drained, critical pressure, no such provider), the rest are idle and eligible, ranked by number.
fn known(device: &str) -> Option<KnownMember> {
    let n: usize = device[1..].parse().unwrap();
    match n {
        50 => None,
        90.. => Some(KnownMember {
            load: 3,
            placement_rank: Some(n),
        }),
        0..40 => Some(KnownMember {
            load: 0,
            placement_rank: None,
        }),
        _ => Some(KnownMember {
            load: 0,
            placement_rank: Some(n),
        }),
    }
}

fn devices(list: &[Member]) -> Vec<String> {
    list.iter().map(|m| m.1.clone()).collect()
}

/// Fleet of 100 (owner 2026-12-05, docs/lanes/goat2_fleet_scale_100.md H10): the fan-out queried the first 32 by
/// node-id order and dropped the other 68. Now the busy machines are queried first (for placement, the ones the
/// placement ranker finds eligible on their last known status, in its order), and every other member is listed.
#[test]
fn a_fleet_of_100_queries_busy_machines_first_and_lists_the_rest() {
    let (queried, listed) = fanout_plan(members(100), known, false, MAX_FANOUT_REMOTES);
    assert_eq!(queried.len(), 32);
    assert_eq!(listed.len(), 68);
    let q = devices(&queried);
    for i in 90..100 {
        assert!(
            q.contains(&format!("m{i:03}")),
            "busy m{i:03} queried: {q:?}"
        );
    }

    let (queried, listed) = fanout_plan(members(100), known, true, MAX_FANOUT_REMOTES);
    let q = devices(&queried);
    assert_eq!(
        q.first().map(String::as_str),
        Some("m040"),
        "ranker order: {q:?}"
    );
    assert!(
        q.iter()
            .all(|d| known(d).and_then(|k| k.placement_rank).is_some()),
        "placement asks machines the ranker would pick, never the 40 it skips: {q:?}"
    );
    assert_eq!(listed.len(), 68);
    assert!(devices(&listed).contains(&"m000".to_owned()));
}

/// Review r2: 32 idle machines the ranker skips (critical pressure) must not take every live slot from a healthy
/// machine with some load.
#[test]
fn placement_never_fills_the_live_slots_with_machines_the_ranker_skips() {
    let known = |device: &str| {
        let n: usize = device[1..].parse().unwrap();
        Some(if n == 99 {
            KnownMember {
                load: 1,
                placement_rank: Some(1),
            }
        } else {
            KnownMember {
                load: 0,
                placement_rank: None,
            }
        })
    };
    let (queried, _) = fanout_plan(members(100), known, true, MAX_FANOUT_REMOTES);
    assert_eq!(queried[0].1, "m099");
}

/// A listed (not queried) member never shows up in the placement ranking, neither eligible nor skipped.
#[test]
fn placement_ranks_only_queried_members() {
    let listed = listed_entry("m077", "Worker 077", None);
    let response =
        build_response_with_truncation(vec![listed], Some(&HostStatusPlacementArgs::default()), 1);
    let SurfaceResult::Ok { value, .. } = response else {
        panic!("host.status answers ok");
    };
    assert_eq!(value["hosts"].as_array().unwrap().len(), 1);
    assert!(
        value["placement"]["eligible"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        value["placement"]["skipped"].as_array().unwrap().is_empty(),
        "{value}"
    );
}

#[test]
fn a_listed_member_names_itself_and_says_it_was_not_queried() {
    let entry = listed_entry("m077", "Worker 077", None);
    assert_eq!(entry.json["reachability"], "not_queried");
    assert_eq!(entry.json["machine"]["name"], "Worker 077");
    assert_eq!(entry.json["lastKnown"], false);
    assert!(!entry.candidate.reachable);
    let response = build_response_with_truncation(vec![entry], None, 1);
    let SurfaceResult::Ok { value, .. } = response else {
        panic!("host.status answers ok");
    };
    assert_eq!(value["hosts"][0]["host"], "m077");
    assert_eq!(value["notQueriedHosts"], 1);
    assert!(value.get("truncated").is_none());
}

/// A live answer for ranking tests: reachable, compatible, with the given work, needs-you count and headroom.
fn live(
    host: Option<&str>,
    running: u32,
    attention: u32,
    load: f64,
    disk_gb: u64,
) -> EvaluatedEntry {
    let mut entry = unsupported_entry(host.unwrap_or("local"), "compatible", "");
    entry.json = json!({ "host": host, "reachability": "reachable" });
    entry.candidate.host_key = host.map(str::to_owned);
    entry.candidate.reachable = true;
    entry.candidate.compatible = true;
    entry.candidate.running = running;
    entry.candidate.load_per_core = Some(load);
    entry.candidate.disk_available_bytes = Some(disk_gb * 1_000_000_000);
    entry.candidate.platform_os = Some("linux".into());
    entry.attention = attention;
    entry
}

fn answer_order(response: &SurfaceResult) -> Vec<String> {
    let SurfaceResult::Ok { value, .. } = response else {
        panic!("host.status answers ok");
    };
    value["hosts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["host"].as_str().unwrap_or("local").to_owned())
        .collect()
}

/// A fleet of 100 in node-id order, with every machine that matters at the tail: m000..m009 unreachable,
/// m010..m038 live and idle, m039 live and idle with the most headroom, m040..m089 listed from last known status
/// (m086 with work), m090 live with a person waiting, m091..m095 live and idle, m096..m099 live and running.
fn fleet_of_100_in_node_id_order() -> Vec<EvaluatedEntry> {
    let mut entries = vec![live(None, 1, 0, 0.3, 500)];
    for i in 0..100 {
        let host = format!("m{i:03}");
        let entry = match i {
            0..10 => unreachable_entry(&host, None, "unreachable"),
            10..39 => live(Some(&host), 0, 0, 0.5, 100 + i),
            39 => live(Some(&host), 0, 0, 0.05, 900),
            40..90 => {
                let mut listed = listed_entry(&host, &format!("Worker {i:03}"), None);
                if i == 86 {
                    listed.json["running"] = json!(2);
                }
                listed
            }
            90 => live(Some(&host), 0, 1, 0.5, 100),
            _ => live(Some(&host), i.saturating_sub(95).min(4) as u32, 0, 0.5, 100),
        };
        entries.push(entry);
    }
    entries
}

/// H10 (R4-FLEET-H10): the answer listed hosts in the order the fan-out planned them, so an unreachable machine
/// could sit above one with work and the byte budget at the MCP edge spent its detail on idle machines. Now the
/// local host comes first, then the machines with work or a person waiting (most first), then the idle machine with
/// the most headroom, then the other idle ones, the unreachable ones and last the listed ones (work first).
#[test]
fn a_fleet_of_100_answers_with_working_and_free_machines_first() {
    let response = build_response_with_truncation(fleet_of_100_in_node_id_order(), None, 50);
    let order = answer_order(&response);
    assert_eq!(order.len(), 101);
    assert_eq!(
        &order[..7],
        &["local", "m099", "m098", "m097", "m090", "m096", "m039"],
        "{order:?}"
    );
    // m091..m095 have no running threads in this fixture (only m096..m099 run, m090 waits on a person).
    let idle_start = order.iter().position(|h| h == "m091").unwrap();
    assert!(idle_start > 6);
    let first_unreachable = order.iter().position(|h| h == "m000").unwrap();
    let first_listed = order.iter().position(|h| h == "m086").unwrap();
    assert!(
        order[7..first_unreachable]
            .iter()
            .all(|h| !matches!(&h[1..].parse::<u32>().unwrap(), 0..10 | 40..90))
    );
    assert!(first_unreachable < first_listed);
    assert_eq!(
        order[first_listed + 1],
        "m040",
        "listed with work first, then by id"
    );
    assert_eq!(order.last().map(String::as_str), Some("m089"));
}

/// With placement the eligible hosts follow the local host in the ranker's order, its recommendation first.
#[test]
fn with_placement_the_recommendation_follows_the_local_host() {
    let response = build_response_with_truncation(
        fleet_of_100_in_node_id_order(),
        Some(&HostStatusPlacementArgs::default()),
        50,
    );
    let SurfaceResult::Ok { value, .. } = &response else {
        panic!();
    };
    let order = answer_order(&response);
    let eligible: Vec<String> = value["placement"]["eligible"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["host"].as_str().unwrap_or("local").to_owned())
        .collect();
    assert!(eligible.len() > 1);
    let recommended = value["placement"]["recommended"]
        .as_str()
        .unwrap_or("local");
    assert_eq!(recommended, eligible[0]);
    // The local host stays first (also when the ranker ranks it); the remote eligible hosts follow in its order.
    let remote: Vec<&String> = eligible.iter().filter(|h| *h != "local").collect();
    assert_eq!(order[0], "local");
    let next: Vec<&String> = order[1..1 + remote.len()].iter().collect();
    assert_eq!(next, remote, "{order:?}");
}

/// The environment.usage fleet rollup asks 32 machines live: the ones doing work, not the first 32 by node id.
#[test]
fn usage_fan_out_orders_members_by_last_known_work() {
    let mut list = members(100);
    order_members_by_work(&mut list, |_| None);
    assert_eq!(list[0].1, "m000", "no known work keeps device-id order");
    let mut list = members(100);
    let busy = |device: &str| -> Option<PeerHostStatus> {
        let n: u32 = device[1..].parse().unwrap();
        (n >= 90).then(|| {
            let mut status: PeerHostStatus = serde_json::from_value(json!({
                "machine": {"nodeId": device, "name": device},
                "serverVersion": "x", "protocolVersion": 1, "minProtocolVersion": 1, "capabilities": [],
                "platform": "linux", "arch": "x86_64", "collectedAt": "2026-12-08T00:00:00Z",
                "threads": {"running": 0, "waiting": 0, "queued": 0, "subagentsRunning": 0},
                "providers": []
            }))
            .expect("peer status");
            status.threads.running = n - 89;
            status
        })
    };
    order_members_by_work(&mut list, busy);
    let first: Vec<&str> = list.iter().take(10).map(|m| m.1.as_str()).collect();
    assert_eq!(
        first,
        [
            "m099", "m098", "m097", "m096", "m095", "m094", "m093", "m092", "m091", "m090"
        ]
    );
    assert_eq!(list[10].1, "m000");
}

/// Review r1 (P2): a member whose only work is a person waiting outranks idle ones in the usage fan-out order.
#[test]
fn a_member_waiting_on_a_person_counts_as_work() {
    let status = |waiting: u32| -> PeerHostStatus {
        let mut status: PeerHostStatus = serde_json::from_value(json!({
            "machine": {"nodeId": "x", "name": "x"},
            "serverVersion": "x", "protocolVersion": 1, "minProtocolVersion": 1, "capabilities": [],
            "platform": "linux", "arch": "x86_64", "collectedAt": "2026-12-08T00:00:00Z",
            "threads": {"running": 0, "waiting": 0, "queued": 0, "subagentsRunning": 0},
            "providers": []
        }))
        .expect("peer status");
        status.threads.waiting = waiting;
        status
    };
    let mut list = members(40);
    order_members_by_work(&mut list, |device| {
        Some(status(u32::from(device == "m039")))
    });
    assert_eq!(list[0].1, "m039");
    let listed = listed_entry("m039", "Worker 039", Some(&status(2)));
    assert_eq!(listed.json["needsYou"], 2);
    // Review r2 (P2): without admission counts, waiting keeps its old meaning (needs you) for existing readers.
    assert_eq!(listed.json["waiting"], 2);
}
