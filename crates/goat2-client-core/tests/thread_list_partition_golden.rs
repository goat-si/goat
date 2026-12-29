//! Golden fixture tests for Thread List V2 partitioning, launch-fold grouping,
//! GOAT Bot visibility, and search ranking (`tests/fixtures/thread-list-partition.json`).

use std::collections::BTreeMap;

use goat2_client_core::composer_subagent::LaunchLift;
use goat2_client_core::domains::thread_groups::{
    BotRosterEntry, PartitionInput, PartitionListItem, PartitionShelfPreferences,
    PartitionThreadInput, partition_thread_list_v2,
};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoldenFixture {
    cases: Vec<GoldenCase>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoldenCase {
    name: String,
    now_ms: i64,
    #[serde(default)]
    search_query: String,
    #[serde(default = "default_true")]
    hides_goat_bot_threads: bool,
    #[serde(default)]
    bots_fold_expanded: bool,
    #[serde(default)]
    settled_shelf_expanded: bool,
    #[serde(default)]
    snoozed_shelf_expanded: bool,
    #[serde(default)]
    bots: Vec<BotRosterEntry>,
    threads: Vec<PartitionThreadInput>,
    expected: ExpectedLayout,
}

fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExpectedBotsFoldRow {
    thread_id: String,
    exact_bot_id: Option<String>,
    bot_name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExpectedLayout {
    row_order: Vec<String>,
    priority_thread_ids: Vec<String>,
    settled_count: u32,
    snoozed_count: u32,
    running_bot_thread_ids: Vec<String>,
    #[serde(default)]
    bots_fold_rows: Option<Vec<ExpectedBotsFoldRow>>,
    #[serde(default)]
    parent_by_child_id: Option<BTreeMap<String, String>>,
    #[serde(default)]
    lift_by_parent_id: Option<BTreeMap<String, LaunchLift>>,
}

#[test]
fn thread_list_partition_golden_vectors_match() {
    let fixture: GoldenFixture =
        serde_json::from_str(include_str!("fixtures/thread-list-partition.json"))
            .expect("valid golden fixture json");

    for case in fixture.cases {
        let input = PartitionInput {
            threads: case.threads,
            bots: case.bots,
            now_ms: case.now_ms,
            search_query: case.search_query,
            hides_goat_bot_threads: case.hides_goat_bot_threads,
            bots_fold_expanded: case.bots_fold_expanded,
            preferences: PartitionShelfPreferences {
                settled_shelf_expanded: case.settled_shelf_expanded,
                snoozed_shelf_expanded: case.snoozed_shelf_expanded,
                ..PartitionShelfPreferences::default()
            },
            ..PartitionInput::default()
        };

        let layout = partition_thread_list_v2(&input);
        let actual_rows: Vec<String> = layout
            .items
            .iter()
            .filter_map(|item| match item {
                PartitionListItem::Row(row) => Some(row.thread_id.clone()),
                _ => None,
            })
            .collect();

        assert_eq!(actual_rows, case.expected.row_order, "case {}", case.name);
        assert_eq!(
            layout.priority_thread_ids, case.expected.priority_thread_ids,
            "case {}",
            case.name
        );
        assert_eq!(
            layout.settled_count, case.expected.settled_count,
            "case {}",
            case.name
        );
        assert_eq!(
            layout.snoozed_count, case.expected.snoozed_count,
            "case {}",
            case.name
        );
        assert_eq!(
            layout.running_bot_thread_ids, case.expected.running_bot_thread_ids,
            "case {}",
            case.name
        );

        if let Some(expected_bots_rows) = case.expected.bots_fold_rows {
            let actual_bots_rows: Vec<_> = layout
                .items
                .iter()
                .filter_map(|item| match item {
                    PartitionListItem::BotsFoldRow(r) => Some((
                        r.thread_id.clone(),
                        r.exact_bot_id.clone(),
                        r.bot_name.clone(),
                    )),
                    _ => None,
                })
                .collect();
            let expected_tuples: Vec<_> = expected_bots_rows
                .into_iter()
                .map(|r| (r.thread_id, r.exact_bot_id, r.bot_name))
                .collect();
            assert_eq!(actual_bots_rows, expected_tuples, "case {}", case.name);
        }

        if let Some(expected_parents) = case.expected.parent_by_child_id {
            assert_eq!(
                layout.parent_by_child_id, expected_parents,
                "case {}",
                case.name
            );
        }
        if let Some(expected_lifts) = case.expected.lift_by_parent_id {
            assert_eq!(
                layout.lift_by_parent_id, expected_lifts,
                "case {}",
                case.name
            );
        }
    }
}
