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
