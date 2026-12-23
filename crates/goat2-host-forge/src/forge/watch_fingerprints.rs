//! Batched GitHub watch fingerprints shared by the pull request watch sweep and the linked pull
//! request refresh (`linked_refresh.rs`). Each target's credential is resolved first, the same
//! pull request under the same credential is asked once per call, and batches are split by forge
//! host and credential identity, up to ten pull requests per request.
//!
//! A fingerprint one path fetched is reused by the other path for [REUSE_FOR]: both paths keep
//! their own due times, and a path's own due read always asks GitHub. Only answers GitHub gave
//! under a credential that was still current after the request are kept; a rate limit, a refusal,
//! a failed batch or a cancelled call stores nothing. The upstream version keeps successful fingerprints per
//! credential for 15 s (`apps/server/src/pullRequest/PullRequestService.ts:141,3802-3823,4818-4832,
//! 4972-4974` @ e4cf750abd) and batches their aliases per credential
//! (`packages/source-control-github/src/server/gitHubGraphQlClient.ts:239-245`,
//! `GitHubPullRequestApi.ts:1941-1946`).
//!
//! A rate limit stops only its own credential: that credential's remaining batches are not sent
//! and its targets answer [ScopedFingerprint::rate_limited]; other forge hosts and credentials
//! are still asked. The upstream version reads each host group on its own and pauses only that host
//! (`apps/server/src/orchestration-v2/PullRequestSyncReactor.ts:821-850` @ e4cf750abd).
use super::super::super::credentials::{CredentialIdentity, CredentialSnapshot, CredentialSource};
use super::super::super::protocol::{PullRequestWatchFingerprint, WatchFingerprintRead};
use super::super::{ForgeCredentialSweep, ForgeHost, ForgeHostError};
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
    snapshot: CredentialSnapshot,
    /// Target indexes this answer goes to.
    targets: Vec<usize>,
}

/// The credential a target's fingerprint was resolved under. A read that pairs with the
/// fingerprint runs under this identity or not at all (`linked_refresh.rs`).
#[derive(Clone)]
pub(crate) struct ResolvedCredential {
    /// [CredentialIdentity::watch_scope_key] of [Self::identity].
    pub(crate) scope: String,
    pub(crate) source: Arc<dyn CredentialSource>,
    pub(crate) identity: CredentialIdentity,
}

/// Which credential the host selects now for a forge host and repository, resolved again as a
/// fresh request would ([ForgeHost::selected_identity]), once per forge host and repository for
/// one step of a call. The host picks one of several stored credentials for an origin
/// (`CredentialStore::find_for_origin`), so the selection can move to another credential while
/// the one an answer was resolved under stays valid; comparing that credential's own source would
/// miss it.
#[derive(Default)]
pub(crate) struct Selection<'a> {
    seen: HashMap<(String, String), Option<CredentialIdentity>>,
    sweep: Option<&'a ForgeCredentialSweep>,
}

impl Selection<'_> {
    /// Whether a fresh request for `host` and `repository` would run under `identity` (the
    /// full identity: provider, origin, account, token fingerprint, credential id and generation).
    pub(crate) async fn selects(
        &mut self,
        forge: &ForgeHost,
        host: &str,
        repository: &str,
        identity: &CredentialIdentity,
    ) -> bool {
        let key = (host.to_ascii_lowercase(), repository.to_ascii_lowercase());
        if !self.seen.contains_key(&key) {
            let selected = forge.selected_identity(host, repository, self.sweep).await;
            self.seen.insert(key.clone(), selected);
        }
        self.seen.get(&key).and_then(Option::as_ref) == Some(identity)
    }
}

/// One target's answer from [ForgeHost::scoped_watch_fingerprints].
#[derive(Clone)]
pub(crate) struct ScopedFingerprint {
    pub(crate) read: WatchFingerprintRead,
    /// None when no usable GitHub credential applies (other forges, no login).
    pub(crate) credential: Option<ResolvedCredential>,
    /// The target's credential hit a rate limit (retry time, if GitHub gave one): nothing was
    /// read or recorded for it.
    pub(crate) rate_limited: Option<Option<u64>>,
}

/// The plain answers, or the first rate limit when any credential hit one (the watch sweep pauses
/// on it; other credentials' answers were still recorded for the linked refresh).
fn plain(answers: Vec<ScopedFingerprint>) -> Result<Vec<WatchFingerprintRead>, ForgeHostError> {
    if let Some(retry_at) = answers.iter().find_map(|answer| answer.rate_limited) {
        return Err(ForgeHostError::RateLimited { retry_at });
    }
    Ok(answers.into_iter().map(|answer| answer.read).collect())
}

impl ForgeHost {
    /// The identity a fresh request for `host` and `repository` runs under now: the credential
    /// selection resolved again and its snapshot (`pr_write_context` does the same). None when no
    /// credential applies or it cannot be read.
    pub(crate) async fn selected_identity(
        &self,
        host: &str,
        repository: &str,
        sweep: Option<&ForgeCredentialSweep>,
    ) -> Option<CredentialIdentity> {
        let (_, snapshot) = self
            .resolve_credential_snapshot(host, repository, sweep)
            .await
            .ok()?;
        Some(snapshot.identity().clone())
    }

    /// Read bounded GitHub watch fingerprints under separately verified credential snapshots.
    /// Other forges answer `NotOffered`; missing aliases, stale credentials and batch errors answer
    /// `Missing` per PR. A rate limit fails the call once every other credential was asked, so the
    /// caller pauses its sweep. Every target is asked (nothing is reused).
    pub async fn pull_request_watch_fingerprints(
        &self,
        targets: &[(PathBuf, goat2_contracts::PullRequestRef)],
    ) -> Result<Vec<WatchFingerprintRead>, ForgeHostError> {
        plain(self.scoped_watch_fingerprints(targets, None).await)
    }

    /// [Self::pull_request_watch_fingerprints] for the watch sweep: a fingerprint a linked
    /// refresh read under the same credential less than [REUSE_FOR] ago answers without a request.
    pub async fn pull_request_watch_sweep_fingerprints(
        &self,
        targets: &[(PathBuf, goat2_contracts::PullRequestRef)],
    ) -> Result<Vec<WatchFingerprintRead>, ForgeHostError> {
        plain(
            self.scoped_watch_fingerprints(targets, Some(FingerprintUse::Watch))
                .await,
        )
    }

    /// [Self::pull_request_watch_sweep_fingerprints] as one step of a caller's sweep: each CLI
    /// login is read once per forge host and account route for as long as `sweep` lives, so a login
    /// switched in between is seen by the next sweep.
    pub async fn pull_request_watch_sweep_fingerprints_with(
        &self,
        targets: &[(PathBuf, goat2_contracts::PullRequestRef)],
        sweep: &ForgeCredentialSweep,
    ) -> Result<Vec<WatchFingerprintRead>, ForgeHostError> {
        plain(
            self.scoped_watch_fingerprints_in(targets, Some(FingerprintUse::Watch), Some(sweep))
                .await,
        )
    }

    /// Each target's fingerprint read, the credential it was resolved under and whether that
    /// credential hit a rate limit. `asker` reuses the other path's recent answers and records its
    /// own; `None` neither reuses nor records.
    pub(crate) async fn scoped_watch_fingerprints(
        &self,
        targets: &[(PathBuf, goat2_contracts::PullRequestRef)],
        asker: Option<FingerprintUse>,
    ) -> Vec<ScopedFingerprint> {
        self.scoped_watch_fingerprints_in(targets, asker, None)
            .await
    }

    async fn scoped_watch_fingerprints_in(
        &self,
        targets: &[(PathBuf, goat2_contracts::PullRequestRef)],
        asker: Option<FingerprintUse>,
        sweep: Option<&ForgeCredentialSweep>,
    ) -> Vec<ScopedFingerprint> {
        use sha2::{Digest, Sha256};
        let mut output = vec![
            ScopedFingerprint {
                read: WatchFingerprintRead::NotOffered,
                credential: None,
                rate_limited: None,
            };
            targets.len()
        ];
        let mut prepared: Vec<Prepared> = Vec::new();
        let mut unique: HashMap<ScopedPr, usize> = HashMap::new();
        for (index, (cwd, pr)) in targets.iter().enumerate() {
            let Ok((_, request, source, snapshot)) = self
                .pr_write_context_in(cwd.clone(), pr.clone(), sweep)
                .await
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
            output[index] = ScopedFingerprint {
                read: WatchFingerprintRead::Missing,
                credential: Some(ResolvedCredential {
                    scope: key.0.clone(),
                    source: source.clone(),
                    identity: snapshot.identity().clone(),
                }),
                rate_limited: None,
            };
            match unique.get(&key) {
                Some(slot) => prepared[*slot].targets.push(index),
                None => {
                    unique.insert(key.clone(), prepared.len());
                    prepared.push(Prepared {
                        key,
                        request,
                        snapshot,
                        targets: vec![index],
                    });
                }
            }
        }
        // The other path's recent answers under the credential just resolved.
        if let Some(asker) = asker {
            let now = Instant::now();
            let cache = self
                .watch_fingerprints
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            prepared.retain(|entry| match cache.reusable(&entry.key, asker, now) {
                Some(fingerprint) => {
                    for index in &entry.targets {
                        output[*index].read = WatchFingerprintRead::Found(fingerprint.clone());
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
        // Credentials that hit a rate limit in this call: their other batches are not sent.
        let mut limited: HashMap<CredentialIdentity, Option<u64>> = HashMap::new();
        for group in super::watch_scope_batches(&scopes) {
            let chunk: Vec<_> = group.iter().map(|index| &prepared[*index]).collect();
            let identity = chunk[0].snapshot.identity().clone();
            let limit = |output: &mut Vec<ScopedFingerprint>, retry_at: Option<u64>| {
                for entry in &chunk {
                    for index in &entry.targets {
                        output[*index].rate_limited = Some(retry_at);
                    }
                }
            };
            if let Some(retry_at) = limited.get(&identity) {
                limit(&mut output, *retry_at);
                continue;
            }
            // Only pull requests whose credential the host still selects are asked.
            let mut selection = Selection {
                sweep,
                ..Default::default()
            };
            let mut current = Vec::new();
            for entry in &chunk {
                if selection
                    .selects(
                        self,
                        &entry.request.host,
                        &entry.request.repository,
                        entry.snapshot.identity(),
                    )
                    .await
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
                    limited.insert(identity.clone(), retry_at);
                    limit(&mut output, retry_at);
                    continue;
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
            // An answer is kept only while the host still selects the credential it was asked
            // under (the selection may have moved while the request ran).
            let mut selection = Selection {
                sweep,
                ..Default::default()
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
                if !selection
                    .selects(
                        self,
                        &entry.request.host,
                        &entry.request.repository,
                        entry.snapshot.identity(),
                    )
                    .await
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
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .insert(entry.key.clone(), asker, fingerprint.clone());
                }
                for index in &entry.targets {
                    output[*index].read = WatchFingerprintRead::Found(fingerprint.clone());
                }
            }
        }
        output
    }
}
