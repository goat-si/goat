//! Host-wide linked pull request batches (RL-C4): due linked pull requests of every thread share
//! fingerprint requests per credential and forge host (at most ten per request), the same pull
//! request is asked and read once, and the watch sweep and linked refreshes share a fingerprint
//! either one fetched in the last minute. The upstream version reads linked pull requests per project and pull
//! request across threads (`apps/server/src/orchestration-v2/PullRequestSyncReactor.ts:558-566,
//! 821-845` @ e4cf750abd) and batches fingerprint aliases per credential
//! (`packages/source-control-github/src/server/gitHubGraphQlClient.ts:239-245`).
use super::*;
use crate::forge::protocol::WatchFingerprintRead;
use std::path::PathBuf;

/// A credential source a test can rotate.
struct Switch(Mutex<CredentialSnapshot>);
#[async_trait::async_trait]
impl CredentialSource for Switch {
    async fn snapshot(&self) -> Result<CredentialSnapshot, CredentialError> {
        Ok(self.0.lock().unwrap().clone())
    }
}

fn open_prs(backend: &CountingForge, numbers: impl IntoIterator<Item = u32>) {
    for number in numbers {
        backend
            .summaries
            .lock()
            .unwrap()
            .insert(number, summary(number, PullRequestState::Open));
    }
}

/// One request per thread: thread `index` links the PRs `links(index)`, all cached open.
fn requests(
    cwd: &std::path::Path,
    threads: usize,
    links: impl Fn(usize) -> Vec<u32>,
) -> Vec<super::super::host::LinkedRefreshRequest> {
    (0..threads)
        .map(|index| super::super::host::LinkedRefreshRequest {
            thread: ThreadId::new(format!("th-batch-{index}")),
            entries: links(index)
                .into_iter()
                .map(|number| (cwd.to_path_buf(), summary(number, PullRequestState::Open)))
                .collect(),
            explicit: false,
        })
        .collect()
}

fn summaries_read(backend: &CountingForge) -> usize {
    backend
        .reads
        .lock()
        .unwrap()
        .reads
        .iter()
        .filter(|((_, operation), _)| *operation == "summary")
        .map(|(_, count)| count)
        .sum()
}

fn fingerprint_sizes(backend: &CountingForge) -> Vec<usize> {
    let mut sizes: Vec<usize> = backend
        .reads
        .lock()
        .unwrap()
        .fingerprints
        .iter()
        .map(Vec::len)
        .collect();
    sizes.sort_unstable();
    sizes
}

fn read_ok(refresh: &LinkedRefresh) -> Option<&PullRequestSummary> {
    match refresh {
        LinkedRefresh::Read(Ok(read)) => Some(read),
        _ => None,
    }
}

use super::super::host::LinkedRefresh;

#[tokio::test]
async fn duplicate_linked_prs_share_one_fingerprint_and_summary_read_across_threads() {
    let dir = scratch();
    let backend = CountingForge::default();
    backend
        .summaries
        .lock()
        .unwrap()
        .insert(5, summary(5, PullRequestState::Merged));
    let forge = github_forge(dir.path(), &backend);
    let results = forge
        .refresh_linked_batch(requests(dir.path(), 3, |_| vec![5]))
        .await;
    for refreshed in &results {
        assert!(
            read_ok(&refreshed[0]).is_some_and(|read| read.state == PullRequestState::Merged),
            "{refreshed:?}"
        );
    }
    let fingerprints = backend.reads.lock().unwrap().fingerprints.len();
    assert_eq!((fingerprints, backend.total(5)), (1, 1));
}

#[tokio::test]
async fn ten_due_prs_on_ten_threads_cost_one_fingerprint_request_and_fifteen_cost_two() {
    let dir = scratch();
    let backend = CountingForge::default();
    open_prs(&backend, 1..=15);
    let forge = github_forge(dir.path(), &backend);
    forge
        .refresh_linked_batch(requests(dir.path(), 10, |index| {
            vec![u32::try_from(index).unwrap() + 1]
        }))
        .await;
    assert_eq!(
        fingerprint_sizes(&backend),
        vec![10],
        "one request for ten PRs"
    );
    assert_eq!(
        summaries_read(&backend),
        10,
        "each PR is read once on first sight"
    );
    // Unchanged: one fingerprint request and no summary read.
    backend.reads.lock().unwrap().fingerprints.clear();
    let quiet = forge
        .refresh_linked_batch(requests(dir.path(), 10, |index| {
            vec![u32::try_from(index).unwrap() + 1]
        }))
        .await;
    assert!(
        quiet
            .iter()
            .flatten()
            .all(|r| matches!(r, LinkedRefresh::Kept(_)))
    );
    assert_eq!(fingerprint_sizes(&backend), vec![10]);
    assert_eq!(
        summaries_read(&backend),
        10,
        "an unchanged fingerprint reads nothing"
    );
    backend.reads.lock().unwrap().fingerprints.clear();
    forge
        .refresh_linked_batch(requests(dir.path(), 15, |index| {
            vec![u32::try_from(index).unwrap() + 1]
        }))
        .await;
    assert_eq!(
        fingerprint_sizes(&backend),
        vec![5, 10],
        "fifteen PRs: two requests"
    );
}

#[tokio::test]
async fn a_changed_fingerprint_reads_one_summary_per_unique_pr_for_every_thread() {
    let dir = scratch();
    let backend = CountingForge::default();
    open_prs(&backend, 1..=3);
    let forge = github_forge(dir.path(), &backend);
    // Six threads, two per PR.
    let links = |index: usize| vec![u32::try_from(index % 3).unwrap() + 1];
    forge
        .refresh_linked_batch(requests(dir.path(), 6, links))
        .await;
    assert_eq!(
        fingerprint_sizes(&backend),
        vec![3],
        "duplicates take one slot"
    );
    assert_eq!(summaries_read(&backend), 3);
    backend.reads.lock().unwrap().updated.insert(2, 'd');
    backend.summaries.lock().unwrap().get_mut(&2).unwrap().title = "Renamed".into();
    let changed = forge
        .refresh_linked_batch(requests(dir.path(), 6, links))
        .await;
    assert_eq!(backend.total(2), 2, "one more read of the changed PR");
    assert_eq!(summaries_read(&backend), 4);
    for (index, refreshed) in changed.iter().enumerate() {
        if links(index) == vec![2] {
            assert!(
                read_ok(&refreshed[0]).is_some_and(|read| read.title == "Renamed"),
                "every thread linking the PR gets the read: {refreshed:?}"
            );
        } else {
            assert!(
                matches!(refreshed[0], LinkedRefresh::Kept(_)),
                "{refreshed:?}"
            );
        }
    }
}

#[tokio::test]
async fn the_watch_sweep_and_linked_refreshes_share_a_fingerprint_from_the_last_minute() {
    let dir = scratch();
    let backend = CountingForge::default();
    open_prs(&backend, [3, 4]);
    let forge = github_forge(dir.path(), &backend);
    let target = |number| {
        vec![(
            PathBuf::from(dir.path()),
            goat2_contracts::PullRequestRef {
                host: "github.com".into(),
                repository: "owner/repo".into(),
                number: NonZeroU32::new(number).unwrap(),
            },
        )]
    };
    forge
        .refresh_linked_batch(requests(dir.path(), 1, |_| vec![4]))
        .await;
    assert_eq!(fingerprint_sizes(&backend), vec![1]);
    let watched = forge
        .pull_request_watch_sweep_fingerprints(&target(4))
        .await
        .unwrap();
    assert!(matches!(watched[0], WatchFingerprintRead::Found(_)));
    assert_eq!(
        fingerprint_sizes(&backend),
        vec![1],
        "the watch sweep reuses the linked refresh's fingerprint"
    );
    // A path never answers its own due read from its own earlier fetch: due times stay its own.
    for _ in 0..2 {
        forge
            .pull_request_watch_sweep_fingerprints(&target(3))
            .await
            .unwrap();
    }
    assert_eq!(fingerprint_sizes(&backend), vec![1, 1, 1]);
    // The linked refresh reuses what the watch sweep just fetched.
    let linked = forge
        .refresh_linked_batch(requests(dir.path(), 2, |_| vec![3]))
        .await;
    assert_eq!(fingerprint_sizes(&backend), vec![1, 1, 1]);
    assert!(
        linked.iter().all(|r| read_ok(&r[0]).is_some()),
        "{linked:?}"
    );
    assert_eq!(
        (backend.total(3), backend.total(4)),
        (1, 1),
        "one first-sight read per PR"
    );
    // The plain call (tests and diagnostics) neither reuses nor records.
    forge
        .pull_request_watch_fingerprints(&target(4))
        .await
        .unwrap();
    assert_eq!(fingerprint_sizes(&backend), vec![1, 1, 1, 1]);
}

#[tokio::test]
async fn another_credential_never_reuses_a_fingerprint_or_a_summary() {
    let dir = scratch();
    let backend = CountingForge::default();
    open_prs(&backend, [6]);
    let source = Arc::new(Switch(Mutex::new(credential("fixture-a"))));
    let forge = github_forge_with(dir.path(), &backend, source.clone());
    let target = vec![(
        PathBuf::from(dir.path()),
        goat2_contracts::PullRequestRef {
            host: "github.com".into(),
            repository: "owner/repo".into(),
            number: NonZeroU32::new(6).unwrap(),
        },
    )];
    forge
        .refresh_linked_batch(requests(dir.path(), 2, |_| vec![6]))
        .await;
    assert_eq!(
        (fingerprint_sizes(&backend), summaries_read(&backend)),
        (vec![1], 1)
    );
    *source.0.lock().unwrap() = credential("fixture-b");
    forge
        .pull_request_watch_sweep_fingerprints(&target)
        .await
        .unwrap();
    assert_eq!(
        fingerprint_sizes(&backend),
        vec![1, 1],
        "the watch sweep under another credential asks again"
    );
    let refreshed = forge
        .refresh_linked_batch(requests(dir.path(), 2, |_| vec![6]))
        .await;
    assert_eq!(
        summaries_read(&backend),
        2,
        "what the first credential read does not count as seen for the second"
    );
    assert!(
        refreshed.iter().all(|r| read_ok(&r[0]).is_some()),
        "{refreshed:?}"
    );
}

#[tokio::test]
async fn a_rate_limit_a_refusal_or_a_cancelled_refresh_keeps_the_prior_state() {
    let dir = scratch();
    let backend = CountingForge::default();
    open_prs(&backend, [9]);
    let forge = github_forge(dir.path(), &backend);
    let batch = || requests(dir.path(), 2, |_| vec![9]);
    forge.refresh_linked_batch(batch()).await;
    assert_eq!(summaries_read(&backend), 1);
    // A rate limit reads nothing and reports it for each asked PR.
    backend.reads.lock().unwrap().fail_fingerprints = Some("rate");
    let limited = forge.refresh_linked_batch(batch()).await;
    assert!(limited.iter().all(|r| matches!(
        r[0],
        LinkedRefresh::Read(Err(super::super::host::ForgeHostError::RateLimited { .. }))
    )));
    assert_eq!(summaries_read(&backend), 1);
    // A refusal answers no fingerprint: the PR is read through the summary cache once.
    backend.reads.lock().unwrap().fail_fingerprints = Some("refused");
    forge.refresh_linked_batch(batch()).await;
    backend.reads.lock().unwrap().fail_fingerprints = None;
    let reads = summaries_read(&backend);
    assert!(reads <= 2, "one read for both threads at most: {reads}");
    // Neither stored anything: the unchanged fingerprint still matches what was last read.
    let quiet = forge.refresh_linked_batch(batch()).await;
    assert!(
        quiet.iter().all(|r| matches!(r[0], LinkedRefresh::Kept(_))),
        "{quiet:?}"
    );
    assert_eq!(summaries_read(&backend), reads);
    // A refresh cancelled during its summary read does not mark the change as seen.
    backend.reads.lock().unwrap().updated.insert(9, 'e');
    backend.summaries.lock().unwrap().get_mut(&9).unwrap().title = "Changed".into();
    backend.reads.lock().unwrap().hang_summaries = true;
    let cancelled = tokio::time::timeout(
        std::time::Duration::from_millis(200),
        forge.refresh_linked_batch(batch()),
    )
    .await;
    assert!(cancelled.is_err(), "the summary read never answers");
    backend.reads.lock().unwrap().hang_summaries = false;
    let after = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        forge.refresh_linked_batch(batch()),
    )
    .await
    .expect("the next refresh does not wait for the cancelled read");
    assert!(
        after
            .iter()
            .all(|r| read_ok(&r[0]).is_some_and(|read| read.title == "Changed")),
        "{after:?}"
    );
}

#[tokio::test]
async fn an_explicit_refresh_forces_one_fresh_read_for_every_thread_of_the_pr() {
    let dir = scratch();
    let backend = CountingForge::default();
    open_prs(&backend, [8]);
    let forge = github_forge(dir.path(), &backend);
    forge
        .refresh_linked_batch(requests(dir.path(), 3, |_| vec![8]))
        .await;
    assert_eq!(summaries_read(&backend), 1);
    let mut asked = requests(dir.path(), 3, |_| vec![8]);
    asked[1].explicit = true;
    let refreshed = forge.refresh_linked_batch(asked).await;
    assert_eq!(
        summaries_read(&backend),
        2,
        "one fresh read although nothing changed"
    );
    assert!(read_ok(&refreshed[1][0]).is_some(), "{refreshed:?}");
}
