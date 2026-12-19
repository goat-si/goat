//! Dry run of a webhook-triggered scheduled task against a sample payload (`schedule.test_filter`,
//! bot sprint B-06): JSON-path filters, the semantic classifier (when configured and asked for),
//! and the preview of what the delivery would render. Nothing is persisted and nothing fires: no
//! delivery record, no thread input, no notice.

use std::collections::BTreeMap;

use goat2_host_gateway::gateway::store::PendingWebhook;
use goat2_host_gateway::gateway::webhooks::scrub_webhook_headers;
use serde::Serialize;
use serde_json::Value;

use super::semantic_filter::{EventClassifier, SemanticDecision, evaluate};
use super::webhook_routing::{StoredWebhookDeliveryMode, StoredWebhookRouting};
use super::webhook_template::{filter_results, render_bounded, render_post};
use super::{StoredWebhookFilter, StoredWebhookFilterOp};

/// Maximum serialized size of a sample body.
pub const MAX_SAMPLE_BODY_BYTES: usize = 256 * 1024;
/// Maximum number of sample headers.
pub const MAX_SAMPLE_HEADERS: usize = 64;
/// The run-mode preview is bounded to this many bytes while it is built.
pub const MAX_PREVIEW_BYTES: usize = 64 * 1024;

/// A sample request as a caller describes it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WebhookSample {
    /// The body: a JSON string is sent as raw text, any other JSON value as its serialization.
    pub body: Value,
    pub headers: BTreeMap<String, String>,
    pub query: String,
}

/// The [PendingWebhook] the gateway would hand the runner for `sample`: headers pass the gateway's own
/// [scrub_webhook_headers] (lower-cased names, credential-named headers and the task's configured
/// `signature_header` redacted, internal relay headers dropped), and a JSON body without a content type
/// gets `application/json`.
pub fn sample_delivery(
    task_id: &str,
    sample: &WebhookSample,
    signature_header: Option<&str>,
) -> PendingWebhook {
    let mut headers = scrub_webhook_headers(&sample.headers, signature_header);
    let body = match &sample.body {
        Value::String(raw) => raw.clone().into_bytes(),
        Value::Null => Vec::new(),
        other => {
            headers
                .entry("content-type".into())
                .or_insert_with(|| "application/json".into());
            other.to_string().into_bytes()
        }
    };
    PendingWebhook {
        delivery_id: "dry-run".into(),
        webhook_id: task_id.to_owned(),
        body,
        headers,
        path: format!("/v1/hooks/{task_id}"),
        query: sample.query.clone(),
        received_at_ms: 0,
    }
}

/// What to dry-run: the task's (or the caller's override) filters, routing and prompt.
pub struct DryRunInput<'a> {
    pub filters: &'a [StoredWebhookFilter],
    pub routing: &'a StoredWebhookRouting,
    pub prompt: &'a str,
    pub bound_thread_id: Option<&'a str>,
    pub sample: &'a PendingWebhook,
    /// Whether to call the classifier (it costs one model call).
    pub evaluate_semantic_filter: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FilterCheck {
    pub index: usize,
    pub path: String,
    pub op: StoredWebhookFilterOp,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    pub passed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SemanticDryRun {
    pub instruction: String,
    pub min_confidence: f64,
    pub evaluated: bool,
    /// Why the classifier was not called.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decision: Option<SemanticDecision>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderedPreview {
    pub text: String,
    pub missing_fields: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum DryRunTarget {
    /// `run`: a fresh thread per delivery.
    NewThread,
    /// `run` on the bound thread, or `post` to its timeline.
    BoundThread { thread_id: String },
}

/// The dry-run answer. `wouldFire` is null when a configured semantic filter was not evaluated.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DryRunReport {
    pub dry_run: bool,
    pub filters: Vec<FilterCheck>,
    pub filters_passed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub semantic_filter: Option<SemanticDryRun>,
    pub would_fire: Option<bool>,
    pub delivery_mode: StoredWebhookDeliveryMode,
    pub target: DryRunTarget,
    pub rendered: RenderedPreview,
}

fn target(bound: Option<&str>) -> DryRunTarget {
    match bound {
        Some(thread) => DryRunTarget::BoundThread {
            thread_id: thread.to_owned(),
        },
        None => DryRunTarget::NewThread,
    }
}

/// Runs the admission checks of a webhook delivery on `input.sample` without side effects.
/// `classifier` is consulted only when a semantic filter is configured, the JSON filters pass
/// and `input.evaluate_semantic_filter` is set (the runner's order).
pub async fn dry_run(
    input: DryRunInput<'_>,
    classifier: Option<&dyn EventClassifier>,
) -> DryRunReport {
    let passed = filter_results(input.filters, input.sample);
    let filters_passed = passed.iter().all(|p| *p);
    let filters = input
        .filters
        .iter()
        .zip(passed)
        .enumerate()
        .map(|(index, (filter, passed))| FilterCheck {
            index,
            path: filter.path.clone(),
            op: filter.op,
            value: filter.value.clone(),
            passed,
        })
        .collect();
    let mut semantic_filter = None;
    let mut would_fire = Some(filters_passed);
    if let Some(filter) = &input.routing.semantic_filter {
        let skipped_reason = if !filters_passed {
            Some("the JSON-path filters did not pass, so the classifier would not run")
        } else if !input.evaluate_semantic_filter {
            Some("evaluateSemanticFilter is false")
        } else if classifier.is_none() {
            Some("no classifier is available on this host")
        } else {
            None
        };
        let decision = match (skipped_reason, classifier) {
            (None, Some(classifier)) => {
                Some(evaluate(classifier, filter, input.sample, "dry-run").await)
            }
            _ => None,
        };
        if filters_passed {
            would_fire = decision.as_ref().map(|d| d.passed);
        }
        semantic_filter = Some(SemanticDryRun {
            instruction: filter.instruction.clone(),
            min_confidence: filter.min_confidence,
            evaluated: decision.is_some(),
            skipped_reason: skipped_reason.map(str::to_owned),
            decision,
        });
    }
    let (text, missing_fields) = match input.routing.delivery_mode {
        StoredWebhookDeliveryMode::Run => {
            render_bounded(input.prompt, input.sample, "dry-run", MAX_PREVIEW_BYTES)
        }
        StoredWebhookDeliveryMode::Post => render_post(input.prompt, input.sample),
    };
    DryRunReport {
        dry_run: true,
        filters,
        filters_passed,
        semantic_filter,
        would_fire,
        delivery_mode: input.routing.delivery_mode,
        target: target(input.bound_thread_id),
        rendered: RenderedPreview {
            text,
            missing_fields,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scheduled_tasks::semantic_filter::{
        ClassificationRequest, ClassificationVerdict, ClassifierError,
    };
    use crate::scheduled_tasks::webhook_routing::StoredSemanticFilter;
    use async_trait::async_trait;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Test double counting calls.
    struct CountingClassifier {
        calls: AtomicUsize,
        matches: bool,
    }

    #[async_trait]
    impl EventClassifier for CountingClassifier {
        async fn classify(
            &self,
            _: &ClassificationRequest,
        ) -> Result<ClassificationVerdict, ClassifierError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(ClassificationVerdict {
                matches: self.matches,
                confidence: 0.9,
                reason: "scripted".into(),
            })
        }
    }

    fn sample() -> PendingWebhook {
        sample_delivery(
            "task-1",
            &WebhookSample {
                body: json!({"action": "completed", "conclusion": "failure", "repo": "goat"}),
                headers: [("X-GitHub-Event".to_owned(), "check_run".to_owned())]
                    .into_iter()
                    .collect(),
                query: String::new(),
            },
            None,
        )
    }

    fn equals(path: &str, value: &str) -> StoredWebhookFilter {
        StoredWebhookFilter {
            path: path.into(),
            op: StoredWebhookFilterOp::Equals,
            value: Some(json!(value)),
        }
    }

    fn semantic_routing(mode: StoredWebhookDeliveryMode) -> StoredWebhookRouting {
        StoredWebhookRouting {
            semantic_filter: Some(StoredSemanticFilter {
                instruction: "a failed CI run".into(),
                min_confidence: 0.8,
            }),
            delivery_mode: mode,
        }
    }

    #[test]
    fn sample_delivery_matches_the_gateway_shape() {
        let req = sample();
        assert_eq!(req.headers.get("x-github-event").unwrap(), "check_run");
        assert_eq!(req.headers.get("content-type").unwrap(), "application/json");
        let raw = sample_delivery(
            "t",
            &WebhookSample {
                body: json!("a=1&b=2"),
                headers: [(
                    "Content-Type".to_owned(),
                    "application/x-www-form-urlencoded".to_owned(),
                )]
                .into_iter()
                .collect(),
                query: "x=1".into(),
            },
            None,
        );
        assert_eq!(raw.body, b"a=1&b=2");
        assert_eq!(raw.query, "x=1");
        assert_eq!(
            raw.headers.get("content-type").unwrap(),
            "application/x-www-form-urlencoded"
        );
    }

    #[tokio::test]
    async fn classifier_runs_only_after_json_filters_pass() {
        let classifier = CountingClassifier {
            calls: AtomicUsize::new(0),
            matches: true,
        };
        let routing = semantic_routing(StoredWebhookDeliveryMode::Run);
        let failing = [equals("body.conclusion", "success")];
        let report = dry_run(
            DryRunInput {
                filters: &failing,
                routing: &routing,
                prompt: "CI {{body.conclusion}}",
                bound_thread_id: None,
                sample: &sample(),
                evaluate_semantic_filter: true,
            },
            Some(&classifier),
        )
        .await;
        assert_eq!(classifier.calls.load(Ordering::SeqCst), 0);
        assert!(!report.filters_passed);
        assert_eq!(report.would_fire, Some(false));
        assert!(!report.semantic_filter.as_ref().unwrap().evaluated);

        let passing = [
            equals("body.conclusion", "failure"),
            equals("headers.x-github-event", "check_run"),
        ];
        let report = dry_run(
            DryRunInput {
                filters: &passing,
                routing: &routing,
                prompt: "CI {{body.conclusion}}",
                bound_thread_id: None,
                sample: &sample(),
                evaluate_semantic_filter: true,
            },
            Some(&classifier),
        )
        .await;
        assert_eq!(classifier.calls.load(Ordering::SeqCst), 1);
        assert_eq!(report.would_fire, Some(true));
        assert_eq!(report.target, DryRunTarget::NewThread);
        assert!(
            report
                .rendered
                .text
                .contains("<webhook-data-dry-run>failure</webhook-data-dry-run>"),
            "{}",
            report.rendered.text
        );
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["dryRun"], true);
        assert_eq!(json["deliveryMode"], "run");
        assert_eq!(json["filters"][1]["passed"], true);
        assert_eq!(
            json["semanticFilter"]["decision"]["verdict"]["confidence"],
            0.9
        );
        assert_eq!(json["target"]["kind"], "new_thread");
    }

    #[tokio::test]
    async fn skipped_classifier_leaves_would_fire_unknown_and_post_renders_plain() {
        let routing = semantic_routing(StoredWebhookDeliveryMode::Post);
        let report = dry_run(
            DryRunInput {
                filters: &[],
                routing: &routing,
                prompt: "Repo {{body.repo}} {{body.missing}}",
                bound_thread_id: Some("thr-1"),
                sample: &sample(),
                evaluate_semantic_filter: false,
            },
            None,
        )
        .await;
        assert_eq!(report.would_fire, None);
        assert_eq!(
            report.semantic_filter.unwrap().skipped_reason.as_deref(),
            Some("evaluateSemanticFilter is false")
        );
        assert_eq!(report.rendered.text, "Repo goat");
        assert_eq!(report.rendered.missing_fields, vec!["body.missing"]);
        assert_eq!(
            report.target,
            DryRunTarget::BoundThread {
                thread_id: "thr-1".into()
            }
        );
    }

    #[tokio::test]
    async fn rejected_classification_blocks_the_delivery() {
        let classifier = CountingClassifier {
            calls: AtomicUsize::new(0),
            matches: false,
        };
        let routing = semantic_routing(StoredWebhookDeliveryMode::Post);
        let report = dry_run(
            DryRunInput {
                filters: &[],
                routing: &routing,
                prompt: "x",
                bound_thread_id: Some("thr-1"),
                sample: &sample(),
                evaluate_semantic_filter: true,
            },
            Some(&classifier),
        )
        .await;
        assert_eq!(report.would_fire, Some(false));
        assert_eq!(
            report.target,
            DryRunTarget::BoundThread {
                thread_id: "thr-1".into()
            }
        );
    }

    #[tokio::test]
    async fn dry_run_scrubs_the_saved_and_inline_signature_header_like_the_gateway() {
        use crate::api::SurfaceResult;
        use crate::core::mcp_ops::run_schedule_test_filter;
        use crate::mcp::schedule::ScheduleTestFilterArgs;
        use crate::scheduled_tasks::{
            CreateTaskRequest, ScheduledTaskService, StoredSchedule, StoredWebhookSignature,
        };
        let svc = ScheduledTaskService::in_memory(None).unwrap();
        let id = svc
            .create_task(CreateTaskRequest {
                project_id: "p".into(),
                title: "signed".into(),
                prompt: "sig={{headers.x-integrity}} event={{headers.x-event}}".into(),
                schedule: StoredSchedule::Webhook {
                    signature: Some(StoredWebhookSignature {
                        header: "X-Integrity".into(),
                        prefix: None,
                        encoding: None,
                        required: None,
                        secret_set: false,
                        secret_ref: None,
                        scheme: None,
                    }),
                    max_delivery_age_minutes: None,
                    dedupe: None,
                    filters: None,
                    allow_checks_without_pull_request: None,
                    capture_mode: None,
                },
                // A signed routine is saved with its signing secret (built at runtime).
                webhook_secret: Some(["fixture", "-signing-", "key"].concat()),
                ..Default::default()
            })
            .unwrap()
            .scheduled_task_id;
        let text_of = |result: SurfaceResult| match result {
            SurfaceResult::Ok { value, .. } => value["rendered"]["text"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            other => panic!("dry run failed: {other:?}"),
        };

        // The saved task's signature header is scrubbed, as the live gateway does.
        let saved: ScheduleTestFilterArgs = serde_json::from_value(json!({
            "scheduledTaskId": id,
            "deliveryMode": "post",
            "sample": {"headers": {
                "X-Integrity": "sha256=raw-sig-value",
                "X-Event": "push",
                "X-Goat-Internal-Relay": "drop-me"
            }}
        }))
        .unwrap();
        let text = text_of(run_schedule_test_filter(&svc, "p", "thr-caller", saved, None).await);
        assert_eq!(text, "sig=[redacted] event=push");

        // An inline signature header is scrubbed too, with no saved task.
        let inline: ScheduleTestFilterArgs = serde_json::from_value(json!({
            "prompt": "{{headers.x-custom-sig}}|{{headers.x-goat-internal-relay}}",
            "deliveryMode": "post",
            "signatureHeader": "X-Custom-Sig",
            "sample": {"headers": {"X-Custom-Sig": "abc123", "X-Goat-Internal-Relay": "drop-me"}}
        }))
        .unwrap();
        let text = text_of(run_schedule_test_filter(&svc, "p", "thr-caller", inline, None).await);
        assert_eq!(text, "[redacted]|");
    }
}
