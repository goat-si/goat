//! Per-(repo, branch) open pull request discovery cache with in-flight deduplication.

use super::*;

/// Maximum number of linked pull request detail fetches executed concurrently.
pub const THREAD_PR_FETCH_CONCURRENCY: usize = 4;
/// Default TTL for per-(repo, branch) open-PR discovery cache entries
/// (v1 `PR_LOOKUP_CACHE_TTL`, `apps/server/src/git/gitManagerLimits.ts:6`).
pub const DISCOVERY_CACHE_TTL: Duration = Duration::from_secs(15 * 60);
/// Upper bound on cached `(canonical_cwd, branch)` discovery entries.
pub(super) const DISCOVERY_CACHE_CAPACITY: usize = 256;

#[derive(Debug, Clone)]
pub(super) struct DiscoveryCacheEntry {
    pub(super) prs: Vec<PullRequestSummary>,
    pub(super) fetched_at: Instant,
}

pub(super) type DiscoveryOutcome = Result<Vec<PullRequestSummary>, GitActionError>;

pub(super) struct InflightDiscovery {
    pub(super) id: u64,
    pub(super) rx: watch::Receiver<Option<DiscoveryOutcome>>,
}

#[derive(Default)]
pub(super) struct DiscoveryCacheState {
    pub(super) entries: HashMap<(PathBuf, String), DiscoveryCacheEntry>,
    pub(super) inflight: HashMap<(PathBuf, String), InflightDiscovery>,
    pub(super) epochs: HashMap<PathBuf, u64>,
    pub(super) next_inflight_id: u64,
}

pub(super) struct InflightDiscoveryGuard {
    pub(super) state: Arc<Mutex<DiscoveryCacheState>>,
    pub(super) key: (PathBuf, String),
    pub(super) id: u64,
    pub(super) armed: bool,
}

impl InflightDiscoveryGuard {
    pub(super) fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for InflightDiscoveryGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut cache = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if cache
            .inflight
            .get(&self.key)
            .is_some_and(|e| e.id == self.id)
        {
            cache.inflight.remove(&self.key);
        }
    }
}

impl ForgeHost {
    pub(super) fn discovery_cache_key(cwd: &Path, branch: &str) -> (PathBuf, String) {
        let canonical = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
        (canonical, branch.to_owned())
    }

    pub fn invalidate_discovery_cache(&self, cwd: &Path, branch: Option<&str>) {
        self.invalidate_discovery_cache_silent(cwd, branch);
        let _ = self.discovery_invalidated.send(cwd.to_path_buf());
    }

    /// Clear the discovery cache without notifying the reactor already doing the read.
    pub fn invalidate_discovery_cache_silent(&self, cwd: &Path, branch: Option<&str>) {
        let canonical = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
        let mut cache = self
            .discovery_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let next_epoch = cache
            .epochs
            .get(&canonical)
            .copied()
            .unwrap_or(0)
            .wrapping_add(1);
        cache.epochs.insert(canonical.clone(), next_epoch);
        match branch {
            Some(b) => {
                let key = (canonical, b.to_owned());
                cache.entries.remove(&key);
                cache.inflight.remove(&key);
            }
            None => {
                cache.entries.retain(|(k_cwd, _), _| k_cwd != &canonical);
                cache.inflight.retain(|(k_cwd, _), _| k_cwd != &canonical);
            }
        }
    }

    pub fn subscribe_discovery_invalidations(&self) -> broadcast::Receiver<PathBuf> {
        self.discovery_invalidated.subscribe()
    }

    #[doc(hidden)]
    pub fn discovery_invalidation_receivers(&self) -> usize {
        self.discovery_invalidated.receiver_count()
    }

    /// Read local branch identity without contacting a forge. An answer git gave while the
    /// repository's fingerprint (revision_probe.rs) was the same before and after is reused without
    /// running git while that fingerprint stays the same. No git starts in a folder that did not answer the
    /// fingerprint's check: it would hang there too.
    pub async fn discovery_revision(&self, cwd: &Path) -> Option<(String, Option<String>)> {
        let fingerprint = Self::revision_fingerprint(cwd).await.ok()?;
        if let Some(fingerprint) = &fingerprint
            && let Some(revision) = self
                .revision_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(cwd, fingerprint)
        {
            return Some(revision);
        }
        let head = self
            .git
            .stdout(
                "read discovery head",
                cwd,
                &["rev-parse", "--verify", "HEAD"],
            )
            .await
            .ok()?;
        // English messages (LC_ALL=C), so "no upstream" can be told apart from any other failure.
        let read = self
            .git
            .run(
                "read discovery upstream",
                cwd,
                &["rev-parse", "--verify", "@{upstream}"],
                crate::worktree::git::GitOptions {
                    env: vec![("LC_ALL".to_owned(), "C".to_owned())],
                    allow_non_zero_exit: true,
                    ..Default::default()
                },
            )
            .await;
        let upstream = match read {
            Ok(out) if out.stdout_truncated || out.stdout_unfinished => Err(()),
            Ok(out) if out.success() => Ok(Some(out.stdout.trim().to_owned())),
            // git's answer that HEAD has no upstream: the same files give it again, so it is kept.
            Ok(out)
                if out.exit_code == Some(128) && revision_probe::says_no_upstream(&out.stderr) =>
            {
                Ok(None)
            }
            // A timeout, a failed start or any other failure says nothing about the upstream: never kept.
            _ => Err(()),
        };
        let revision = (head.trim().to_owned(), upstream.clone().unwrap_or(None));
        // Kept only when nothing moved while git read: the fingerprint is taken again and must match.
        if let (Some(fingerprint), Ok(_)) = (fingerprint, upstream)
            && Self::revision_fingerprint(cwd).await == Ok(Some(fingerprint))
        {
            self.revision_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .put(cwd, fingerprint, revision.clone());
        }
        Some(revision)
    }

    /// [revision_probe::fingerprint] off the async workers, bounded like every folder probe; an error when the
    /// folder does not answer.
    async fn revision_fingerprint(
        cwd: &Path,
    ) -> Result<Option<revision_probe::Fingerprint>, goat2_engine_api::fs_gate::FsGateError> {
        let folder = cwd.to_path_buf();
        goat2_engine_api::fs_gate::probe(cwd, move || revision_probe::fingerprint(&folder)).await
    }

    /// Bounded TTL-cached, single-flight wrapper around `self.pr_driver.find_open_prs(cwd, branch)`.
    /// Concurrent callers for the same `(canonical_cwd, branch)` share one `gh pr list` invocation;
    /// successful empty and non-empty answers are cached for `DISCOVERY_CACHE_TTL` unless
    /// invalidated (push, branch change, explicit refresh), while errors are never cached so
    /// transient failures can retry.
    pub(super) async fn discover_open_prs_cached(
        &self,
        cwd: &Path,
        branch: &str,
    ) -> Result<Vec<PullRequestSummary>, GitActionError> {
        enum DiscoveryStep {
            Hit(Vec<PullRequestSummary>),
            Join(watch::Receiver<Option<DiscoveryOutcome>>),
            Lead {
                tx: watch::Sender<Option<DiscoveryOutcome>>,
                inflight_id: u64,
                started_epoch: u64,
            },
        }
        let key = Self::discovery_cache_key(cwd, branch);
        loop {
            let step = {
                let mut cache = self
                    .discovery_cache
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if let Some(entry) = cache.entries.get(&key)
                    && entry.fetched_at.elapsed() < DISCOVERY_CACHE_TTL
                {
                    DiscoveryStep::Hit(entry.prs.clone())
                } else if let Some(existing) = cache.inflight.get(&key) {
                    DiscoveryStep::Join(existing.rx.clone())
                } else {
                    cache.next_inflight_id = cache.next_inflight_id.wrapping_add(1);
                    let inflight_id = cache.next_inflight_id;
                    let started_epoch = cache.epochs.get(&key.0).copied().unwrap_or(0);
                    let (tx, rx) = watch::channel(None);
                    cache.inflight.insert(
                        key.clone(),
                        InflightDiscovery {
                            id: inflight_id,
                            rx,
                        },
                    );
                    DiscoveryStep::Lead {
                        tx,
                        inflight_id,
                        started_epoch,
                    }
                }
            };
            let (tx, inflight_id, started_epoch) = match step {
                DiscoveryStep::Hit(prs) => return Ok(prs),
                DiscoveryStep::Join(mut rx) => {
                    if let Ok(guard) = rx.wait_for(|v| v.is_some()).await
                        && let Some(outcome) = guard.as_ref()
                    {
                        return outcome.clone();
                    }
                    // Leader was cancelled before publishing a result; retry cleanly.
                    continue;
                }
                DiscoveryStep::Lead {
                    tx,
                    inflight_id,
                    started_epoch,
                } => (tx, inflight_id, started_epoch),
            };

            let mut guard = InflightDiscoveryGuard {
                state: self.discovery_cache.clone(),
                key: key.clone(),
                id: inflight_id,
                armed: true,
            };
            let result = match self.gitea_branch_prs(cwd, branch).await {
                Some(result) => result,
                None => self.pr_driver.find_open_prs(cwd, branch).await,
            };
            {
                let mut cache = self
                    .discovery_cache
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if cache
                    .inflight
                    .get(&key)
                    .is_some_and(|e| e.id == inflight_id)
                {
                    cache.inflight.remove(&key);
                }
                guard.disarm();
                let current_epoch = cache.epochs.get(&key.0).copied().unwrap_or(0);
                if let Ok(found) = &result
                    && current_epoch == started_epoch
                {
                    let now = Instant::now();
                    cache.entries.retain(|_, entry| {
                        now.saturating_duration_since(entry.fetched_at) < DISCOVERY_CACHE_TTL
                    });
                    if cache.entries.len() >= DISCOVERY_CACHE_CAPACITY
                        && !cache.entries.contains_key(&key)
                        && let Some(oldest_key) = cache
                            .entries
                            .iter()
                            .min_by_key(|(_, entry)| entry.fetched_at)
                            .map(|(k, _)| k.clone())
                    {
                        cache.entries.remove(&oldest_key);
                    }
                    cache.entries.insert(
                        key,
                        DiscoveryCacheEntry {
                            prs: found.clone(),
                            fetched_at: now,
                        },
                    );
                }
            }
            let _ = tx.send(Some(result.clone()));
            return result;
        }
    }
}
