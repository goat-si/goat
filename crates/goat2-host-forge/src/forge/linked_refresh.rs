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
//! read, whose answer goes to every thread linking it. T3 Code groups linked pull requests the
//! same way, per project and pull request across threads
//! (`apps/server/src/orchestration-v2/PullRequestSyncReactor.ts:558-566` @ e4cf750abd).
use super::pr_writes::{FingerprintUse, ScopedPr};
use super::{ForgeHost, ForgeHostError, THREAD_PR_FETCH_CONCURRENCY};
use crate::forge::credentials::CredentialIdentity;
use crate::forge::helper::{QuotaBucket, QuotaReport, Refusal};
use crate::forge::protocol::WatchFingerprintRead;
use futures_util::stream::{self, StreamExt};
use goat2_contracts::{PullRequestRef, PullRequestState, PullRequestSummary, ThreadId};
use std::collections::HashMap;
use std::path::PathBuf;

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
    /// Unchanged since a read this thread's copy does not have yet.
    Known(Box<PullRequestSummary>),
}

/// One summary read of a batch.
struct Read {
    cwd: PathBuf,
    pr: PullRequestRef,
    /// Past the summary cache: explicit, or a first or changed fingerprint.
    fresh: bool,
    /// The fingerprint to record once the read succeeded.
    found: Option<(ScopedPr, (String, String))>,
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
    /// limit reads nothing. Nothing is recorded as seen until its summary read succeeded, so a
    /// refusal or a cancelled call leaves the last state in place.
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
            match self
                .scoped_watch_fingerprints(&targets, Some(FingerprintUse::Linked))
                .await
            {
                Ok(fingerprints) => fingerprints,
                // A rate limit reads nothing: every open pull request keeps its cached summary.
                Err(ForgeHostError::RateLimited { retry_at }) => {
                    return requests
                        .into_iter()
                        .map(|request| {
                            request
                                .entries
                                .into_iter()
                                .map(|(_, summary)| {
                                    if asked(&summary.state, request.explicit) {
                                        LinkedRefresh::Read(Err(ForgeHostError::RateLimited {
                                            retry_at,
                                        }))
                                    } else {
                                        LinkedRefresh::Kept(summary)
                                    }
                                })
                                .collect()
                        })
                        .collect();
                }
                Err(_) => vec![(WatchFingerprintRead::Missing, None); targets.len()],
            }
        };
        let mut reads: Vec<Read> = Vec::new();
        let mut plans: HashMap<(usize, usize), Plan> = HashMap::new();
        {
            // One read per pull request and credential.
            let mut unique: HashMap<ScopedPr, usize> = HashMap::new();
            let seen = self.linked_seen.lock().expect("linked seen");
            for (slot, (r, e)) in slots.iter().enumerate() {
                let (explicit, cached) = (requests[*r].explicit, &requests[*r].entries[*e].1);
                let (fingerprint, scope) = &fingerprints[slot];
                let key = scope.as_deref().map(|scope| key(scope, cached));
                let found = match (fingerprint, &key) {
                    (WatchFingerprintRead::Found(fingerprint), Some(key)) => Some((
                        key.clone(),
                        (fingerprint.status.clone(), fingerprint.updated.clone()),
                    )),
                    _ => None,
                };
                if let Some((key, now)) = &found
                    && !explicit
                    && let Some((last, read)) = seen.get(key)
                    && last == now
                {
                    if !same_summary(cached, read) {
                        plans.insert((*r, *e), Plan::Known(Box::new(read.clone())));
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
                            cwd: requests[*r].entries[*e].0.clone(),
                            pr: pr_ref(cached),
                            fresh: false,
                            found: None,
                        });
                        reads.len() - 1
                    }
                };
                // A first or changed fingerprint is paired with a read past the summary cache,
                // which may predate what GitHub just reported.
                reads[index].fresh |= explicit || found.is_some();
                if reads[index].found.is_none() {
                    reads[index].found = found;
                }
                plans.insert((*r, *e), Plan::Read(index));
            }
        }
        let jobs: Vec<_> = reads
            .iter()
            .map(|read| (read.cwd.clone(), read.pr.clone(), read.fresh))
            .collect();
        let fetched: Vec<Result<PullRequestSummary, ForgeHostError>> =
            stream::iter(jobs.into_iter().map(|(cwd, pr, fresh)| async move {
                self.pull_request_get(cwd, pr, false, fresh)
                    .await
                    .map(|(summary, _)| summary)
            }))
            .buffered(THREAD_PR_FETCH_CONCURRENCY)
            .collect()
            .await;
        {
            let mut seen = self.linked_seen.lock().expect("linked seen");
            for (read, result) in reads.iter().zip(&fetched) {
                if let (Ok(summary), Some((key, fingerprint))) = (result, &read.found) {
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
                    .map(|(e, (_, summary))| match plans.remove(&(r, e)) {
                        Some(Plan::Read(index)) => LinkedRefresh::Read(fetched[index].clone()),
                        Some(Plan::Known(read)) => LinkedRefresh::Read(Ok(*read)),
                        None => LinkedRefresh::Kept(summary),
                    })
                    .collect()
            })
            .collect()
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
