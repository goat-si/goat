use super::rollups::{GroupRollups, SeenGroup};
use super::wire::{
    GroupPageFilter, GroupRollupsFrame, INITIAL_CARD_BUDGET, PagingSupport, group_page_request,
    initial_page_request, mark_group_read_request,
};
use serde_json::{Value, json};

fn frame(value: Value) -> GroupRollupsFrame {
    serde_json::from_value(value).expect("group_rollups frame")
}

fn row(key: &str, total: u64, latest_seq: u64) -> Value {
    json!({"groupKey": key, "kind": "thread", "ownerThreadId": key, "total": total, "running": 13, "needsYou": 1,
        "failedUnread": 2, "unread": 42, "latestActivityAt": "2026-12-24T14:00:00Z", "latestSeq": latest_seq})
}

fn rollups(
    node: Option<&str>,
    epoch: &str,
    seq: u64,
    reset: bool,
    rows: Vec<Value>,
) -> GroupRollupsFrame {
    let mut value = json!({"type": "group_rollups", "subId": "c", "epoch": epoch, "seq": seq, "rows": rows,
        "totals": {"total": 9, "running": 1, "needsYou": 0, "failedUnread": 0, "unread": 0}, "groupCount": 1});
    if let Some(node) = node {
        value["nodeId"] = json!(node);
    }
    if reset {
        value["reset"] = json!(true);
    }
    frame(value)
}

#[test]
fn the_first_request_uses_only_what_the_host_announced() {
    let page = |caps: &[&str]| initial_page_request(PagingSupport::from_capabilities(caps));
    assert_eq!(page(&[]), json!({"kind": "initial", "sort": "settled"}));
    assert_eq!(
        page(&["launch_pages/1"]),
        json!({"kind": "initial", "sort": "settled", "launchChildren": true})
    );
    assert_eq!(
        page(&["launch_pages/2", "launch_pages/1"]),
        json!({"kind": "initial", "sort": "settled", "launchChildren": true, "crossMachineLaunchChildren": true})
    );
    assert_eq!(
        page(&["launch_pages/1", "launch_pages/2", "zero_idle_bootstrap/1"]),
        json!({"kind": "initial", "zeroIdleChildren": true, "initialBudget": 35})
    );
    assert_eq!(INITIAL_CARD_BUDGET, 35);
}

#[test]
fn a_group_page_asks_for_25_threads_and_names_only_a_linked_machine() {
    assert_eq!(
        group_page_request("g", None, GroupPageFilter::Completed, None),
        json!({"kind": "group", "groupKey": "g", "filter": "completed", "limit": 25, "before": null})
    );
    assert_eq!(
        group_page_request("g", Some("node-b"), GroupPageFilter::Active, Some("c1")),
        json!({"kind": "group", "groupKey": "g", "nodeId": "node-b", "filter": "active", "limit": 25, "before": "c1"})
    );
}

#[test]
fn rows_replace_each_other_per_machine_and_a_total_of_zero_removes_one() {
    let mut held = GroupRollups::new();
    held.apply(rollups(
        None,
        "e",
        1,
        true,
        vec![row("g", 1475, 8), row("h", 3, 5)],
    ));
    held.apply(rollups(Some("node-b"), "f", 1, true, vec![row("g", 7, 2)]));
    held.apply(rollups(
        None,
        "e",
        2,
        false,
        vec![row("g", 1476, 9), row("h", 0, 6)],
    ));
    let total = |node: Option<&str>, key: &str| held.row(node, key).map(|r| r.total);
    assert_eq!(total(None, "g"), Some(1476));
    assert_eq!(total(None, "h"), None);
    assert_eq!(total(Some("node-b"), "g"), Some(7));
}

#[test]
fn a_reset_drops_the_rows_of_its_machine_only_and_an_older_frame_is_ignored() {
    let mut held = GroupRollups::new();
    held.apply(rollups(
        None,
        "e",
        5,
        true,
        vec![row("g", 10, 8), row("h", 3, 5)],
    ));
    held.apply(rollups(Some("node-b"), "f", 1, true, vec![row("g", 7, 2)]));
    assert!(!held.apply(rollups(None, "e", 4, false, vec![row("g", 1, 1)])));
    assert_eq!(held.row(None, "g").map(|r| r.total), Some(10));
    assert!(held.apply(rollups(None, "e2", 1, true, vec![row("g", 11, 1)])));
    assert_eq!(held.row(None, "g").map(|r| r.total), Some(11));
    assert!(held.row(None, "h").is_none());
    assert!(held.row(Some("node-b"), "g").is_some());
    held.clear_machine(Some("node-b"));
    assert!(held.row(Some("node-b"), "g").is_none());
}

#[test]
fn a_change_from_another_epoch_waits_for_the_reset() {
    let mut held = GroupRollups::new();
    held.apply(rollups(None, "e", 5, true, vec![row("g", 10, 8)]));
    assert!(!held.apply(rollups(None, "other", 6, false, vec![row("g", 1, 1)])));
    assert_eq!(held.row(None, "g").map(|r| r.total), Some(10));
}

#[test]
fn unknown_and_old_counts_can_be_told_from_an_empty_machine() {
    let mut held = GroupRollups::new();
    assert!(!held.is_known(None));
    let mut offline = rollups(None, "e", 1, true, vec![]);
    offline.stale = true;
    held.apply(offline);
    assert!(held.is_known(None));
    assert!(held.is_stale(None));
}

#[test]
fn reading_a_group_sends_the_row_the_person_saw_even_when_it_changed_since() {
    let mut held = GroupRollups::new();
    held.apply(rollups(
        Some("node-b"),
        "e",
        1,
        true,
        vec![row("g", 10, 812)],
    ));
    let seen = held.seen(Some("node-b"), "g").expect("row on screen");
    held.apply(rollups(
        Some("node-b"),
        "e",
        2,
        false,
        vec![row("g", 11, 900)],
    ));
    assert_eq!(
        seen,
        SeenGroup {
            node_id: Some("node-b".into()),
            group_key: "g".into(),
            until_seq: 812,
            epoch: "e".into()
        }
    );
    assert_eq!(
        mark_group_read_request(&seen, Some("B")),
        json!({"groupKey": "g", "untilSeq": 812, "epoch": "e", "machine": {"nodeId": "node-b", "name": "B"}})
    );
    let local = SeenGroup {
        node_id: None,
        ..seen
    };
    assert_eq!(
        mark_group_read_request(&local, None),
        json!({"groupKey": "g", "untilSeq": 812, "epoch": "e"})
    );
}

#[test]
fn a_kind_and_fields_from_a_newer_host_do_not_break_the_frame() {
    let mut newer = row("g", 4, 1);
    newer["kind"] = json!("team");
    newer["color"] = json!("none");
    let mut held = GroupRollups::new();
    assert!(held.apply(rollups(None, "e", 1, true, vec![newer])));
    assert_eq!(held.row(None, "g").map(|r| r.total), Some(4));
}

#[test]
fn the_host_and_the_phone_agree_on_every_frame_of_thread_groups() {
    use goat2_contracts::{ClientFrame, HostFrame};
    // what the host writes, the phone reads
    let host: HostFrame = serde_json::from_str(include_str!(
        "../../../../goat2-contracts/tests/fixtures/host_frame/group_rollups.json"
    ))
    .expect("a host frame");
    let mut held = GroupRollups::new();
    assert!(held.apply(frame(serde_json::to_value(host).expect("json"))));
    let node = Some("machine-2");
    assert!(held.is_stale(node));
    let row = held.row(node, "thread:t").expect("the thread's group");
    assert_eq!(
        (
            row.total,
            row.running,
            row.needs_you,
            row.unread,
            row.latest_seq
        ),
        (25, 1, 1, 4, 812)
    );
    let seen = held.seen(node, "thread:t").expect("row on screen");

    // what the phone writes, the host reads
    let zero_idle =
        PagingSupport::from_capabilities(&[goat2_contracts::ZERO_IDLE_BOOTSTRAP_CAPABILITY]);
    assert_eq!(zero_idle, PagingSupport::ZeroIdle);
    for page in [
        initial_page_request(zero_idle),
        group_page_request("thread:t", None, GroupPageFilter::All, None),
        group_page_request("thread:t", node, GroupPageFilter::Active, Some("c1")),
        group_page_request("thread:t", node, GroupPageFilter::Completed, None),
    ] {
        let sent = json!({"type": "subscribe_cards", "subId": "c", "after": null, "includeRemote": true,
            "projectPage": page});
        let read: ClientFrame = serde_json::from_value(sent.clone()).expect("the host reads it");
        assert_eq!(
            serde_json::to_value(read).expect("json")["projectPage"],
            sent["projectPage"]
        );
    }
    let mut read = mark_group_read_request(&seen, Some("B"));
    read["type"] = json!("mark_group_read");
    read["reqId"] = json!("r");
    read["clientRequestId"] = json!("k");
    let back: ClientFrame = serde_json::from_value(read.clone()).expect("the host reads it");
    assert_eq!(serde_json::to_value(back).expect("json"), read);
}
