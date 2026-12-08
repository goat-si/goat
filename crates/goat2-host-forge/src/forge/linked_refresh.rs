//! Linked pull request refreshes on the shared GitHub quota. Every machine and lane shares one
//! GitHub account, and the host re-read every linked pull request of a thread (merged ones too)
//! for its PR chip, list and card. Merged pull requests are kept as linked (they never change
//! again), and closed ones too unless the caller asks to see a reopen (an explicit refresh). The
//! rest are asked through the batched watch fingerprint
//! ([ForgeHost::pull_request_watch_fingerprints]) and read only when it changed since that
//! thread's last read of them. Forges without fingerprints read as before.
use super::{ForgeHost, ForgeHostError, THREAD_PR_FETCH_CONCURRENCY};
use crate::forge::credentials::CredentialIdentity;
use crate::forge::helper::{QuotaBucket, QuotaReport, Refusal};
use crate::forge::protocol::WatchFingerprintRead;
use futures_util::stream::{self, StreamExt};
use goat2_contracts::{PullRequestRef, PullRequestState, PullRequestSummary, ThreadId};
use std::collections::HashMap;
use std::path::PathBuf;

/// Fingerprints (status, updated) of each thread's linked pull requests as of that thread's last
/// summary read: each thread keeps its own copy of the summary. The digests are scoped to the
/// credential that read them, so another credential never matches.
/// Each entry keeps the summary that read returned: a thread whose saved copy differs (its caller
/// never stored the read) gets it again instead of keeping a stale one.
pub(super) type LinkedSeen =
    HashMap<(String, String, String, u32), ((String, String), PullRequestSummary)>;
const LINKED_SEEN_MAX: usize = 4096;

/// What one linked pull request refresh did.
#[derive(Debug)]
pub enum LinkedRefresh {
    /// Not read: merged or closed, or open with an unchanged fingerprint.
    Kept(PullRequestSummary),
    /// Read from the forge.
    Read(Result<PullRequestSummary, ForgeHostError>),
}

fn key(thread: &ThreadId, summary: &PullRequestSummary) -> (String, String, String, u32) {
    (
        thread.as_str().to_owned(),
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
        let asked = |state: &PullRequestState| {
            *state == PullRequestState::Open || (explicit && *state == PullRequestState::Closed)
        };
        let open: Vec<usize> = (0..entries.len())
            .filter(|index| asked(&entries[*index].1.state))
            .collect();
        let targets: Vec<_> = open
            .iter()
            .map(|index| (entries[*index].0.clone(), pr_ref(&entries[*index].1)))
            .collect();
        let fingerprints = if targets.is_empty() {
            Vec::new()
        } else {
            match self.pull_request_watch_fingerprints(&targets).await {
                Ok(fingerprints) => fingerprints,
                // A rate limit reads nothing: every open pull request keeps its cached summary.
                Err(ForgeHostError::RateLimited { retry_at }) => {
                    return entries
                        .into_iter()
                        .map(|(_, summary)| {
                            if asked(&summary.state) {
                                LinkedRefresh::Read(Err(ForgeHostError::RateLimited { retry_at }))
                            } else {
                                LinkedRefresh::Kept(summary)
                            }
                        })
                        .collect();
                }
                Err(_) => vec![WatchFingerprintRead::Missing; targets.len()],
            }
        };
        let mut found: HashMap<usize, (String, String)> = HashMap::new();
        // Summaries already read for this fingerprint that the thread's copy does not have yet.
        let mut known: HashMap<usize, PullRequestSummary> = HashMap::new();
        // (entry, read past the summary cache: GitHub showed a change since the last read).
        let mut reads: Vec<(usize, bool)> = Vec::new();
        {
            let seen = self.linked_seen.lock().expect("linked seen");
            for (slot, index) in open.iter().enumerate() {
                let mut fresh = explicit;
                if let Some(WatchFingerprintRead::Found(fingerprint)) = fingerprints.get(slot) {
                    let now = (fingerprint.status.clone(), fingerprint.updated.clone());
                    // A first or changed fingerprint is paired with a read past the summary cache,
                    // which may predate what GitHub just reported.
                    match seen.get(&key(thread, &entries[*index].1)) {
                        Some((last, read)) if *last == now && !explicit => {
                            if !same_summary(&entries[*index].1, read) {
                                known.insert(*index, read.clone());
                            }
                            continue;
                        }
                        _ => fresh = true,
                    }
                    found.insert(*index, now);
                }
                reads.push((*index, fresh));
            }
        }
        let fetched: HashMap<usize, Result<PullRequestSummary, ForgeHostError>> =
            stream::iter(reads.into_iter().map(|(index, fresh)| {
                let (cwd, summary) = (entries[index].0.clone(), pr_ref(&entries[index].1));
                async move {
                    let result = self
                        .pull_request_get(cwd, summary, false, fresh)
                        .await
                        .map(|(summary, _)| summary);
                    (index, result)
                }
            }))
            .buffered(THREAD_PR_FETCH_CONCURRENCY)
            .collect()
            .await;
        {
            let mut seen = self.linked_seen.lock().expect("linked seen");
            for (index, result) in &fetched {
                if let (Ok(read), Some(fingerprint)) = (result, found.get(index)) {
                    if seen.len() >= LINKED_SEEN_MAX {
                        seen.clear();
                    }
                    seen.insert(
                        key(thread, &entries[*index].1),
                        (fingerprint.clone(), read.clone()),
                    );
                }
            }
        }
        let mut fetched = fetched;
        entries
            .into_iter()
            .enumerate()
            .map(|(index, (_, summary))| match fetched.remove(&index) {
                Some(result) => LinkedRefresh::Read(result),
                None => match known.remove(&index) {
                    Some(read) => LinkedRefresh::Read(Ok(read)),
                    None => LinkedRefresh::Kept(summary),
                },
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
