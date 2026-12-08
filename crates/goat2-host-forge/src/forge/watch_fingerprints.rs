//! Batched GitHub watch fingerprints shared by the pull request watch sweep and the linked pull
//! request refresh (`linked_refresh.rs`). Each target's credential is resolved first, the same
//! pull request under the same credential is asked once per call, and batches are split by forge
//! host and credential identity, up to ten pull requests per request.
//!
//! A fingerprint one path fetched is reused by the other path for [REUSE_FOR]: both paths keep
//! their own due times, and a path's own due read always asks GitHub. Only answers GitHub gave
//! under a credential that was still current after the request are kept; a rate limit, a refusal,
//! a failed batch or a cancelled call stores nothing. T3 Code keeps successful fingerprints per
//! credential for 15 s (`apps/server/src/pullRequest/PullRequestService.ts:141,3802-3823,4818-4832,
//! 4972-4974` @ e4cf750abd) and batches their aliases per credential
//! (`packages/source-control-github/src/server/gitHubGraphQlClient.ts:239-245`,
//! `GitHubPullRequestApi.ts:1941-1946`).
use super::super::super::credentials::{CredentialSnapshot, CredentialSource};
use super::super::super::protocol::{PullRequestWatchFingerprint, WatchFingerprintRead};
use super::super::{ForgeHost, ForgeHostError};
use super::{ForgeError, PullRequestRef, request_matches_origin, valid_repository};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long one path's fingerprint answers the other path.
pub(crate) const REUSE_FOR: Duration = Duration::from_secs(60);
const CACHE_MAX: usize = 4096;

/// Which path asked for a fingerprint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FingerprintUse {
    /// The pull request watch sweep (`core/pr_watch/reads.rs`).
    Watch,
    /// Linked pull request summaries (pr_sync and a thread's PR chip).
    Linked,
}

/// (credential scope, forge host, repository, number), lowercased.
pub(crate) type ScopedPr = (String, String, String, u32);

/// Recent fingerprints by credential scope and pull request.
#[derive(Default)]
pub(crate) struct FingerprintCache {
    entries: HashMap<ScopedPr, (Instant, FingerprintUse, PullRequestWatchFingerprint)>,
}

impl FingerprintCache {
    fn reusable(
        &self,
        key: &ScopedPr,
        asker: FingerprintUse,
        now: Instant,
    ) -> Option<PullRequestWatchFingerprint> {
        self.entries
            .get(key)
            .filter(|(at, by, _)| *by != asker && now.saturating_duration_since(*at) < REUSE_FOR)
            .map(|(_, _, fingerprint)| fingerprint.clone())
    }

    fn insert(
        &mut self,
        key: ScopedPr,
        by: FingerprintUse,
        fingerprint: PullRequestWatchFingerprint,
    ) {
        let now = Instant::now();
        if self.entries.len() >= CACHE_MAX {
            self.entries
                .retain(|_, (at, _, _)| now.saturating_duration_since(*at) < REUSE_FOR);
            if self.entries.len() >= CACHE_MAX {
                self.entries.clear();
            }
        }
        self.entries.insert(key, (now, by, fingerprint));
    }
}

pub(crate) fn scoped_pr(scope: &str, request: &PullRequestRef) -> ScopedPr {
    (
        scope.to_owned(),
        request.host.to_ascii_lowercase(),
        request.repository.to_ascii_lowercase(),
        request.number.get(),
    )
}

/// One unique (credential, pull request) asked in this call.
struct Prepared {
    key: ScopedPr,
    request: PullRequestRef,
    source: Arc<dyn CredentialSource>,
    snapshot: CredentialSnapshot,
    /// Target indexes this answer goes to.
    targets: Vec<usize>,
}

impl ForgeHost {
    /// Read bounded GitHub watch fingerprints under separately verified credential snapshots.
    /// Other forges answer `NotOffered`; missing aliases, stale credentials and batch errors answer
    /// `Missing` per PR. A rate limit or quota refusal fails the whole call, so the caller stops
    /// its sweep. Every target is asked (nothing is reused).
    pub async fn pull_request_watch_fingerprints(
        &self,
        targets: &[(PathBuf, goat2_contracts::PullRequestRef)],
    ) -> Result<Vec<WatchFingerprintRead>, ForgeHostError> {
        Ok(self
            .scoped_watch_fingerprints(targets, None)
            .await?
            .into_iter()
            .map(|(read, _)| read)
            .collect())
    }

    /// [Self::pull_request_watch_fingerprints] for the watch sweep: a fingerprint a linked
    /// refresh read under the same credential less than [REUSE_FOR] ago answers without a request.
    pub async fn pull_request_watch_sweep_fingerprints(
        &self,
        targets: &[(PathBuf, goat2_contracts::PullRequestRef)],
    ) -> Result<Vec<WatchFingerprintRead>, ForgeHostError> {
        Ok(self
            .scoped_watch_fingerprints(targets, Some(FingerprintUse::Watch))
            .await?
            .into_iter()
            .map(|(read, _)| read)
            .collect())
    }

    /// Each target's fingerprint read and the credential scope it was resolved under (none when
    /// no usable GitHub credential applies). `asker` reuses the other path's recent answers and
    /// records its own; `None` neither reuses nor records.
    pub(crate) async fn scoped_watch_fingerprints(
        &self,
        targets: &[(PathBuf, goat2_contracts::PullRequestRef)],
        asker: Option<FingerprintUse>,
    ) -> Result<Vec<(WatchFingerprintRead, Option<String>)>, ForgeHostError> {
        use sha2::{Digest, Sha256};
        let mut output = vec![(WatchFingerprintRead::NotOffered, None); targets.len()];
        let mut prepared: Vec<Prepared> = Vec::new();
        let mut unique: HashMap<ScopedPr, usize> = HashMap::new();
        for (index, (cwd, pr)) in targets.iter().enumerate() {
            let Ok((_, request, source, snapshot)) =
                self.pr_write_context(cwd.clone(), pr.clone()).await
            else {
                continue;
            };
            if snapshot.identity().provider() != "github"
                || request.number.get() > i32::MAX as u32
                || !valid_repository(&request.repository)
                || !request_matches_origin(&request.host, snapshot.identity().origin())
            {
                continue;
            }
            let key = scoped_pr(&snapshot.identity().watch_scope_key(), &request);
            output[index] = (WatchFingerprintRead::Missing, Some(key.0.clone()));
            match unique.get(&key) {
                Some(slot) => prepared[*slot].targets.push(index),
                None => {
                    unique.insert(key.clone(), prepared.len());
                    prepared.push(Prepared {
                        key,
                        request,
                        source,
                        snapshot,
                        targets: vec![index],
                    });
                }
            }
        }
        // The other path's recent answers under the credential just resolved.
        if let Some(asker) = asker {
            let now = Instant::now();
            let cache = self.watch_fingerprints.lock().expect("watch fingerprints");
            prepared.retain(|entry| match cache.reusable(&entry.key, asker, now) {
                Some(fingerprint) => {
                    for index in &entry.targets {
                        output[*index].0 = WatchFingerprintRead::Found(fingerprint.clone());
                    }
                    false
                }
                None => true,
            });
        }
        let scopes: Vec<_> = prepared
            .iter()
            .map(|entry| {
                (
                    entry.request.host.clone(),
                    entry.snapshot.identity().clone(),
                )
            })
            .collect();
        for group in super::watch_scope_batches(&scopes) {
            let chunk: Vec<_> = group.iter().map(|index| &prepared[*index]).collect();
            let identity = chunk[0].snapshot.identity().clone();
            let mut current = Vec::new();
            for entry in chunk {
                if entry
                    .source
                    .snapshot()
                    .await
                    .is_ok_and(|fresh| fresh.identity() == entry.snapshot.identity())
                {
                    current.push(entry);
                }
            }
            let Some(first) = current.first() else {
                continue;
            };
            let Some(service) = self.service.as_ref() else {
                continue;
            };
            let items: Vec<_> = current.iter().map(|entry| serde_json::json!({"repository": entry.request.repository, "number": entry.request.number.get()})).collect();
            let value = match service
                .dispatch_pr_write(
                    &first.request,
                    &first.snapshot,
                    "pr.watch_fingerprints",
                    &serde_json::json!({"items": items}),
                )
                .await
            {
                Ok(value) => value,
                Err(ForgeError::RateLimited { retry_at }) => {
                    return Err(ForgeHostError::RateLimited { retry_at });
                }
                Err(_) => continue,
            };
            #[derive(serde::Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Reply {
                fingerprints: Vec<Option<PullRequestWatchFingerprint>>,
            }
            let Ok(reply) = serde_json::from_value::<Reply>(value) else {
                continue;
            };
            if reply.fingerprints.len() != current.len() {
                continue;
            }
            let scope = identity.watch_scope_key();
            let digest = |value: &str| -> Option<String> {
                (value.len() == 64
                    && value
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()))
                .then(|| {
                    format!(
                        "{:x}",
                        Sha256::digest(format!("{scope}:{value}").as_bytes())
                    )
                })
            };
            for (entry, fingerprint) in current.into_iter().zip(reply.fingerprints) {
                let Some((status, remarks, updated)) = fingerprint.and_then(|value| {
                    Some((
                        digest(&value.status)?,
                        digest(&value.remarks)?,
                        digest(&value.updated)?,
                    ))
                }) else {
                    continue;
                };
                if !entry
                    .source
                    .snapshot()
                    .await
                    .is_ok_and(|fresh| fresh.identity() == entry.snapshot.identity())
                {
                    continue;
                }
                let fingerprint = PullRequestWatchFingerprint {
                    status,
                    remarks,
                    updated,
                };
                if let Some(asker) = asker {
                    self.watch_fingerprints
                        .lock()
                        .expect("watch fingerprints")
                        .insert(entry.key.clone(), asker, fingerprint.clone());
                }
                for index in &entry.targets {
                    output[*index].0 = WatchFingerprintRead::Found(fingerprint.clone());
                }
            }
        }
        Ok(output)
    }
}
