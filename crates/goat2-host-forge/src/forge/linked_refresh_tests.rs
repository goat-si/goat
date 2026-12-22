//! Linked pull request refreshes spend the shared GitHub quota (`thread_pull_request` and the
//! host's PR sync): merged and closed pull requests are never read again, the other open ones are
//! asked through one batched fingerprint and read only when it changed, and only the primary
//! pull request's detail is read.
use super::credentials::{
    CredentialError, CredentialIdentity, CredentialMetadata, CredentialSnapshot, CredentialSource,
};
use super::host::{ForgeHost, ForgeHostConfig};
use super::protocol::PullRequestDetail;
use super::{
    DispatchFence, ExecutionContext, ForgeBackendError, ForgeError, ForgeOperation, ForgeRead,
    ForgeService, PullRequestRef, ScopedForgeBackend,
};
use crate::secrets::SecretValue;
use futures_util::future::{BoxFuture, FutureExt};
use goat2_contracts::{PullRequestState, PullRequestSummary, ThreadId};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::num::NonZeroU32;
use std::sync::{Arc, Mutex};

struct Source(CredentialSnapshot);
#[async_trait::async_trait]
impl CredentialSource for Source {
    async fn snapshot(&self) -> Result<CredentialSnapshot, CredentialError> {
        Ok(self.0.clone())
    }
}

#[derive(Default)]
struct Reads {
    /// (number, operation) -> count.
    reads: HashMap<(u32, &'static str), usize>,
    /// Items per fingerprint request.
    fingerprints: Vec<Vec<u32>>,
    /// The `updated` part per PR (bumped to simulate a change).
    updated: HashMap<u32, char>,
    /// Fingerprint requests fail: "rate" (rate limit) or "refused" (forbidden).
    fail_fingerprints: Option<&'static str>,
    /// Summary reads never answer (the caller gives up: a cancellation).
    hang_summaries: bool,
    /// Summary titles end with " @<account>" of the credential the read ran under.
    tag_account: bool,
    /// The account of every summary or detail read, in order.
    read_accounts: Vec<Option<String>>,
    /// The checkout folder of every summary or detail read, in order. A read from a folder that
    /// no longer exists fails, as the helper cannot run there.
    read_cwds: Vec<std::path::PathBuf>,
    /// Fingerprint requests under these accounts hit a rate limit.
    limited_accounts: Vec<String>,
    /// Runs inside every fingerprint request once it started (after its dispatch fence).
    on_fingerprints: Option<Box<dyn FnMut() + Send>>,
    /// Runs inside every summary or detail read once it started (after its dispatch fence).
    on_read: Option<Box<dyn FnMut() + Send>>,
}

#[derive(Clone, Default)]
struct CountingForge {
    summaries: Arc<Mutex<HashMap<u32, PullRequestSummary>>>,
    reads: Arc<Mutex<Reads>>,
}

impl CountingForge {
    fn count(&self, number: u32, operation: &'static str) -> usize {
        self.reads
            .lock()
            .unwrap()
            .reads
            .get(&(number, operation))
            .copied()
            .unwrap_or(0)
    }
    fn total(&self, number: u32) -> usize {
        self.count(number, "summary") + self.count(number, "detail")
    }
}

fn summary(number: u32, state: PullRequestState) -> PullRequestSummary {
    PullRequestSummary {
        host: "github.com".into(),
        repository: "owner/repo".into(),
        number: NonZeroU32::new(number).unwrap(),
        url: format!("https://github.com/owner/repo/pull/{number}"),
        state,
        title: format!("PR {number}"),
        head_branch: format!("feat/{number}"),
        base_branch: "main".into(),
        is_draft: false,
        updated_at: Some("2026-12-01T10:00:00Z".into()),
        synced_at: "2026-12-01T10:00:00Z".into(),
        author: None,
        additions: None,
        deletions: None,
        changed_files: None,
        review_decision: None,
        checks_state: None,
        mergeability: None,
        rebase_required: None,
        labels: None,
        viewer_review_requested: None,
        merged_at: None,
        closed_at: None,
        watching: None,
    }
}

impl ScopedForgeBackend for CountingForge {
    fn dispatch(
        &self,
        _: &PullRequestRef,
        _: &ExecutionContext,
        _: &CredentialIdentity,
        _: &SecretValue,
    ) -> Result<BoxFuture<'static, Result<PullRequestSummary, ForgeBackendError>>, ForgeBackendError>
    {
        Err(Box::new(ForgeError::Unavailable))
    }
    fn dispatch_operation(
        &self,
        request: &PullRequestRef,
        context: &ExecutionContext,
        identity: &CredentialIdentity,
        _: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<ForgeRead, ForgeBackendError>>, ForgeBackendError> {
        let number = request.number.get();
        let mut summary = self.summaries.lock().unwrap()[&number].clone();
        let operation = match context.operation {
            ForgeOperation::PullRequestSummary => "summary",
            ForgeOperation::PullRequestDetail => "detail",
            _ => return Err(Box::new(ForgeError::Unavailable)),
        };
        let reads = self.reads.clone();
        let cwd = request.cwd.clone();
        let account = identity.account().map(str::to_owned);
        // The service dispatches under the credential store lock; the helper runs the fence when
        // its request starts, so the request (counted here) and the hooks run after it.
        Ok(async move {
            fence
                .run(|| ())
                .map_err(|e| Box::new(e) as ForgeBackendError)?;
            let (hang, missing) = {
                let mut reads = reads.lock().unwrap();
                *reads.reads.entry((number, operation)).or_default() += 1;
                reads.read_accounts.push(account.clone());
                reads.read_cwds.push(cwd.clone());
                if reads.tag_account {
                    summary.title = format!("{} @{}", summary.title, account.unwrap_or_default());
                }
                if let Some(hook) = reads.on_read.as_mut() {
                    hook();
                }
                (
                    reads.hang_summaries && operation == "summary",
                    !cwd.exists(),
                )
            };
            if missing {
                return Err(Box::new(ForgeError::BackendFailed) as ForgeBackendError);
            }
            if hang {
                futures_util::future::pending::<()>().await;
            }
            Ok(if operation == "summary" {
                ForgeRead::Summary(summary)
            } else {
                ForgeRead::Detail(PullRequestDetail {
                    merge_queue: None,
                    merge_queue_removal: None,
                    closing_issues: None,
                    maintainer_can_modify: None,
                    can_edit_maintainer_edits: None,
                    summary,
                    body: None,
                    head_sha: Some("abc".into()),
                    reviewers: None,
                    checks: None,
                    merge_state_status: None,
                    behind_by: None,
                    merge_capabilities: None,
                })
            })
        }
        .boxed())
    }
    fn dispatch_pr_write(
        &self,
        _: &PullRequestRef,
        method: &str,
        input: &Value,
        identity: &CredentialIdentity,
        _: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<Value, ForgeBackendError>>, ForgeBackendError> {
        if method != "pr.watch_fingerprints" {
            return Err(Box::new(ForgeError::Unavailable));
        }
        let numbers: Vec<u32> = input["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| u32::try_from(item["number"].as_u64().unwrap()).unwrap())
            .collect();
        let reads = self.reads.clone();
        let account = identity.account().map(str::to_owned);
        Ok(async move {
            fence
                .run(|| ())
                .map_err(|e| Box::new(e) as ForgeBackendError)?;
            let mut reads = reads.lock().unwrap();
            reads.fingerprints.push(numbers.clone());
            if let Some(hook) = reads.on_fingerprints.as_mut() {
                hook();
            }
            let limited = account
                .as_ref()
                .is_some_and(|account| reads.limited_accounts.contains(account));
            match reads.fail_fingerprints.or(limited.then_some("rate")) {
                Some("rate") => {
                    return Err(Box::new(ForgeError::RateLimited {
                        retry_at: Some(4_102_444_800_000),
                    }) as ForgeBackendError);
                }
                Some(_) => return Err(Box::new(ForgeError::Forbidden) as ForgeBackendError),
                None => {}
            }
            let fingerprints: Vec<Value> = numbers
                .iter()
                .map(|number| {
                    let updated = reads.updated.get(number).copied().unwrap_or('c');
                    json!({"status": "a".repeat(64), "remarks": "b".repeat(64), "updated": updated.to_string().repeat(64)})
                })
                .collect();
            Ok(json!({"fingerprints": fingerprints}))
        }
        .boxed())
    }
}

fn credential(secret: &str) -> CredentialSnapshot {
    credential_as("fixture", secret)
}

fn credential_as(account: &str, secret: &str) -> CredentialSnapshot {
    CredentialSnapshot::external(
        CredentialMetadata {
            provider: "github".into(),
            origin: "https://github.com".into(),
            account: Some(account.into()),
            secret_kind: None,
        },
        SecretValue::new(secret),
    )
    .unwrap()
}

fn github_forge(dir: &std::path::Path, backend: &CountingForge) -> Arc<ForgeHost> {
    github_forge_with(dir, backend, Arc::new(Source(credential("fixture-secret"))))
}

fn github_forge_with(
    dir: &std::path::Path,
    backend: &CountingForge,
    source: Arc<dyn CredentialSource>,
) -> Arc<ForgeHost> {
    ForgeHost::open(
        dir.to_path_buf(),
        Some(ForgeHostConfig {
            service: Some(ForgeService::with_credentials(Arc::new(backend.clone()))),
            credential_source: Some(source),
            ..Default::default()
        }),
        None,
    )
}

fn scratch() -> tempfile::TempDir {
    let path = crate::forge::test_home().join(".cache/goat2/scratch/forge");
    std::fs::create_dir_all(&path).unwrap();
    tempfile::Builder::new()
        .prefix("linked-refresh-")
        .tempdir_in(path)
        .unwrap()
}

#[tokio::test]
async fn merged_linked_prs_are_not_read_and_other_open_ones_only_when_their_fingerprint_changes() {
    let dir = scratch();
    let backend = CountingForge::default();
    // #1 and #2 merged long ago, #3 and #4 open; #4 (the newest open one) is the primary.
    for (number, state) in [
        (1, PullRequestState::Merged),
        (2, PullRequestState::Closed),
        (3, PullRequestState::Open),
        (4, PullRequestState::Open),
    ] {
        backend
            .summaries
            .lock()
            .unwrap()
            .insert(number, summary(number, state));
    }
    let forge = github_forge(dir.path(), &backend);
    let thread = ThreadId::new("th-linked-refresh");
    let cwd = dir.path().to_path_buf();
    for number in 1..=4 {
        let state = backend.summaries.lock().unwrap()[&number].state.clone();
        forge.link_thread_pr(thread.clone(), cwd.clone(), summary(number, state));
    }
    for _ in 0..3 {
        let status = forge
            .thread_pull_request(&thread, Some(cwd.clone()), false)
            .await
            .unwrap();
        assert_eq!(status.pull_requests.unwrap().len(), 4);
        assert_eq!(status.pull_request.unwrap().number.get(), 4);
    }
    assert_eq!(
        (backend.total(1), backend.total(2)),
        (0, 0),
        "merged and closed PRs are never read again"
    );
    assert_eq!(
        backend.total(3),
        1,
        "the other open PR is read once, then only when its fingerprint changes"
    );
    assert_eq!(
        backend.count(4, "summary"),
        0,
        "the primary's detail carries its summary"
    );
    assert!(backend.count(4, "detail") >= 1);
    assert_eq!(
        backend.reads.lock().unwrap().fingerprints,
        vec![vec![3]; 3],
        "one batched fingerprint request per refresh, for the open PRs besides the primary"
    );
    backend.reads.lock().unwrap().updated.insert(3, 'd');
    forge
        .thread_pull_request(&thread, Some(cwd.clone()), false)
        .await
        .unwrap();
    assert_eq!(
        backend.total(3),
        2,
        "a changed fingerprint reads the summary again"
    );
    assert_eq!((backend.total(1), backend.total(2)), (0, 0));
}

struct QuotaForge(CredentialIdentity);
impl ScopedForgeBackend for QuotaForge {
    fn dispatch(
        &self,
        _: &PullRequestRef,
        _: &ExecutionContext,
        _: &CredentialIdentity,
        _: &SecretValue,
    ) -> Result<BoxFuture<'static, Result<PullRequestSummary, ForgeBackendError>>, ForgeBackendError>
    {
        Err(Box::new(ForgeError::Unavailable))
    }
    fn quota_report(&self) -> Vec<crate::forge::quota::QuotaReport> {
        vec![crate::forge::quota::QuotaReport {
            identity: self.0.clone(),
            quota: Some(crate::forge::quota::QuotaSeen {
                buckets: vec![crate::forge::quota::QuotaBucket {
                    resource: "graphql".into(),
                    limit: 5000,
                    remaining: 4948,
                    reset_at_ms: 1_800_000_000_000,
                    restored: false,
                }],
                observed_at_ms: 1_799_999_000_000,
            }),
            refusals: Vec::new(),
            pauses: vec![("primary-quota-reserve", 1_800_000_000_000)],
        }]
    }
}

#[test]
fn forge_quota_names_the_credential_source_and_its_buckets_without_the_secret() {
    let dir = scratch();
    let snapshot = CredentialSnapshot::external(
        CredentialMetadata {
            provider: "github".into(),
            origin: "https://github.com".into(),
            account: Some("fixture".into()),
            secret_kind: None,
        },
        SecretValue::new("CANARY-quota-diagnostics"),
    )
    .unwrap();
    let forge = ForgeHost::open(
        dir.path().to_path_buf(),
        Some(ForgeHostConfig {
            service: Some(ForgeService::with_credentials(Arc::new(QuotaForge(
                snapshot.identity().clone(),
            )))),
            ..Default::default()
        }),
        None,
    );
    let quota = forge.forge_quota();
    assert_eq!(quota.len(), 1);
    let entry = &quota[0];
    assert_eq!(
        (
            entry.provider.as_str(),
            entry.origin.as_str(),
            entry.account.as_deref(),
            entry.source
        ),
        ("github", "https://github.com", Some("fixture"), "cli"),
        "a credential that is not configured in Settings came from GH_TOKEN or the gh login"
    );
    assert_eq!(entry.buckets[0].remaining, 4948);
    assert_eq!(
        entry.pauses,
        vec![("primary-quota-reserve", 1_800_000_000_000)]
    );
    assert!(!format!("{quota:?}").contains("CANARY-quota-diagnostics"));
}

#[tokio::test]
async fn each_thread_learns_a_merge_even_after_another_thread_read_it() {
    let dir = scratch();
    let backend = CountingForge::default();
    backend
        .summaries
        .lock()
        .unwrap()
        .insert(5, summary(5, PullRequestState::Merged));
    let forge = github_forge(dir.path(), &backend);
    let cached = vec![(dir.path().to_path_buf(), summary(5, PullRequestState::Open))];
    for thread in ["th-coordinator", "th-lane"] {
        let refreshed = forge
            .refresh_linked_summaries(&ThreadId::new(thread), cached.clone(), false)
            .await;
        assert!(
            matches!(&refreshed[0], super::host::LinkedRefresh::Read(Ok(read)) if read.state == PullRequestState::Merged),
            "{thread} keeps its own copy and must read the merge: {refreshed:?}"
        );
    }
    // The callers never stored the read (cancelled, or a failed save): the merge comes back from
    // memory without another forge read until a thread's copy has it.
    for thread in ["th-coordinator", "th-lane"] {
        let refreshed = forge
            .refresh_linked_summaries(&ThreadId::new(thread), cached.clone(), false)
            .await;
        assert!(
            matches!(&refreshed[0], super::host::LinkedRefresh::Read(Ok(read)) if read.state == PullRequestState::Merged),
            "{refreshed:?}"
        );
    }
    assert_eq!(
        backend.total(5),
        1,
        "the second thread gets the first thread's read of the same PR and credential"
    );
    // Once a thread's copy has the merge, nothing more is read or returned.
    let stored = vec![(
        dir.path().to_path_buf(),
        summary(5, PullRequestState::Merged),
    )];
    let refreshed = forge
        .refresh_linked_summaries(&ThreadId::new("th-lane"), stored, false)
        .await;
    assert!(matches!(refreshed[0], super::host::LinkedRefresh::Kept(_)));
}

#[tokio::test]
async fn a_closed_pr_is_asked_about_only_on_an_explicit_refresh_and_a_merged_one_never() {
    let dir = scratch();
    let backend = CountingForge::default();
    for (number, state) in [(6, PullRequestState::Open), (7, PullRequestState::Merged)] {
        backend
            .summaries
            .lock()
            .unwrap()
            .insert(number, summary(number, state));
    }
    let forge = github_forge(dir.path(), &backend);
    let thread = ThreadId::new("th-reopen");
    // #6 was closed and has been reopened on GitHub.
    let cached = vec![
        (
            dir.path().to_path_buf(),
            summary(6, PullRequestState::Closed),
        ),
        (
            dir.path().to_path_buf(),
            summary(7, PullRequestState::Merged),
        ),
    ];
    let quiet = forge
        .refresh_linked_summaries(&thread, cached.clone(), false)
        .await;
    assert!(matches!(quiet[0], super::host::LinkedRefresh::Kept(_)));
    let explicit = forge.refresh_linked_summaries(&thread, cached, true).await;
    assert!(
        matches!(&explicit[0], super::host::LinkedRefresh::Read(Ok(read)) if read.state == PullRequestState::Open),
        "{explicit:?}"
    );
    assert!(matches!(explicit[1], super::host::LinkedRefresh::Kept(_)));
    assert_eq!(backend.total(7), 0, "a merged PR never changes again");
}

#[cfg(test)]
#[path = "linked_batch_review_tests.rs"]
mod linked_batch_review_tests;
#[path = "linked_batch_selection_tests.rs"]
mod linked_batch_selection_tests;
#[path = "linked_batch_tests.rs"]
mod linked_batch_tests;
