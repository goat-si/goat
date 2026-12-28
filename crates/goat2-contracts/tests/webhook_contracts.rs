//! Webhook routine contracts shared by the desktop UI, MCP and the host: provider presets, text and regex filters,
//! semantic filter and delivery mode, secret rotation with a grace window, edit-and-replay and the public route
//! status. JSON in and out: what an older build sent still reads the same.

use std::sync::LazyLock;

use goat2_contracts::codegen::{self, SCHEMA_DIR, TS_DIR};
use goat2_contracts::{
    ClientFrame, CommandValue, ScheduledTaskSchedule, ScheduledTaskView,
    ScheduledTaskWebhookDelivery, ScheduledTaskWebhookFilter,
};
use serde_json::{Value, json};

fn frame(kind: &str, extra: Value) -> Value {
    let mut frame = json!({"type": kind, "reqId": "r", "clientRequestId": "c"});
    frame
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    frame
}

static SCHEMA: LazyLock<jsonschema::Validator> = LazyLock::new(|| {
    let files = codegen::render_json_schemas();
    let schema: Value =
        serde_json::from_str(&files[&format!("{SCHEMA_DIR}/ClientFrame.schema.json")]).unwrap();
    jsonschema::validator_for(&schema).unwrap()
});

/// Whether the host's decoder takes the frame; the published JSON Schema must say the same.
fn accepts(frame: &Value) -> bool {
    let by_schema = SCHEMA.is_valid(frame);
    let decoded = serde_json::from_value::<ClientFrame>(frame.clone());
    assert_eq!(
        by_schema,
        decoded.is_ok(),
        "schema and decoder disagree: {frame}"
    );
    if let Ok(decoded) = &decoded {
        assert_eq!(&serde_json::to_value(decoded).unwrap(), frame, "round trip");
    }
    decoded.is_ok()
}

fn create(schedule: Value) -> Value {
    frame(
        "create_scheduled_task",
        json!({"prompt": "Deploy {{body.id}}", "schedule": schedule}),
    )
}

fn task_view(extra: Value) -> Value {
    let mut view = json!({
        "routineMode": null, "scheduledTaskId": "sched_1", "title": "Hook", "prompt": "p", "enabled": true,
        "projectId": "default", "boundThreadId": null, "freshSession": false, "schedule": {"type": "webhook"},
        "notificationPolicy": "all_runs", "nextRunAt": null, "lastRunStatus": "never", "lastRun": null,
        "recentRuns": [], "recentRunsIncomplete": false, "lastRunError": null, "runCount": 0, "lastRunAt": null,
        "webhookUrl": null, "webhookUrlUnavailableReason": null, "webhookSignature": null,
        "webhookSignatureSecretRef": null
    });
    view.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    view
}

#[test]
fn provider_presets_are_accepted_as_signature_schemes() {
    for scheme in [
        "hmac",
        "github",
        "slack",
        "standard_webhooks",
        "stripe",
        "linear",
        "gitlab_token",
        "vercel_sha1",
    ] {
        let raw =
            create(json!({"type": "webhook", "signature": {"header": "x-sig", "scheme": scheme}}));
        let decoded =
            serde_json::from_value::<ClientFrame>(raw).unwrap_or_else(|e| panic!("{scheme}: {e}"));
        let ClientFrame::CreateScheduledTask {
            schedule: ScheduledTaskSchedule::Webhook { signature, .. },
            ..
        } = decoded
        else {
            panic!("a webhook schedule");
        };
        let stored = signature.unwrap().scheme.unwrap();
        assert_eq!(serde_json::to_value(stored).unwrap(), scheme);
    }
    let unknown = create(json!({"type": "webhook", "signature": {"header": "x", "scheme": "md5"}}));
    assert!(serde_json::from_value::<ClientFrame>(unknown).is_err());
}

#[test]
fn text_and_regex_filters_need_a_bounded_text_value() {
    let with = |filter: Value| create(json!({"type": "webhook", "filters": [filter]}));
    for op in ["contains", "notContains", "containsIgnoreCase", "regex"] {
        assert!(
            accepts(&with(
                json!({"path": "body.title", "op": op, "value": "deploy"})
            )),
            "{op}"
        );
        for bad in [
            json!({"path": "body.title", "op": op}),
            json!({"path": "body.title", "op": op, "value": ""}),
            json!({"path": "body.title", "op": op, "value": 7}),
            json!({"path": "body.title", "op": op, "value": null}),
        ] {
            assert!(!accepts(&with(bad.clone())), "{bad}");
        }
    }
    let regex =
        |chars: usize| with(json!({"path": "body.t", "op": "regex", "value": "é".repeat(chars)}));
    assert!(accepts(&regex(256)), "the limit counts characters");
    assert!(!accepts(&regex(257)));
}

#[test]
fn the_earlier_filter_operators_read_as_before() {
    for filter in [
        json!({"path": "body.a", "op": "equals", "value": "x".repeat(300)}),
        json!({"path": "body.a", "op": "notEquals"}),
        json!({"path": "body.a", "op": "startsWith", "value": "v"}),
        json!({"path": "body.a", "op": "in", "value": ["a", 1]}),
        json!({"path": "body.a", "op": "exists"}),
    ] {
        let read: ScheduledTaskWebhookFilter = serde_json::from_value(filter.clone()).unwrap();
        assert_eq!(serde_json::to_value(read).unwrap(), filter);
    }
    let extra = json!({"path": "body.a", "op": "exists", "surprise": 1});
    assert!(serde_json::from_value::<ScheduledTaskWebhookFilter>(extra).is_err());
}

#[test]
fn coalesce_mode_is_latest_or_batch() {
    let with = |dedupe: Value| create(json!({"type": "webhook", "dedupe": dedupe}));
    assert!(accepts(&with(json!({"coalesceKey": "body.id"}))));
    assert!(accepts(&with(
        json!({"coalesceKey": "body.id", "coalesceMode": "latest"})
    )));
    assert!(accepts(&with(
        json!({"coalesceKey": "body.id", "coalesceMode": "batch"})
    )));
    assert!(!accepts(&with(json!({"coalesceMode": "oldest"}))));
    assert!(!accepts(&with(json!({"coalesceMode": null}))));
}

/// The MCP tools already name these fields semanticFilter.instruction, minConfidence and deliveryMode.
#[test]
fn a_webhook_schedule_carries_the_routing_the_mcp_tools_take() {
    let with = |extra: Value| {
        let mut schedule = json!({"type": "webhook"});
        schedule
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        create(schedule)
    };
    for good in [
        json!({"semanticFilter": {"instruction": "a failed deploy"}}),
        json!({"semanticFilter": {"instruction": "a failed deploy", "minConfidence": 0.8, "model": "small"}}),
        json!({"semanticFilter": null, "deliveryMode": null, "postTemplate": null}),
        json!({"deliveryMode": "run"}),
        json!({"deliveryMode": "post", "postTemplate": "Deploy {{body.id}} failed"}),
    ] {
        assert!(accepts(&with(good.clone())), "{good}");
    }
    for bad in [
        json!({"semanticFilter": {}}),
        json!({"semanticFilter": {"instruction": ""}}),
        json!({"semanticFilter": {"instruction": "x".repeat(2_001)}}),
        json!({"semanticFilter": {"instruction": "x", "minConfidence": 1.1}}),
        json!({"semanticFilter": {"instruction": "x", "minConfidence": -0.1}}),
        json!({"semanticFilter": {"instruction": "x", "model": ""}}),
        json!({"semanticFilter": {"instruction": "x", "minConfidence": null}}),
        json!({"semanticFilter": {"instruction": "x", "model": null}}),
        json!({"semanticFilter": {"instruction": "x", "prompt": "y"}}),
        json!({"deliveryMode": "board"}),
        json!({"postTemplate": ""}),
    ] {
        assert!(!accepts(&with(bad.clone())), "{bad}");
    }
}

/// An omitted field keeps the stored value on update, so an older client's edit never clears it; null clears.
#[test]
fn omitted_and_null_routing_fields_stay_apart() {
    let read = |raw: Value| match serde_json::from_value::<ScheduledTaskSchedule>(raw).unwrap() {
        ScheduledTaskSchedule::Webhook {
            semantic_filter,
            delivery_mode,
            post_template,
            ..
        } => (semantic_filter, delivery_mode, post_template),
        other => panic!("{other:?}"),
    };
    assert_eq!(read(json!({"type": "webhook"})), (None, None, None));
    assert_eq!(
        read(
            json!({"type": "webhook", "semanticFilter": null, "deliveryMode": null, "postTemplate": null})
        ),
        (Some(None), Some(None), Some(None))
    );
}

#[test]
fn an_end_is_written_on_create_and_update_and_null_removes_it() {
    let interval = json!({"type": "interval", "everyMs": 60_000});
    let create = |at: Value| {
        frame(
            "create_scheduled_task",
            json!({"prompt": "p", "schedule": interval, "expiresAt": at}),
        )
    };
    let update = |at: Value| {
        frame(
            "update_scheduled_task",
            json!({"scheduledTaskId": "s", "expiresAt": at}),
        )
    };
    assert!(accepts(&create(json!("2027-01-31T18:00:00+09:00"))));
    assert!(accepts(&update(json!("2027-01-31T09:00:00Z"))));
    assert!(accepts(&update(Value::Null)));
    assert!(!accepts(&create(Value::Null)));
    for bad in ["", "tomorrow", "2027-01-31", "2027-01-31T18:00:00"] {
        assert!(!accepts(&create(json!(bad))), "{bad:?}");
        assert!(!accepts(&update(json!(bad))), "{bad:?}");
    }
}

#[test]
fn a_view_reports_routing_grace_and_public_route_and_older_views_still_read() {
    let old = task_view(json!({}));
    let read: ScheduledTaskView = serde_json::from_value(old.clone()).unwrap();
    assert_eq!(
        serde_json::to_value(read).unwrap(),
        old,
        "nothing new is written when unset"
    );
    let new = task_view(json!({
        "semanticFilter": {"instruction": "a failed deploy", "minConfidence": 0.7},
        "deliveryMode": "post",
        "postTemplate": "Deploy failed",
        "expiresAt": "2027-01-31T09:00:00Z",
        "previousSecretGraceUntil": "2027-01-02T09:00:00Z",
        "publicRouteActive": true,
        "publicRouteStatus": "active"
    }));
    let read: ScheduledTaskView = serde_json::from_value(new.clone()).unwrap();
    assert_eq!(serde_json::to_value(read).unwrap(), new);
}

#[test]
fn a_delivery_tells_why_it_was_refused_and_what_it_replays() {
    let old = json!({
        "id": "d1", "taskId": "s", "receivedAt": "2027-01-01T00:00:00Z", "method": "POST", "contentType": null,
        "bodyBytes": 2, "outcome": "filtered", "signatureVerified": true, "pendingWindow": null,
        "firingAccepted": null, "missingFields": [], "error": null
    });
    let read: ScheduledTaskWebhookDelivery = serde_json::from_value(old.clone()).unwrap();
    assert_eq!(serde_json::to_value(read).unwrap(), old);
    let mut new = old;
    new.as_object_mut().unwrap().extend(
        json!({"filterReason": "body.action", "ingressRejected": true, "httpStatus": 401, "replayOfDeliveryId": "d0"})
            .as_object()
            .unwrap()
            .clone(),
    );
    let read: ScheduledTaskWebhookDelivery = serde_json::from_value(new.clone()).unwrap();
    assert_eq!(serde_json::to_value(read).unwrap(), new);
}

#[test]
fn both_rotations_take_a_grace_period_of_at_most_a_week() {
    for kind in [
        "rotate_webhook_token",
        "rotate_scheduled_task_webhook_token",
    ] {
        let rotate = |grace: Value| {
            frame(
                kind,
                json!({"scheduledTaskId": "s", "gracePeriodSeconds": grace}),
            )
        };
        assert!(
            accepts(&frame(kind, json!({"scheduledTaskId": "s"}))),
            "{kind}"
        );
        for good in [0, 86_400, 604_800] {
            assert!(accepts(&rotate(json!(good))), "{kind} {good}");
        }
        for bad in [
            json!(604_801),
            json!(-1),
            json!(1.5),
            json!("60"),
            Value::Null,
        ] {
            assert!(!accepts(&rotate(bad.clone())), "{kind} {bad}");
        }
    }
}

#[test]
fn a_rotation_receipt_keeps_the_grace_end_and_drops_the_secret() {
    let raw = json!({"scheduledTaskWebhookRotation": {
        "task": task_view(json!({})), "webhookSecretOnce": "whsec_canary", "secretAlreadyRevealed": false,
        "graceUntil": "2027-01-02T09:00:00Z"
    }});
    let value: CommandValue = serde_json::from_value(raw).unwrap();
    let rotation = value.scheduled_task_webhook_rotation.unwrap();
    assert!(!format!("{rotation:?}").contains("whsec_canary"));
    let kept = serde_json::to_value(rotation.scrubbed()).unwrap();
    assert_eq!(kept["graceUntil"], "2027-01-02T09:00:00Z");
    assert!(kept.get("webhookSecretOnce").is_none());
}

#[test]
fn a_replay_takes_an_edited_body_of_at_most_64_kib() {
    let replay = |body: Value| {
        frame(
            "replay_webhook_delivery",
            json!({"scheduledTaskId": "s", "deliveryId": "d", "payloadOverride": body}),
        )
    };
    assert!(accepts(&frame(
        "replay_webhook_delivery",
        json!({"scheduledTaskId": "s", "deliveryId": "d"})
    )));
    assert!(accepts(&replay(json!(""))));
    assert!(accepts(&replay(json!("x".repeat(65_536)))));
    assert!(!accepts(&replay(json!("x".repeat(65_537)))));
    assert!(!accepts(&replay(Value::Null)));
    // JSON Schema can only count characters; the decoder counts bytes and decides.
    assert!(accepts(&replay(json!("é".repeat(32_768)))));
    let multibyte = replay(json!("é".repeat(32_769)));
    assert!(SCHEMA.is_valid(&multibyte));
    assert!(serde_json::from_value::<ClientFrame>(multibyte).is_err());
}

#[test]
fn the_typescript_bindings_mark_every_addition_optional() {
    let files = codegen::render_typescript().unwrap();
    let ts = |name: &str| files[&format!("{TS_DIR}/{name}.ts")].clone();
    for (file, fields) in [
        (
            "ScheduledTaskView",
            &[
                "semanticFilter?:",
                "deliveryMode?:",
                "postTemplate?:",
                "previousSecretGraceUntil?:",
                "publicRouteActive?:",
                "publicRouteStatus?:",
            ][..],
        ),
        (
            "ScheduledTaskWebhookDelivery",
            &[
                "filterReason?:",
                "ingressRejected?:",
                "httpStatus?:",
                "replayOfDeliveryId?:",
            ][..],
        ),
        ("ScheduledTaskWebhookDedupe", &["coalesceMode?:"][..]),
        ("RotateWebhookTokenResult", &["graceUntil?:"][..]),
        (
            "ScheduledTaskSchedule",
            &["semanticFilter?:", "deliveryMode?:", "postTemplate?:"][..],
        ),
        (
            "ClientFrame",
            &["expiresAt?:", "gracePeriodSeconds?:", "payloadOverride?:"][..],
        ),
    ] {
        let text = ts(file);
        for field in fields {
            assert!(text.contains(field), "{file} {field}");
        }
    }
}
