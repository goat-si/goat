use crate::feed_projection::approval_options::{
    normalize_approval_decision, project_thread_approval_options, supports_accept_always,
};
use crate::feed_projection::todo_list::{ProjectedTodoListSnapshot, project_latest_todo_list};
use crate::feed_projection::{
    ProjectedApprovalOption, ProjectedAutoReviewDecision, ProjectedLogEvent,
    ProjectedPlanStepStatus, ProjectedTurnItem, classify_log_line,
};
use crate::ingest::parser_cards::{parse_card_auto_review_active, parse_card_metadata_json};
use serde_json::json;

#[test]
fn approval_options_preserve_accept_always_only_when_offered_and_not_single_call() {
    let offered = vec![
        ProjectedApprovalOption {
            decision: "accept".into(),
            label: "Allow once".into(),
            warning: None,
        },
        ProjectedApprovalOption {
            decision: "accept_always".into(),
            label: "Always allow".into(),
            warning: Some("Applies to future calls".into()),
        },
        ProjectedApprovalOption {
            decision: "decline".into(),
            label: "Decline".into(),
            warning: None,
        },
    ];

    assert_eq!(
        normalize_approval_decision("acceptAlways"),
        Some("acceptAlways")
    );
    assert_eq!(
        normalize_approval_decision("accept_always"),
        Some("acceptAlways")
    );
    assert_eq!(
        normalize_approval_decision("accept_for_session"),
        Some("acceptForSession")
    );
    assert_eq!(normalize_approval_decision("bogus"), None);

    let normal = project_thread_approval_options(&offered, false);
    assert_eq!(
        normal
            .iter()
            .map(|o| o.decision.as_str())
            .collect::<Vec<_>>(),
        vec!["accept", "acceptAlways", "decline"]
    );
    assert!(supports_accept_always(&normal, false));

    let single_call = project_thread_approval_options(&offered, true);
    assert_eq!(
        single_call
            .iter()
            .map(|o| o.decision.as_str())
            .collect::<Vec<_>>(),
        vec!["accept", "decline"]
    );
    assert!(!supports_accept_always(&offered, true));
    assert!(!supports_accept_always(&[], false));
}

#[test]
fn request_opened_code_cell_strips_accept_always_capability() {
    let line = json!({
        "seq": 10,
        "type": "request.opened",
        "requestId": "req-code-1",
        "kind": "approval",
        "summary": "Run screen cell",
        "codeCellApproval": { "summary": "click button" },
        "item": {
            "type": "approval_request",
            "requestId": "req-code-1",
            "requestKind": "command",
            "options": [
                { "decision": "accept", "label": "Allow once" },
                { "decision": "acceptAlways", "label": "Always allow" },
                { "decision": "decline", "label": "Decline" }
            ]
        }
    });
    let projected = classify_log_line(&line.to_string(), None).expect("valid line");
    match projected.event {
        ProjectedLogEvent::RequestOpened { request } => {
            assert!(!request.supports_accept_always);
            assert_eq!(
                request
                    .approval_options
                    .iter()
                    .map(|o| o.decision.as_str())
                    .collect::<Vec<_>>(),
                vec!["accept", "decline"]
            );
        }
        other => panic!("expected RequestOpened, got {other:?}"),
    }
}

#[test]
fn classify_log_line_extracts_display_only_auto_review_decisions() {
    for (raw, expected) in [
        ("approved", Some(ProjectedAutoReviewDecision::Approved)),
        ("escalated", Some(ProjectedAutoReviewDecision::Escalated)),
        ("denied", Some(ProjectedAutoReviewDecision::Denied)),
        ("auto_approve", None),
    ] {
        let line = json!({
            "seq": 4,
            "type": "item.completed",
            "runId": "run-1",
            "item": {
                "id": "cmd-1",
                "type": "command_execution",
                "status": "completed",
                "input": "git status",
                "nativeItemRef": {
                    "driver": "antigravity",
                    "nativeId": "call-1",
                    "strength": "weak",
                    "autoReview": raw
                }
            }
        });
        let projected = classify_log_line(&line.to_string(), None).expect("valid line");
        match projected.event {
            ProjectedLogEvent::ItemCompleted { auto_review, .. } => {
                assert_eq!(auto_review, expected, "raw={raw}");
            }
            other => panic!("expected ItemCompleted, got {other:?}"),
        }
    }

    let silent_line = json!({
        "seq": 5,
        "type": "item.completed",
        "item": { "id": "cmd-2", "type": "command_execution", "input": "ls" }
    });
    let silent = classify_log_line(&silent_line.to_string(), None).expect("valid line");
    match silent.event {
        ProjectedLogEvent::ItemCompleted { auto_review, .. } => assert_eq!(auto_review, None),
        other => panic!("expected ItemCompleted, got {other:?}"),
    }
}

#[test]
fn card_metadata_auto_review_active_is_silent_by_default() {
    let default_card = json!({
        "id": "thr-1",
        "runtimeMode": "full-access"
    });
    let parsed_default = parse_card_metadata_json(&default_card.to_string()).expect("valid card");
    assert!(!parsed_default.auto_review_active);

    // work / codex -> true (via engineRef.driver and via resolved provider-list driver)
    let work_codex = json!({
        "id": "thr-2",
        "engine": { "providerInstanceId": "work", "runtimeMode": "auto" },
        "engineRef": { "driver": "codex", "id": "ses-1" }
    });
    assert!(
        parse_card_metadata_json(&work_codex.to_string())
            .expect("valid card")
            .auto_review_active
    );

    // work / antigravity -> false
    let work_antigravity = json!({
        "id": "thr-2a",
        "engine": { "providerInstanceId": "work", "runtimeMode": "auto" },
        "engineRef": { "driver": "antigravity", "id": "ses-2" }
    });
    assert!(
        !parse_card_metadata_json(&work_antigravity.to_string())
            .expect("valid card")
            .auto_review_active
    );

    // codex-lab / pi -> false (must NOT substring match providerInstanceId!)
    let codex_lab_pi = json!({
        "id": "thr-2b",
        "engine": { "providerInstanceId": "codex-lab", "runtimeMode": "auto" },
        "engineRef": { "driver": "pi", "id": "ses-3" }
    });
    assert!(
        !parse_card_metadata_json(&codex_lab_pi.to_string())
            .expect("valid card")
            .auto_review_active
    );

    // unknown driver (no engineRef, no resolved provider driver) -> false even if instanceId contains "codex"
    let unknown_driver = json!({
        "id": "thr-2c",
        "engine": { "providerInstanceId": "codex-lab", "runtimeMode": "auto" }
    });
    assert!(
        !parse_card_metadata_json(&unknown_driver.to_string())
            .expect("valid card")
            .auto_review_active
    );

    // Priority: resolved provider-list driver beats engineRef.driver
    let unknown_obj = unknown_driver.as_object().expect("obj");
    assert!(parse_card_auto_review_active(
        unknown_obj,
        Some("auto"),
        Some("codex")
    ));
    assert!(!parse_card_auto_review_active(
        unknown_obj,
        Some("auto"),
        Some("antigravity")
    ));
    assert!(!parse_card_auto_review_active(
        unknown_obj,
        Some("auto"),
        Some("pi")
    ));
    assert!(!parse_card_auto_review_active(
        unknown_obj,
        Some("auto"),
        None
    ));

    let explicit_bool_card = json!({
        "id": "thr-3",
        "runtimeMode": "full-access",
        "autoReview": true
    });
    assert!(
        parse_card_metadata_json(&explicit_bool_card.to_string())
            .expect("valid card")
            .auto_review_active
    );

    let reviewer_card = json!({
        "id": "thr-4",
        "approvalsReviewer": "auto_review"
    });
    assert!(
        parse_card_metadata_json(&reviewer_card.to_string())
            .expect("valid card")
            .auto_review_active
    );

    let disabled_card = json!({
        "id": "thr-5",
        "autoReview": false,
        "approvalsReviewer": "user"
    });
    assert!(
        !parse_card_metadata_json(&disabled_card.to_string())
            .expect("valid card")
            .auto_review_active
    );
}

#[test]
fn todo_list_item_preserves_steps_and_snapshot_projection_persists_across_reloads() {
    let line1 = classify_log_line(
        &json!({
            "seq": 10,
            "type": "item.completed",
            "runId": "run-1",
            "item": {
                "id": "todo-1",
                "type": "todo_list",
                "planId": "plan-1",
                "explanation": "Initial plan",
                "steps": [
                    { "id": "s1", "text": "Audit contracts", "status": "completed", "durationMs": 1200 },
                    { "id": "s2", "text": "Wire iOS & Android", "status": "in_progress" },
                    { "id": "s3", "text": "   ", "status": "pending" },
                    { "id": "s4", "text": "Upload screenshots", "status": "pending" }
                ]
            }
        })
        .to_string(),
        None,
    )
    .expect("line1");

    match &line1.event {
        ProjectedLogEvent::ItemCompleted {
            item:
                ProjectedTurnItem::TodoList {
                    steps,
                    step_count,
                    completed_count,
                    ..
                },
            ..
        } => {
            assert_eq!(*step_count, 3);
            assert_eq!(*completed_count, 1);
            assert_eq!(steps.len(), 3);
            assert_eq!(steps[0].status, ProjectedPlanStepStatus::Completed);
            assert_eq!(steps[0].duration_ms, Some(1200));
            assert_eq!(steps[1].status, ProjectedPlanStepStatus::Running);
            assert_eq!(steps[2].status, ProjectedPlanStepStatus::Pending);
        }
        other => panic!("expected TodoList, got {other:?}"),
    }

    let line2_older_seq_reload = classify_log_line(
        &json!({
            "seq": 5,
            "type": "item.completed",
            "runId": "run-1",
            "item": {
                "id": "todo-1",
                "type": "todo_list",
                "planId": "plan-1",
                "steps": [
                    { "id": "s1", "text": "Stale step", "status": "pending" }
                ]
            }
        })
        .to_string(),
        None,
    )
    .expect("line2");

    // Even if older seq appears after newer seq in an out-of-order merge, newer seq wins.
    let snap: ProjectedTodoListSnapshot = project_latest_todo_list(
        &[line1.clone(), line2_older_seq_reload],
        Some("run-1"),
        false,
        false,
    )
    .expect("unfinished todo persists on reload");
    assert_eq!(snap.item_id, "todo-1");
    assert_eq!(snap.completed_count, 1);
    assert_eq!(snap.total_count, 3);
    assert_eq!(snap.current_step, "Wire iOS & Android");
    assert_eq!(snap.steps.len(), 3);

    // Settled all-completed list hides when not busy, shows when busy.
    let line_done = classify_log_line(
        &json!({
            "seq": 12,
            "type": "item.completed",
            "runId": "run-1",
            "item": {
                "id": "todo-1",
                "type": "todo_list",
                "planId": "plan-1",
                "steps": [
                    { "id": "s1", "text": "Done step", "status": "done" }
                ]
            }
        })
        .to_string(),
        None,
    )
    .expect("line_done");
    assert!(
        project_latest_todo_list(
            std::slice::from_ref(&line_done),
            Some("run-1"),
            false,
            false
        )
        .is_none()
    );
    assert!(project_latest_todo_list(&[line_done], Some("run-1"), true, false).is_some());

    // Newer run hides stale prior-run unfinished list unless keeps_list_across_runs is true (claudeAgent).
    assert!(
        project_latest_todo_list(std::slice::from_ref(&line1), Some("run-2"), false, false)
            .is_none()
    );
    assert!(project_latest_todo_list(&[line1], Some("run-2"), false, true).is_some());
}

/// A list written without steps is over: the agent emptied or removed it.
#[test]
fn an_emptied_todo_list_is_no_longer_the_current_one() {
    let line = |seq: u64, run: &str, plan: &str, steps: &[&str]| {
        // Live lines have no number yet.
        let seq = (seq < 100).then_some(seq);
        let steps: Vec<_> = steps
            .iter()
            .map(|text| json!({ "id": text, "text": text, "status": "pending" }))
            .collect();
        classify_log_line(
            &json!({
                "seq": seq,
                "type": "item.completed",
                "runId": run,
                "item": { "id": plan, "type": "todo_list", "planId": plan, "steps": steps }
            })
            .to_string(),
            None,
        )
        .expect("a line")
    };
    let current = |lines: &[_], across_runs: bool| {
        project_latest_todo_list(lines, Some("run-2"), true, across_runs)
            .map(|list| list.current_step)
    };
    let (a, b) = (line(1, "run-2", "a", &["A"]), line(2, "run-2", "b", &["B"]));
    let (no_a, no_b) = (line(3, "run-2", "a", &[]), line(3, "run-2", "b", &[]));
    assert_eq!(
        current(&[a.clone(), b.clone()], false).as_deref(),
        Some("B")
    );
    assert_eq!(current(&[a.clone(), b.clone(), no_b.clone()], false), None);
    // Pages merged out of order.
    assert_eq!(current(&[no_b.clone(), b.clone(), a.clone()], false), None);
    // Another list's end changes nothing, and a list written after it is current.
    assert_eq!(
        current(&[a.clone(), b.clone(), no_a], false).as_deref(),
        Some("B")
    );
    let a_again = line(4, "run-2", "a", &["A"]);
    assert_eq!(
        current(&[a, b.clone(), no_b.clone(), a_again], false).as_deref(),
        Some("A")
    );
    // It does not bring back a list of an earlier run.
    let earlier = line(0, "run-1", "old", &["Old"]);
    assert_eq!(current(&[earlier.clone(), b, no_b], true), None);
    let live = [
        line(100, "run-2", "b", &["B"]),
        line(100, "run-2", "b", &[]),
    ];
    let [b, no_b] = live;
    assert_eq!(current(&[earlier.clone(), b, no_b], true), None);
    assert_eq!(current(&[earlier], true).as_deref(), Some("Old"));
}
