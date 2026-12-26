use serde_json::{Value, json};

use super::*;

const REQUEST: &str = "req-1";

fn owner_item() -> Value {
    json!({
        "id": "pending:thr-1:req-1", "source": "pending_request", "kind": "question", "status": "open",
        "from": {"threadId": "thr-1"}, "title": "Where does it go?", "context": "", "options": [],
        "createdAt": "2026-12-23T10:00:01.000Z",
        "pending": {"threadId": "thr-1", "requestId": REQUEST, "questions": [
            {"id": "q-1", "header": "Target", "question": "Where does it go?", "options": [{"label": "Staging", "description": ""}]}
        ]}
    })
}

fn hub_summary() -> Value {
    json!({
        "id": "pending:thr-1:remote-node-owner-question", "source": "pending_request", "kind": "question",
        "status": "open", "machine": {"nodeId": "node-owner", "name": "Studio"},
        "from": {"threadId": "thr-1"}, "title": "Where does it go?", "context": "", "options": [],
        "createdAt": "2026-12-23T10:00:01.000Z", "truncated": true,
        "dock": {"threadId": "thr-1", "requestId": REQUEST}
    })
}

fn computers() -> Vec<InboxComputer> {
    [("env-owner", "node-owner"), ("env-hub", "node-hub")]
        .map(|(environment, node)| InboxComputer {
            environment_id: environment.into(),
            node_id: Some(node.into()),
            name: None,
            is_connected: true,
        })
        .to_vec()
}

fn by_request(id: &str) -> InboxRequestRef {
    InboxRequestRef {
        request_id: Some(id.into()),
        ..InboxRequestRef::default()
    }
}

/// The two phones kept one map by request id, so the hub's summary took the owner's place, and went with its id.
#[test]
fn the_owners_record_survives_the_hub_in_every_order() {
    let owner = ("env-owner", owner_item());
    let hub = ("env-hub", hub_summary());
    let mut answers = Vec::new();
    for order in [[&owner, &hub], [&hub, &owner]] {
        let mut fleet = InboxFleet::new();
        fleet.set_computers(computers());
        for (environment, item) in order {
            fleet.apply_list(environment, std::slice::from_ref(item));
        }
        for hub_drops_it in [false, true] {
            if hub_drops_it {
                fleet.apply_list("env-hub", &[]);
            }
            let rows = fleet.rows();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].environment_id, "env-owner");
            assert_eq!(rows[0].item_id, "pending:thr-1:req-1");
            assert_eq!(rows[0].readiness, InboxReadiness::Ready);
            let target = fleet.answer_target(&by_request(REQUEST), None).unwrap();
            assert_eq!(target.environment_id, "env-owner");
            assert_eq!(target.machine, None);
            answers.push((rows, target));
        }
        assert!(fleet.remove_computer("env-hub"));
        assert_eq!(fleet.rows(), answers[0].0);
    }
    assert!(answers.windows(2).all(|pair| pair[0] == pair[1]));
}

#[test]
fn a_list_reports_a_change_once() {
    let mut fleet = InboxFleet::new();
    let list = json!([owner_item()]).to_string();
    let first = fleet.apply_list_json("env-owner", &list).unwrap();
    assert_eq!((first.changed, first.listed), (true, 1));
    let again = fleet.apply_list_json("env-owner", &list).unwrap();
    assert_eq!((again.changed, again.listed), (false, 1));
    assert!(fleet.set_computers(computers()));
    assert!(!fleet.set_computers(computers()));
    assert!(!fleet.remove_computer("env-unknown"));
}

#[test]
fn an_unreadable_list_changes_nothing_and_its_error_has_no_text_of_it() {
    let mut fleet = InboxFleet::new();
    fleet.apply_list("env-owner", &[owner_item()]);
    for broken in ["{\"private words\":1}", "[\"private words\"", ""] {
        let error = fleet.apply_list_json("env-owner", broken).unwrap_err();
        assert!(!error.to_string().contains("private"), "{error}");
        assert_eq!(fleet.rows().len(), 1);
    }
    let long = " ".repeat(fleet::MAX_INBOX_LIST_JSON_BYTES + 1);
    assert!(matches!(
        fleet.apply_list_json("env-owner", &long),
        Err(InboxListError::TooLarge { .. })
    ));
}

#[test]
fn entries_that_are_no_items_are_left_out() {
    let mut fleet = InboxFleet::new();
    let report = fleet.apply_list(
        "env-owner",
        &[
            json!(null),
            json!("text"),
            json!({}),
            json!({"id": " "}),
            owner_item(),
        ],
    );
    assert_eq!(report.listed, 1);
    // An open request that names no thread is still shown.
    fleet.apply_list(
        "env-owner",
        &[json!({"id": "x", "kind": "approval", "title": "Do it"})],
    );
    assert_eq!(fleet.rows()[0].readiness, InboxReadiness::Unsupported);
}

fn ids(requests: &[InboxThreadRequest]) -> Vec<&str> {
    requests
        .iter()
        .map(|request| request.open.request_id.as_str())
        .collect()
}

#[test]
fn the_log_leaves_what_is_open_in_any_order_of_its_lines() {
    let opened = |seq: u64, id: &str| json!({"seq": seq, "type": "request.opened", "requestId": id, "kind": "resend", "summary": id});
    let mut lines = vec![
        opened(1, "early"),
        json!({"seq": 2, "type": "checkpoint", "fold": {"openRequests": [{"requestId": "kept", "kind": "resend", "summary": ""}, {"requestId": "closed", "kind": "resend", "summary": ""}]}}),
        opened(3, "late"),
        opened(4, "late"),
        json!({"seq": 5, "type": "request.resolved", "requestId": "closed", "outcome": "resend"}),
        json!({"seq": 6, "type": "checkpoint", "fold": {}}),
        json!({"seq": 7, "type": "request.opened", "requestId": "limit", "kind": "usage_limit", "summary": ""}),
    ];
    assert_eq!(ids(&open_requests(&lines)), ["kept", "late"]);
    lines.reverse();
    assert_eq!(ids(&open_requests(&lines)), ["kept", "late"]);
    assert!(open_requests(&[]).is_empty());
}

#[test]
fn an_open_request_is_ready_once_its_content_is_there() {
    let read = |lines: &[Value]| open_requests(lines).remove(0);
    let line = |extra: Value| {
        let mut line = json!({"seq": 1, "type": "request.opened", "requestId": "r", "runId": "run-1", "summary": "Do it"});
        line.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        line
    };
    let item =
        |item: Value| json!({"seq": 2, "type": "item.completed", "runId": "run-1", "item": item});
    let approval = line(json!({"kind": "approval", "itemId": "i"}));
    assert_eq!(
        read(std::slice::from_ref(&approval)).readiness,
        InboxReadiness::NeedsLoading
    );
    let with_item = read(&[
        approval.clone(),
        item(
            json!({"id": "i", "prompt": "migrate --all", "options": [{"decision": "accept", "label": "Run"}]}),
        ),
    ]);
    assert_eq!(with_item.readiness, InboxReadiness::Ready);
    assert_eq!(with_item.facts.approval_decisions, ["accept"]);
    assert_eq!(with_item.open.texts, ["Do it", "migrate --all"]);
    assert!(with_item.item.is_some());
    let hooks = read(&[
        approval,
        item(json!({"id": "i", "requestKind": "codex-hooks"})),
    ]);
    assert_eq!(hooks.readiness, InboxReadiness::OwnerOnly);

    for (extra, readiness) in [
        (
            json!({"kind": "approval", "runId": null}),
            InboxReadiness::Ready,
        ),
        (json!({"kind": "question"}), InboxReadiness::NeedsLoading),
        (
            json!({"kind": "question", "origin": "agent"}),
            InboxReadiness::Ready,
        ),
        (
            json!({"kind": "decision", "options": [{"id": "a", "label": "A"}]}),
            InboxReadiness::Ready,
        ),
        (json!({"kind": "resend"}), InboxReadiness::Ready),
        (json!({"kind": "signin"}), InboxReadiness::Ready),
        (json!({"kind": "secret"}), InboxReadiness::NeedsLoading),
        (
            json!({"kind": "secret", "secret": {"kind": "login", "label": "Shop"}}),
            InboxReadiness::Ready,
        ),
        (json!({"kind": "handoff"}), InboxReadiness::NeedsLoading),
        (
            json!({"kind": "handoff", "handoff": {"title": "Log in"}}),
            InboxReadiness::Ready,
        ),
        (json!({"kind": "future_kind"}), InboxReadiness::Unsupported),
        (
            json!({"kind": "resend", "responseCapability": "not_resumable"}),
            InboxReadiness::Unsupported,
        ),
        (
            json!({"kind": "approval", "requestId": "escalation_1"}),
            InboxReadiness::OwnerOnly,
        ),
    ] {
        assert_eq!(read(&[line(extra.clone())]).readiness, readiness, "{extra}");
    }
    let secret = read(&[line(
        json!({"kind": "secret", "secret": {"kind": "login", "label": "Shop"}}),
    )]);
    assert_eq!(secret.facts.secret_kind.as_deref(), Some("login"));
}

/// An engine that was started again can use the same item id for another question.
#[test]
fn a_request_takes_the_item_of_its_own_run() {
    let item = |run: &str, question: &str| json!({"type": "item.completed", "runId": run, "item": {"id": "i", "questions": [{"id": "q", "question": question}]}});
    let asked = json!({"type": "request.opened", "requestId": "r", "runId": "run-1", "itemId": "i", "kind": "question", "summary": ""});
    let lines = [item("run-1", "First?"), asked, item("run-2", "Second?")];
    assert_eq!(open_requests(&lines)[0].open.texts, ["First?"]);
    let elsewhere = open_requests(&lines[1..]).remove(0);
    assert_eq!(elsewhere.readiness, InboxReadiness::NeedsLoading);
}

#[test]
fn one_script_call_is_never_approved_for_the_session() {
    let decisions = |options: Value| {
        let line = json!({
            "type": "request.opened", "requestId": "r", "kind": "approval", "summary": "Run it",
            "codeCellApproval": {}, "item": {"options": options}
        });
        open_requests(&[line]).remove(0).facts.approval_decisions
    };
    assert_eq!(decisions(json!([])), ["accept", "decline", "cancel"]);
    let named =
        json!([{"decision": "acceptForSession", "label": ""}, {"decision": "accept", "label": ""}]);
    assert_eq!(decisions(named), ["accept"]);
}

/// Each answer that is offered has a command, and the host contract reads its outcome or answer type.
#[test]
fn every_offered_answer_can_be_sent() {
    use InboxRequestKind as K;
    for kind in [
        K::Approval,
        K::Question,
        K::Decision,
        K::Resend,
        K::Signin,
        K::Secret,
        K::Handoff,
    ] {
        for secret_kind in [None, Some("login"), Some("card"), Some("code")] {
            let facts = InboxRequestFacts {
                kind,
                approval_decisions: Vec::new(),
                has_options: true,
                secret_kind: secret_kind.map(str::to_owned),
                exact: false,
            };
            let actions = available_actions(&facts, InboxRequestPhase::Ready, true);
            assert!(!actions.is_empty());
            for action in actions {
                let command = action_command(kind, action).expect("a command");
                if let Some(outcome) = command.outcome {
                    let outcome: goat2_contracts::log::RequestOutcome =
                        serde_json::from_value(json!(outcome)).unwrap();
                    assert!(
                        !format!("{outcome:?}").starts_with("Unknown"),
                        "{outcome:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn only_the_last_answered_requests_are_remembered() {
    let mut state = InboxRequestState::default();
    for index in 0..40 {
        let request_id = format!("r{index}");
        for event in [
            InboxRequestEvent::Listed {
                request_id: Some(request_id.clone()),
                readiness: InboxReadiness::Ready,
                revision: String::new(),
            },
            InboxRequestEvent::Submit { request_id },
            InboxRequestEvent::Accepted { keeps_open: false },
        ] {
            let next = transition(&state, &event);
            assert!(next.is_applied);
            state = next.state;
        }
    }
    assert_eq!(state.answered_request_ids.len(), 32);
    assert_eq!(state.answered_request_ids.last().unwrap(), "r39");
}

#[test]
fn p1_3_approval_request_exact_survives_inbox_matcher_and_fleet_fail_closed() {
    let opened = |seq: u64, id: &str, inline_item: Option<Value>| {
        let mut line = json!({
            "seq": seq,
            "type": "request.opened",
            "requestId": id,
            "runId": "run-1",
            "itemId": format!("it-{id}"),
            "kind": "approval",
            "summary": "Run command"
        });
        if let Some(it) = inline_item {
            line.as_object_mut().unwrap().insert("item".into(), it);
        }
        line
    };
    let completed = |seq: u64, id: &str, exact_field: Option<Value>| {
        let mut item = json!({
            "id": format!("it-{id}"),
            "type": "approval_request",
            "requestId": id,
            "requestKind": "command",
            "prompt": "ls -la"
        });
        if let Some(val) = exact_field {
            item.as_object_mut().unwrap().insert("exact".into(), val);
        }
        json!({
            "seq": seq,
            "type": "item.completed",
            "runId": "run-1",
            "item": item
        })
    };

    // 1. exact: true survives matcher
    let exact_true = open_requests(&[
        opened(1, "r-true", None),
        completed(2, "r-true", Some(json!(true))),
    ]);
    assert_eq!(
        serde_json::to_value(&exact_true[0].facts)
            .unwrap()
            .get("exact"),
        Some(&json!(true))
    );

    // 2. exact: false and legacy omitted fail closed (exact omitted in JSON == false)
    let exact_false = open_requests(&[
        opened(1, "r-false", None),
        completed(2, "r-false", Some(json!(false))),
    ]);
    assert_eq!(
        serde_json::to_value(&exact_false[0].facts)
            .unwrap()
            .get("exact"),
        None
    );

    let legacy_omitted =
        open_requests(&[opened(1, "r-legacy", None), completed(2, "r-legacy", None)]);
    assert_eq!(
        serde_json::to_value(&legacy_omitted[0].facts)
            .unwrap()
            .get("exact"),
        None
    );

    // 3. Conflicting inline item (exact: true) + logged item (serialized-omitted false) fails closed
    let conflict = open_requests(&[
        opened(
            1,
            "r-conflict",
            Some(json!({"id": "it-r-conflict", "prompt": "ls", "exact": true})),
        ),
        completed(2, "r-conflict", None),
    ]);
    assert_eq!(
        serde_json::to_value(&conflict[0].facts)
            .unwrap()
            .get("exact"),
        None,
        "conflicting inline exact=true and completed omitted/false must fail closed"
    );

    // 4. InboxFleet preserves exact from pending.item and fails closed on conflicting serialized-omitted false
    let mut fleet = InboxFleet::new();
    fleet.set_computers(vec![InboxComputer {
        environment_id: "env-1".into(),
        node_id: Some("node-1".into()),
        name: Some("Mac".into()),
        is_connected: true,
    }]);
    fleet.apply_list(
        "env-1",
        &[
            json!({
                "id": "pending:thr-1:req-exact",
                "source": "pending_request",
                "kind": "approval",
                "status": "open",
                "title": "Exact command",
                "createdAt": "2026-12-26T00:00:02Z",
                "pending": {
                    "threadId": "thr-1",
                    "requestId": "req-exact",
                    "approval": { "kind": "command", "prompt": "ls" },
                    "item": { "type": "approval_request", "exact": true }
                }
            }),
            json!({
                "id": "pending:thr-1:req-conflict",
                "source": "pending_request",
                "kind": "approval",
                "status": "open",
                "title": "Conflict command",
                "createdAt": "2026-12-26T00:00:01Z",
                "pending": {
                    "threadId": "thr-1",
                    "requestId": "req-conflict",
                    "approval": { "kind": "command", "prompt": "ls", "exact": true },
                    "item": { "type": "approval_request" }
                }
            }),
        ],
    );
    let rows = fleet.rows();
    assert_eq!(rows.len(), 2);
    assert_eq!(
        serde_json::to_value(&rows[0].facts).unwrap().get("exact"),
        Some(&json!(true))
    );
    assert_eq!(
        serde_json::to_value(&rows[1].facts).unwrap().get("exact"),
        None
    );
}
