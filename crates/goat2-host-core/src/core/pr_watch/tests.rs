use super::*;
use serde_json::json;

fn detail(status: &str) -> PullRequestDetail {
    serde_json::from_value(json!({
            "summary": { "host":"github.com", "repository":"acme/repo", "number":7,
                "url":"https://github.com/acme/repo/pull/7", "state":"open", "title":"example",
                "headBranch":"work", "baseBranch":"main", "isDraft":false, "updatedAt":null, "syncedAt":"now" },
            "headSha":"abc", "checks":[{"name":"test", "status":status, "description":null, "url":null, "required":true}]
        })).unwrap()
}
fn activity() -> PullRequestActivity {
    serde_json::from_value(json!({"comments":[], "commentsTruncated":false, "reviewThreadsTruncated":false, "viewer":"agent", "checkRuns":[]})).unwrap()
}
fn watch() -> Watch {
    Watch {
        generation: "generation".into(),
        thread_id: ThreadId::new("thread"),
        cwd: PathBuf::from("/repo"),
        pr: PullRequestRef {
            host: "github.com".into(),
            repository: "acme/repo".into(),
            number: 7.try_into().unwrap(),
        },
        url: "https://github.com/acme/repo/pull/7".into(),
        cursor: Cursor {
            merge_queue_removal: None,
            merge_queue_baselined: false,
            rebase_required: None,
            rebase_notified: false,
            head: Some("abc".into()),
            checks: None,
            remarks_through: "2026-01-01T00:00:00Z".into(),
            remark_ids: BTreeSet::new(),
            state: PullRequestState::Open,
            mergeability: None,
            conflicting: false,
            failed_checks: None,
            workflow_approvals_required: None,
            approval_head: None,
            approval_checks: None,
            context: Vec::new(),
        },
        pending: None,
        failures: 0,
        retry_at_ms: 0,
        comment_wakes: 0,
        checks_waiting_since_ms: None,
        no_checks_reported: false,
        delivered_wakes: Vec::new(),
        started_at: None,
        checks_pending: None,
        retained_context: Vec::new(),
    }
}

#[test]
fn newly_failed_checks_wake_while_others_run_and_do_not_repeat() {
    let mut w = watch();
    let mut d = detail("pending");
    d.checks.as_mut().unwrap().push(serde_json::from_value(json!({"name":"lint", "status":"pending", "description":null, "url":null, "required":false})).unwrap());
    w.cursor = cursor(&d, Some(&activity()), None).unwrap();
    d.checks.as_mut().unwrap()[0].status = PullRequestCheckStatus::Failure;
    let next = cursor(&d, None, Some(&w.cursor)).unwrap();
    let lines = changes(&w, &d, None, &next).unwrap().join("\n");
    assert!(
        lines.contains("test") && lines.contains("required"),
        "{lines}"
    );
    w.cursor = next;
    let next = cursor(&d, None, Some(&w.cursor)).unwrap();
    assert!(changes(&w, &d, None, &next).unwrap().is_empty());
}

#[test]
fn newly_failed_checks_distinguish_advisory_and_unknown() {
    let mut w = watch();
    let mut d = detail("success");
    d.checks.as_mut().unwrap().extend([serde_json::from_value(json!({"name":"advisory", "status":"pending", "description":null, "url":null, "required":false})).unwrap(), serde_json::from_value(json!({"name":"unknown", "status":"pending", "description":null, "url":null})).unwrap()]);
    w.cursor = cursor(&d, Some(&activity()), None).unwrap();
    d.checks.as_mut().unwrap()[1].status = PullRequestCheckStatus::Failure;
    d.checks.as_mut().unwrap()[2].status = PullRequestCheckStatus::Failure;
    let next = cursor(&d, None, Some(&w.cursor)).unwrap();
    let lines = changes(&w, &d, None, &next).unwrap().join("\n");
    assert!(
        lines.contains("advisory") && lines.contains("unknown"),
        "{lines}"
    );
    assert!(
        lines.contains("advisory") && lines.contains("required status unknown"),
        "{lines}"
    );
}

#[test]
fn incomplete_checks_preserve_failure_baseline_without_waking() {
    let mut w = watch();
    let mut d = detail("success");
    w.cursor = cursor(&d, Some(&activity()), None).unwrap();
    d.checks.as_mut().unwrap()[0].status = PullRequestCheckStatus::Failure;
    d.checks.as_mut().unwrap().push(serde_json::from_value(json!({"name":"unread", "status":"pending", "description":null, "url":null, "placeholder":true})).unwrap());
    let next = cursor(&d, None, Some(&w.cursor)).unwrap();
    assert_eq!(next.failed_checks, w.cursor.failed_checks);
    assert!(changes(&w, &d, None, &next).unwrap().is_empty());
    d.checks.as_mut().unwrap().pop();
    let next = cursor(&d, None, Some(&w.cursor)).unwrap();
    assert!(
        changes(&w, &d, None, &next)
            .unwrap()
            .join("\n")
            .contains("test")
    );
}

#[tokio::test]
async fn approval_reads_only_when_head_or_checks_change() {
    use std::cell::Cell;
    let calls = Cell::new(0);
    let mut w = watch();
    let mut d = detail("pending");
    w.cursor = cursor(&d, Some(&activity()), None).unwrap();
    w.cursor.workflow_approvals_required = Some(0);
    w.cursor.approval_head = d.head_sha.clone();
    w.cursor.approval_checks = approval_check_states(&d);
    let read = || {
        calls.set(calls.get() + 1);
        async { Some(2) }
    };
    assert_eq!(poll_approvals(&w, &d, read).await, Some(0));
    assert_eq!(calls.get(), 0);
    d.checks.as_mut().unwrap()[0].status = PullRequestCheckStatus::Failure;
    assert_eq!(poll_approvals(&w, &d, read).await, Some(2));
    assert_eq!(calls.get(), 1);
    w.cursor.approval_checks = approval_check_states(&d);
    d.head_sha = Some("newhead".into());
    assert_eq!(poll_approvals(&w, &d, read).await, Some(2));
    assert_eq!(calls.get(), 2);
    w.cursor.workflow_approvals_required = None;
    d.head_sha = w.cursor.approval_head.clone();
    assert_eq!(poll_approvals(&w, &d, read).await, Some(2));
    assert_eq!(calls.get(), 3);
    w.cursor.workflow_approvals_required = Some(0);
    d.checks.as_mut().unwrap()[0].status = PullRequestCheckStatus::Success;
    let failed_read = || {
        calls.set(calls.get() + 1);
        async { None }
    };
    assert_eq!(poll_approvals(&w, &d, failed_read).await, None);
    assert_eq!(poll_approvals(&w, &d, read).await, Some(2));
    assert_eq!(calls.get(), 5);
}

#[test]
fn workflow_approval_transition_is_reported_once() {
    assert!(approval_change(Some(0), Some(2)).is_some());
    assert!(approval_change(Some(2), Some(2)).is_none());
    assert!(approval_change(Some(2), None).is_none());
    let mut w = watch();
    let d = detail("success");
    w.cursor = cursor(&d, Some(&activity()), None).unwrap();
    w.cursor.workflow_approvals_required = Some(0);
    let mut next = cursor(&d, None, Some(&w.cursor)).unwrap();
    next.workflow_approvals_required = Some(2);
    assert!(
        changes(&w, &d, None, &next)
            .unwrap()
            .join("\n")
            .contains("2 workflow runs are awaiting approval")
    );
    w.cursor = next;
    let next = cursor(&d, None, Some(&w.cursor)).unwrap();
    assert!(changes(&w, &d, None, &next).unwrap().is_empty());
}

#[test]
fn old_cursor_deserializes_without_ci_transition_fields() {
    let mut old = serde_json::to_value(&watch().cursor).unwrap();
    let fields = old.as_object_mut().unwrap();
    fields.remove("failed_checks");
    fields.remove("workflow_approvals_required");
    let restored: Cursor = serde_json::from_value(old).unwrap();
    assert!(restored.failed_checks.is_none());
    assert!(restored.workflow_approvals_required.is_none());
}

#[test]
fn policy_sorts_checks_and_bot_remarks_and_normalizes_allowlist() {
    use goat2_contracts::PullRequestWatchWakeMode as Mode;
    let mut w = watch();
    let mut d = detail("pending");
    w.cursor = cursor(&d, Some(&activity()), None).unwrap();
    w.cursor.remarks_through = "2026-01-01T00:00:00Z".into();
    d.checks.as_mut().unwrap()[0].status = PullRequestCheckStatus::Failure;
    let mut a = activity();
    a.comments = serde_json::from_value(json!([{"id":"bot", "kind":"issue-comment", "author":{"login":"Build[bot]", "isBot":true, "name":null, "avatarUrl":null}, "body":"coverage", "createdAt":"2026-01-01T00:00:01Z", "editedAt":null, "url":null, "path":null, "reviewState":null}])).unwrap();
    let next = cursor(&d, Some(&a), Some(&w.cursor)).unwrap();
    let mut policy = goat2_contracts::PullRequestWatchPolicy {
        checks_failed: Mode::KeepAsContext,
        ..Default::default()
    };
    let mut next = next;
    next.workflow_approvals_required = Some(2);
    let events = changes_with_policy(&w, &d, Some(&a), &next, &policy, true).unwrap();
    assert!(events.react.is_empty());
    assert!(
        events
            .context
            .iter()
            .map(|e| e.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
            .contains("2 workflow runs are awaiting approval")
    );
    assert!(
        events
            .context
            .iter()
            .map(|e| e.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
            .contains("Checks failed")
    );
    assert!(
        !events
            .context
            .iter()
            .map(|e| e.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
            .contains("coverage")
    );
    policy.allowed_bot_logins.push("BUILD".into());
    let events = changes_with_policy(&w, &d, Some(&a), &next, &policy, true).unwrap();
    assert!(events.react.join("\n").contains("coverage"));
    policy.allowed_bot_logins.clear();
    policy.bot_remarks = Mode::KeepAsContext;
    let events = changes_with_policy(&w, &d, Some(&a), &next, &policy, true).unwrap();
    assert!(
        events
            .context
            .iter()
            .map(|e| e.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
            .contains("coverage")
    );
    policy.checks_failed = Mode::Ignore;
    let events = changes_with_policy(&w, &d, Some(&a), &next, &policy, true).unwrap();
    assert!(
        !events
            .context
            .iter()
            .map(|e| e.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
            .contains("Checks failed")
    );
    let mut retained = next;
    retained.context = events.context.iter().map(|e| e.text.clone()).collect();
    let restored: Cursor =
        serde_json::from_str(&serde_json::to_string(&retained).unwrap()).unwrap();
    assert!(restored.context.join("\n").contains("coverage"));
}

#[test]
fn conflict_policy_respects_idle_limit() {
    use goat2_contracts::PullRequestWatchWakeMode as Mode;
    let mut w = watch();
    let mut d = detail("success");
    w.cursor = cursor(&d, Some(&activity()), None).unwrap();
    d.summary.mergeability = Some(PullRequestMergeability::Conflicting);
    let next = cursor(&d, None, Some(&w.cursor)).unwrap();
    let policy = goat2_contracts::PullRequestWatchPolicy {
        conflicts: Mode::KeepAsContext,
        ..Default::default()
    };
    assert!(
        changes_with_policy(&w, &d, None, &next, &policy, false)
            .unwrap()
            .context
            .is_empty()
    );
    assert!(
        changes_with_policy(&w, &d, None, &next, &policy, true)
            .unwrap()
            .context
            .iter()
            .map(|e| e.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
            .contains("conflicts")
    );
}

#[test]
fn no_checks_obeys_failed_checks_policy() {
    use goat2_contracts::PullRequestWatchWakeMode as Mode;
    for mode in [Mode::React, Mode::KeepAsContext, Mode::Ignore] {
        let policy = goat2_contracts::PullRequestWatchPolicy {
            checks_failed: mode,
            checks_passed: Mode::Ignore,
            ..Default::default()
        };
        let mut events = WatchChanges::default();
        add_no_checks(
            &mut events,
            &policy,
            &Some("head".into()),
            "- No checks".into(),
        );
        assert_eq!(!events.react.is_empty(), mode == Mode::React);
        assert_eq!(!events.context.is_empty(), mode == Mode::KeepAsContext);
    }
}

#[test]
fn ten_comment_wakes_do_not_reset_for_previously_retained_check_context() {
    let mut count = 0;
    let mut w = watch();
    remember_context(
        &mut w,
        vec![RetainedEvent {
            id: "old-check".into(),
            text: "- Checks failed".into(),
            comment: false,
        }],
    );
    for expected in 1..=10 {
        let (next, comments_only) = comment_wake_count(count, false, true, false, false);
        assert!(comments_only);
        assert_eq!(next, expected);
        count = next;
    }
    assert_eq!(comment_wake_count(count, false, true, false, true).0, 1);
}

#[test]
fn merge_queue_removal_obeys_failed_checks_policy() {
    use goat2_contracts::PullRequestWatchWakeMode as Mode;
    let mut w = watch();
    let d = detail("success");
    w.cursor = cursor(&d, Some(&activity()), None).unwrap();
    let mut raw = serde_json::to_value(&d).unwrap();
    raw["mergeQueueRemoval"] =
        json!({"id":"new", "removedAt":"2026-01-01T00:00:01Z", "reason":"checks failed"});
    let d: PullRequestDetail = serde_json::from_value(raw).unwrap();
    let next = cursor(&d, None, Some(&w.cursor)).unwrap();
    for mode in [Mode::React, Mode::KeepAsContext, Mode::Ignore] {
        let policy = goat2_contracts::PullRequestWatchPolicy {
            checks_failed: mode,
            ..Default::default()
        };
        let events = changes_with_policy(&w, &d, None, &next, &policy, true).unwrap();
        assert_eq!(!events.react.is_empty(), mode == Mode::React);
        assert_eq!(!events.context.is_empty(), mode == Mode::KeepAsContext);
    }
}

#[test]
fn coderabbit_acknowledgements_do_not_wake_allowed_bots() {
    let mut w = watch();
    let d = detail("success");
    w.cursor = cursor(&d, Some(&activity()), None).unwrap();
    w.cursor.remarks_through = "2026-01-01T00:00:00Z".into();
    let mut a = activity();
    a.comments = serde_json::from_value(json!([{"id":"ack", "kind":"issue-comment", "author":{"login":"coderabbitai[bot]", "isBot":true, "name":null, "avatarUrl":null}, "body":"<!-- This is an auto-generated reply by CodeRabbit --><details><summary>Actions performed</summary><dl><dd><br>Full review triggered.</dd></dl></details>", "createdAt":"2026-01-01T00:00:01Z", "editedAt":null, "url":null, "path":null, "reviewState":null}])).unwrap();
    let next = cursor(&d, Some(&a), Some(&w.cursor)).unwrap();
    let policy = goat2_contracts::PullRequestWatchPolicy {
        allowed_bot_logins: vec!["coderabbitai".into()],
        ..Default::default()
    };
    let events = changes_with_policy(&w, &d, Some(&a), &next, &policy, true).unwrap();
    assert!(events.react.is_empty());
    assert!(events.context.is_empty());
}

#[test]
fn retained_context_has_event_and_byte_bounds() {
    let mut w = watch();
    let mut d = detail("pending");
    w.cursor = cursor(&d, Some(&activity()), None).unwrap();
    d.checks = Some((0..120).map(|n| serde_json::from_value(json!({"name":format!("{n}{}", "x".repeat(8000)), "status":"failure", "description":null, "url": format!("https://example.com/{}", "y".repeat(8000)), "required":false})).unwrap()).collect());
    let next = cursor(&d, None, Some(&w.cursor)).unwrap();
    let policy = goat2_contracts::PullRequestWatchPolicy {
        checks_failed: goat2_contracts::PullRequestWatchWakeMode::KeepAsContext,
        ..Default::default()
    };
    let events = changes_with_policy(&w, &d, None, &next, &policy, true).unwrap();
    assert!(events.context.len() <= 100);
    assert!(
        events
            .context
            .iter()
            .map(|e| e.text.len() + e.id.len())
            .sum::<usize>()
            <= 32768
    );
    assert!(context_bytes(&events.context) <= MAX_RETAINED_BYTES);
}

#[test]
fn merge_queue_removal_wakes_once_and_survives_restart() {
    let mut w = watch();
    let initial = detail("success");
    w.cursor = cursor(&initial, Some(&activity()), None).unwrap();
    let mut raw = serde_json::to_value(&initial).unwrap();
    raw["mergeQueueRemoval"] =
        json!({"id":"one", "removedAt":"2026-01-01T00:00:01Z", "reason":"checks failed"});
    let removed: PullRequestDetail = serde_json::from_value(raw.clone()).unwrap();
    let next = cursor(&removed, Some(&activity()), Some(&w.cursor)).unwrap();
    assert!(
        changes(&w, &removed, Some(&activity()), &next)
            .unwrap()
            .iter()
            .any(|s| s.contains("checks failed"))
    );
    w.cursor = serde_json::from_str(&serde_json::to_string(&next).unwrap()).unwrap();
    let next = cursor(&removed, Some(&activity()), Some(&w.cursor)).unwrap();
    assert!(
        changes(&w, &removed, Some(&activity()), &next)
            .unwrap()
            .is_empty()
    );
    let queued = cursor(&initial, Some(&activity()), Some(&w.cursor)).unwrap();
    w.cursor = queued;
    raw["mergeQueueRemoval"]["id"] = json!("two");
    let removed_again: PullRequestDetail = serde_json::from_value(raw.clone()).unwrap();
    let next = cursor(&removed_again, Some(&activity()), Some(&w.cursor)).unwrap();
    assert_eq!(
        changes(&w, &removed_again, Some(&activity()), &next)
            .unwrap()
            .len(),
        1
    );
    raw["mergeQueueRemoval"]["reason"] = json!("merged");
    let merged: PullRequestDetail = serde_json::from_value(raw).unwrap();
    let next = cursor(&merged, Some(&activity()), Some(&w.cursor)).unwrap();
    assert!(
        changes(&w, &merged, Some(&activity()), &next)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn rebase_transition_is_baselined_deduplicated_and_rearmed() {
    let mut w = watch();
    let mut d = detail("success");
    d.summary.rebase_required = Some(true);
    w.cursor = cursor(&d, Some(&activity()), None).unwrap();
    let next = cursor(&d, Some(&activity()), Some(&w.cursor)).unwrap();
    assert!(changes(&w, &d, None, &next).unwrap().is_empty());
    d.summary.rebase_required = Some(false);
    w.cursor = cursor(&d, None, Some(&w.cursor)).unwrap();
    d.summary.rebase_required = Some(true);
    let next = cursor(&d, None, Some(&w.cursor)).unwrap();
    assert!(
        changes(&w, &d, None, &next)
            .unwrap()
            .iter()
            .any(|line| line.contains("rebase"))
    );
    w.cursor = next;
    let next = cursor(&d, None, Some(&w.cursor)).unwrap();
    assert!(changes(&w, &d, None, &next).unwrap().is_empty());
    d.summary.rebase_required = Some(false);
    w.cursor = cursor(&d, None, Some(&w.cursor)).unwrap();
    d.summary.rebase_required = Some(true);
    let next = cursor(&d, None, Some(&w.cursor)).unwrap();
    assert!(changes(&w, &d, None, &next).unwrap().is_empty());
    d.head_sha = Some("def".into());
    let next = cursor(&d, None, Some(&w.cursor)).unwrap();
    assert_eq!(
        changes(&w, &d, None, &next)
            .unwrap()
            .iter()
            .filter(|line| line.contains("rebase"))
            .count(),
        1
    );
    d.summary.mergeability = Some(PullRequestMergeability::Conflicting);
    let next = cursor(&d, None, Some(&w.cursor)).unwrap();
    assert_eq!(
        changes(&w, &d, None, &next)
            .unwrap()
            .iter()
            .filter(|line| line.contains("branch"))
            .count(),
        1
    );
    let mut persisted = serde_json::to_value(&w.cursor).unwrap();
    persisted.as_object_mut().unwrap().remove("rebase_required");
    let _: Cursor = serde_json::from_value(persisted).unwrap();
}

#[tokio::test]
async fn unregister_waiting_for_caller_fence_does_not_block_actor_stop() {
    use crate::api::Caller;
    use crate::core::HostOptions;
    use crate::core::commands::{NewThread, create_thread};
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::{LaneAStore, ThreadStore};
    use goat2_contracts::{ModelSelection, RunId, RuntimeMode, ThreadKind};
    use std::{future::poll_fn, sync::Arc, task::Poll};
    use tokio::time::timeout;

    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn ThreadStore> = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
    let opts = HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "ui-token".into(),
        dir.path().display().to_string(),
    );
    let host = Host::open(
        opts,
        store,
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    let new_thread = |title: &str| {
        create_thread(
            &host,
            None,
            NewThread {
                project_id: None,
                kind: ThreadKind::User,
                side_chat_of: None,
                title: title.into(),
                bot_id: None,
                parent: None,
                launched_by: None,
                engine: goat2_contracts::EngineConfig {
                    additional_workspace_roots: None,
                    interaction_mode: None,
                    provider_instance_id: "codex".into(),
                    model_selection: ModelSelection {
                        instance_id: "codex".into(),
                        model: "gpt-5.3-codex".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::ApprovalRequired,
                    cwd: dir.path().display().to_string(),
                },
                bot_work_kind: None,
            },
        )
        .unwrap()
        .id
    };
    let a = new_thread("caller A");
    let b = new_thread("thread B");
    let run_id = RunId::new("active-run");
    host.runtime_update(&a, |rt| rt.active_run = Some(run_id.clone()));
    let caller = Caller {
        process_generation: 1,
        thread_id: a.clone(),
        run_id,
        kind: ThreadKind::User,
    };
    let mut a_watch = watch();
    a_watch.thread_id = a.clone();
    let mut b_watch = watch();
    b_watch.thread_id = b.clone();
    save(&path(&host), &[a_watch, b_watch]).unwrap();

    let fence = host.fence(&caller).await.unwrap();
    let (parked_tx, parked_rx) = tokio::sync::oneshot::channel();
    let task_host = host.clone();
    let task_a = a.clone();
    let unregister_task = tokio::spawn(async move {
        let mut future = Box::pin(unregister(&task_host, &caller, &task_a, None));
        // A single poll runs unregister until it actually waits on the held fence.
        let first = poll_fn(|cx| Poll::Ready(future.as_mut().poll(cx))).await;
        assert!(first.is_pending(), "unregister unexpectedly completed");
        parked_tx.send(()).unwrap();
        future.await
    });
    timeout(Duration::from_secs(10), parked_rx)
        .await
        .expect("unregister was not polled")
        .expect("unregister task failed before parking");
    assert!(
        host.inner.forge.try_lock_pr_watch().is_ok(),
        "unregister holds pr_watch_lock while waiting for the caller fence"
    );
    let (reply, stopped) = tokio::sync::oneshot::channel();
    host.actor(&b)
        .unwrap()
        .send(Msg::Stop {
            hold: false,
            fence: None,
            reply: Some(reply),
        })
        .unwrap();
    timeout(Duration::from_secs(10), stopped)
        .await
        .expect("stopping thread B blocked behind unregister")
        .unwrap()
        .unwrap();
    let remaining = read(&path(&host)).unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].thread_id, a);
    drop(fence);
    assert!(
        timeout(Duration::from_secs(10), unregister_task)
            .await
            .expect("unregister did not finish after releasing the fence")
            .unwrap()
            .unwrap()
    );
    assert!(read(&path(&host)).unwrap().is_empty());
}
#[test]
fn cursor_preserves_boundaries_and_rejects_partial_activity() {
    let w = watch();
    let mut a = activity();
    a.comments = serde_json::from_value(json!([
            {"id":"own", "kind":"issue-comment", "author":{"login":"agent", "name":null, "avatarUrl":null}, "body":"mine", "createdAt":"2026-01-01T00:00:01Z", "editedAt":null, "url":null, "path":null, "reviewState":null},
            {"id":"review", "kind":"review", "author":{"login":"reviewer", "name":null, "avatarUrl":null}, "body":"", "createdAt":"2026-01-01T00:00:01Z", "editedAt":null, "url":null, "path":null, "reviewState":"APPROVED"}
        ])).unwrap();
    let next = cursor(&detail("success"), Some(&a), Some(&w.cursor)).unwrap();
    assert_eq!(next.remark_ids.len(), 2);
    let lines = changes(&w, &detail("success"), Some(&a), &next)
        .unwrap()
        .join("\n");
    assert!(lines.contains("All 1 required check passed"));
    assert!(lines.contains("reviewer: APPROVED"));
    assert!(!lines.contains("agent: mine"));
    let mut updated = w.clone();
    updated.cursor = next;
    let unchanged = cursor(&detail("success"), Some(&a), Some(&updated.cursor)).unwrap();
    assert!(
        changes(&updated, &detail("success"), Some(&a), &unchanged)
            .unwrap()
            .is_empty()
    );
    a.review_threads_truncated = true;
    assert!(cursor(&detail("success"), Some(&a), Some(&updated.cursor)).is_err());
}

#[test]
fn bot_remarks_are_ignored_but_advance_the_cursor() {
    let mut w = watch();
    w.cursor.checks = gate(detail("success").checks.as_ref());
    let mut a = activity();
    a.comments = serde_json::from_value(json!([
            {"id":"typed", "kind":"issue-comment", "author":{"login":"machine", "isBot":true, "name":null, "avatarUrl":null}, "body":"typed", "createdAt":"2026-01-01T00:00:01Z", "editedAt":null, "url":null, "path":null, "reviewState":null},
            {"id":"suffix", "kind":"issue-comment", "author":{"login":"robot[BOT]", "name":null, "avatarUrl":null}, "body":"suffix", "createdAt":"2026-01-01T00:00:02Z", "editedAt":null, "url":null, "path":null, "reviewState":null}
        ])).unwrap();
    let next = cursor(&detail("success"), Some(&a), Some(&w.cursor)).unwrap();
    assert!(
        changes(&w, &detail("success"), Some(&a), &next)
            .unwrap()
            .is_empty()
    );
    assert_eq!(next.remarks_through, "2026-01-01T00:00:02Z");
    assert!(next.remark_ids.contains("suffix"));
}

#[test]
fn recorded_github_bot_activity_is_filtered_after_normalization() {
    // Normalized activity of recorded GitHub responses, captured from the retired forge helper's
    // GitHub driver (apps/forge-helper/test/fixtures/pr-watch @ 82fda87602).
    let activity: PullRequestActivity =
        serde_json::from_str(include_str!("fixtures/github-normalized.json")).unwrap();
    let mut w = watch();
    w.cursor.checks = gate(detail("success").checks.as_ref());
    for kind in ["issue-comment", "review-comment", "review"] {
        assert!(
            activity.comments.iter().any(
                |r| r.kind == kind && r.author.as_ref().is_some_and(|a| a.is_bot == Some(true))
            )
        );
    }
    let next = cursor(&detail("success"), Some(&activity), Some(&w.cursor)).unwrap();
    assert!(
        changes(&w, &detail("success"), Some(&activity), &next)
            .unwrap()
            .is_empty()
    );
    assert_eq!(next.remark_ids.len(), 1);
}

#[tokio::test]
async fn register_ui_holds_pr_watch_lock_before_linking_and_mcp_register_rejects_dismissed() {
    use crate::api::Caller;
    use crate::core::HostOptions;
    use crate::core::commands::{NewThread, create_thread};
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::forge::host::{ForgeHostConfig, ForgePollCadence};
    use crate::forge::protocol::{
        PullRequestActivity as ProtoActivity, PullRequestCheck as ProtoCheck,
        PullRequestDetail as ProtoDetail,
    };
    use crate::forge::{
        ForgeBackend, ForgeBackendError, ForgeService, PullRequestRef as ForgePrRef,
    };
    use crate::stall::StallRecorder;
    use crate::store::{LaneAStore, ThreadStore};
    use goat2_contracts::{ModelSelection, RunId, RuntimeMode, ThreadKind};
    use std::num::NonZeroU32;
    use std::sync::{Arc, Mutex};
    use tokio::sync::Notify;
    use tokio::time::timeout;

    fn proto_detail() -> ProtoDetail {
        ProtoDetail {
            merge_queue: None,
            merge_queue_removal: None,
            closing_issues: None,
            maintainer_can_modify: None,
            can_edit_maintainer_edits: None,
            summary: detail("pending").summary,
            body: Some(String::new()),
            head_sha: Some("abc".into()),
            reviewers: Some(Vec::new()),
            checks: Some(vec![ProtoCheck {
                name: "ci".into(),
                status: "pending".into(),
                description: None,
                url: None,
                required: Some(true),
                placeholder: None,
            }]),
            merge_state_status: None,
            behind_by: None,
            merge_capabilities: None,
        }
    }

    struct GatedBackend {
        entered: Arc<Notify>,
        release: Arc<Notify>,
        armed: Mutex<bool>,
    }

    #[async_trait::async_trait]
    impl ForgeBackend for GatedBackend {
        async fn read_pull_request(
            &self,
            _req: &ForgePrRef,
        ) -> Result<goat2_contracts::PullRequestSummary, ForgeBackendError> {
            Ok(proto_detail().summary)
        }
        async fn read_detail(&self, _req: &ForgePrRef) -> Result<ProtoDetail, ForgeBackendError> {
            let should_wait = {
                let mut armed = self.armed.lock().unwrap();
                let was = *armed;
                *armed = false;
                was
            };
            if should_wait {
                self.entered.notify_one();
                self.release.notified().await;
            }
            Ok(proto_detail())
        }
        async fn read_activity(
            &self,
            _req: &ForgePrRef,
        ) -> Result<ProtoActivity, ForgeBackendError> {
            Ok(ProtoActivity {
                comments: Vec::new(),
                check_runs: Vec::new(),
                viewer: "agent".into(),
                comments_truncated: false,
                review_threads_truncated: false,
            })
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn ThreadStore> = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let backend = Arc::new(GatedBackend {
        entered: entered.clone(),
        release: release.clone(),
        armed: Mutex::new(true),
    });
    let mut opts = HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "ui-token".into(),
        dir.path().display().to_string(),
    );
    opts.forge = Some(ForgeHostConfig {
        service: Some(ForgeService::new(backend.clone())),
        pr_driver: None,
        text_generator: None,
        credential_source: None,
        cli_credentials: None,
        azure_credentials: None,
        gitea_credentials: None,
        github_app: None,
        gh_program: None,
        poll: ForgePollCadence {
            open_interval: Duration::from_secs(600),
            checks_pending_interval: Duration::from_secs(600),
            merged_interval: Duration::from_secs(600),
        },
        git: Default::default(),
    });
    let host = Host::open(
        opts,
        store,
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    let tid = create_thread(
        &host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::User,
            bot_work_kind: None,
            side_chat_of: None,
            title: "Race test".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            engine: goat2_contracts::EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "codex".into(),
                model_selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-5.3-codex".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::ApprovalRequired,
                cwd: dir.path().display().to_string(),
            },
        },
    )
    .unwrap()
    .id;
    let pr = PullRequestRef {
        host: "github.com".into(),
        repository: "acme/repo".into(),
        number: NonZeroU32::new(7).unwrap(),
    };

    // 1. Start register_ui, pause inside snapshot, then hold pr_watch_lock while releasing
    //    snapshot. register_ui MUST NOT call try_link_thread_pr before acquiring pr_watch_lock.
    let reg_host = host.clone();
    let reg_tid = tid.clone();
    let reg_cwd = dir.path().to_path_buf();
    let reg_pr = pr.clone();
    let reg_task =
        tokio::spawn(async move { register_ui(&reg_host, reg_tid, reg_cwd, reg_pr, None).await });
    timeout(Duration::from_secs(5), entered.notified())
        .await
        .expect("register_ui entered snapshot");

    let lock_guard = host.inner.forge.lock_pr_watch().await;
    release.notify_one();
    // Give register_ui a chance to proceed past snapshot up to pr_watch_lock.
    tokio::task::yield_now().await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(
        host.forge().linked_thread_prs(&tid).is_empty(),
        "register_ui must NOT link the PR before acquiring pr_watch_lock (would race unlink)"
    );
    drop(lock_guard);
    let _ = timeout(Duration::from_secs(5), reg_task)
        .await
        .expect("register_ui finished")
        .unwrap()
        .unwrap();
    assert_eq!(host.forge().linked_thread_prs(&tid).len(), 1);
    assert_eq!(read(&path(&host)).unwrap().len(), 1);

    // 2. MCP register must refuse to create a watch if the PR was unlinked/tombstoned while
    //    snapshot() was in flight!
    let _ = unregister_without_caller(&host, &tid, &pr).await.unwrap();
    let run_id = RunId::new("mcp-watch-run");
    host.runtime_update(&tid, |rt| rt.active_run = Some(run_id.clone()));
    let caller = Caller {
        process_generation: 1,
        thread_id: tid.clone(),
        run_id,
        kind: ThreadKind::User,
    };
    *backend.armed.lock().unwrap() = true;
    let mcp_host = host.clone();
    let mcp_tid = tid.clone();
    let mcp_cwd = dir.path().to_path_buf();
    let mcp_pr = pr.clone();
    let mcp_task = tokio::spawn(async move {
        register::register(
            &mcp_host,
            &caller,
            mcp_tid,
            mcp_cwd,
            mcp_pr,
            "https://github.com/acme/repo/pull/7".into(),
            None,
        )
        .await
    });
    timeout(Duration::from_secs(5), entered.notified())
        .await
        .expect("mcp register entered snapshot");
    // Unlink the PR while MCP snapshot() is in flight!
    assert!(host.forge().unlink_thread_pr(&tid, &pr).unwrap());
    release.notify_one();
    let mcp_res = timeout(Duration::from_secs(5), mcp_task)
        .await
        .expect("mcp register finished")
        .unwrap();
    assert!(
        mcp_res.is_err(),
        "MCP watch registration must refuse when PR was unlinked/tombstoned during snapshot"
    );
    assert!(
        read(&path(&host)).unwrap().is_empty(),
        "no hidden live watch may exist for an unlinked/tombstoned PR"
    );
    host.shutdown().await;
}
