//! Wave 21-R R4: ports of `usageLimitRecovery.test.ts` and the cases Web leaves to its callers.

use super::*;
use serde_json::{Value, json};

const RESET: &str = "2026-12-02T00:00:00Z";
const CHATGPT: &str = "subscription_sharing_usage_limit_exceeded";

fn project(lines: &[Value]) -> Option<ProjectedUsageLimitRecovery> {
    let entries: Vec<_> = lines
        .iter()
        .map(|l| l.as_object().expect("object"))
        .collect();
    project_usage_limit_recovery(&entries)
}

fn request(id: &str) -> Value {
    json!({"requestId": id, "runId": null, "itemId": null, "kind": "usage_limit", "summary": "Limited"})
}

fn opened(seq: u64, id: &str) -> Value {
    with(request(id), json!({"seq": seq, "type": "request.opened"}))
}

fn with(mut base: Value, extra: Value) -> Value {
    for (key, value) in extra.as_object().expect("object") {
        base[key] = value.clone();
    }
    base
}

fn started(seq: u64, run: &str) -> Value {
    json!({"seq": seq, "type": "run.started", "runId": run})
}

fn finished(seq: u64, run: &str, outcome: &str) -> Value {
    json!({"seq": seq, "type": "run.finished", "runId": run, "outcome": outcome})
}

fn resolved(seq: u64, id: &str, outcome: &str) -> Value {
    json!({"seq": seq, "type": "request.resolved", "requestId": id, "outcome": outcome})
}

fn error(seq: u64, run: &str, class: &str, code: Option<&str>) -> Value {
    json!({"seq": seq, "type": "item.completed", "runId": run, "item": {
        "type": "error", "id": format!("e{seq}"), "failure": {"class": class, "message": "Stopped", "code": code}}})
}

#[test]
fn feed_projection_usage_limit_prefers_expiry_then_generation_then_recency() {
    let card = project(&[
        opened(1, "usage_limit:9:r9"),
        with(opened(2, "usage_limit:1:r1"), json!({"expiresAt": RESET})),
        with(
            opened(3, "usage_limit:2:r2"),
            json!({"expiresAt": RESET, "context": USAGE_LIMIT_UNKNOWN_RESET_CONTEXT}),
        ),
    ])
    .expect("card");
    assert_eq!(
        card,
        ProjectedUsageLimitRecovery {
            request_id: Some("usage_limit:2:r2".into()),
            run_id: Some("r2".into()),
            summary: "Limited".into(),
            reset_at: Some(RESET.into()),
            reset_unknown: true,
            error_code: None,
            is_chatgpt_limit: false,
            is_workspace_limit: false,
            can_schedule: true,
            guidance_only: false,
        }
    );
    let newest = project(&[opened(1, "usage_limit:3:a"), opened(2, "usage_limit:3:b")]);
    assert_eq!(newest.expect("card").run_id.as_deref(), Some("b"));
}

#[test]
fn feed_projection_usage_limit_session_request_uses_the_failed_run() {
    let card = project(&[
        opened(1, "usage_limit:session:s1"),
        finished(2, "r1", "failed"),
    ]);
    assert_eq!(card.expect("card").run_id.as_deref(), Some("r1"));
}

#[test]
fn feed_projection_usage_limit_withdrawn_after_failure_stays_recoverable() {
    let id = "usage_limit:2:r1";
    let base = |outcome: &str| {
        vec![
            opened(1, id),
            finished(2, "r1", "failed"),
            resolved(3, id, outcome),
        ]
    };
    let card = project(&base("withdrawn")).expect("card");
    assert_eq!(
        (card.request_id, card.run_id.as_deref()),
        (None, Some("r1"))
    );
    assert!(!card.guidance_only);
    assert_eq!(project(&base("cancel")), None);

    let mut next = base("withdrawn");
    next.push(started(4, "r2"));
    assert_eq!(project(&next), None);
    next.push(finished(5, "r2", "completed"));
    assert_eq!(project(&next), None);

    // Withdrawn while the run went on: it failed for another reason.
    assert_eq!(
        project(&[
            opened(1, id),
            resolved(2, id, "withdrawn"),
            finished(3, "r1", "failed")
        ]),
        None
    );
}

#[test]
fn feed_projection_usage_limit_judges_only_the_newest_request_of_the_run() {
    let lines = [
        opened(1, "usage_limit:1:r1"),
        finished(2, "r1", "failed"),
        resolved(3, "usage_limit:1:r1", "withdrawn"),
        opened(4, "usage_limit:2:r1"),
        resolved(5, "usage_limit:2:r1", "cancel"),
    ];
    assert_eq!(project(&lines), None);
}

#[test]
fn feed_projection_usage_limit_checkpoint_replaces_the_open_requests() {
    let checkpoint = |seq: u64, open: Value| json!({"seq": seq, "type": "checkpoint", "fold": {"openRequests": open}});
    let id = "usage_limit:1:r1";
    assert_eq!(project(&[opened(1, id), checkpoint(2, json!([]))]), None);
    let restored = project(&[checkpoint(1, json!([request(id)]))]).expect("card");
    assert_eq!(restored.request_id.as_deref(), Some(id));
    assert_eq!(
        project(&[
            checkpoint(1, json!([request(id)])),
            resolved(2, id, "cancel")
        ]),
        None
    );
    // A withdrawal before the checkpoint is still known after it.
    let kept = project(&[
        opened(1, id),
        finished(2, "r1", "failed"),
        resolved(3, id, "withdrawn"),
        checkpoint(4, json!([])),
    ]);
    assert_eq!(kept.expect("card").run_id.as_deref(), Some("r1"));
}

#[test]
fn feed_projection_usage_limit_reopened_request_is_open_and_order_does_not_matter() {
    let id = "usage_limit:1:r1";
    let card = project(&[opened(5, id), resolved(3, id, "cancel"), opened(1, id)]);
    assert_eq!(card.expect("card").request_id.as_deref(), Some(id));
}

#[test]
fn feed_projection_usage_limit_error_code_is_the_last_error_of_the_run() {
    let id = "usage_limit:1:r1";
    let limit = error(1, "r1", "usage_limit", Some(CHATGPT));
    let open = project(&[limit.clone(), opened(2, id), finished(3, "r1", "failed")]).expect("card");
    assert!(open.is_chatgpt_limit && !open.is_workspace_limit && !open.guidance_only);
    assert_eq!(open.error_code.as_deref(), Some(CHATGPT));

    let withdrawn = [
        limit.clone(),
        opened(2, id),
        finished(3, "r1", "failed"),
        resolved(4, id, "withdrawn"),
    ];
    let withdrawn = project(&withdrawn).expect("card");
    assert!(withdrawn.is_chatgpt_limit && !withdrawn.guidance_only);

    let later = error(2, "r1", "transport", Some("socket_closed"));
    let other = project(&[limit, later, opened(3, id)]).expect("card");
    assert!(!other.is_chatgpt_limit);
    assert_eq!(other.error_code.as_deref(), Some("socket_closed"));
}

#[test]
fn feed_projection_usage_limit_dismissed_chatgpt_card_leaves_only_guidance() {
    let id = "usage_limit:1:r1";
    for (code, workspace) in [
        (CHATGPT, false),
        ("chatgpt_usage_limit", false),
        (
            "subscription_sharing_workplace_individual_usage_limit_exceeded",
            true,
        ),
        ("chatgpt_workspace_usage_limit", true),
    ] {
        let card = project(&[
            error(1, "r1", "usage_limit", Some(code)),
            opened(2, id),
            finished(3, "r1", "failed"),
            resolved(4, id, "cancel"),
        ])
        .expect("guidance");
        assert!(card.guidance_only && card.is_chatgpt_limit, "{code}");
        assert_eq!(card.is_workspace_limit, workspace, "{code}");
        assert_eq!(card.request_id, None);
    }
    // Another provider's limit without an open request shows nothing, and neither does a run that went on.
    let other = error(1, "r1", "usage_limit", Some("rate_limited"));
    assert_eq!(project(&[other, finished(2, "r1", "failed")]), None);
    let chatgpt = error(1, "r1", "usage_limit", Some(CHATGPT));
    assert_eq!(
        project(&[chatgpt.clone(), finished(2, "r1", "completed")]),
        None
    );
    assert_eq!(
        project(&[chatgpt, finished(2, "r1", "failed"), started(3, "r2")]),
        None
    );
}
