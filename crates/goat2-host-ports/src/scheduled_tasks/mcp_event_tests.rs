//! B-15: the stored `mcp_event` schedule (validation, normalization, wire round trip, no timer).

use serde_json::json;

use super::*;

fn mcp(server: &str, filter: Option<StoredMcpEventFilter>) -> StoredSchedule {
    StoredSchedule::McpEvent {
        server: server.to_owned(),
        event_kind: StoredMcpEventKind::ResourcesUpdated,
        filter,
    }
}

fn pred(
    path: &str,
    op: StoredWebhookFilterOp,
    value: Option<serde_json::Value>,
) -> StoredWebhookFilter {
    StoredWebhookFilter {
        path: path.to_owned(),
        op,
        value,
    }
}

#[test]
fn wire_shape_is_tagged_snake_case_with_camel_case_fields() {
    let wire = json!({
        "type": "mcp_event",
        "server": "github",
        "eventKind": "resources_updated",
        "filter": {
            "method": "notifications/resources/updated",
            "uriPrefix": "repo://",
            "payload": [{"path": "state", "op": "equals", "value": "crashed"}]
        }
    });
    let contract: goat2_contracts::ScheduledTaskSchedule =
        serde_json::from_value(wire.clone()).expect("contract decodes");
    let stored: StoredSchedule = contract.clone().into();
    assert_eq!(serde_json::to_value(&stored).unwrap(), wire);
    let back: goat2_contracts::ScheduledTaskSchedule = stored.into();
    assert_eq!(back, contract);
    assert_eq!(serde_json::to_value(&back).unwrap(), wire);
    // The contract refuses unknown fields.
    let mut extra = wire;
    extra["everyMs"] = json!(60_000);
    assert!(serde_json::from_value::<goat2_contracts::ScheduledTaskSchedule>(extra).is_err());
}

#[test]
fn every_kind_round_trips_its_wire_name() {
    for kind in StoredMcpEventKind::ALL {
        let text = serde_json::to_value(kind).unwrap();
        assert_eq!(text, json!(kind.as_str()));
        assert_eq!(StoredMcpEventKind::parse(kind.as_str()), Some(kind));
        let contract: goat2_contracts::ScheduledTaskMcpEventKind =
            serde_json::from_value(text).unwrap();
        assert_eq!(StoredMcpEventKind::from(contract), kind);
    }
    assert_eq!(StoredMcpEventKind::parse("Tools_List_Changed"), None);
}

#[test]
fn validation_trims_the_server_and_refuses_bad_names() {
    let ok = mcp("  github  ", None).validate_and_normalize().unwrap();
    assert_eq!(ok, mcp("github", None));
    for bad in [
        "",
        "   ",
        "a..b",
        "..",
        "with space",
        "a/b",
        "ünï",
        &"s".repeat(129),
    ] {
        assert!(
            matches!(
                mcp(bad, None).validate_and_normalize(),
                Err(ScheduleError::InvalidRequest(_))
            ),
            "{bad:?}"
        );
    }
}

#[test]
fn empty_filter_parts_normalize_away() {
    let empty = StoredMcpEventFilter {
        method: None,
        uri_prefix: None,
        payload: Some(Vec::new()),
    };
    assert_eq!(
        mcp("s", Some(empty)).validate_and_normalize().unwrap(),
        mcp("s", None)
    );
    let trimmed = StoredMcpEventFilter {
        method: Some("  notifications/message ".into()),
        uri_prefix: None,
        payload: None,
    };
    assert_eq!(
        mcp("s", Some(trimmed)).validate_and_normalize().unwrap(),
        mcp(
            "s",
            Some(StoredMcpEventFilter {
                method: Some("notifications/message".into()),
                uri_prefix: None,
                payload: None,
            })
        )
    );
}

#[test]
fn filter_limits_and_predicate_rules_are_enforced() {
    use StoredWebhookFilterOp::*;
    let with = |filter: StoredMcpEventFilter| mcp("s", Some(filter)).validate_and_normalize();
    let blank_method = StoredMcpEventFilter {
        method: Some("  ".into()),
        ..Default::default()
    };
    assert!(with(blank_method).is_err());
    let long_prefix = StoredMcpEventFilter {
        uri_prefix: Some("u".repeat(MAX_MCP_EVENT_URI_PREFIX_BYTES + 1)),
        ..Default::default()
    };
    assert!(with(long_prefix).is_err());
    let control = StoredMcpEventFilter {
        method: Some("a\u{7}b".into()),
        ..Default::default()
    };
    assert!(with(control).is_err());
    let too_many = StoredMcpEventFilter {
        payload: Some(vec![
            pred("a", Exists, None);
            MAX_MCP_EVENT_PAYLOAD_FILTERS + 1
        ]),
        ..Default::default()
    };
    assert!(with(too_many).is_err());
    let max = StoredMcpEventFilter {
        payload: Some(vec![pred("a", Exists, None); MAX_MCP_EVENT_PAYLOAD_FILTERS]),
        ..Default::default()
    };
    assert!(with(max).is_ok());

    let accepted = [
        pred("state", Equals, Some(json!("crashed"))),
        pred("attempt", NotEquals, Some(json!(3))),
        pred("nested.name", StartsWith, Some(json!("build-"))),
        pred("items[].id", In, Some(json!(["a", 2, true]))),
        pred("x", Exists, None),
        pred("x", Exists, Some(json!(false))),
    ];
    for (i, p) in accepted.iter().enumerate() {
        assert!(validate_mcp_event_payload_filter(i, p).is_ok(), "{p:?}");
    }
    let refused = [
        pred("", Exists, None),
        pred(" state", Exists, None),
        pred("a..b", Exists, None),
        pred("state", Equals, None),
        pred("state", Equals, Some(json!(null))),
        pred("state", NotEquals, Some(json!(null))),
        pred("state", Equals, Some(json!({"a": 1}))),
        pred("state", StartsWith, Some(json!(""))),
        pred("state", StartsWith, Some(json!(1))),
        pred("state", In, Some(json!([]))),
        pred("state", In, Some(json!("a"))),
        pred("state", In, Some(json!([null]))),
        pred("state", In, Some(json!([[1]]))),
        pred("state", Exists, Some(json!("yes"))),
        pred(
            &"p".repeat(MAX_MCP_EVENT_FILTER_PATH_BYTES + 1),
            Exists,
            None,
        ),
    ];
    for (i, p) in refused.iter().enumerate() {
        assert!(validate_mcp_event_payload_filter(i, p).is_err(), "{p:?}");
    }
    let many_in = pred(
        "state",
        In,
        Some(json!(
            (0..=MAX_MCP_EVENT_FILTER_IN_VALUES).collect::<Vec<_>>()
        )),
    );
    assert!(validate_mcp_event_payload_filter(0, &many_in).is_err());
}

#[test]
fn mcp_event_schedules_have_no_timer() {
    let schedule = mcp("s", None);
    assert!(schedule.is_mcp_event());
    assert!(schedule.is_event_triggered());
    assert!(!schedule.is_webhook());
    assert_eq!(compute_next_run_ms(&schedule, 1_796_153_400_000), None);
    assert_eq!(
        compute_next_run_for(
            "sched_x",
            &schedule,
            &StoredTiming::default(),
            None,
            1_796_153_400_000
        ),
        None
    );
    // Only a manual run makes it due; the ticker may still dispatch that one after a restart.
    assert!(store::catch_up_grace_ms(&schedule, 1_796_153_400_000).is_some());
    assert!(
        StoredSchedule::Webhook {
            signature: None,
            max_delivery_age_minutes: None,
            dedupe: None,
            filters: None,
            allow_checks_without_pull_request: None,
            capture_mode: None,
        }
        .is_event_triggered()
    );
    assert!(!StoredSchedule::Interval { every_ms: 60_000 }.is_event_triggered());
}

#[test]
fn created_mcp_event_task_is_never_due_and_gets_no_webhook_token() {
    let service = ScheduledTaskService::in_memory(None).unwrap();
    let view = service
        .create_task(CreateTaskRequest {
            project_id: "proj".into(),
            title: "On resource change".into(),
            prompt: "Summarize the change".into(),
            enabled: true,
            schedule: mcp(" fs ", None),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(view.schedule, mcp("fs", None));
    assert_eq!(view.next_run_at, None);
    assert_eq!(view.webhook_signature, None);
    assert_eq!(view.webhook_url_unavailable_reason, None);
    let record = service.get_task(&view.scheduled_task_id).unwrap().unwrap();
    assert_eq!(record.webhook_token, None);
    let store = service.store().lock().unwrap();
    assert_eq!(store.earliest_next_run_ms().unwrap(), None);
}

#[test]
fn update_keeps_an_omitted_filter_clears_null_and_replaces_a_value() {
    use crate::core::mcp_ops::update_trigger;
    use crate::mcp::schedule::ScheduleTriggerInput;
    let stored_filter = StoredMcpEventFilter {
        method: Some("notifications/resources/updated".into()),
        ..Default::default()
    };
    let existing = mcp("github", Some(stored_filter.clone()));
    let input = |extra: serde_json::Value| -> ScheduleTriggerInput {
        let mut v =
            json!({"type": "mcp_event", "server": "github", "eventKind": "resources_updated"});
        for (k, val) in extra.as_object().unwrap() {
            v[k] = val.clone();
        }
        serde_json::from_value(v).unwrap()
    };
    let (kept, _, _) = update_trigger(&input(json!({})), &existing);
    assert_eq!(kept, mcp("github", Some(stored_filter)));
    let (cleared, _, _) = update_trigger(&input(json!({"filter": null})), &existing);
    assert_eq!(cleared, mcp("github", None));
    let (replaced, _, _) = update_trigger(
        &input(json!({"filter": {"uriPrefix": "repo://"}})),
        &existing,
    );
    assert_eq!(
        replaced,
        mcp(
            "github",
            Some(StoredMcpEventFilter {
                uri_prefix: Some("repo://".into()),
                ..Default::default()
            })
        )
    );
    // From another kind there is nothing to keep.
    let (fresh, _, _) = update_trigger(
        &input(json!({})),
        &StoredSchedule::Interval { every_ms: 60_000 },
    );
    assert_eq!(fresh, mcp("github", None));
}

#[test]
fn app_listing_leaves_mcp_event_routines_to_agents() {
    let service = ScheduledTaskService::in_memory(None).unwrap();
    let create = |title: &str, schedule: StoredSchedule| {
        service
            .create_task(CreateTaskRequest {
                project_id: "proj".into(),
                title: title.into(),
                prompt: "Look".into(),
                schedule,
                ..Default::default()
            })
            .unwrap()
            .scheduled_task_id
    };
    let event = create("event", mcp("github", None));
    let interval = create("interval", StoredSchedule::Interval { every_ms: 60_000 });
    let app: Vec<_> = service
        .list_app_tasks(None)
        .unwrap()
        .into_iter()
        .map(|t| t.scheduled_task_id)
        .collect();
    assert_eq!(app, vec![interval.clone()]);
    // Tasks created in the same millisecond list in id order: compare as sets.
    let all: std::collections::BTreeSet<_> = service
        .list_tasks(None)
        .unwrap()
        .into_iter()
        .map(|t| t.scheduled_task_id)
        .collect();
    assert_eq!(all, [event, interval].into_iter().collect());
}

fn thread(kind: StoredThreadEventKind, filter: Option<StoredThreadEventFilter>) -> StoredSchedule {
    StoredSchedule::ThreadEvent {
        event_kind: kind,
        filter,
    }
}

#[test]
fn thread_event_wire_shape_round_trips_with_dotted_kinds() {
    for kind in StoredThreadEventKind::ALL {
        let wire = json!({"type": "thread_event", "eventKind": kind.as_str()});
        let contract: goat2_contracts::ScheduledTaskSchedule =
            serde_json::from_value(wire.clone()).expect("contract decodes");
        let stored: StoredSchedule = contract.clone().into();
        assert_eq!(stored, thread(kind, None));
        assert_eq!(serde_json::to_value(&stored).unwrap(), wire);
        assert_eq!(
            goat2_contracts::ScheduledTaskSchedule::from(stored),
            contract
        );
        assert_eq!(StoredThreadEventKind::parse(kind.as_str()), Some(kind));
    }
    assert!(
        serde_json::from_value::<goat2_contracts::ScheduledTaskSchedule>(
            json!({"type": "thread_event", "eventKind": "thread.completed", "server": "x"})
        )
        .is_err()
    );
}

#[test]
fn thread_event_validation_normalizes_the_filter_and_has_no_timer() {
    let empty = StoredThreadEventFilter {
        payload: Some(Vec::new()),
    };
    assert_eq!(
        thread(StoredThreadEventKind::ThreadFailed, Some(empty))
            .validate_and_normalize()
            .unwrap(),
        thread(StoredThreadEventKind::ThreadFailed, None)
    );
    let bad = StoredThreadEventFilter {
        payload: Some(vec![pred("outcome", StoredWebhookFilterOp::Equals, None)]),
    };
    assert!(
        thread(StoredThreadEventKind::ThreadFailed, Some(bad))
            .validate_and_normalize()
            .is_err()
    );
    let too_many = StoredThreadEventFilter {
        payload: Some(vec![
            pred("a", StoredWebhookFilterOp::Exists, None);
            MAX_THREAD_EVENT_PAYLOAD_FILTERS + 1
        ]),
    };
    assert!(
        thread(StoredThreadEventKind::PrUpdated, Some(too_many))
            .validate_and_normalize()
            .is_err()
    );
    let schedule = thread(StoredThreadEventKind::ThreadCompleted, None);
    assert!(schedule.is_thread_event() && schedule.is_event_triggered());
    assert_eq!(compute_next_run_ms(&schedule, 1_796_153_400_000), None);
}

#[test]
fn mcp_input_requires_the_kind_family_of_its_trigger() {
    use crate::mcp::schedule::{ScheduleTriggerInput, validate_trigger};
    let input =
        |v: serde_json::Value| -> ScheduleTriggerInput { serde_json::from_value(v).unwrap() };
    assert!(
        validate_trigger(&input(
            json!({"type": "thread_event", "eventKind": "pr.updated"})
        ))
        .is_ok()
    );
    assert!(
        validate_trigger(&input(json!({
            "type": "thread_event",
            "eventKind": "thread.completed",
            "filter": {"payload": [{"path": "outcome", "op": "equals", "value": "completed"}]}
        })))
        .is_ok()
    );
    for bad in [
        json!({"type": "thread_event", "eventKind": "notification"}),
        json!({"type": "thread_event"}),
        json!({"type": "thread_event", "eventKind": "pr.updated", "server": "github"}),
        json!({"type": "thread_event", "eventKind": "pr.updated", "everyMs": 60000}),
        json!({"type": "thread_event", "eventKind": "pr.updated", "filter": {"method": "x"}}),
        json!({"type": "mcp_event", "server": "github", "eventKind": "thread.completed"}),
        json!({"type": "interval", "everyMs": 60000, "eventKind": "thread.completed"}),
    ] {
        assert!(validate_trigger(&input(bad.clone())).is_err(), "{bad}");
    }
    assert!(
        serde_json::from_value::<ScheduleTriggerInput>(
            json!({"type": "thread_event", "eventKind": "nope"})
        )
        .is_err()
    );
}

#[test]
fn thread_event_update_keeps_an_omitted_filter_and_app_lists_leave_it_out() {
    use crate::core::mcp_ops::update_trigger;
    use crate::mcp::schedule::ScheduleTriggerInput;
    let stored = StoredThreadEventFilter {
        payload: Some(vec![pred(
            "outcome",
            StoredWebhookFilterOp::Equals,
            Some(json!("failed")),
        )]),
    };
    let existing = thread(StoredThreadEventKind::ThreadFailed, Some(stored.clone()));
    let input: ScheduleTriggerInput =
        serde_json::from_value(json!({"type": "thread_event", "eventKind": "thread.failed"}))
            .unwrap();
    assert_eq!(update_trigger(&input, &existing).0, existing);
    let cleared: ScheduleTriggerInput = serde_json::from_value(
        json!({"type": "thread_event", "eventKind": "thread.failed", "filter": null}),
    )
    .unwrap();
    assert_eq!(
        update_trigger(&cleared, &existing).0,
        thread(StoredThreadEventKind::ThreadFailed, None)
    );

    let service = ScheduledTaskService::in_memory(None).unwrap();
    let view = service
        .create_task(CreateTaskRequest {
            project_id: "proj".into(),
            title: "On failure".into(),
            prompt: "Triage".into(),
            schedule: thread(StoredThreadEventKind::ThreadFailed, None),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(view.next_run_at, None);
    assert!(service.list_app_tasks(None).unwrap().is_empty());
    assert_eq!(service.list_tasks(None).unwrap().len(), 1);
}
