//! Shared vectors with desktop (`apps/web/src/sidebar/priorityRowsGolden.test.ts`) and both phones.

use std::collections::BTreeMap;

use goat2_client_wire::priority_rows::{PriorityRow, place_priority_rows};
use serde::Deserialize;

#[derive(Deserialize)]
struct Vectors {
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    steps: Vec<Step>,
}

#[derive(Deserialize)]
struct Step {
    #[serde(default)]
    released: Vec<String>,
    rows: Vec<PriorityRow>,
    shown: Vec<String>,
}

#[test]
fn priority_shows_the_same_rows_as_on_desktop() {
    let vectors: Vectors =
        serde_json::from_str(include_str!("fixtures/priority-rows.json")).expect("vectors");
    assert!(vectors.cases.len() >= 9);
    for case in vectors.cases {
        let mut holds: BTreeMap<String, bool> = BTreeMap::new();
        for (at, mut step) in case.steps.into_iter().enumerate() {
            holds.retain(|key, _| !step.released.contains(key));
            for row in &mut step.rows {
                row.held_settled = holds.get(&row.key).copied();
            }
            let shown: Vec<&PriorityRow> = place_priority_rows(&step.rows)
                .into_iter()
                .map(|(place, _)| &step.rows[place])
                .collect();
            holds = shown
                .iter()
                .map(|row| (row.key.clone(), row.is_settled))
                .collect();
            let keys: Vec<&String> = shown.iter().map(|row| &row.key).collect();
            assert_eq!(
                keys,
                step.shown.iter().collect::<Vec<_>>(),
                "{} {at}",
                case.name
            );
        }
    }
}
