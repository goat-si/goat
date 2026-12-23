//! Replays the shared Inbox request vectors (tests/fixtures/inbox-requests.json) through the Rust client core. The same file
//! runs through TypeScript in packages/goat2-client/src/inboxRequestsGolden.test.ts.

use goat2_client_core::inbox_requests::{
    InboxAction, InboxComputer, InboxFleet, InboxListedRequest, InboxOpenRequest,
    InboxRequestEvent, InboxRequestFacts, InboxRequestKind, InboxRequestPhase, InboxRequestRef,
    InboxRequestState, action_command, available_actions, classify_answer_failure,
    is_owner_only_request, match_open_request, transition,
};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

#[path = "support/golden.rs"]
mod golden;
use golden::text;

fn read<T: DeserializeOwned>(value: &Value) -> T {
    serde_json::from_value(value.clone()).unwrap_or_else(|error| panic!("{value}: {error}"))
}

fn entries<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value[key]
        .as_array()
        .unwrap_or_else(|| panic!("{key} is a list"))
}

fn fleet(input: &Value) -> Value {
    let mut fleet = InboxFleet::new();
    for step in entries(input, "steps") {
        match text(step, "op") {
            "computers" => {
                fleet.set_computers(read::<Vec<InboxComputer>>(&step["computers"]));
            }
            "list" => {
                fleet.apply_list(text(step, "environmentId"), entries(step, "items"));
            }
            "remove" => {
                fleet.remove_computer(text(step, "environmentId"));
            }
            other => panic!("unknown step {other}"),
        }
    }
    let targets: Vec<Value> = entries(input, "refs")
        .iter()
        .map(|asked| {
            let wanted: InboxRequestRef = read(&asked["ref"]);
            match fleet.answer_target(&wanted, asked["loaded"].as_str()) {
                Ok(target) => json!(target),
                Err(refusal) => json!(refusal),
            }
        })
        .collect();
    json!({ "rows": fleet.rows(), "targets": targets })
}

fn match_request(input: &Value) -> Value {
    let listed: InboxListedRequest = read(&input["listed"]);
    let open: Vec<InboxOpenRequest> = read(&input["open"]);
    let answered: Vec<String> = read(&input["answered"]);
    json!(
        match_open_request(&listed, &open, input["keeping"].as_str(), &answered)
            .map(|request| &request.request_id)
    )
}

fn actions(input: &Value) -> Value {
    let facts: InboxRequestFacts = read(&input["facts"]);
    let phase: InboxRequestPhase = read(&input["phase"]);
    json!(available_actions(
        &facts,
        phase,
        input["canOperate"] == json!(true)
    ))
}

fn commands(input: &Value) -> Value {
    let kind: InboxRequestKind = read(&input["kind"]);
    let answers: Map<String, Value> = entries(input, "actions")
        .iter()
        .map(|name| {
            let action: InboxAction = read(name);
            let name = name.as_str().expect("an action").to_owned();
            (name, json!(action_command(kind, action)))
        })
        .collect();
    Value::Object(answers)
}

fn transitions(input: &Value) -> Value {
    let mut state = InboxRequestState::default();
    let steps: Vec<Value> = entries(input, "events")
        .iter()
        .map(|event| {
            let after = transition(&state, &read::<InboxRequestEvent>(event));
            state = after.state.clone();
            json!(after)
        })
        .collect();
    json!(steps)
}

#[test]
fn the_shared_inbox_requests_answer_as_in_typescript() {
    golden::replay(
        include_str!("fixtures/inbox-requests.json"),
        &[
            ("fleet", fleet),
            ("requestKind", |input| {
                json!(InboxRequestKind::from_wire(text(input, "kind")))
            }),
            ("ownerOnlyRequest", |input| {
                json!(is_owner_only_request(text(input, "requestId")))
            }),
            ("matchRequest", match_request),
            ("availableActions", actions),
            ("actionCommand", commands),
            ("answerFailure", |input| {
                json!(classify_answer_failure(input["reason"].as_str()))
            }),
            ("transitions", transitions),
        ],
    );
}

/// The lists in the fixture are what a host sends.
#[test]
fn the_listed_items_are_bodies_the_host_contract_accepts() {
    let golden: Value =
        serde_json::from_str(include_str!("fixtures/inbox-requests.json")).expect("fixture");
    let mut checked = 0;
    for case in entries(&golden["sections"], "fleet") {
        for step in entries(&case["input"], "steps") {
            for item in step["items"].as_array().into_iter().flatten() {
                read::<goat2_contracts::DecisionItem>(item);
                checked += 1;
            }
        }
    }
    assert!(checked > 0);
}
