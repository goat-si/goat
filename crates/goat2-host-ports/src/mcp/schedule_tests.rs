//! Tests of the `schedule.*` MCP argument validation (including the `mcp_event` trigger).

use super::*;
use serde_json::json;

fn create(schedule: serde_json::Value) -> ScheduleCreateArgs {
    serde_json::from_value(json!({
        "prompt": "Watch the MCP server",
        "schedule": schedule,
    }))
    .expect("schedule payload deserializes")
}

fn mcp(extra: serde_json::Value) -> serde_json::Value {
    let mut schedule = json!({
        "type": "mcp_event",
        "server": "github",
        "eventKind": "resources_updated",
    });
    if let (Some(base), Some(more)) = (schedule.as_object_mut(), extra.as_object()) {
        for (key, value) in more {
            base.insert(key.clone(), value.clone());
        }
    }
    schedule
}

#[test]
fn mcp_event_accepts_server_kind_and_payload_filter() {
    let args = create(mcp(json!({
        "server": "  github.tools:prod  ",
        "filter": {
            "method": " notifications/resources/updated ",
            "uriPrefix": "goat://files/",
            "payload": [
                { "path": "state", "op": "equals", "value": "crashed" },
                { "path": "attempt", "op": "notEquals", "value": 3 },
                { "path": "nested.name", "op": "startsWith", "value": "build-" },
                { "path": "items[].id", "op": "in", "value": ["a", 2, true] },
                { "path": "flag", "op": "exists", "value": false }
            ]
        }
    })));
    assert!(validate_create(&args).is_ok());
    assert_eq!(
        args.schedule.filter.as_ref().map(Option::is_some),
        Some(true)
    );

    let (stored, secret, secret_ref) =
        crate::core::mcp_ops::convert_schedule_trigger(&args.schedule);
    assert!(secret.is_none());
    assert!(secret_ref.is_none());
    match stored {
        crate::scheduled_tasks::StoredSchedule::McpEvent {
            server,
            event_kind,
            filter,
        } => {
            assert_eq!(server, "  github.tools:prod  ");
            assert_eq!(
                event_kind,
                crate::scheduled_tasks::StoredMcpEventKind::ResourcesUpdated
            );
            let filter = filter.expect("filter");
            assert_eq!(
                filter.method.as_deref(),
                Some(" notifications/resources/updated ")
            );
            assert_eq!(filter.payload.as_ref().map(Vec::len), Some(5));
        }
        other => panic!("expected mcp_event, got {other:?}"),
    }
}

#[test]
fn mcp_event_distinguishes_omitted_and_null_filter() {
    let omitted = create(mcp(json!({})));
    assert_eq!(omitted.schedule.filter, None);
    assert!(validate_create(&omitted).is_ok());

    let cleared = create(mcp(json!({ "filter": null })));
    assert_eq!(cleared.schedule.filter, Some(None));
    assert!(validate_create(&cleared).is_ok());

    let empty = create(mcp(json!({ "filter": {} })));
    assert!(validate_create(&empty).is_ok());
}

#[test]
fn mcp_event_rejects_missing_fields_bad_names_and_foreign_options() {
    let missing_server = create(json!({
        "type": "mcp_event",
        "eventKind": "notification",
    }));
    assert!(
        validate_create(&missing_server)
            .unwrap_err()
            .contains("schedule.server is required")
    );

    let missing_kind = create(json!({
        "type": "mcp_event",
        "server": "github",
    }));
    assert!(
        validate_create(&missing_kind)
            .unwrap_err()
            .contains("schedule.eventKind is required")
    );

    assert!(
        serde_json::from_value::<ScheduleCreateArgs>(json!({
            "prompt": "Watch",
            "schedule": { "type": "mcp_event", "server": "github", "eventKind": "nope" }
        }))
        .is_err()
    );

    let long_server = "s".repeat(129);
    for server in [
        "",
        "   ",
        "a..b",
        "..",
        "with space",
        "a/b",
        "ünï",
        long_server.as_str(),
    ] {
        let bad = create(mcp(json!({ "server": server })));
        let err = validate_create(&bad).unwrap_err();
        assert!(err.contains("schedule.server"), "{server:?}: {err}");
    }

    let with_interval = create(mcp(json!({ "everyMs": 60_000 })));
    assert!(
        validate_create(&with_interval)
            .unwrap_err()
            .contains("not valid for mcp_event")
    );

    let with_webhook = create(mcp(json!({
        "filters": [{ "path": "body.action", "op": "exists" }]
    })));
    assert!(
        validate_create(&with_webhook)
            .unwrap_err()
            .contains("webhook options")
    );

    // #6383's webhook capture switch is a webhook option too, on both event triggers.
    let with_capture = create(mcp(json!({ "captureMode": true })));
    assert!(
        validate_create(&with_capture)
            .unwrap_err()
            .contains("webhook options")
    );
    let thread_capture = create(json!({
        "type": "thread_event",
        "eventKind": "thread.completed",
        "captureMode": true,
    }));
    assert!(
        validate_create(&thread_capture)
            .unwrap_err()
            .contains("thread_event schedules take only eventKind and filter")
    );

    // #6401's webhook routing (semantic classifier, delivery mode) is webhook-only as well.
    for routing in [
        json!({ "semanticFilter": { "instruction": "only deploys" } }),
        json!({ "deliveryMode": "post" }),
    ] {
        let on_mcp = create(mcp(routing.clone()));
        assert!(
            validate_create(&on_mcp)
                .unwrap_err()
                .contains("webhook options"),
            "{routing}"
        );
        let mut thread = json!({ "type": "thread_event", "eventKind": "pr.updated" });
        if let (Some(base), Some(more)) = (thread.as_object_mut(), routing.as_object()) {
            base.extend(more.clone());
        }
        assert!(
            validate_create(&create(thread))
                .unwrap_err()
                .contains("thread_event schedules take only eventKind and filter"),
            "{routing}"
        );
    }
}

#[test]
fn mcp_event_filter_reuses_payload_predicate_rules() {
    let blank_method = create(mcp(json!({
        "filter": { "method": "  " }
    })));
    assert!(
        validate_create(&blank_method)
            .unwrap_err()
            .contains("schedule.filter.method")
    );

    let bad_path = create(mcp(json!({
        "filter": { "payload": [{ "path": "a..b", "op": "exists" }] }
    })));
    assert!(
        validate_create(&bad_path)
            .unwrap_err()
            .contains("schedule.filter.payload[0].path")
    );

    let null_in = create(mcp(json!({
        "filter": { "payload": [{ "path": "state", "op": "in", "value": [null] }] }
    })));
    assert!(
        validate_create(&null_in)
            .unwrap_err()
            .contains("schedule.filter.payload[0].value")
    );

    let too_many: Vec<_> = (0..17)
        .map(|i| json!({ "path": format!("k{i}"), "op": "exists" }))
        .collect();
    let many = create(mcp(json!({ "filter": { "payload": too_many } })));
    assert!(
        validate_create(&many)
            .unwrap_err()
            .contains("schedule.filter.payload")
    );
}

#[test]
fn other_trigger_kinds_reject_mcp_event_fields() {
    for schedule in [
        json!({ "type": "interval", "everyMs": 60_000, "server": "github" }),
        json!({ "type": "fixed_time", "timeOfDay": "09:00", "eventKind": "notification" }),
        json!({
            "type": "webhook",
            "filter": { "method": "notifications/message" }
        }),
    ] {
        let args = create(schedule);
        let err = validate_create(&args).unwrap_err();
        assert!(err.contains("only valid for mcp_event"), "{err}");
    }

    let null_filter = create(json!({
        "type": "interval",
        "everyMs": 60_000,
        "filter": null
    }));
    assert!(validate_create(&null_filter).is_ok());
}
