use super::rollups::GroupRollups;
use super::wire::GroupRollupsFrame;
use serde_json::{Value, json};

fn row(key: &str, total: u64) -> Value {
    let (kind, id) = key.split_once(':').unwrap_or((key, ""));
    let mut row = json!({"groupKey": key, "kind": kind, "total": total, "running": 1, "needsYou": 2, "failedUnread": 0,
        "unread": 3, "latestActivityAt": "1970-01-01T00:00:01.5Z", "latestSeq": 4});
    match kind {
        "project" => row["projectId"] = json!(id),
        "bot" => row["botId"] = json!(id),
        "thread" => row["ownerThreadId"] = json!(id),
        _ => {}
    }
    row
}

fn frame(node: Option<&str>, reset: bool, groups: u64, keys: &[&str]) -> GroupRollupsFrame {
    let rows: Vec<Value> = keys.iter().map(|key| row(key, 9)).collect();
    let mut value =
        json!({"epoch": "e", "seq": 5, "reset": reset, "rows": rows, "groupCount": groups});
    if let Some(node) = node {
        value["nodeId"] = json!(node);
    }
    serde_json::from_value(value).expect("frame")
}

fn held(node: Option<&str>, groups: u64, keys: &[&str]) -> GroupRollups {
    let mut held = GroupRollups::new();
    assert!(held.apply(frame(node, true, groups, keys)));
    held
}

#[test]
fn a_time_that_is_missing_or_unreadable_is_not_known() {
    for time in [Value::Null, json!("yesterday")] {
        let mut value = row("project:p", 1);
        value["latestActivityAt"] = time;
        let row: super::RollupRow = serde_json::from_value(value).expect("row");
        assert_eq!(row.latest_activity_ms(), None);
    }
}

#[test]
fn machines_are_listed_once_they_reported() {
    let mut held = held(None, 1, &["other"]);
    assert!(held.apply(frame(Some("b"), true, 0, &[])));
    assert_eq!(held.machines().collect::<Vec<_>>(), [None, Some("b")]);
    assert!(held.has_all_top_level(Some("b")));
    assert!(!held.is_known(Some("c")));
    assert!(!held.has_all_top_level(Some("c")));
}

#[test]
fn every_group_that_was_counted_is_there() {
    for node in [None, Some("b")] {
        let mut held = held(node, 3, &["other", "project:p"]);
        assert!(!held.has_all_top_level(node));
        assert!(held.apply(frame(node, false, 3, &["project:q"])));
        assert!(held.has_all_top_level(node));
    }
}

#[test]
fn a_thread_group_after_the_top_level_rows_shows_that_none_of_them_was_cut_off() {
    for node in [None, Some("b")] {
        // the active threads' groups come first, so they show nothing
        assert!(!held(node, 900, &["thread:t", "project:p"]).has_all_top_level(node));
        assert!(!held(node, 900, &["thread:t"]).has_all_top_level(node));
        let mut held = held(node, 900, &["thread:t", "project:p", "thread:u"]);
        assert!(held.has_all_top_level(node));
        // later frames hold changes in any order
        assert!(held.apply(frame(node, false, 901, &["project:q"])));
        assert!(held.has_all_top_level(node));
        assert!(held.apply(frame(node, true, 900, &["project:p"])));
        assert!(!held.has_all_top_level(node));
    }
}

#[test]
fn a_change_does_not_show_that_the_first_rows_were_complete() {
    let mut held = held(None, 900, &["project:p"]);
    assert!(held.apply(frame(None, false, 900, &["project:q", "thread:t"])));
    assert!(!held.has_all_top_level(None));
}

#[test]
fn a_linked_machine_reports_only_the_5000_groups_that_changed_last() {
    let keys = ["project:p", "thread:t"];
    assert!(held(Some("b"), 5_000, &keys).has_all_top_level(Some("b")));
    assert!(!held(Some("b"), 5_001, &keys).has_all_top_level(Some("b")));
    assert!(held(None, 5_001, &keys).has_all_top_level(None));
}

#[test]
fn counts_that_miss_threads_can_miss_groups() {
    let mut partial = frame(Some("b"), true, 2, &["project:p", "thread:t"]);
    partial.omitted_count = 1;
    let mut held = GroupRollups::new();
    assert!(held.apply(partial));
    assert!(!held.has_all_top_level(Some("b")));
}

#[test]
fn a_cut_off_answer_can_have_all_top_level_groups_and_still_miss_others() {
    let held = held(None, 900, &["project:p", "thread:t"]);
    assert!(held.has_all_top_level(None));
    assert!(!held.has_every_group(None));
}
