//! Round-2 review regression for the host-wide linked pull request batch (RL-C4): the host picks
//! one of several stored credentials for an origin (the first active record,
//! [CredentialStore::find_for_origin]), so the selection can move to another credential while
//! the credential a fingerprint was resolved under stays valid. A batch must not read, record or
//! hand out a summary under the credential it no longer selects: it re-resolves the selection at
//! each step and fails the pull request with a changed credential when it moved. The fake forge
//! runs its hooks after the dispatch fence, where a helper request starts, so a switch while a
//! request is in flight is exercised.
use super::super::credentials::{CredentialId, CredentialMaterial, CredentialStore};
use super::super::host::{ForgeHostError, LinkedRefresh, LinkedRefreshRequest};
use super::*;

fn metadata(account: &str) -> CredentialMetadata {
    CredentialMetadata {
        provider: "github".into(),
        origin: "https://github.com".into(),
        account: Some(account.into()),
        secret_kind: None,
    }
}

fn material(account: &str) -> CredentialMaterial {
    CredentialMaterial::Value(SecretValue::new(format!("secret-{account}")))
}

/// Two stored credentials for https://github.com. The record that sorts first starts signed out,
/// so the host selects the other one (`old`); [Self::switch] reconnects the first record, which
/// moves the selection to it (`new`) while `old` stays active and unchanged.
#[derive(Clone)]
struct TwoAccounts {
    store: Arc<CredentialStore>,
    first: CredentialId,
    new: String,
    old: String,
}

impl TwoAccounts {
    fn open(dir: &std::path::Path) -> Self {
        let store = CredentialStore::open(dir.join("forge-credentials")).unwrap();
        let x = store
            .create(metadata("acct-x"), material("acct-x"))
            .unwrap();
        let y = store
            .create(metadata("acct-y"), material("acct-y"))
            .unwrap();
        let ((first, new), (_, old)) = if x.as_str() < y.as_str() {
            ((x, "acct-x"), (y, "acct-y"))
        } else {
            ((y, "acct-y"), (x, "acct-x"))
        };
        store.disconnect(&first).unwrap();
        Self {
            store,
            first,
            new: new.into(),
            old: old.into(),
        }
    }
    fn switch(&self) {
        self.store
            .rotate(&self.first, metadata(&self.new), material(&self.new))
            .unwrap();
    }
    fn switch_back(&self) {
        self.store.disconnect(&self.first).unwrap();
    }
    /// A hook that switches once.
    fn switch_once(&self) -> Box<dyn FnMut() + Send> {
        let mut once = Some(self.clone());
        Box::new(move || {
            if let Some(accounts) = once.take() {
                accounts.switch();
            }
        })
    }
}

fn host(dir: &std::path::Path, backend: &CountingForge) -> Arc<ForgeHost> {
    ForgeHost::open(
        dir.to_path_buf(),
        Some(ForgeHostConfig {
            service: Some(ForgeService::with_credentials(Arc::new(backend.clone()))),
            ..Default::default()
        }),
        None,
    )
}

fn backend_with(numbers: &[u32]) -> CountingForge {
    let backend = CountingForge::default();
    for number in numbers {
        backend
            .summaries
            .lock()
            .unwrap()
            .insert(*number, summary(*number, PullRequestState::Open));
    }
    backend.reads.lock().unwrap().tag_account = true;
    backend
}

fn threads(cwd: &std::path::Path, numbers: &[u32], count: usize) -> Vec<LinkedRefreshRequest> {
    (0..count)
        .map(|index| LinkedRefreshRequest {
            thread: ThreadId::new(format!("th-selection-{index}")),
            entries: numbers
                .iter()
                .map(|number| (cwd.to_path_buf(), summary(*number, PullRequestState::Open)))
                .collect(),
            explicit: false,
        })
        .collect()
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

fn changed(results: &[Vec<LinkedRefresh>]) -> bool {
    results.iter().flatten().all(|refresh| {
        matches!(refresh, LinkedRefresh::Read(Err(ForgeHostError::Precondition(message))) if message == "Forge credential changed.")
    })
}

fn reads_under(backend: &CountingForge, account: &str) -> usize {
    let reads = backend.reads.lock().unwrap();
    reads
        .read_accounts
        .iter()
        .filter(|read| read.as_deref() == Some(account))
        .count()
}

async fn bounded<T>(batch: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(std::time::Duration::from_secs(10), batch)
        .await
        .expect("the batch answers")
}

#[tokio::test]
async fn a_selection_switch_while_the_fingerprint_request_runs_reads_nothing_under_the_old_credential()
 {
    let dir = scratch();
    let accounts = TwoAccounts::open(dir.path());
    let backend = backend_with(&[6]);
    let forge = host(dir.path(), &backend);
    backend.reads.lock().unwrap().on_fingerprints = Some(accounts.switch_once());
    let switched = bounded(forge.refresh_linked_batch(threads(dir.path(), &[6], 2))).await;
    assert!(changed(&switched), "{switched:?}");
    assert_eq!(
        reads_under(&backend, &accounts.old),
        0,
        "no summary read under the credential the host no longer selects"
    );
    let next = bounded(forge.refresh_linked_batch(threads(dir.path(), &[6], 2))).await;
    assert_eq!(
        titles(&next),
        vec![Some(format!("PR 6 @{}", accounts.new)); 2],
        "the next pass reads under the credential now selected: {next:?}"
    );
}

#[tokio::test]
async fn a_selection_switch_while_the_summary_read_runs_records_and_hands_out_nothing() {
    let dir = scratch();
    let accounts = TwoAccounts::open(dir.path());
    let backend = backend_with(&[6]);
    let forge = host(dir.path(), &backend);
    backend.reads.lock().unwrap().on_read = Some(accounts.switch_once());
    let switched = bounded(forge.refresh_linked_batch(threads(dir.path(), &[6], 2))).await;
    assert_eq!(
        reads_under(&backend, &accounts.old),
        1,
        "the read started under the old credential"
    );
    assert!(changed(&switched), "{switched:?}");
    let next = bounded(forge.refresh_linked_batch(threads(dir.path(), &[6], 2))).await;
    assert_eq!(
        titles(&next),
        vec![Some(format!("PR 6 @{}", accounts.new)); 2],
        "{next:?}"
    );
    // Back on the old credential: its read was never recorded, so #6 is read again.
    backend.reads.lock().unwrap().on_read = None;
    accounts.switch_back();
    let back = bounded(forge.refresh_linked_batch(threads(dir.path(), &[6], 2))).await;
    assert_eq!(
        titles(&back),
        vec![Some(format!("PR 6 @{}", accounts.old)); 2],
        "{back:?}"
    );
    assert_eq!(reads_under(&backend, &accounts.old), 2);
}

#[tokio::test]
async fn a_selection_switch_before_a_known_read_is_handed_out_fails_it() {
    let dir = scratch();
    let accounts = TwoAccounts::open(dir.path());
    let backend = backend_with(&[6, 7]);
    let forge = host(dir.path(), &backend);
    // #6 is read under the old credential; the threads never store the read, so the next pass
    // hands it out from memory (unchanged fingerprint).
    let first = bounded(forge.refresh_linked_batch(threads(dir.path(), &[6], 2))).await;
    assert_eq!(
        titles(&first),
        vec![Some(format!("PR 6 @{}", accounts.old)); 2]
    );
    // #7 is new and read in the same batch; the selection moves while it is read.
    backend.reads.lock().unwrap().on_read = Some(accounts.switch_once());
    let switched = bounded(forge.refresh_linked_batch(threads(dir.path(), &[6, 7], 2))).await;
    assert_eq!(
        backend.total(6),
        1,
        "#6 was answered from memory, not read again"
    );
    assert!(changed(&switched), "{switched:?}");
    let next = bounded(forge.refresh_linked_batch(threads(dir.path(), &[6, 7], 2))).await;
    assert_eq!(
        titles(&next),
        [6, 7, 6, 7]
            .iter()
            .map(|number| Some(format!("PR {number} @{}", accounts.new)))
            .collect::<Vec<_>>(),
        "{next:?}"
    );
}
