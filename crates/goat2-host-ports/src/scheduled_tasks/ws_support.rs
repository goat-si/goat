//! What the wire can ask of a scheduled task before this host can do it. The contracts landed ahead of the work, so
//! each unfinished part is refused here, in one place: accepting it would drop a filter, an end or a grace period
//! without a word. The change that adds a part removes its refusal.

use goat2_contracts::{
    ScheduledTaskSchedule, ScheduledTaskWebhookCoalesceMode, ScheduledTaskWebhookDeliveryMode,
    ScheduledTaskWebhookFilter, ScheduledTaskWebhookFilterOp,
};

use crate::api::{Command, CommandError, Reason, command_error};

/// `frame` again when this host can do all it asks, else `invalid_request` that names the part it cannot do.
#[allow(clippy::result_large_err)] // reason: wire command error envelope
pub fn accept(frame: Command) -> Result<Command, CommandError> {
    match unfinished(&frame) {
        None => Ok(frame),
        Some(part) => Err(command_error(
            Reason::InvalidRequest,
            format!("this host does not support {part} yet"),
        )),
    }
}

fn unfinished(frame: &Command) -> Option<&'static str> {
    match frame {
        Command::CreateScheduledTask {
            schedule,
            expires_at,
            ..
        } => unfinished_schedule(schedule, false)
            .or_else(|| expires_at.is_some().then_some("expiresAt")),
        Command::UpdateScheduledTask {
            schedule,
            expires_at,
            ..
        } => schedule
            .as_ref()
            .and_then(|schedule| unfinished_schedule(schedule, true))
            .or_else(|| expires_at.is_some().then_some("expiresAt")),
        Command::RotateWebhookToken {
            grace_period_seconds,
            ..
        }
        | Command::RotateScheduledTaskWebhookToken {
            grace_period_seconds,
            ..
        } => grace_period_seconds
            .is_some_and(|seconds| seconds > 0)
            .then_some("gracePeriodSeconds"),
        Command::ReplayWebhookDelivery {
            payload_override, ..
        } => payload_override.is_some().then_some("payloadOverride"),
        _ => None,
    }
}

/// On an `update`, null and `run` change the stored routing too; on a create they ask for what happens anyway.
fn unfinished_schedule(schedule: &ScheduledTaskSchedule, update: bool) -> Option<&'static str> {
    let filters = match schedule {
        ScheduledTaskSchedule::Webhook {
            dedupe,
            filters,
            semantic_filter,
            delivery_mode,
            post_template,
            ..
        } => {
            let batch = Some(ScheduledTaskWebhookCoalesceMode::Batch);
            if dedupe.as_ref().is_some_and(|d| d.coalesce_mode == batch) {
                return Some("coalesceMode \"batch\"");
            }
            if semantic_filter
                .as_ref()
                .is_some_and(|f| update || f.is_some())
            {
                return Some("semanticFilter");
            }
            let post = Some(ScheduledTaskWebhookDeliveryMode::Post);
            if delivery_mode.is_some_and(|mode| update || mode == post) {
                return Some("deliveryMode");
            }
            if post_template
                .as_ref()
                .is_some_and(|t| update || t.is_some())
            {
                return Some("postTemplate");
            }
            filters.as_ref()
        }
        ScheduledTaskSchedule::AppEvent { filters, .. } => filters.as_ref(),
        ScheduledTaskSchedule::McpEvent { filter, .. } => {
            filter.as_ref().and_then(|f| f.payload.as_ref())
        }
        ScheduledTaskSchedule::ThreadEvent { filter, .. } => {
            filter.as_ref().and_then(|f| f.payload.as_ref())
        }
        ScheduledTaskSchedule::Interval { .. } | ScheduledTaskSchedule::FixedTime { .. } => None,
    };
    filters?.iter().find_map(unfinished_filter)
}

fn unfinished_filter(filter: &ScheduledTaskWebhookFilter) -> Option<&'static str> {
    use ScheduledTaskWebhookFilterOp as Op;
    match filter.op {
        Op::Contains => Some("the filter operator contains"),
        Op::NotContains => Some("the filter operator notContains"),
        Op::ContainsIgnoreCase => Some("the filter operator containsIgnoreCase"),
        Op::Regex => Some("the filter operator regex"),
        Op::Equals | Op::NotEquals | Op::StartsWith | Op::In | Op::Exists => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scheduled_tasks::{StoredSchedule, StoredWebhookFilter};
    use serde_json::{Value, json};

    #[allow(clippy::result_large_err)] // reason: the error of [accept], as is
    fn check(kind: &str, extra: Value) -> Result<Command, CommandError> {
        let mut frame = json!({"type": kind, "reqId": "r", "clientRequestId": "c"});
        frame
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        accept(serde_json::from_value(frame).unwrap())
    }

    fn refused(kind: &str, extra: Value, part: &str) {
        let error = check(kind, extra.clone()).expect_err(part);
        assert_eq!(error.reason, "invalid_request", "{extra}");
        assert!(error.message.contains(part), "{part}: {}", error.message);
    }

    #[test]
    fn a_part_this_host_cannot_do_is_refused_by_name() {
        for (field, value) in [
            ("semanticFilter", json!({"instruction": "x"})),
            ("deliveryMode", json!("post")),
            ("postTemplate", json!("t")),
        ] {
            let schedule = json!({"type": "webhook", field: value});
            refused(
                "create_scheduled_task",
                json!({"prompt": "p", "schedule": schedule}),
                field,
            );
            refused(
                "update_scheduled_task",
                json!({"scheduledTaskId": "s", "schedule": schedule}),
                field,
            );
            let clear = json!({"type": "webhook", field: null});
            refused(
                "update_scheduled_task",
                json!({"scheduledTaskId": "s", "schedule": clear}),
                field,
            );
            assert!(
                check(
                    "create_scheduled_task",
                    json!({"prompt": "p", "schedule": clear})
                )
                .is_ok()
            );
        }
        let batch = json!({"type": "webhook", "dedupe": {"coalesceMode": "batch"}});
        refused(
            "create_scheduled_task",
            json!({"prompt": "p", "schedule": batch}),
            "coalesceMode",
        );
        let end = json!("2027-01-31T09:00:00Z");
        let interval = json!({"type": "interval", "everyMs": 60_000});
        refused(
            "create_scheduled_task",
            json!({"prompt": "p", "schedule": interval, "expiresAt": end}),
            "expiresAt",
        );
        refused(
            "update_scheduled_task",
            json!({"scheduledTaskId": "s", "expiresAt": null}),
            "expiresAt",
        );
        for kind in [
            "rotate_webhook_token",
            "rotate_scheduled_task_webhook_token",
        ] {
            refused(
                kind,
                json!({"scheduledTaskId": "s", "gracePeriodSeconds": 60}),
                "gracePeriodSeconds",
            );
        }
        refused(
            "replay_webhook_delivery",
            json!({"scheduledTaskId": "s", "deliveryId": "d", "payloadOverride": "{}"}),
            "payloadOverride",
        );
    }

    /// Every trigger with payload filters is covered, and a filter that slips past still lets nothing through.
    #[test]
    fn new_filter_operators_never_widen_a_trigger() {
        for op in ["contains", "notContains", "containsIgnoreCase", "regex"] {
            let filter = json!({"path": "a", "op": op, "value": "x"});
            for schedule in [
                json!({"type": "webhook", "filters": [filter]}),
                json!({"type": "app_event", "provider": "slack", "connectionId": "c", "eventType": "message",
                    "filters": [filter]}),
                json!({"type": "mcp_event", "server": "s", "eventKind": "notification",
                    "filter": {"payload": [filter]}}),
                json!({"type": "thread_event", "eventKind": "thread.completed", "filter": {"payload": [filter]}}),
            ] {
                refused(
                    "create_scheduled_task",
                    json!({"prompt": "p", "schedule": schedule}),
                    op,
                );
            }
            let wire: ScheduledTaskWebhookFilter = serde_json::from_value(filter).unwrap();
            let stored = [StoredWebhookFilter::from(wire)];
            for payload in [json!({"a": "x"}), json!({"a": "y"}), json!({})] {
                let failed = crate::scheduled_tasks::webhook_template::failed_payload_filter(
                    &stored, &payload,
                );
                assert_eq!(failed, Some(0), "{op} {payload}");
            }
        }
    }

    /// A preset the gateway cannot verify must not be saved: the stored schedule's allowlist refuses it.
    #[test]
    fn a_signature_preset_without_a_verifier_is_not_stored() {
        for scheme in ["stripe", "linear", "gitlab_token", "vercel_sha1"] {
            let wire: ScheduledTaskSchedule = serde_json::from_value(
                json!({"type": "webhook", "signature": {"header": "x-sig", "scheme": scheme}}),
            )
            .unwrap();
            assert!(
                StoredSchedule::from(wire).validate_and_normalize().is_err(),
                "{scheme}"
            );
        }
    }

    #[test]
    fn what_older_clients_send_passes() {
        let schedule = json!({"type": "webhook", "dedupe": {"coalesceKey": "a", "coalesceMode": "latest"},
            "filters": [{"path": "a", "op": "equals", "value": "x"}]});
        assert!(
            check(
                "create_scheduled_task",
                json!({"prompt": "p", "schedule": schedule})
            )
            .is_ok()
        );
        assert!(
            check(
                "update_scheduled_task",
                json!({"scheduledTaskId": "s", "schedule": schedule})
            )
            .is_ok()
        );
        for grace in [
            json!({"scheduledTaskId": "s"}),
            json!({"scheduledTaskId": "s", "gracePeriodSeconds": 0}),
        ] {
            assert!(check("rotate_webhook_token", grace).is_ok());
        }
        assert!(
            check(
                "replay_webhook_delivery",
                json!({"scheduledTaskId": "s", "deliveryId": "d"})
            )
            .is_ok()
        );
    }

    fn dedupe(kind: &str, extra: Value) -> Value {
        let mut frame = json!({"type": kind, "reqId": "r", "clientRequestId": "c"});
        frame
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        crate::core::dedupe_cache::dedupe_args(&serde_json::from_value(frame).unwrap())
    }

    /// A repeat of a clientRequestId answers from the cache before [accept] runs, so a changed scheme must read
    /// as a different request, never as the earlier success.
    #[test]
    fn a_retry_with_another_scheme_is_a_different_request() {
        let update = |scheme: &str| {
            let signature = json!({"header": "x-sig", "scheme": scheme});
            let schedule = json!({"type": "webhook", "signature": signature});
            dedupe(
                "update_scheduled_task",
                json!({"scheduledTaskId": "s", "schedule": schedule}),
            )
        };
        assert_eq!(update("hmac"), update("hmac"));
        assert_ne!(update("hmac"), update("stripe"));
    }

    /// The scheme stays out of the view's closed signature, where older clients refuse a field they do not know.
    #[test]
    fn a_view_never_carries_the_scheme_in_its_signature() {
        let wire: ScheduledTaskSchedule = serde_json::from_value(
            json!({"type": "webhook", "signature": {"header": "x-sig", "scheme": "github"}}),
        )
        .unwrap();
        let shown = ScheduledTaskSchedule::from(StoredSchedule::from(wire));
        let shown = serde_json::to_value(shown).unwrap();
        assert_eq!(
            shown["signature"],
            json!({"header": "x-sig", "secretSet": false})
        );
    }

    #[test]
    fn an_edited_replay_body_is_kept_only_as_a_digest() {
        let replay = |body: &str| {
            let extra = json!({"scheduledTaskId": "s", "deliveryId": "d", "payloadOverride": body});
            dedupe("replay_webhook_delivery", extra)
        };
        let kept = replay("BODY-CANARY-1");
        assert!(!kept.to_string().contains("BODY-CANARY"));
        assert_eq!(kept, replay("BODY-CANARY-1"));
        assert_ne!(kept, replay("BODY-CANARY-2"));
    }
}
