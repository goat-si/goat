//! Round-1 review regressions for the host-wide linked pull request batch (RL-C4).
//!
//! - P1-a: a summary read is bound to the credential its fingerprint was resolved under. A
//!   credential switch while the fingerprint call is in flight, or right after it answered, never
//!   records another credential's read under the first one's scope or hands it to its threads.
//! - P1-b: a rate limit fails only its own credential group (forge host + credential); the other
//!   groups of the batch refresh normally. The upstream version reads each host group on its own and pauses only
//!   that host (`apps/server/src/orchestration-v2/PullRequestSyncReactor.ts:821-850` @ e4cf750abd).
//! - P2: a shared summary read that fails on one checkout is tried once on each other checkout of
//!   the same credential scope, and a failure goes only to threads whose own checkout failed.
//!   GOAT 1 reads each watch from its own checkout
//!   (`apps/server/src/orchestration-v2/PullRequestWatchReactor.ts:145-147` @ origin/dev).
use super::super::credentials::{CredentialMaterial, CredentialStore};
use super::super::host::{ForgeHostError, LinkedRefresh, LinkedRefreshRequest};
use super::*;

/// A credential source that switches to another credential once armed: after `skip` more
/// snapshots, every snapshot answers `next`.
struct Flip {
    current: Mutex<CredentialSnapshot>,
    pending: Mutex<Option<(usize, CredentialSnapshot)>>,
}
impl Flip {
    fn arm(&self, skip: usize, next: CredentialSnapshot) {
        *self.pending.lock().unwrap() = Some((skip, next));
    }
    fn set(&self, next: CredentialSnapshot) {
        *self.pending.lock().unwrap() = None;
        *self.current.lock().unwrap() = next;
    }
}
#[async_trait::async_trait]
impl CredentialSource for Flip {
    async fn snapshot(&self) -> Result<CredentialSnapshot, CredentialError> {
        let mut pending = self.pending.lock().unwrap();
        match pending.as_mut() {
            Some((0, _)) => {
                let (_, next) = pending.take().unwrap();
                *self.current.lock().unwrap() = next;
            }
            Some((skip, _)) => *skip -= 1,
            None => {}
        }
        Ok(self.current.lock().unwrap().clone())
    }
}

fn pr_summary(host: &str, number: u32) -> PullRequestSummary {
    let mut summary = summary(number, PullRequestState::Open);
    summary.host = host.into();
    summary.url = format!("https://{host}/owner/repo/pull/{number}");
    summary
}

fn linked(entries: Vec<(std::path::PathBuf, PullRequestSummary)>) -> LinkedRefreshRequest {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let index = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    LinkedRefreshRequest {
        thread: ThreadId::new(format!("th-review-{index}")),
        entries,
        explicit: false,
    }
}

fn titles(results: &[Vec<LinkedRefresh>]) -> Vec<Option<String>> {
    results
        .iter()
        .flatten()
        .map(|refresh| match refresh {
            LinkedRefresh::Read(Ok(read)) => Some(read.title.clone()),
            _ => None,
        })
        .collect()
}

fn accounts(backend: &CountingForge) -> Vec<Option<String>> {
    backend.reads.lock().unwrap().read_accounts.clone()
}

/// A batch must answer; a hang fails the test instead of the run.
async fn bounded<T>(batch: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(std::time::Duration::from_secs(10), batch)
        .await
        .expect("the batch answers")
}

/// Two threads link #6; the credential switches from acct-a to acct-b during the batch, `skip`
/// snapshots after the fingerprint request was sent (0: while it is in flight; 1: after the
/// fingerprint answer was checked, before the summary read).
async fn credential_switch_during_the_batch(skip: usize) {
    let dir = scratch();
    let backend = CountingForge::default();
    backend
        .summaries
        .lock()
        .unwrap()
        .insert(6, summary(6, PullRequestState::Open));
    backend.reads.lock().unwrap().tag_account = true;
    let source = Arc::new(Flip {
        current: Mutex::new(credential_as("acct-a", "secret-a")),
        pending: Mutex::new(None),
    });
    let forge = github_forge_with(dir.path(), &backend, source.clone());
    let batch = || {
        vec![
            linked(vec![(
                dir.path().to_path_buf(),
                summary(6, PullRequestState::Open),
            )]),
            linked(vec![(
                dir.path().to_path_buf(),
                summary(6, PullRequestState::Open),
            )]),
        ]
    };
    let armed = source.clone();
    backend.reads.lock().unwrap().on_fingerprints = Some(Box::new(move || {
        armed.arm(skip, credential_as("acct-b", "secret-b"));
    }));
    let switched = forge.refresh_linked_batch(batch()).await;
    backend.reads.lock().unwrap().on_fingerprints = None;
    assert!(
        titles(&switched)
            .iter()
            .all(|title| title.as_deref() != Some("PR 6 @acct-b")),
        "acct-b's read never answers threads asked under acct-a: {switched:?}"
    );
    assert!(
        !accounts(&backend).contains(&Some("acct-b".into())),
        "no summary read under acct-b for acct-a's fingerprint: {:?}",
        accounts(&backend)
    );
    // The next sweep reads under the credential now selected.
    let next = forge.refresh_linked_batch(batch()).await;
    assert_eq!(
        titles(&next),
        vec![Some("PR 6 @acct-b".into()); 2],
        "{next:?}"
    );
    // Back on acct-a: nothing was recorded under acct-a's scope, so #6 is read under acct-a.
    source.set(credential_as("acct-a", "secret-a"));
    let back = forge.refresh_linked_batch(batch()).await;
    assert_eq!(
        titles(&back),
        vec![Some("PR 6 @acct-a".into()); 2],
        "{back:?}"
    );
    assert_eq!(accounts(&backend).last(), Some(&Some("acct-a".into())));
}

#[tokio::test]
async fn a_credential_switch_while_the_fingerprint_call_is_in_flight_never_crosses_scopes() {
    credential_switch_during_the_batch(0).await;
}

#[tokio::test]
async fn a_credential_switch_after_the_fingerprint_answered_never_crosses_scopes() {
    credential_switch_during_the_batch(1).await;
}

#[tokio::test]
async fn a_rate_limit_fails_only_its_own_credential_group() {
    let dir = scratch();
    let store = CredentialStore::open(dir.path().join("forge-credentials")).unwrap();
    for (origin, account) in [
        ("https://github.com", "acct-a"),
        ("https://ghe.example.com", "acct-b"),
    ] {
        store
            .create(
                CredentialMetadata {
                    provider: "github".into(),
                    origin: origin.into(),
                    account: Some(account.into()),
                    secret_kind: None,
                },
                CredentialMaterial::Value(SecretValue::new(format!("secret-{account}"))),
            )
            .unwrap();
    }
    let backend = CountingForge::default();
    for (host, number) in [
        ("github.com", 1),
        ("github.com", 2),
        ("ghe.example.com", 11),
        ("ghe.example.com", 12),
    ] {
        backend
            .summaries
            .lock()
            .unwrap()
            .insert(number, pr_summary(host, number));
    }
    backend.reads.lock().unwrap().limited_accounts = vec!["acct-b".into()];
    let forge = ForgeHost::open(
        dir.path().to_path_buf(),
        Some(ForgeHostConfig {
            service: Some(ForgeService::with_credentials(Arc::new(backend.clone()))),
            ..Default::default()
        }),
        None,
    );
    let cwd = dir.path().to_path_buf();
    let batch = || {
        vec![
            linked(vec![
                (cwd.clone(), pr_summary("github.com", 1)),
                (cwd.clone(), pr_summary("github.com", 2)),
            ]),
            linked(vec![
                (cwd.clone(), pr_summary("ghe.example.com", 11)),
                (cwd.clone(), pr_summary("ghe.example.com", 12)),
            ]),
            linked(vec![
                (cwd.clone(), pr_summary("github.com", 1)),
                (cwd.clone(), pr_summary("ghe.example.com", 11)),
            ]),
        ]
    };
    let limited = bounded(forge.refresh_linked_batch(batch())).await;
    let kinds: Vec<Vec<&str>> = limited
        .iter()
        .map(|thread| {
            thread
                .iter()
                .map(|refresh| match refresh {
                    LinkedRefresh::Read(Ok(_)) => "read",
                    LinkedRefresh::Read(Err(ForgeHostError::RateLimited { .. })) => "limited",
                    LinkedRefresh::Read(Err(_)) => "error",
                    LinkedRefresh::Kept(_) => "kept",
                })
                .collect()
        })
        .collect();
    assert_eq!(
        kinds,
        vec![
            vec!["read", "read"],
            vec!["limited", "limited"],
            vec!["read", "limited"]
        ],
        "{limited:?}"
    );
    assert_eq!(
        (
            backend.total(1),
            backend.total(2),
            backend.total(11),
            backend.total(12)
        ),
        (1, 1, 0, 0),
        "github.com PRs are read once each, the limited group's PRs not at all"
    );
    // The limited group recorded nothing: once the limit lifts its PRs are read on first sight,
    // and the other group's unchanged PRs are kept.
    backend.reads.lock().unwrap().limited_accounts.clear();
    let lifted = bounded(forge.refresh_linked_batch(batch())).await;
    assert!(
        matches!(
            lifted[0][..],
            [LinkedRefresh::Kept(_), LinkedRefresh::Kept(_)]
        ),
        "{lifted:?}"
    );
    assert!(
        lifted[1]
            .iter()
            .all(|refresh| matches!(refresh, LinkedRefresh::Read(Ok(_)))),
        "{lifted:?}"
    );
    assert_eq!((backend.total(11), backend.total(12)), (1, 1));
}

#[tokio::test]
async fn a_failed_checkout_retries_the_shared_read_on_a_sibling_checkout() {
    let dir = scratch();
    let backend = CountingForge::default();
    backend
        .summaries
        .lock()
        .unwrap()
        .insert(7, summary(7, PullRequestState::Open));
    let forge = github_forge(dir.path(), &backend);
    let removed = dir.path().join("co-removed");
    let usable = dir.path().join("co-usable");
    std::fs::create_dir_all(&usable).unwrap();
    let batch = |explicit: bool| {
        let mut requests = vec![
            linked(vec![(removed.clone(), summary(7, PullRequestState::Open))]),
            linked(vec![(usable.clone(), summary(7, PullRequestState::Open))]),
        ];
        for request in &mut requests {
            request.explicit = explicit;
        }
        requests
    };
    let refreshed = forge.refresh_linked_batch(batch(false)).await;
    assert!(
        matches!(refreshed[1][0], LinkedRefresh::Read(Ok(_))),
        "the thread with a usable checkout gets the summary: {refreshed:?}"
    );
    assert!(
        matches!(refreshed[0][0], LinkedRefresh::Read(_)),
        "the removed checkout's thread gets the read or its own error: {refreshed:?}"
    );
    let cwds = backend.reads.lock().unwrap().read_cwds.clone();
    assert_eq!(
        cwds,
        vec![removed.clone(), usable.clone()],
        "one try per checkout, one successful read"
    );
    // Both checkouts gone, both threads ask: each checkout is tried once and both threads report
    // the failure.
    std::fs::remove_dir_all(&usable).unwrap();
    let failed = forge.refresh_linked_batch(batch(true)).await;
    assert!(
        failed
            .iter()
            .all(|thread| matches!(thread[0], LinkedRefresh::Read(Err(_)))),
        "{failed:?}"
    );
    assert_eq!(backend.reads.lock().unwrap().read_cwds.len(), 4);
}
