//! Replays the shared Connect Apps cases (tests/fixtures/connect_apps_projection.json) through the Rust core.

use goat2_client_core::domains::connectors::project_connect_apps;
use goat2_contracts::ConnectorsSnapshot;
use serde_json::{Map, Value, json};

const FIXTURE: &str = include_str!("fixtures/connect_apps_projection.json");

fn fixture() -> Value {
    serde_json::from_str(FIXTURE).expect("fixture is JSON")
}

/// Adds the two lookups the cases use: the order of keys, and each item by its key.
fn with_lookups(mut projected: Value) -> Value {
    let items = projected["items"].as_array().expect("items").clone();
    let keys: Vec<Value> = items.iter().map(|item| item["key"].clone()).collect();
    let by_key: Map<String, Value> = items
        .into_iter()
        .map(|item| (item["key"].as_str().expect("key").to_owned(), item))
        .collect();
    projected["itemKeys"] = Value::Array(keys);
    projected["itemsByKey"] = Value::Object(by_key);
    projected
}

/// Objects match by the listed keys, everything else matches completely.
fn differences(path: &str, expected: &Value, actual: &Value, out: &mut Vec<String>) {
    match (expected, actual) {
        (Value::Object(want), Value::Object(got)) => {
            for (key, value) in want {
                match got.get(key) {
                    Some(found) => differences(&format!("{path}.{key}"), value, found, out),
                    None => out.push(format!("{path}.{key} is missing")),
                }
            }
        }
        (Value::Array(want), Value::Array(got)) if want.len() == got.len() => {
            for (index, (value, found)) in want.iter().zip(got).enumerate() {
                differences(&format!("{path}[{index}]"), value, found, out);
            }
        }
        _ if expected == actual => {}
        _ => out.push(format!(
            "{path}\n    expected {expected}\n    actual   {actual}"
        )),
    }
}

#[test]
fn every_shared_case_projects_as_recorded() {
    let fixture = fixture();
    let cases = fixture["cases"].as_array().expect("cases");
    assert!(!cases.is_empty());
    let mut failures = Vec::new();
    for case in cases {
        let name = case["name"].as_str().expect("name");
        let snapshot = match case["snapshot"].as_str() {
            Some(key) => {
                let found = &fixture["snapshots"][key];
                assert!(found.is_object(), "{name}: snapshot {key} exists");
                found.to_string()
            }
            None => String::new(),
        };
        let projected = project_connect_apps(&snapshot, &case["query"].to_string())
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        let actual = serde_json::to_value(projected).expect("projection serializes");
        if case["exact"] == json!(true) {
            if actual != case["expect"] {
                failures.push(format!(
                    "{name}
    expected {}
    actual   {actual}",
                    case["expect"]
                ));
            }
            continue;
        }
        differences(name, &case["expect"], &with_lookups(actual), &mut failures);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn the_cases_cover_every_state() {
    let fixture = fixture();
    let mut seen: Vec<&str> = fixture["cases"]
        .as_array()
        .expect("cases")
        .iter()
        .filter_map(|case| case["expect"]["itemsByKey"].as_object())
        .flat_map(|items| items.values().filter_map(|item| item["state"].as_str()))
        .collect();
    seen.sort_unstable();
    seen.dedup();
    assert_eq!(
        seen,
        [
            "cancelled",
            "connected",
            "connecting",
            "failed",
            "needs_reauth",
            "needs_reconsent",
            "not_connected",
            "pending_approval",
        ]
    );
}

#[test]
fn the_snapshots_are_bodies_the_host_contract_accepts() {
    let mut fixture = fixture();
    // Made up to show what a client does with an answer this host never sends.
    for (snapshot, map, id) in [
        (
            "confirmedHostFields",
            "googleAiTransferPerBot",
            "bot-broken",
        ),
        (
            "confirmedHostFields",
            "googleAiTransferPerProvider",
            "live-voice:other",
        ),
        ("signedOutAccounts", "googleAiTransferPerBot", "bot-blocked"),
        ("signedOutAccounts", "googleAiTransferPerBot", "bot-unclear"),
    ] {
        let states = fixture["snapshots"][snapshot][map].as_object_mut();
        let removed = states.and_then(|states| states.remove(id));
        assert!(removed.is_some(), "{snapshot} {id}");
    }
    for (name, snapshot) in fixture["snapshots"].as_object().expect("snapshots") {
        serde_json::from_value::<ConnectorsSnapshot>(snapshot.clone())
            .unwrap_or_else(|error| panic!("{name}: {error}"));
    }
}
