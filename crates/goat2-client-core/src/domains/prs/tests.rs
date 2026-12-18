use crate::contracts::DEFAULT_DRAIN_BATCH_BYTES;

use super::{
    PrCheckConclusion, PrCheckRollupState, PrCheckRun, PrCheckStatus, PrDetailInput, PrFilter,
    PrMergeableState, PrReviewComment, PrState, PrStore, PullRequestDomainError,
    PullRequestReviewEvent, compute_check_rollup,
};

fn check(id: &str, name: &str, status: PrCheckStatus, conclusion: PrCheckConclusion) -> PrCheckRun {
    PrCheckRun {
        check_id: id.into(),
        name: name.into(),
        status,
        conclusion,
        details_url: None,
        updated_at_ms: Some(100),
    }
}

fn sample_pr(id: &str, repo: &str, number: u64, state: PrState, updated: u64) -> PrDetailInput {
    PrDetailInput {
        pr_id: id.into(),
        repo: repo.into(),
        number,
        title: format!("PR #{number} title"),
        body: "details".into(),
        author: "jun".into(),
        url: Some(format!("https://github.com/{repo}/pull/{number}")),
        state,
        mergeable: PrMergeableState::Mergeable,
        head_ref: format!("feat/{id}"),
        base_ref: "main".into(),
        head_sha: format!("sha-{id}-v1"),
        observed_seq: 1,
        watched: None,
        checks: Vec::new(),
        review_comments: Vec::new(),
        updated_at_ms: updated,
    }
}

#[test]
fn check_rollup_precedence_handles_empty_failing_pending_cancelled_and_passing() {
    assert_eq!(compute_check_rollup(&[]).state, PrCheckRollupState::Empty);

    let failing = compute_check_rollup(&[
        check(
            "1",
            "lint",
            PrCheckStatus::Completed,
            PrCheckConclusion::Success,
        ),
        check(
            "2",
            "test",
            PrCheckStatus::InProgress,
            PrCheckConclusion::Pending,
        ),
        check(
            "3",
            "build",
            PrCheckStatus::Completed,
            PrCheckConclusion::Failure,
        ),
    ]);
    assert_eq!(failing.state, PrCheckRollupState::Failing);
    assert_eq!(failing.passed, 1);
    assert_eq!(failing.pending, 1);
    assert_eq!(failing.failed, 1);

    let pending = compute_check_rollup(&[
        check(
            "1",
            "lint",
            PrCheckStatus::Completed,
            PrCheckConclusion::Cancelled,
        ),
        check(
            "2",
            "test",
            PrCheckStatus::Queued,
            PrCheckConclusion::Pending,
        ),
    ]);
    assert_eq!(pending.state, PrCheckRollupState::Pending);

    let cancelled = compute_check_rollup(&[
        check(
            "1",
            "lint",
            PrCheckStatus::Completed,
            PrCheckConclusion::Success,
        ),
        check(
            "2",
            "ci",
            PrCheckStatus::Completed,
            PrCheckConclusion::Cancelled,
        ),
    ]);
    assert_eq!(cancelled.state, PrCheckRollupState::Cancelled);

    let passing = compute_check_rollup(&[
        check(
            "1",
            "lint",
            PrCheckStatus::Completed,
            PrCheckConclusion::Success,
        ),
        check(
            "2",
            "docs",
            PrCheckStatus::Completed,
            PrCheckConclusion::Skipped,
        ),
        check(
            "3",
            "info",
            PrCheckStatus::Completed,
            PrCheckConclusion::Neutral,
        ),
    ]);
    assert_eq!(passing.state, PrCheckRollupState::Passing);
    assert_eq!(passing.total, 3);
}

#[test]
fn stale_head_sha_and_observation_seq_guard_checks_detail_and_mergeable_mutations() {
    let mut store = PrStore::new();
    store
        .upsert_pr(sample_pr("pr-1", "goat-si/goat", 42, PrState::Open, 1_000))
        .expect("upsert v1");

    // Advance PR to head v2 at observed_seq = 2.
    let mut v2 = sample_pr("pr-1", "goat-si/goat", 42, PrState::Open, 1_500);
    v2.head_sha = "sha-pr-1-v2".into();
    v2.observed_seq = 2;
    store.upsert_pr(v2).expect("upsert v2");

    let rev_before = store.revision();
    let pending_before = store.pending_changes();

    // Delayed older detail response (observed_seq = 1, head v1) must NOT overwrite head v2.
    assert!(matches!(
        store.upsert_pr(sample_pr("pr-1", "goat-si/goat", 42, PrState::Open, 1_000)),
        Err(PullRequestDomainError::StaleObservation {
            current: 2,
            got: 1,
            ..
        })
    ));
    // Empty or stale expected_head_sha on checks rejected without advancing revision/queue.
    assert!(matches!(
        store.upsert_checks("pr-1", "", vec![]),
        Err(PullRequestDomainError::Domain(_))
    ));
    assert!(matches!(
        store.upsert_checks("pr-1", "sha-pr-1-v1", vec![]),
        Err(PullRequestDomainError::StaleHeadSha { .. })
    ));
    assert!(matches!(
        store.set_mergeable_state("pr-1", "sha-pr-1-v1", PrMergeableState::Conflicting),
        Err(PullRequestDomainError::StaleHeadSha { .. })
    ));
    assert_eq!(store.revision(), rev_before);
    assert_eq!(store.pending_changes(), pending_before);
    assert_eq!(
        store.detail("pr-1").expect("detail").summary.head_sha,
        "sha-pr-1-v2"
    );

    let rollup = store
        .upsert_checks(
            "pr-1",
            "sha-pr-1-v2",
            vec![check(
                "c1",
                "clippy",
                PrCheckStatus::Completed,
                PrCheckConclusion::Success,
            )],
        )
        .expect("matching sha");
    assert_eq!(rollup.state, PrCheckRollupState::Passing);

    store
        .set_mergeable_state("pr-1", "sha-pr-1-v2", PrMergeableState::Conflicting)
        .expect("set conflicting");
    assert_eq!(
        store.detail("pr-1").expect("detail").summary.mergeable,
        PrMergeableState::Conflicting
    );
}

#[test]
fn review_comments_watch_state_filters_and_pull_drain() {
    let mut store = PrStore::new();
    store
        .upsert_pr(sample_pr("pr-1", "goat-si/goat", 10, PrState::Open, 2_000))
        .expect("pr-1");
    store
        .upsert_pr(sample_pr(
            "pr-2",
            "goat-si/other",
            11,
            PrState::Draft,
            3_000,
        ))
        .expect("pr-2");

    assert!(store.set_watched("pr-1", true).expect("watch pr-1"));
    // Refreshing pr-1 with watched=None preserves watched=true.
    let refreshed = store
        .upsert_pr(sample_pr("pr-1", "goat-si/goat", 10, PrState::Open, 4_000))
        .expect("refresh");
    assert!(refreshed.summary.watched);

    let count = store
        .upsert_review_comments(
            "pr-1",
            vec![
                PrReviewComment {
                    comment_id: "c2".into(),
                    author: "alice".into(),
                    body: "looks good".into(),
                    path: Some("src/lib.rs".into()),
                    line: Some(12),
                    resolved: true,
                    created_at_ms: 200,
                    event: Some(PullRequestReviewEvent::Approve),
                },
                PrReviewComment {
                    comment_id: "c1".into(),
                    author: "bob".into(),
                    body: "nit".into(),
                    path: Some("src/lib.rs".into()),
                    line: Some(5),
                    resolved: false,
                    created_at_ms: 100,
                    event: Some(PullRequestReviewEvent::Comment),
                },
            ],
        )
        .expect("comments");
    assert_eq!(count, 2);
    let detail = store.detail("pr-1").expect("detail");
    assert_eq!(detail.summary.unresolved_comment_count, 1);
    assert_eq!(detail.review_comments[0].comment_id, "c1");

    // Filter by repo + status + watched.
    let list = store.set_filter(PrFilter {
        state: Some(PrState::Open),
        repo: Some("GOAT-SI/GOAT".into()),
        watched_only: true,
        search_query: Some("#10".into()),
    });
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].pr_id, "pr-1");

    let snap = store.snapshot();
    assert_eq!(snap.total_count, 2);
    assert_eq!(snap.watched_count, 1);
    assert_eq!(snap.items.len(), 1);

    let batch = store.drain_changes(DEFAULT_DRAIN_BATCH_BYTES);
    assert_eq!(batch.from_revision, 0);
    assert_eq!(batch.revision, store.revision());
    assert!(!batch.has_more);
    assert_eq!(store.pending_changes(), 0);
}
