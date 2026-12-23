use serde_json::{Value, json};

use super::*;

const FIXTURE: &str = include_str!("../../goat2-client-core/tests/fixtures/inbox-requests.json");

fn wanted(request_id: &str) -> FfiInboxRequestRef {
    FfiInboxRequestRef {
        environment_id: None,
        thread_id: None,
        item_id: None,
        request_id: Some(request_id.to_owned()),
    }
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

#[test]
fn every_shared_fleet_case_crosses_the_boundary_unchanged() {
    let fixture: Value = serde_json::from_str(FIXTURE).unwrap();
    for case in fixture["sections"]["fleet"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let handle = InboxFleetHandle::new();
        for step in case["input"]["steps"].as_array().unwrap() {
            let environment = || text(&step["environmentId"]).unwrap();
            match step["op"].as_str().unwrap() {
                "computers" => {
                    let computers = step["computers"].as_array().unwrap().iter();
                    handle.set_computers(
                        computers
                            .map(|computer| FfiInboxComputer {
                                environment_id: text(&computer["environmentId"]).unwrap(),
                                node_id: text(&computer["nodeId"]),
                                name: text(&computer["name"]),
                                is_connected: computer["isConnected"].as_bool().unwrap(),
                            })
                            .collect(),
                    );
                }
                "list" => {
                    handle
                        .apply_list(environment(), step["items"].to_string())
                        .unwrap();
                }
                _ => {
                    handle.remove_computer(environment());
                }
            }
        }
        let rows = handle.rows();
        let expected = case["expect"]["rows"].as_array().unwrap();
        assert_eq!(rows.len(), expected.len(), "{name}");
        for (row, expected) in rows.iter().zip(expected) {
            assert_eq!(text(&expected["key"]).as_ref(), Some(&row.key), "{name}");
            assert_eq!(
                text(&expected["environmentId"]).as_ref(),
                Some(&row.environment_id),
                "{name}"
            );
            assert_eq!(
                text(&expected["itemId"]).as_ref(),
                Some(&row.item_id),
                "{name}"
            );
            assert_eq!(text(&expected["requestId"]), row.request_id, "{name}");
            assert_eq!(text(&expected["ownerName"]), row.owner_name, "{name}");
            assert_eq!(
                text(&expected["routeEnvironmentId"]).as_ref(),
                Some(&row.route_environment_id),
                "{name}"
            );
            let machine = row
                .route_machine
                .as_ref()
                .map(|machine| machine.node_id.clone());
            assert_eq!(text(&expected["routeMachine"]["nodeId"]), machine, "{name}");
        }
        let refs = case["input"]["refs"].as_array().unwrap();
        for (asked, expected) in refs
            .iter()
            .zip(case["expect"]["targets"].as_array().unwrap())
        {
            let wanted = FfiInboxRequestRef {
                environment_id: text(&asked["ref"]["environmentId"]),
                thread_id: text(&asked["ref"]["threadId"]),
                item_id: text(&asked["ref"]["itemId"]),
                request_id: text(&asked["ref"]["requestId"]),
            };
            match handle.answer_target(wanted, text(&asked["loaded"])) {
                Ok(target) => {
                    assert_eq!(
                        text(&expected["environmentId"]),
                        Some(target.environment_id),
                        "{name}"
                    );
                    assert_eq!(
                        text(&expected["requestId"]),
                        Some(target.request_id),
                        "{name}"
                    );
                    assert_eq!(
                        text(&expected["threadId"]),
                        Some(target.thread_id),
                        "{name}"
                    );
                }
                Err(refusal) => {
                    let refusal: core::InboxAnswerRefusal = refusal.into();
                    assert_eq!(*expected, json!(refusal), "{name}");
                }
            }
        }
    }
}

/// The path PR B takes for a hub's summary: list, read the thread, match, answer.
#[test]
fn a_summary_is_read_matched_and_answered() {
    let handle = InboxFleetHandle::new();
    handle.set_computers(vec![FfiInboxComputer {
        environment_id: "env-hub".into(),
        node_id: Some("node-hub".into()),
        name: Some("Hub".into()),
        is_connected: true,
    }]);
    let items = json!([{
        "id": "pending:thr-1:remote-node-owner-secret", "source": "pending_request", "kind": "secret", "status": "open",
        "machine": {"nodeId": "node-owner", "name": "Studio"}, "from": {"threadId": "thr-1"}, "title": "Shop login",
        "createdAt": "2026-12-23T10:00:01.000Z", "truncated": true
    }]);
    assert!(
        handle
            .apply_list("env-hub".into(), items.to_string())
            .unwrap()
            .changed
    );
    let row = handle.rows().remove(0);
    assert_eq!(row.readiness, FfiInboxReadiness::NeedsLoading);
    let by_item = FfiInboxRequestRef {
        item_id: Some(row.item_id.clone()),
        request_id: None,
        ..wanted("")
    };
    assert_eq!(
        handle.answer_target(by_item.clone(), None),
        Err(FfiInboxAnswerRefusal::NeedsLoading)
    );
    assert_eq!(handle.find(by_item.clone()).unwrap(), row);

    let step = |state: FfiInboxRequestState, event| {
        let next = inbox_request_transition(state, event);
        assert!(next.is_applied);
        next.state
    };
    let mut state = step(
        inbox_request_state_new(),
        FfiInboxRequestEvent::Listed {
            request_id: row.request_id.clone(),
            readiness: row.readiness,
            revision: row.revision.clone(),
        },
    );
    state = step(state, FfiInboxRequestEvent::Load);
    let lines = json!([{
        "seq": 1, "type": "request.opened", "requestId": "sec-1", "kind": "secret", "summary": "Shop login",
        "secret": {"kind": "login", "label": "Shop"}
    }]);
    let open = inbox_open_requests(lines.to_string()).unwrap();
    let listed = FfiInboxListedRequest {
        request_id: row.request_id.clone(),
        kind: row.facts.kind,
        words: vec![row.title.clone()],
    };
    let id = inbox_match_request(
        listed,
        open.clone(),
        None,
        state.answered_request_ids.clone(),
    )
    .unwrap();
    state = step(
        state,
        FfiInboxRequestEvent::Loaded {
            request_id: id.clone(),
            readiness: open[0].readiness,
        },
    );
    let actions = inbox_available_actions(open[0].facts.clone(), state.phase, true);
    assert_eq!(
        actions,
        [FfiInboxAction::SaveLogin, FfiInboxAction::Decline]
    );
    let command = inbox_action_command(open[0].kind, actions[0]).unwrap();
    assert_eq!(command.command, "answer_secret_request");
    assert_eq!(command.answer_type.as_deref(), Some("save_login"));
    state = step(
        state,
        FfiInboxRequestEvent::Submit {
            request_id: id.clone(),
        },
    );
    let target = handle.answer_target(by_item, Some(id)).unwrap();
    assert_eq!(target.environment_id, "env-hub");
    assert_eq!(target.request_id, "sec-1");
    assert_eq!(target.machine.unwrap().node_id, "node-owner");
    state = step(
        state,
        FfiInboxRequestEvent::Accepted {
            keeps_open: command.keeps_open,
        },
    );
    assert_eq!(state.phase, FfiInboxRequestPhase::Resolved);
    assert!(inbox_available_actions(open[0].facts.clone(), state.phase, true).is_empty());
}

#[test]
fn refused_input_is_an_error_and_an_escalation_is_never_sent() {
    let handle = InboxFleetHandle::new();
    assert!(matches!(
        handle.apply_list("env".into(), "{".into()),
        Err(FfiInboxListError::InvalidJson { .. })
    ));
    assert!(inbox_open_requests("nope".into()).is_err());
    assert!(inbox_is_owner_only_request("escalation_1".into()));
    assert_eq!(
        handle.answer_target(wanted("escalation_1"), None),
        Err(FfiInboxAnswerRefusal::OwnerOnly)
    );
    assert_eq!(inbox_answer_failure(None), FfiInboxAnswerFailure::Unknown);
    assert_eq!(
        inbox_answer_failure(Some("request_not_found".into())),
        FfiInboxAnswerFailure::Closed
    );
}
