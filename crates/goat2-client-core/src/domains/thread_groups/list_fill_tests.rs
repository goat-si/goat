use super::list_fill::{FILL_LIMIT, FillGroup, FillGroupId, FillPlanner, FillRead, FillState};
use super::wire::fill_page_request;
use serde_json::json;

fn id(node: Option<&str>, key: &str) -> FillGroupId {
    FillGroupId {
        host_id: "h".into(),
        node_id: node.map(str::to_owned),
        group_key: key.into(),
    }
}

fn group(key: &str, total: u64, activity: i64) -> FillGroup {
    FillGroup {
        id: id(None, key),
        machine_id: "h".into(),
        total,
        latest_activity_ms: Some(activity),
        is_owner_missing: false,
        is_stale: false,
    }
}

fn planner(groups: Vec<FillGroup>) -> FillPlanner {
    let mut planner = FillPlanner::new();
    planner.set_groups(groups, true);
    planner
}

fn keys(reads: &[FillRead]) -> Vec<&str> {
    reads.iter().map(|r| r.id.group_key.as_str()).collect()
}

fn ids(from: usize, count: usize) -> Vec<String> {
    (from..from + count).map(|n| format!("t{n}")).collect()
}

/// A host that answers every read, newest first, with 100 threads at most. Returns the threads per group it sent.
fn answer(planner: &mut FillPlanner, read: &FillRead, total: usize) {
    let from: usize = read
        .before
        .as_deref()
        .map_or(0, |b| b.parse().expect("cursor"));
    let count = (total - from).min(100);
    let next = (from + count < total).then(|| (from + count).to_string());
    let threads = (from..from + count)
        .map(|n| format!("{}-{n}", read.id.group_key))
        .collect();
    planner.finish_read(
        read.token,
        threads,
        next,
        Some(1_000 - (from + count) as i64),
    );
}

#[test]
fn every_group_is_read_to_its_end_three_at_a_time_newest_first() {
    let mut planner = planner(vec![
        group("a", 40, 1),
        group("b", 250, 4),
        group("c", 3, 3),
        group("d", 1, 2),
    ]);
    assert!(!planner.status().is_complete);
    assert!(planner.status().is_loading);
    let first = planner.next_reads();
    assert_eq!(keys(&first), ["b", "c", "d"]);
    assert!(planner.next_reads().is_empty());
    let totals = |key: &str| match key {
        "a" => 40,
        "b" => 250,
        "c" => 3,
        _ => 1,
    };
    let mut open = first;
    let mut pages = 0;
    while !open.is_empty() {
        for read in std::mem::take(&mut open) {
            pages += 1;
            answer(&mut planner, &read, totals(&read.id.group_key));
        }
        open = planner.next_reads();
    }
    assert_eq!(pages, 6);
    let status = planner.status();
    assert!(status.is_complete && !status.is_loading && !status.can_load_more);
}

#[test]
fn the_request_names_the_machine_the_cursor_and_the_largest_page() {
    let mut remote = group("project:p", 120, 1);
    remote.id.node_id = Some("b".into());
    let mut planner = planner(vec![remote]);
    let read = planner.next_reads().remove(0);
    let page = json!({"kind": "group", "groupKey": "project:p", "nodeId": "b", "filter": "all", "limit": 100, "before": null});
    assert_eq!(fill_page_request(&read), page);
    assert_eq!(
        planner.finish_read(read.token, ids(0, 100), Some("c1".into()), Some(5)),
        None
    );
    let read = planner.next_reads().remove(0);
    assert_eq!(fill_page_request(&read)["before"], "c1");
    let filled = planner
        .finish_read(read.token, ids(100, 20), None, Some(1))
        .expect("the last page");
    assert_eq!(filled.id, id(Some("b"), "project:p"));
    assert_eq!(filled.thread_ids, ids(0, 120));
}

#[test]
fn threads_without_a_launcher_come_last_and_a_group_of_unknown_age_first() {
    let mut orphans = group("orphans", 2, 99);
    orphans.is_owner_missing = true;
    let mut unknown = group("unknown", 2, 0);
    unknown.latest_activity_ms = None;
    let mut planner = planner(vec![orphans, group("a", 2, 1), unknown]);
    assert_eq!(keys(&planner.next_reads()), ["unknown", "a", "orphans"]);
}

#[test]
fn totals_too_large_to_add_up_keep_the_limit() {
    let mut orphans = group("orphans", 5, 99);
    orphans.is_owner_missing = true;
    let mut planner = planner(vec![
        group("a", u64::MAX, 2),
        group("b", u64::MAX, 1),
        orphans,
    ]);
    // The other groups still need more than the limit, so the threads without a launcher wait.
    assert_eq!(keys(&planner.next_reads()), ["a", "b"]);
    assert!(planner.status().is_loading);
}

#[test]
fn a_long_list_stops_at_the_limit_and_goes_on_when_asked() {
    let totals = |key: &str| if key == "a" { 450 } else { 250 };
    let mut planner = planner(vec![group("a", 450, 1_000), group("b", 250, 900)]);
    let mut read_to = std::collections::HashMap::new();
    let mut run = |planner: &mut FillPlanner| {
        let mut pages = 0;
        loop {
            let open = planner.next_reads();
            if open.is_empty() {
                break pages;
            }
            for read in open {
                pages += 1;
                *read_to.entry(read.id.group_key.clone()).or_insert(0) += 100;
                answer(planner, &read, totals(&read.id.group_key));
            }
        }
    };
    assert_eq!(run(&mut planner) * 100, FILL_LIMIT);
    let status = planner.status();
    assert!(!status.is_complete && !status.is_loading && status.can_load_more);
    // one page each time: of the group with the newest unread threads, or of the project that is opened
    planner.load_more(&[]);
    assert!(planner.status().is_loading);
    assert_eq!(run(&mut planner), 1);
    planner.load_more(&[id(None, "a")]);
    assert_eq!(run(&mut planner), 1);
    assert!(!planner.status().is_complete);
    for _ in 0..5 {
        planner.load_more(&[]);
        run(&mut planner);
    }
    let status = planner.status();
    assert!(status.is_complete && !status.can_load_more);
}

#[test]
fn a_failed_page_waits_for_retry_and_goes_on_where_it_stopped() {
    let mut planner = planner(vec![group("a", 150, 2), group("b", 1, 1)]);
    let reads = planner.next_reads();
    planner.finish_read(reads[0].token, ids(0, 100), Some("c1".into()), Some(1));
    planner.finish_read(reads[1].token, ids(200, 1), None, Some(1));
    let read = planner.next_reads().remove(0);
    planner.fail_read(read.token);
    assert!(planner.next_reads().is_empty());
    let status = planner.status();
    assert!(
        status.has_failed && !status.is_complete && !status.is_loading && !status.can_load_more
    );
    planner.retry();
    let again = planner.next_reads().remove(0);
    assert_eq!(again.before.as_deref(), Some("c1"));
    assert!(
        planner
            .finish_read(again.token, ids(100, 50), None, Some(1))
            .is_some()
    );
    assert!(planner.status().is_complete);
}

#[test]
fn a_cursor_that_does_not_move_is_a_failure() {
    let mut planner = planner(vec![group("a", 300, 2)]);
    let read = planner.next_reads().remove(0);
    planner.finish_read(read.token, ids(0, 100), Some("c1".into()), Some(1));
    let read = planner.next_reads().remove(0);
    planner.finish_read(read.token, ids(100, 100), Some("c1".into()), Some(1));
    assert!(planner.status().has_failed);
    planner.retry();
    let read = planner.next_reads().remove(0);
    planner.finish_read(read.token, vec![], Some("c2".into()), None);
    assert!(planner.status().has_failed);
}

#[test]
fn a_new_connection_reads_everything_again_and_drops_answers_of_the_old_one() {
    let mut other = group("a", 1, 5);
    other.id.host_id = "h2".into();
    other.machine_id = "h2".into();
    let mut planner = planner(vec![group("a", 1, 1), group("b", 1, 2), other]);
    let reads = planner.next_reads();
    for read in &reads[..2] {
        answer(&mut planner, read, 1);
    }
    planner.restart_host("h");
    assert_eq!(
        planner.finish_read(reads[2].token, ids(0, 1), None, None),
        None
    );
    let again = planner.next_reads();
    assert_eq!(keys(&again), ["b", "a"]);
    assert!(again.iter().all(|r| r.id.host_id == "h"));
}

#[test]
fn a_reset_of_one_machine_reads_only_its_groups_again() {
    let mut remote = group("a", 1, 5);
    remote.id.node_id = Some("b".into());
    remote.machine_id = "b".into();
    let mut planner = planner(vec![group("a", 1, 1), remote]);
    for read in planner.next_reads() {
        answer(&mut planner, &read, 1);
    }
    assert!(planner.status().is_complete);
    planner.restart_machine("h", Some("b"));
    let again = planner.next_reads();
    assert_eq!(again.len(), 1);
    assert_eq!(again[0].id, id(Some("b"), "a"));
}

#[test]
fn changed_rows_of_a_group_that_was_read_do_not_read_it_again_but_a_new_group_is_read() {
    let mut planner = planner(vec![group("a", 1, 1)]);
    for read in planner.next_reads() {
        answer(&mut planner, &read, 1);
    }
    planner.set_groups(vec![group("a", 2, 9), group("b", 1, 8)], true);
    assert_eq!(keys(&planner.next_reads()), ["b"]);
    planner.set_groups(vec![group("b", 1, 8)], true);
    assert_eq!(planner.groups().count(), 1);
}

#[test]
fn a_machine_that_is_offline_or_has_not_reported_keeps_the_number_inexact() {
    let mut offline = group("a", 1, 1);
    offline.is_stale = true;
    let mut planner = planner(vec![offline]);
    assert!(planner.next_reads().is_empty());
    let status = planner.status();
    assert!(!status.is_complete && !status.is_loading && !status.can_load_more);
    planner.set_groups(vec![group("a", 1, 1)], false);
    for read in planner.next_reads() {
        answer(&mut planner, &read, 1);
    }
    assert!(planner.groups().all(|(_, state)| state == FillState::Done));
    assert!(!planner.status().is_complete);
    planner.set_groups(vec![group("a", 1, 1)], true);
    assert!(planner.status().is_complete);
}

#[test]
fn a_machine_that_two_hosts_report_is_read_once() {
    let mut linked = group("a", 5, 9);
    linked.id = FillGroupId {
        host_id: "h2".into(),
        node_id: Some("h-node".into()),
        group_key: "a".into(),
    };
    let mut planner = planner(vec![group("a", 5, 9), linked]);
    let reads = planner.next_reads();
    assert_eq!(reads.len(), 1);
    assert_eq!(reads[0].id, id(None, "a"));
}

#[test]
fn a_list_without_threads_is_complete() {
    assert!(planner(vec![group("a", 0, 1)]).status().is_complete);
    assert!(!FillPlanner::new().status().is_complete);
}

fn orphans(total: u64) -> FillGroup {
    FillGroup {
        is_owner_missing: true,
        ..group("orphans", total, 9_999)
    }
}

/// Reads all that is read without asking. Returns how many threads were asked for per group.
fn run_to_rest(
    planner: &mut FillPlanner,
    totals: &[(&str, usize)],
) -> std::collections::BTreeMap<String, usize> {
    let mut read = std::collections::BTreeMap::new();
    loop {
        let open = planner.next_reads();
        if open.is_empty() {
            return read;
        }
        for page in open {
            let key = page.id.group_key.clone();
            let total = totals.iter().find(|(k, _)| *k == key).expect("group").1;
            let from: usize = page
                .before
                .as_deref()
                .map_or(0, |b| b.parse().expect("cursor"));
            *read.entry(key).or_insert(0) += (total - from).min(100);
            answer(planner, &page, total);
        }
    }
}

#[test]
fn threads_without_a_launcher_never_take_the_place_of_others_at_the_limit() {
    let mut planner = planner(vec![group("a", 450, 5), orphans(155)]);
    let read = run_to_rest(&mut planner, &[("a", 450), ("orphans", 155)]);
    assert_eq!(read, [("a".to_owned(), 450)].into());
    assert!(planner.status().can_load_more);
    planner.load_more(&[]);
    let read = run_to_rest(&mut planner, &[("orphans", 155)]);
    assert_eq!(read, [("orphans".to_owned(), 100)].into());
}

#[test]
fn a_coordinator_archived_while_connected_brings_its_threads() {
    let mut planner = planner(vec![group("a", 128, 5)]);
    run_to_rest(&mut planner, &[("a", 128)]);
    assert!(planner.status().is_complete);
    planner.set_groups(vec![group("a", 127, 5), orphans(155)], true);
    assert!(!planner.status().is_complete);
    let read = run_to_rest(&mut planner, &[("orphans", 155)]);
    assert_eq!(read, [("orphans".to_owned(), 155)].into());
    assert!(planner.status().is_complete);
}
