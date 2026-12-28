//! Webhook routing of a scheduled task (bot sprint B-06): an optional natural-language
//! semantic filter that an LLM classifier evaluates after the JSON-path filters, and the delivery
//! mode. `run` (the default) starts an agent turn with the rendered prompt, as before. `post`
//! renders the prompt template and posts it to the task's bound thread as a notice without
//! starting an LLM turn. Posting to a board is not offered yet: the board API cannot mark a
//! member thread's post as untrusted data, and webhook text must never read as a member's own.
//!
//! The routing is stored beside the task row (`scheduled_tasks.webhook_routing_json`), not in
//! [super::StoredSchedule], so records written before B-06 read as the default (no semantic
//! filter, `run`).

use serde::{Deserialize, Serialize};

/// Maximum length (chars) of a semantic filter instruction.
pub const MAX_SEMANTIC_INSTRUCTION_CHARS: usize = 2_000;
/// Default minimum classifier confidence for a semantic filter match.
pub const DEFAULT_MIN_CONFIDENCE: f64 = 0.7;

fn default_min_confidence() -> f64 {
    DEFAULT_MIN_CONFIDENCE
}

/// A natural-language condition an LLM classifier checks against each webhook event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StoredSemanticFilter {
    /// What the event must be about, in plain language ("a failed deploy of the api service").
    pub instruction: String,
    /// The classifier must say the event matches with at least this confidence (0..=1).
    #[serde(default = "default_min_confidence")]
    pub min_confidence: f64,
}

/// How an admitted webhook delivery reaches its target.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoredWebhookDeliveryMode {
    /// Start an agent turn with the rendered prompt (the behaviour before B-06).
    #[default]
    Run,
    /// Post the rendered template to the bound thread without starting an LLM turn.
    Post,
}

impl StoredWebhookDeliveryMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Run => "run",
            Self::Post => "post",
        }
    }

    fn is_run(&self) -> bool {
        *self == Self::Run
    }
}

/// Per-task webhook routing. The default value means "no routing configured".
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StoredWebhookRouting {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub semantic_filter: Option<StoredSemanticFilter>,
    #[serde(default, skip_serializing_if = "StoredWebhookDeliveryMode::is_run")]
    pub delivery_mode: StoredWebhookDeliveryMode,
}

impl StoredWebhookRouting {
    /// Whether nothing is configured (stored as NULL).
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Trims the instruction and checks the bounds. `bound_thread_id` is the task's binding after
    /// the same write: `post` needs a thread to post to.
    pub fn validate_and_normalize(mut self, bound_thread_id: Option<&str>) -> Result<Self, String> {
        if let Some(filter) = self.semantic_filter.as_mut() {
            let instruction = filter.instruction.trim();
            if instruction.is_empty() {
                return Err("semanticFilter.instruction must not be blank".into());
            }
            if instruction.chars().count() > MAX_SEMANTIC_INSTRUCTION_CHARS {
                return Err(format!(
                    "semanticFilter.instruction must be at most {MAX_SEMANTIC_INSTRUCTION_CHARS} characters"
                ));
            }
            filter.instruction = instruction.to_owned();
            if !filter.min_confidence.is_finite() || !(0.0..=1.0).contains(&filter.min_confidence) {
                return Err("semanticFilter.minConfidence must be a number from 0 to 1".into());
            }
        }
        if self.delivery_mode == StoredWebhookDeliveryMode::Post
            && bound_thread_id.is_none_or(|id| id.trim().is_empty())
        {
            return Err(
                "deliveryMode \"post\" needs a bound thread (bindToCurrentThread: true): the template is posted there"
                    .into(),
            );
        }
        Ok(self)
    }
}

/// A field-level change to a task's routing, applied to the stored routing inside the locked
/// update (B-06): `None` keeps a field, `Some(None)` clears it, `Some(Some(v))` sets it. A concurrent edit
/// of another field is never lost to an earlier copy of the whole routing.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WebhookRoutingPatch {
    pub semantic_filter: Option<Option<StoredSemanticFilter>>,
    pub delivery_mode: Option<Option<StoredWebhookDeliveryMode>>,
}

impl WebhookRoutingPatch {
    /// The routing after this patch; `None` when nothing is left configured.
    pub fn apply(&self, existing: Option<StoredWebhookRouting>) -> Option<StoredWebhookRouting> {
        let mut routing = existing.unwrap_or_default();
        if let Some(filter) = &self.semantic_filter {
            routing.semantic_filter = filter.clone();
        }
        if let Some(mode) = self.delivery_mode {
            routing.delivery_mode = mode.unwrap_or_default();
        }
        (!routing.is_default()).then_some(routing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_patch_changes_only_the_fields_it_names() {
        let stored = StoredWebhookRouting {
            semantic_filter: Some(StoredSemanticFilter {
                instruction: "failed deploy".into(),
                min_confidence: 0.6,
            }),
            delivery_mode: StoredWebhookDeliveryMode::Post,
        };
        let mode_only = WebhookRoutingPatch {
            delivery_mode: Some(Some(StoredWebhookDeliveryMode::Run)),
            ..Default::default()
        };
        let after = mode_only.apply(Some(stored.clone())).unwrap();
        assert_eq!(after.semantic_filter, stored.semantic_filter);
        assert_eq!(after.delivery_mode, StoredWebhookDeliveryMode::Run);
        let clear_filter = WebhookRoutingPatch {
            semantic_filter: Some(None),
            ..Default::default()
        };
        let after = clear_filter.apply(Some(stored.clone())).unwrap();
        assert_eq!(after.semantic_filter, None);
        assert_eq!(after.delivery_mode, StoredWebhookDeliveryMode::Post);
        let clear_all = WebhookRoutingPatch {
            semantic_filter: Some(None),
            delivery_mode: Some(None),
        };
        assert_eq!(clear_all.apply(Some(stored.clone())), None);
        assert_eq!(
            WebhookRoutingPatch::default().apply(Some(stored.clone())),
            Some(stored)
        );
        assert_eq!(WebhookRoutingPatch::default().apply(None), None);
    }

    fn semantic(instruction: &str, min_confidence: f64) -> StoredWebhookRouting {
        StoredWebhookRouting {
            semantic_filter: Some(StoredSemanticFilter {
                instruction: instruction.into(),
                min_confidence,
            }),
            ..Default::default()
        }
    }

    #[test]
    fn default_routing_serializes_empty_and_reads_back() {
        let routing = StoredWebhookRouting::default();
        assert!(routing.is_default());
        assert_eq!(serde_json::to_string(&routing).unwrap(), "{}");
        let parsed: StoredWebhookRouting = serde_json::from_str("{}").unwrap();
        assert_eq!(parsed, routing);
        let filter: StoredSemanticFilter =
            serde_json::from_str(r#"{"instruction":"deploy failed"}"#).unwrap();
        assert_eq!(filter.min_confidence, DEFAULT_MIN_CONFIDENCE);
    }

    #[test]
    fn validation_trims_and_bounds_the_semantic_filter() {
        let ok = semantic("  failed deploy  ", 0.5)
            .validate_and_normalize(None)
            .unwrap();
        assert_eq!(ok.semantic_filter.unwrap().instruction, "failed deploy");
        assert!(semantic("   ", 0.5).validate_and_normalize(None).is_err());
        assert!(semantic("x", 1.5).validate_and_normalize(None).is_err());
        assert!(semantic("x", -0.1).validate_and_normalize(None).is_err());
        assert!(
            semantic("x", f64::NAN)
                .validate_and_normalize(None)
                .is_err()
        );
        let long = "a".repeat(MAX_SEMANTIC_INSTRUCTION_CHARS + 1);
        assert!(semantic(&long, 0.5).validate_and_normalize(None).is_err());
    }

    #[test]
    fn post_mode_needs_a_bound_thread() {
        let post = StoredWebhookRouting {
            delivery_mode: StoredWebhookDeliveryMode::Post,
            ..Default::default()
        };
        assert!(post.clone().validate_and_normalize(None).is_err());
        assert!(post.clone().validate_and_normalize(Some("  ")).is_err());
        assert!(post.validate_and_normalize(Some("thr-1")).is_ok());
        assert!(
            serde_json::from_str::<StoredWebhookRouting>(
                r#"{"deliveryMode":"post","postBoardId":"b"}"#
            )
            .is_err(),
            "unknown fields are refused"
        );
    }

    mod service {
        use super::super::*;
        use crate::scheduled_tasks::{
            CreateTaskRequest, ScheduleError, ScheduledTaskService, StoredSchedule,
            UpdateTaskRequest,
        };

        fn webhook() -> StoredSchedule {
            StoredSchedule::Webhook {
                signature: None,
                max_delivery_age_minutes: None,
                dedupe: None,
                filters: None,
                allow_checks_without_pull_request: None,
                capture_mode: None,
            }
        }

        fn post_routing() -> StoredWebhookRouting {
            StoredWebhookRouting {
                semantic_filter: Some(StoredSemanticFilter {
                    instruction: " a failed deploy ".into(),
                    min_confidence: 0.6,
                }),
                delivery_mode: StoredWebhookDeliveryMode::Post,
            }
        }

        fn create(
            svc: &ScheduledTaskService,
            bound: Option<&str>,
            schedule: StoredSchedule,
            routing: Option<StoredWebhookRouting>,
        ) -> Result<String, ScheduleError> {
            svc.create_task(CreateTaskRequest {
                project_id: "p".into(),
                title: "hook".into(),
                prompt: "Deploy {{body.status}}".into(),
                bound_thread_id: bound.map(str::to_owned),
                schedule,
                webhook_routing: routing,
                ..Default::default()
            })
            .map(|view| view.scheduled_task_id)
        }

        #[test]
        fn routing_is_stored_normalized_and_shown_on_every_view() {
            let svc = ScheduledTaskService::in_memory(None).unwrap();
            let id = create(&svc, Some("thr-1"), webhook(), Some(post_routing())).unwrap();
            let stored = svc.webhook_routing(&id).unwrap().unwrap();
            assert_eq!(
                stored.semantic_filter.as_ref().unwrap().instruction,
                "a failed deploy"
            );
            assert_eq!(stored.delivery_mode, StoredWebhookDeliveryMode::Post);
            let view = svc.get_task_view(&id).unwrap().unwrap();
            assert_eq!(view.webhook_routing.as_ref(), Some(&stored));
            let listed = svc.list_tasks(Some("p")).unwrap();
            assert_eq!(listed[0].webhook_routing.as_ref(), Some(&stored));
            let json = serde_json::to_value(&view).unwrap();
            assert_eq!(json["webhookRouting"]["deliveryMode"], "post");
            assert_eq!(
                json["webhookRouting"]["semanticFilter"]["minConfidence"],
                0.6
            );

            // WebSocket clients read it at the top level: older ones refuse a schedule field they do not know.
            let wire: goat2_contracts::ScheduledTaskView = view.into();
            let wire = serde_json::to_value(wire).unwrap();
            assert_eq!(wire["deliveryMode"], "post");
            assert_eq!(
                wire["semanticFilter"],
                serde_json::json!({"instruction": "a failed deploy", "minConfidence": 0.6})
            );
            assert_eq!(wire["schedule"], serde_json::json!({"type": "webhook"}));

            // A task without routing shows none and stores NULL.
            let plain =
                create(&svc, None, webhook(), Some(StoredWebhookRouting::default())).unwrap();
            assert_eq!(svc.webhook_routing(&plain).unwrap(), None);
            let plain_json =
                serde_json::to_value(svc.get_task_view(&plain).unwrap().unwrap()).unwrap();
            assert!(plain_json.get("webhookRouting").is_none());
        }

        #[test]
        fn invalid_routing_refuses_the_whole_create() {
            let svc = ScheduledTaskService::in_memory(None).unwrap();
            let unbound = create(&svc, None, webhook(), Some(post_routing()));
            assert!(
                matches!(unbound, Err(ScheduleError::InvalidRequest(m)) if m.contains("bound thread"))
            );
            let interval = create(
                &svc,
                Some("thr-1"),
                StoredSchedule::Interval { every_ms: 60_000 },
                Some(post_routing()),
            );
            assert!(
                matches!(interval, Err(ScheduleError::InvalidRequest(m)) if m.contains("only to webhook"))
            );
            assert!(
                svc.list_tasks(None).unwrap().is_empty(),
                "nothing was stored"
            );
        }

        #[test]
        fn updates_keep_clear_revalidate_and_drop_routing() {
            let svc = ScheduledTaskService::in_memory(None).unwrap();
            let id = create(&svc, Some("thr-1"), webhook(), Some(post_routing())).unwrap();

            // Omitted routing is kept across an unrelated edit.
            let view = svc
                .update_task(UpdateTaskRequest {
                    id: id.clone(),
                    title: Some("renamed".into()),
                    ..Default::default()
                })
                .unwrap();
            assert_eq!(
                view.webhook_routing.unwrap().delivery_mode,
                StoredWebhookDeliveryMode::Post
            );

            // Unbinding a post task is refused and changes nothing.
            let unbind = svc.update_task(UpdateTaskRequest {
                id: id.clone(),
                bound_thread_id: Some(None),
                ..Default::default()
            });
            assert!(matches!(unbind, Err(ScheduleError::InvalidRequest(_))));
            let task = svc.get_task(&id).unwrap().unwrap();
            assert_eq!(task.bound_thread_id.as_deref(), Some("thr-1"));
            assert_eq!(task.title, "renamed");

            // Some(None) clears.
            let cleared = svc
                .update_task(UpdateTaskRequest {
                    id: id.clone(),
                    webhook_routing: Some(None),
                    ..Default::default()
                })
                .unwrap();
            assert_eq!(cleared.webhook_routing, None);
            assert_eq!(svc.webhook_routing(&id).unwrap(), None);

            // A schedule that stops being a webhook drops its routing.
            svc.update_task(UpdateTaskRequest {
                id: id.clone(),
                webhook_routing: Some(Some(post_routing())),
                ..Default::default()
            })
            .unwrap();
            let interval = svc
                .update_task(UpdateTaskRequest {
                    id: id.clone(),
                    schedule: Some(StoredSchedule::Interval { every_ms: 60_000 }),
                    ..Default::default()
                })
                .unwrap();
            assert_eq!(interval.webhook_routing, None);
            assert_eq!(svc.webhook_routing(&id).unwrap(), None);
        }

        #[test]
        fn routing_survives_reopening_the_database() {
            let dir = tempfile::tempdir().unwrap();
            let id = {
                let svc = ScheduledTaskService::open(dir.path(), None).unwrap();
                create(&svc, Some("thr-1"), webhook(), Some(post_routing())).unwrap()
            };
            let svc = ScheduledTaskService::open(dir.path(), None).unwrap();
            assert_eq!(
                svc.webhook_routing(&id).unwrap().unwrap().delivery_mode,
                StoredWebhookDeliveryMode::Post
            );
        }
    }

    #[test]
    fn routing_only_triggers_and_patches_from_mcp_input() {
        use crate::core::mcp_ops::webhook_routing_patch;
        use crate::mcp::schedule::ScheduleTriggerInput;
        let trigger = |value: serde_json::Value| -> ScheduleTriggerInput {
            serde_json::from_value(value).unwrap()
        };
        let mode_only = trigger(serde_json::json!({"type": "webhook", "deliveryMode": "post"}));
        assert!(mode_only.is_routing_only());
        assert_eq!(
            webhook_routing_patch(&mode_only),
            Some(WebhookRoutingPatch {
                semantic_filter: None,
                delivery_mode: Some(Some(StoredWebhookDeliveryMode::Post)),
            })
        );
        let cleared = trigger(serde_json::json!({"type": "webhook", "semanticFilter": null}));
        assert!(cleared.is_routing_only());
        assert_eq!(
            webhook_routing_patch(&cleared).unwrap().semantic_filter,
            Some(None)
        );
        // Any trigger option, a null signature included, makes it a full trigger replacement.
        for full in [
            serde_json::json!({"type": "webhook", "deliveryMode": "post", "signature": null}),
            serde_json::json!({"type": "webhook", "deliveryMode": "post", "filters": []}),
            serde_json::json!({"type": "webhook", "deliveryMode": "post", "captureMode": true}),
            serde_json::json!({"type": "webhook"}),
        ] {
            assert!(!trigger(full.clone()).is_routing_only(), "{full}");
        }
        let interval = trigger(serde_json::json!({"type": "interval", "everyMs": 60000}));
        assert!(!interval.is_routing_only());
        assert_eq!(webhook_routing_patch(&interval), None);
    }

    #[test]
    fn a_routing_patch_is_applied_to_the_routing_as_stored() {
        use crate::scheduled_tasks::{
            CreateTaskRequest, ScheduledTaskService, StoredSchedule, UpdateTaskRequest,
        };
        let svc = ScheduledTaskService::in_memory(None).unwrap();
        let id = svc
            .create_task(CreateTaskRequest {
                project_id: "p".into(),
                title: "hook".into(),
                prompt: "x".into(),
                bound_thread_id: Some("thr-1".into()),
                schedule: StoredSchedule::Webhook {
                    signature: None,
                    max_delivery_age_minutes: None,
                    dedupe: None,
                    filters: None,
                    allow_checks_without_pull_request: None,
                    capture_mode: None,
                },
                webhook_routing: Some(StoredWebhookRouting {
                    semantic_filter: Some(StoredSemanticFilter {
                        instruction: "failed deploy".into(),
                        min_confidence: 0.6,
                    }),
                    delivery_mode: StoredWebhookDeliveryMode::Run,
                }),
                ..Default::default()
            })
            .unwrap()
            .scheduled_task_id;
        // Another writer changed the filter after this caller read the task: the patch only
        // touches the delivery mode, so that edit survives.
        svc.update_task(UpdateTaskRequest {
            id: id.clone(),
            webhook_routing: Some(Some(StoredWebhookRouting {
                semantic_filter: Some(StoredSemanticFilter {
                    instruction: "failed prod deploy".into(),
                    min_confidence: 0.8,
                }),
                delivery_mode: StoredWebhookDeliveryMode::Run,
            })),
            ..Default::default()
        })
        .unwrap();
        let view = svc
            .update_task(UpdateTaskRequest {
                id: id.clone(),
                webhook_routing_patch: Some(WebhookRoutingPatch {
                    delivery_mode: Some(Some(StoredWebhookDeliveryMode::Post)),
                    ..Default::default()
                }),
                ..Default::default()
            })
            .unwrap();
        let routing = view.webhook_routing.unwrap();
        assert_eq!(routing.delivery_mode, StoredWebhookDeliveryMode::Post);
        assert_eq!(
            routing.semantic_filter.unwrap().instruction,
            "failed prod deploy"
        );
    }
}
