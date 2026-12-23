//! Linked pull request refreshes on the shared GitHub quota. Every machine and lane shares one
//! GitHub account, and the host re-read every linked pull request of a thread (merged ones too)
//! for its PR chip, list and card. Merged pull requests are kept as linked (they never change
//! again), and closed ones too unless the caller asks to see a reopen (an explicit refresh). The
//! rest are asked through the batched watch fingerprint
//! ([ForgeHost::pull_request_watch_fingerprints]) and read only when it changed since the last
//! read under the same credential. Forges without fingerprints read as before.
//!
//! The host`s PR sync refreshes every due thread in one [ForgeHost::refresh_linked_batch]: the
//! same pull request under the same credential takes one fingerprint slot and at most one summary
//! read, whose answer goes to every thread linking it. The upstream version groups linked pull requests the
//! same way, per project and pull request across threads
//! (`apps/server/src/orchestration-v2/PullRequestSyncReactor.ts:558-566` @ e4cf750abd).
//!
//! The shared read runs under the credential its fingerprint was resolved under, or not at all
//! (a credential selected meanwhile is read on the next pass). The host picks one of several
//! stored credentials for an origin, so the selection can move while that credential stays
//! valid: the credential selection is resolved again as a fresh request would before the read,
//! after a failed read, and once more before anything is recorded or handed out (answers from
//! memory included); a pull request whose credential is no longer selected fails with a changed
//! credential and nothing is recorded for it. It starts from the first thread`s
//! checkout and moves to the next distinct checkout only while a read fails on its checkout, so a
//! removed or broken checkout does not fail the threads with a working one. GOAT 1 reads each
//! watch from its own checkout (`apps/server/src/orchestration-v2/PullRequestWatchReactor.ts:145-147`
//! @ origin/dev).
use super::pr_writes::{FingerprintUse, ResolvedCredential, ScopedPr, Selection};
use super::{
    ExecutionContext, ForgeHost, ForgeHostError, ForgeOperation, ForgeRead,
    LOCAL_EXECUTION_CONTEXT, THREAD_PR_FETCH_CONCURRENCY,
};
use crate::forge::credentials::{
    CredentialError, CredentialIdentity, CredentialSnapshot, CredentialSource,
};
use crate::forge::protocol::WatchFingerprintRead;
use crate::forge::quota::{QuotaBucket, QuotaReport, Refusal};
use futures_util::stream::{self, StreamExt};
use goat2_contracts::{PullRequestRef, PullRequestState, PullRequestSummary, ThreadId};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Fingerprints (status, updated) of linked pull requests as of their last summary read, by
/// credential scope and pull request. Each entry keeps the summary that read returned: a thread
/// whose saved copy differs (another thread read it, or its caller never stored the read) gets it
/// without another read.
pub(super) type LinkedSeen = HashMap<ScopedPr, ((String, String), PullRequestSummary)>;
const LINKED_SEEN_MAX: usize = 4096;

/// One thread's linked pull requests in a host-wide refresh ([ForgeHost::refresh_linked_batch]).
#[derive(Clone, Debug)]
pub struct LinkedRefreshRequest {
    pub thread: ThreadId,
    /// (checkout, cached summary).
    pub entries: Vec<(PathBuf, PullRequestSummary)>,
    /// A person or agent asked: every open and closed one is read past the caches.
    pub explicit: bool,
}

/// What one linked pull request refresh did.
#[derive(Debug)]
pub enum LinkedRefresh {
    /// Not read: merged or closed, or open with an unchanged fingerprint.
    Kept(PullRequestSummary),
    /// Read from the forge.
    Read(Result<PullRequestSummary, ForgeHostError>),
}

fn key(scope: &str, summary: &PullRequestSummary) -> ScopedPr {
    (
        scope.to_owned(),
        summary.host.to_ascii_lowercase(),
        summary.repository.to_ascii_lowercase(),
        summary.number.get(),
    )
}

/// The same summary as far as a linked copy goes (`synced_at` is only when it was read).
fn same_summary(left: &PullRequestSummary, right: &PullRequestSummary) -> bool {
    let mut right = right.clone();
    right.synced_at.clone_from(&left.synced_at);
    *left == right
}

fn pr_ref(summary: &PullRequestSummary) -> PullRequestRef {
    PullRequestRef {
        host: summary.host.clone(),
        repository: summary.repository.clone(),
        number: summary.number,
    }
}

/// What a batch does with one asked pull request of one thread.
enum Plan {
    /// Read (shared by every thread linking it under the same credential).
    Read(usize),
    /// Unchanged since a read this thread's copy does not have yet, recorded under this
    /// credential.
    Known(Box<PullRequestSummary>, CredentialIdentity),
    /// Its credential is no longer the one the host selects: nothing is handed out.
    Changed,
    /// Its credential hit a rate limit: nothing is read and its cached summary stays.
    Limited(Option<u64>),
}

/// One summary read of a batch.
#[derive(Clone)]
struct Read {
    /// The distinct checkouts of the threads sharing this read, in request order.
    cwds: Vec<PathBuf>,
    pr: PullRequestRef,
    /// Past the summary cache: explicit, or a first or changed fingerprint.
    fresh: bool,
    /// The fingerprint to record once the read succeeded.
    found: Option<(ScopedPr, (String, String))>,
    /// The credential the fingerprint was resolved under: the read runs under it or fails.
    credential: Option<ResolvedCredential>,
}

/// What one shared read gave.
#[derive(Default)]
struct Outcome {
    summary: Option<PullRequestSummary>,
    /// Checkouts the read failed on, with their errors.
    failed: Vec<(PathBuf, ForgeHostError)>,
    /// The failure (not the checkout's) that ended the read before a summary.
    stopped: Option<ForgeHostError>,
}

impl Outcome {
    /// A thread whose own checkout failed gets that failure; the others get the summary, or the
    /// failure that ended the read.
    fn for_checkout(&self, cwd: &Path) -> Result<PullRequestSummary, ForgeHostError> {
        if let Some((_, error)) = self.failed.iter().find(|(failed, _)| failed == cwd) {
            return Err(error.clone());
        }
        if let Some(summary) = &self.summary {
            return Ok(summary.clone());
        }
        Err(self
            .stopped
            .clone()
            .or_else(|| self.failed.last().map(|(_, error)| error.clone()))
            .unwrap_or_else(|| ForgeHostError::Failed("pull request read failed".to_owned())))
    }
}

/// A failure that can be the checkout's own (a removed folder, no repository there, the helper
/// could not run in it): another checkout of the same credential may still read the pull
/// request. A rate limit, a missing pull request, a refusal or a changed credential would answer
/// the same from every checkout.
fn checkout_failure(error: &ForgeHostError) -> bool {
    matches!(
        error,
        ForgeHostError::InvalidRequest(_)
            | ForgeHostError::Unavailable(_)
            | ForgeHostError::Failed(_)
    )
}

fn credential_changed() -> ForgeHostError {
    ForgeHostError::Precondition("Forge credential changed.".to_owned())
}

/// A credential source held to one identity: a snapshot under any other identity fails, so a read
/// paired with a fingerprint never runs under a rotated or revoked credential. A switch to another
/// credential is caught by resolving the selection again ([Selection]).
struct Pinned {
    inner: Arc<dyn CredentialSource>,
    identity: CredentialIdentity,
}

#[async_trait::async_trait]
impl CredentialSource for Pinned {
    async fn snapshot(&self) -> Result<CredentialSnapshot, CredentialError> {
        let snapshot = self.inner.snapshot().await?;
        if *snapshot.identity() == self.identity {
            Ok(snapshot)
        } else {
            Err(CredentialError::Changed)
        }
    }
}

/// One credential's forge quota and pauses as the host last saw them (host diagnostics).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeQuotaEntry {
    pub provider: String,
    pub origin: String,
    pub account: Option<String>,
    /// Where the host got this credential: `settings` (a token saved in Settings > Source
    /// control), `github-app` (GOAT's GitHub App sign-in) or `cli` (`GH_TOKEN` /
    /// `GITHUB_TOKEN`, else the gh CLI login).
    pub source: &'static str,
    pub buckets: Vec<QuotaBucket>,
    pub observed_at_ms: Option<u64>,
    /// (mechanism, until in ms since the epoch): `primary-quota-reserve` or `rate-limit-backoff`.
    pub pauses: Vec<(&'static str, u64)>,
    pub refusals: Vec<Refusal>,
    /// GitHub only, and only from [ForgeHost::forge_quota_with_spend]: what the helper counted.
    pub spend: Option<super::ForgeSpend>,
}

impl ForgeHost {
    /// Refreshes one thread's linked pull request summaries in order. `entries` are (checkout,
    /// cached summary). `explicit` (a person or agent asked to refresh) reads every open and
    /// closed one past the caches, so a reopen is seen too; otherwise only changes are read.
    pub async fn refresh_linked_summaries(
        &self,
        thread: &ThreadId,
        entries: Vec<(PathBuf, PullRequestSummary)>,
        explicit: bool,
    ) -> Vec<LinkedRefresh> {
        self.refresh_linked_batch(vec![LinkedRefreshRequest {
            thread: thread.clone(),
            entries,
            explicit,
        }])
        .await
        .pop()
        .unwrap_or_default()
    }

    /// Refreshes many threads' linked pull requests at once; one answer list per request, in
    /// order. Fingerprints are asked in batches per forge host and credential (at most ten pull
    /// requests per request), each pull request once per credential; a changed or first-seen one
    /// is read once past the summary cache and the read goes to every thread that links it. A rate
    /// limit reads nothing for its own credential; other credentials refresh as usual. Nothing is
    /// recorded as seen until its summary read succeeded, so a refusal or a cancelled call leaves
    /// the last state in place.
    pub async fn refresh_linked_batch(
        &self,
        requests: Vec<LinkedRefreshRequest>,
    ) -> Vec<Vec<LinkedRefresh>> {
        let asked = |state: &PullRequestState, explicit: bool| {
            *state == PullRequestState::Open || (explicit && *state == PullRequestState::Closed)
        };
        // (request, entry) of every pull request asked about.
        let slots: Vec<(usize, usize)> = requests
            .iter()
            .enumerate()
            .flat_map(|(r, request)| {
                (0..request.entries.len())
                    .filter(|e| asked(&request.entries[*e].1.state, request.explicit))
                    .map(move |e| (r, e))
            })
            .collect();
        let targets: Vec<_> = slots
            .iter()
            .map(|(r, e)| {
                let (cwd, summary) = &requests[*r].entries[*e];
                (cwd.clone(), pr_ref(summary))
            })
            .collect();
        let fingerprints = if targets.is_empty() {
            Vec::new()
        } else {
            self.scoped_watch_fingerprints(&targets, Some(FingerprintUse::Linked))
                .await
        };
        let mut reads: Vec<Read> = Vec::new();
        let mut plans: HashMap<(usize, usize), Plan> = HashMap::new();
        {
            // One read per pull request and credential.
            let mut unique: HashMap<ScopedPr, usize> = HashMap::new();
            let seen = self
                .linked_seen
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for (slot, (r, e)) in slots.iter().enumerate() {
                let explicit = requests[*r].explicit;
                let (cwd, cached) = &requests[*r].entries[*e];
                let answer = &fingerprints[slot];
                if let Some(retry_at) = answer.rate_limited {
                    plans.insert((*r, *e), Plan::Limited(retry_at));
                    continue;
                }
                let key = answer
                    .credential
                    .as_ref()
                    .map(|credential| key(&credential.scope, cached));
                let found = match (&answer.read, &key) {
                    (WatchFingerprintRead::Found(fingerprint), Some(key)) => Some((
                        key.clone(),
                        (fingerprint.status.clone(), fingerprint.updated.clone()),
                    )),
                    _ => None,
                };
                if let Some((key, now)) = &found
                    && !explicit
                    && let Some(credential) = &answer.credential
                    && let Some((last, read)) = seen.get(key)
                    && last == now
                {
                    if !same_summary(cached, read) {
                        plans.insert(
                            (*r, *e),
                            Plan::Known(Box::new(read.clone()), credential.identity.clone()),
                        );
                    }
                    continue;
                }
                let index = match key.as_ref().and_then(|key| unique.get(key)) {
                    Some(index) => *index,
                    None => {
                        if let Some(key) = key {
                            unique.insert(key, reads.len());
                        }
                        reads.push(Read {
                            cwds: Vec::new(),
                            pr: pr_ref(cached),
                            fresh: false,
                            found: None,
                            credential: answer.credential.clone(),
                        });
                        reads.len() - 1
                    }
                };
                let read = &mut reads[index];
                if !read.cwds.contains(cwd) {
                    read.cwds.push(cwd.clone());
                }
                // A first or changed fingerprint is paired with a read past the summary cache,
                // which may predate what GitHub just reported.
                read.fresh |= explicit || found.is_some();
                if read.found.is_none() {
                    read.found = found;
                }
                plans.insert((*r, *e), Plan::Read(index));
            }
        }
        let mut outcomes: Vec<Outcome> = stream::iter(
            reads
                .clone()
                .into_iter()
                .map(|read| async move { self.read_shared(&read).await }),
        )
        .buffered(THREAD_PR_FETCH_CONCURRENCY)
        .collect()
        .await;
        // A read is recorded and handed out, and an answer from memory handed out, only while the
        // host still selects the credential it was resolved under. The selection is resolved
        // again here, after every read of the batch; recording and the hand-out follow without
        // awaiting anything else.
        let mut selection = Selection::default();
        for (read, outcome) in reads.iter().zip(outcomes.iter_mut()) {
            if outcome.summary.is_some()
                && let Some(credential) = &read.credential
                && !selection
                    .selects(
                        self,
                        &read.pr.host,
                        &read.pr.repository,
                        &credential.identity,
                    )
                    .await
            {
                outcome.summary = None;
                outcome.stopped = Some(credential_changed());
            }
        }
        for plan in plans.values_mut() {
            if let Plan::Known(summary, identity) = plan
                && !selection
                    .selects(self, &summary.host, &summary.repository, identity)
                    .await
            {
                *plan = Plan::Changed;
            }
        }
        {
            let mut seen = self
                .linked_seen
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for (read, outcome) in reads.iter().zip(&outcomes) {
                if let (Some(summary), Some((key, fingerprint))) = (&outcome.summary, &read.found) {
                    if seen.len() >= LINKED_SEEN_MAX {
                        seen.clear();
                    }
                    seen.insert(key.clone(), (fingerprint.clone(), summary.clone()));
                }
            }
        }
        requests
            .into_iter()
            .enumerate()
            .map(|(r, request)| {
                request
                    .entries
                    .into_iter()
                    .enumerate()
                    .map(|(e, (cwd, summary))| match plans.remove(&(r, e)) {
                        Some(Plan::Read(index)) => {
                            LinkedRefresh::Read(outcomes[index].for_checkout(&cwd))
                        }
                        Some(Plan::Known(read, _)) => LinkedRefresh::Read(Ok(*read)),
                        Some(Plan::Changed) => LinkedRefresh::Read(Err(credential_changed())),
                        Some(Plan::Limited(retry_at)) => {
                            LinkedRefresh::Read(Err(ForgeHostError::RateLimited { retry_at }))
                        }
                        None => LinkedRefresh::Kept(summary),
                    })
                    .collect()
            })
            .collect()
    }

    /// One shared summary read: each distinct checkout at most once, the next one only after a
    /// failure that can be the checkout's own.
    async fn read_shared(&self, read: &Read) -> Outcome {
        let mut outcome = Outcome::default();
        for cwd in &read.cwds {
            match self
                .linked_summary(
                    cwd.clone(),
                    read.pr.clone(),
                    read.fresh,
                    read.credential.as_ref(),
                )
                .await
            {
                Ok(summary) => {
                    outcome.summary = Some(summary);
                    break;
                }
                Err(error) if checkout_failure(&error) => outcome.failed.push((cwd.clone(), error)),
                Err(error) => {
                    outcome.stopped = Some(error);
                    break;
                }
            }
        }
        outcome
    }

    /// Reads one summary under `credential` (the fingerprint's), or under the credential resolved
    /// now when there was none. A credential that changed since the fingerprint fails the read
    /// with a precondition and reads nothing.
    async fn linked_summary(
        &self,
        cwd: PathBuf,
        pr: PullRequestRef,
        fresh: bool,
        credential: Option<&ResolvedCredential>,
    ) -> Result<PullRequestSummary, ForgeHostError> {
        let (Some(credential), Some(service)) = (
            credential,
            self.service.as_ref().filter(|service| service.is_scoped()),
        ) else {
            return self
                .pull_request_get(cwd, pr, false, fresh)
                .await
                .map(|(summary, _)| summary);
        };
        if !cwd.is_absolute() {
            return Err(ForgeHostError::InvalidRequest(
                "cwd must be an absolute path.".to_owned(),
            ));
        }
        // The host still selects the fingerprint's credential for this pull request.
        let (host, repository) = (pr.host.clone(), pr.repository.clone());
        let selected = || async {
            Selection::default()
                .selects(self, &host, &repository, &credential.identity)
                .await
        };
        if !selected().await {
            return Err(credential_changed());
        }
        let source: Arc<dyn CredentialSource> = Arc::new(Pinned {
            inner: credential.source.clone(),
            identity: credential.identity.clone(),
        });
        let request = super::PullRequestRef {
            cwd,
            host: pr.host,
            repository: pr.repository,
            number: pr.number,
        };
        let context = ExecutionContext {
            execution: LOCAL_EXECUTION_CONTEXT.to_owned(),
            operation: ForgeOperation::PullRequestSummary,
        };
        let read = if fresh {
            service.invalidate(&request);
            match service.read_fresh_scoped(request, context, source).await {
                Ok(ForgeRead::Summary(summary)) => Ok(summary),
                Ok(_) => {
                    return Err(ForgeHostError::Failed(
                        "unexpected forge response".to_owned(),
                    ));
                }
                Err(error) => Err(error),
            }
        } else {
            let id = service.open_scoped_surface(request, context, source)?;
            let read = service.read(id).await;
            service.close_surface(id);
            read
        };
        match read {
            Ok(summary) => Ok(summary),
            // The pinned source refused a changed credential, or another one is selected now.
            Err(_) if !selected().await => Err(credential_changed()),
            Err(error) => Err(error.into()),
        }
    }

    /// Each credential's forge quota and pauses for host diagnostics: which credential the host
    /// uses, how much quota GitHub last reported for it, and whether reads are paused and until when.
    pub fn forge_quota(&self) -> Vec<ForgeQuotaEntry> {
        let Some(service) = self.service.as_ref() else {
            return Vec::new();
        };
        service
            .quota_report()
            .into_iter()
            .map(|report| self.quota_entry(report))
            .collect()
    }

    pub(super) fn quota_entry(&self, report: QuotaReport) -> ForgeQuotaEntry {
        ForgeQuotaEntry {
            provider: report.identity.provider().to_owned(),
            origin: report.identity.origin().to_owned(),
            account: report.identity.account().map(str::to_owned),
            source: self.credential_source_kind(&report.identity),
            buckets: report
                .quota
                .as_ref()
                .map(|quota| quota.buckets.clone())
                .unwrap_or_default(),
            observed_at_ms: report.quota.as_ref().map(|quota| quota.observed_at_ms),
            pauses: report.pauses,
            refusals: report.refusals,
            spend: None,
        }
    }

    fn credential_source_kind(&self, identity: &CredentialIdentity) -> &'static str {
        match (identity.configured(), self.credentials.as_ref()) {
            (Some((id, _)), Some(store)) if store.is_app_sign_in(id) => "github-app",
            (Some(_), _) => "settings",
            (None, _) => "cli",
        }
    }
}
