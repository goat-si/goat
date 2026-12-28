//! Thread-to-pull-request links, PR surface leases and thread-prs.json persistence.

use super::*;

/// Non-secret persisted link (or unlink tombstone) between a thread and its pull request
/// (v1 `ThreadPullRequestLink` / `stack-dismissed`, `packages/shared/src/threadPullRequests.ts:3-8`
/// @ 064e2b2814d).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkedPullRequest {
    pub cwd: PathBuf,
    pub summary: PullRequestSummary,
    /// RFC 3339 timestamp when this link was attached (v1 `ThreadSettlementService.ts:111-118`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_at: Option<String>,
    /// Unlink tombstone: persisted so discovery skips this PR until explicitly re-linked.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dismissed: bool,
}

pub(super) fn pr_identity_key(
    host: &str,
    repository: &str,
    number: NonZeroU32,
) -> (String, String, NonZeroU32) {
    (
        host.to_ascii_lowercase(),
        repository.to_ascii_lowercase(),
        number,
    )
}

/// GOAT 1 `ThreadPullRequestService.ts:56-67` (@ 064e2b2814d): skip already-merged/closed PRs
/// whose state-specific terminal timestamp (`mergedAt` / `closedAt`, never `updatedAt`) predates
/// the thread's creation (reused branch names).
pub fn is_historical_pr_for_thread(
    thread_created_at: Option<&str>,
    pr: &PullRequestSummary,
) -> bool {
    let terminal_raw = match &pr.state {
        PullRequestState::Merged => pr.merged_at.as_deref(),
        PullRequestState::Closed => pr.closed_at.as_deref(),
        PullRequestState::Open | PullRequestState::Unknown(_) => None,
    };
    let Some(terminal_raw) = terminal_raw else {
        return false;
    };
    let Some(created_raw) = thread_created_at else {
        return false;
    };
    let Ok(created_at) = chrono::DateTime::parse_from_rfc3339(created_raw) else {
        return false;
    };
    let Ok(terminal_at) = chrono::DateTime::parse_from_rfc3339(terminal_raw) else {
        return false;
    };
    terminal_at < created_at
}

pub(super) fn primary_linked_pr(entries: &[LinkedPullRequest]) -> Option<&LinkedPullRequest> {
    entries
        .iter()
        .rev()
        .find(|link| !link.dismissed && link.summary.state == PullRequestState::Open)
        .or_else(|| entries.iter().rev().find(|link| !link.dismissed))
}

impl LinkedPullRequest {
    pub fn identity_key(&self) -> (String, String, NonZeroU32) {
        pr_identity_key(
            &self.summary.host,
            &self.summary.repository,
            self.summary.number,
        )
    }

    pub fn pr_ref(&self) -> PullRequestRef {
        PullRequestRef {
            cwd: self.cwd.clone(),
            host: self.summary.host.clone(),
            repository: self.summary.repository.clone(),
            number: self.summary.number,
        }
    }
}

/// RAII visibility lease held by an open `subscribe_pull_request` subscription.
/// Dropping the lease closes the underlying `ForgeService` surface immediately.
pub struct PrSurfaceLease {
    pub(super) service: Option<ForgeService>,
    pub(super) surface_id: Option<SurfaceId>,
    pub(super) active_surfaces: Arc<AtomicUsize>,
    pub(super) request: PullRequestRef,
}

impl PrSurfaceLease {
    pub fn request(&self) -> &PullRequestRef {
        &self.request
    }

    pub async fn read_detail(&self) -> Result<PullRequestDetail, ForgeHostError> {
        let Some(service) = &self.service else {
            return Err(ForgeHostError::Disabled(
                "forge service is not configured on this host".to_owned(),
            ));
        };
        let Some(id) = self.surface_id else {
            return Err(ForgeHostError::Unavailable(
                "forge surface is not open".to_owned(),
            ));
        };
        match service.read_contract_detail(id).await {
            Ok(detail) => Ok(detail),
            Err(ForgeError::Unavailable) if !service.is_scoped() => {
                // Compatibility fallback for fake test backends that implement summary-only reads.
                let summary = service.read(id).await?;
                Ok(PullRequestDetail {
                    merge_queue: None,
                    required_contexts: None,
                    required_policy: None,
                    merge_queue_removal: None,
                    closing_issues: None,
                    maintainer_can_modify: None,
                    can_edit_maintainer_edits: None,
                    summary,
                    body: None,
                    head_sha: None,
                    reviewers: None,
                    assignees: None,
                    milestone: None,
                    checks: None,
                    merge_state_status: None,
                    behind_by: None,
                    merge_capabilities: None,
                })
            }
            Err(err) => Err(err.into()),
        }
    }
}

impl Drop for PrSurfaceLease {
    fn drop(&mut self) {
        if let (Some(service), Some(id)) = (&self.service, self.surface_id.take()) {
            service.close_surface(id);
        }
        self.active_surfaces.fetch_sub(1, Ordering::SeqCst);
    }
}

impl ForgeHost {
    /// Atomically mutate and persist `thread-prs.json` before committing to in-memory state so a
    /// disk failure can never leave memory ahead of persisted tombstones/links.
    pub(super) fn mutate_thread_prs<R>(
        &self,
        mutate: impl FnOnce(&mut HashMap<ThreadId, Vec<LinkedPullRequest>>) -> (bool, R),
    ) -> std::io::Result<R> {
        let _save_guard = self
            .thread_prs_save_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut candidate = self
            .thread_prs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let (dirty, result) = mutate(&mut candidate);
        if dirty {
            save_thread_prs(&self.data_dir, &candidate)?;
            *self
                .thread_prs
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = candidate;
        }
        Ok(result)
    }

    /// Run `f` with the thread's visible (non-dismissed) linked PRs while holding
    /// `thread_prs_save_lock`, so callers can evaluate PR state and commit a thread decision
    /// atomically against concurrent link, unlink, discovery, or summary mutations without
    /// blocking concurrent read-only card projections (`linked_thread_prs`).
    pub fn with_linked_thread_prs<R>(
        &self,
        thread_id: &ThreadId,
        f: impl FnOnce(&[LinkedPullRequest]) -> R,
    ) -> R {
        let _save_guard = self
            .thread_prs_save_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let visible: Vec<LinkedPullRequest> = self
            .thread_prs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(thread_id)
            .map(|list| list.iter().filter(|e| !e.dismissed).cloned().collect())
            .unwrap_or_default();
        f(&visible)
    }

    /// Explicitly link (or update in place) a PR on a thread, clearing any unlink tombstone, and
    /// return an error if persisting `thread-prs.json` fails. A visible link keeps its place and
    /// `linked_at`; a re-link after an unlink is the newest link, so it moves to the end of the
    /// link-order list with a fresh `linked_at` (clients list links newest first).
    pub fn try_link_thread_pr(
        &self,
        thread_id: ThreadId,
        cwd: PathBuf,
        summary: PullRequestSummary,
    ) -> Result<(), ForgeHostError> {
        let pr_ref = PullRequestRef {
            cwd: cwd.clone(),
            host: summary.host.clone(),
            repository: summary.repository.clone(),
            number: summary.number,
        };
        let key = pr_identity_key(&summary.host, &summary.repository, summary.number);
        self.mutate_thread_prs(|map| {
            let list = map.entry(thread_id).or_default();
            if let Some(position) = list.iter().position(|l| l.identity_key() == key) {
                if !list[position].dismissed && list[position].linked_at.is_some() {
                    let existing = &mut list[position];
                    existing.cwd = cwd;
                    existing.summary = summary;
                } else {
                    let mut relinked = list.remove(position);
                    relinked.cwd = cwd;
                    relinked.summary = summary;
                    relinked.linked_at = Some(now_rfc3339());
                    relinked.dismissed = false;
                    list.push(relinked);
                }
            } else {
                list.push(LinkedPullRequest {
                    cwd,
                    summary,
                    linked_at: Some(now_rfc3339()),
                    dismissed: false,
                });
            }
            (true, ())
        })
        .map_err(|err| {
            ForgeHostError::Failed(format!("failed to persist linked pull request: {err}"))
        })?;
        self.invalidate_pr(&pr_ref);
        Ok(())
    }

    /// Link (or update in place) a PR on a thread without overwriting sibling linked PRs, and
    /// persist the non-secret mapping atomically. Explicitly linking a previously unlinked PR
    /// clears its unlink tombstone (v1 `Orchestrator.ts:3353-3365` @ 064e2b2814d).
    pub fn link_thread_pr(&self, thread_id: ThreadId, cwd: PathBuf, summary: PullRequestSummary) {
        if let Err(err) = self.try_link_thread_pr(thread_id, cwd, summary) {
            tracing::warn!(error = %err, "failed to persist thread PR link");
        }
    }

    /// The stored link entry for `pr` on `thread_id`, tombstoned or not, so a caller can put it
    /// back with [Self::restore_thread_pr_link] if a step after its link fails.
    pub fn thread_pr_link_entry(
        &self,
        thread_id: &ThreadId,
        pr: &goat2_contracts::PullRequestRef,
    ) -> Option<LinkedPullRequest> {
        let key = pr_identity_key(&pr.host, &pr.repository, pr.number);
        self.thread_prs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(thread_id)?
            .iter()
            .find(|l| l.identity_key() == key)
            .cloned()
    }

    /// Put back the link entry [Self::thread_pr_link_entry] returned (`None` removes the link),
    /// persisting it before memory changes, and invalidate the pull request.
    pub fn restore_thread_pr_link(
        &self,
        thread_id: &ThreadId,
        pr: &goat2_contracts::PullRequestRef,
        prior: Option<LinkedPullRequest>,
    ) -> Result<(), ForgeHostError> {
        let key = pr_identity_key(&pr.host, &pr.repository, pr.number);
        let mut refs = Vec::new();
        self.mutate_thread_prs(|map| {
            let list = map.entry(thread_id.clone()).or_default();
            let index = list.iter().position(|l| l.identity_key() == key);
            if let Some(index) = index {
                refs.push(list[index].pr_ref());
            }
            match (index, prior) {
                (Some(index), Some(prior)) => list[index] = prior,
                (Some(index), None) => {
                    list.remove(index);
                }
                (None, Some(prior)) => list.push(prior),
                (None, None) => {}
            }
            if list.is_empty() {
                map.remove(thread_id);
            }
            (true, ())
        })
        .map_err(|err| {
            ForgeHostError::Failed(format!("failed to restore linked pull request: {err}"))
        })?;
        for pr_ref in refs {
            self.invalidate_pr(&pr_ref);
        }
        Ok(())
    }

    /// Record an unlink tombstone for a matching linked PR on `thread_id`, persist it atomically
    /// before mutating in-memory state so reload cannot resurrect the link, and invalidate that PR.
    /// Returns `Ok(true)` if a visible link was unlinked (v1 `Orchestrator.ts:3335-3347`).
    pub fn unlink_thread_pr(
        &self,
        thread_id: &ThreadId,
        pr: &goat2_contracts::PullRequestRef,
    ) -> Result<bool, ForgeHostError> {
        let target = pr_identity_key(&pr.host, &pr.repository, pr.number);
        let removed_refs = self
            .mutate_thread_prs(|map| {
                let mut removed = Vec::new();
                if let Some(list) = map.get_mut(thread_id) {
                    for link in list.iter_mut() {
                        if !link.dismissed && link.identity_key() == target {
                            link.dismissed = true;
                            removed.push(link.pr_ref());
                        }
                    }
                }
                let dirty = !removed.is_empty();
                (dirty, removed)
            })
            .map_err(|err| {
                ForgeHostError::Failed(format!("failed to persist pull request unlink: {err}"))
            })?;
        if removed_refs.is_empty() {
            return Ok(false);
        }
        for pr_ref in removed_refs {
            self.invalidate_pr(&pr_ref);
        }
        Ok(true)
    }

    /// True if `thread_id` holds an unlink tombstone for `(host, repository, number)`.
    pub fn is_pr_dismissed(
        &self,
        thread_id: &ThreadId,
        host: &str,
        repository: &str,
        number: NonZeroU32,
    ) -> bool {
        let target = pr_identity_key(host, repository, number);
        self.thread_prs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(thread_id)
            .is_some_and(|list| {
                list.iter()
                    .any(|link| link.dismissed && link.identity_key() == target)
            })
    }

    /// Update an existing non-dismissed linked PR summary in place without reviving tombstones or
    /// creating new links. Returns `true` if the stored entry changed. A summary read from the data folder leaves a
    /// link's folder on an external volume as it is: the checkout is still there, it only could not be read now.
    pub fn update_linked_pr_summary(
        &self,
        thread_id: &ThreadId,
        cwd: PathBuf,
        summary: PullRequestSummary,
    ) -> bool {
        let target = pr_identity_key(&summary.host, &summary.repository, summary.number);
        let changed = match self.mutate_thread_prs(|map| {
            let mut dirty = false;
            if let Some(list) = map.get_mut(thread_id)
                && let Some(slot) = list
                    .iter_mut()
                    .find(|l| !l.dismissed && l.identity_key() == target)
            {
                let keep = cwd == self.data_dir
                    && goat2_engine_api::external_volume::volume_of(&slot.cwd).is_some();
                let cwd = if keep { slot.cwd.clone() } else { cwd };
                if slot.summary != summary || slot.cwd != cwd {
                    slot.cwd = cwd;
                    slot.summary = summary;
                    dirty = true;
                }
            }
            (dirty, dirty)
        }) {
            Ok(dirty) => dirty,
            Err(err) => {
                tracing::warn!(error = %err, "failed to persist updated PR summary");
                false
            }
        };
        if changed {
            self.bump_refresh_epoch();
        }
        changed
    }

    /// Atomically link discovered PR candidates onto `thread_id`, skipping tombstoned PRs and
    /// new historical closed/merged PRs predating `thread_created_at` (exempting already-linked
    /// visible PRs per v1 `ThreadPullRequestService.ts:283-286`). Never resurrects an unlinked PR
    /// even under concurrent unlink. Returns the newly linked or updated summaries.
    pub(super) fn link_discovered_prs(
        &self,
        thread_id: &ThreadId,
        cwd: &Path,
        candidates: Vec<PullRequestSummary>,
        thread_created_at: Option<&str>,
    ) -> Vec<PullRequestSummary> {
        if candidates.is_empty() {
            return Vec::new();
        }
        let touched = match self.mutate_thread_prs(|map| {
            let list = map.entry(thread_id.clone()).or_default();
            let mut touched: Vec<PullRequestSummary> = Vec::new();
            let mut changed = false;
            for found in candidates {
                let key = pr_identity_key(&found.host, &found.repository, found.number);
                if let Some(existing) = list.iter_mut().find(|l| l.identity_key() == key) {
                    if existing.dismissed {
                        continue;
                    }
                    if existing.summary != found || existing.cwd != cwd {
                        existing.cwd = cwd.to_path_buf();
                        existing.summary = found.clone();
                        changed = true;
                        touched.push(found);
                    }
                } else {
                    if is_historical_pr_for_thread(thread_created_at, &found) {
                        continue;
                    }
                    list.push(LinkedPullRequest {
                        cwd: cwd.to_path_buf(),
                        summary: found.clone(),
                        linked_at: Some(now_rfc3339()),
                        dismissed: false,
                    });
                    changed = true;
                    touched.push(found);
                }
            }
            if list.is_empty() {
                map.remove(thread_id);
            }
            (changed, touched)
        }) {
            Ok(touched) => touched,
            Err(err) => {
                tracing::warn!(error = %err, "failed to persist discovered PR links");
                Vec::new()
            }
        };
        for summary in &touched {
            let pr_ref = PullRequestRef {
                cwd: cwd.to_path_buf(),
                host: summary.host.clone(),
                repository: summary.repository.clone(),
                number: summary.number,
            };
            self.invalidate_pr(&pr_ref);
        }
        touched
    }

    /// Headless branch PR discovery for `thread_id` (v1 `ThreadPullRequestService.ts:340-415`):
    /// discovers open PRs for the current upstream-tracked branch, rechecks checkout branch after
    /// async I/O before committing, skips tombstoned and historical PRs, persists any new or
    /// updated links, and returns `Ok(true)` if linked PR state changed.
    pub async fn discover_branch_prs(
        &self,
        thread_id: &ThreadId,
        cwd: &Path,
        branch: Option<&str>,
        thread_created_at: Option<&str>,
        refresh: bool,
    ) -> Result<bool, ForgeHostError> {
        // git would hang where the folder's own checks do.
        let folder = cwd.to_path_buf();
        let answers = goat2_engine_api::fs_gate::probe(cwd, move || folder.is_dir()).await;
        if answers.is_err() {
            return Err(ForgeHostError::Unavailable(format!(
                "The folder {} is not responding. Try again later.",
                cwd.display()
            )));
        }
        let status = read_git_status(&self.git, cwd).await?;
        if !status.is_repo || !status.has_upstream {
            return Ok(false);
        }
        let Some(branch_name) = branch.or(status.ref_name.as_deref()) else {
            return Ok(false);
        };
        if refresh {
            self.invalidate_discovery_cache_silent(cwd, Some(branch_name));
        }
        let discovered = self.discover_open_prs_cached(cwd, branch_name).await?;
        if discovered.is_empty() {
            return Ok(false);
        }
        // Recheck checkout state after async discovery I/O (v1 ThreadPullRequestService.ts:355-375).
        let current = read_git_status(&self.git, cwd).await?;
        if !current.is_repo
            || !current.has_upstream
            || current.ref_name.as_deref() != Some(branch_name)
        {
            return Ok(false);
        }
        let touched = self.link_discovered_prs(thread_id, cwd, discovered, thread_created_at);
        Ok(!touched.is_empty())
    }

    /// Return all visible (non-dismissed) pull requests linked to `thread_id`.
    pub fn linked_thread_prs(&self, thread_id: &ThreadId) -> Vec<LinkedPullRequest> {
        self.thread_prs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(thread_id)
            .map(|list| list.iter().filter(|l| !l.dismissed).cloned().collect())
            .unwrap_or_default()
    }

    /// P5-07 `worktree_on_merge`: the merged pull request that shipped the worktree at `worktree`
    /// on `branch`, as GOAT 1 asks for the pull request of that checkout and branch
    /// (`storageCleanupShipping.ts` `branchPullRequest({ cwd: worktreePath, branch })`). A link
    /// counts only when it was found from inside that worktree, its head is that branch, it merged
    /// after the thread began (a reused branch name's older pull request does not), and no link of
    /// the same repository and branch is still open.
    pub fn merged_pr_for_worktree(
        &self,
        thread_id: &ThreadId,
        thread_created_at: Option<&str>,
        worktree: &Path,
        branch: &str,
    ) -> Option<PullRequestSummary> {
        let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let root = real(worktree);
        let links = self.linked_thread_prs(thread_id);
        let same = |a: &PullRequestSummary, b: &PullRequestSummary| {
            a.host.eq_ignore_ascii_case(&b.host)
                && a.repository.eq_ignore_ascii_case(&b.repository)
                && a.head_branch == b.head_branch
        };
        links
            .iter()
            .filter(|l| {
                l.summary.state == PullRequestState::Merged
                    && l.summary.head_branch == branch
                    && real(&l.cwd).starts_with(&root)
                    && !is_historical_pr_for_thread(thread_created_at, &l.summary)
            })
            .find(|l| {
                !links.iter().any(|o| {
                    o.summary.state == PullRequestState::Open && same(&o.summary, &l.summary)
                })
            })
            .map(|l| l.summary.clone())
    }

    /// [Self::merged_pr_for_worktree] for `card`'s thread: the storage cleanup plan and the
    /// recheck before each move ask the same question (none without a branch).
    pub fn merged_pr_for_card(
        &self,
        card: &goat2_contracts::ThreadCard,
        worktree: &Path,
        branch: Option<&str>,
    ) -> Option<PullRequestSummary> {
        let created = card.created_at.as_ref().map(|t| t.0.as_str());
        self.merged_pr_for_worktree(&card.id, created, worktree, branch?)
    }

    /// Return all thread IDs that currently have at least one visible (non-dismissed) linked PR.
    pub fn linked_thread_ids(&self) -> Vec<ThreadId> {
        let mut ids: Vec<ThreadId> = self
            .thread_prs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .filter(|(_, links)| links.iter().any(|l| !l.dismissed))
            .map(|(tid, _)| tid.clone())
            .collect();
        ids.sort();
        ids
    }

    /// Find threads linked to a PR (v1 apps/server/src/ws.ts:2564-2572), ignoring tombstones.
    pub fn pull_request_linked_threads(
        &self,
        pr: &goat2_contracts::PullRequestRef,
    ) -> Vec<ThreadId> {
        let target = pr_identity_key(&pr.host, &pr.repository, pr.number);
        let mut threads: Vec<_> = self
            .thread_prs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .filter(|(_, links)| {
                links
                    .iter()
                    .any(|link| !link.dismissed && link.identity_key() == target)
            })
            .map(|(thread, _)| thread.clone())
            .collect();
        threads.sort();
        threads
    }

    /// Backward-compatible primary PR accessor (prefers the most recently linked open PR, else
    /// the most recently linked visible PR).
    pub fn linked_thread_pr(&self, thread_id: &ThreadId) -> Option<LinkedPullRequest> {
        self.thread_prs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(thread_id)
            .and_then(|list| primary_linked_pr(list))
            .cloned()
    }

    /// Remove all linked PRs and tombstones for a deleted thread, persisting and invalidating any
    /// active links that were removed.
    pub fn forget_thread_prs(&self, thread_id: &ThreadId) {
        let removed_refs = match self.mutate_thread_prs(|map| match map.remove(thread_id) {
            Some(links) if !links.is_empty() => (
                true,
                links
                    .into_iter()
                    .filter(|l| !l.dismissed)
                    .map(|l| l.pr_ref())
                    .collect(),
            ),
            _ => (false, Vec::new()),
        }) {
            Ok(removed) => removed,
            Err(err) => {
                tracing::warn!(error = %err, "failed to persist forgotten thread PRs");
                Vec::new()
            }
        };
        for pr_ref in removed_refs {
            self.invalidate_pr(&pr_ref);
        }
    }

    /// Invalidate cached forge entries for `pr`, wake open `subscribe_pull_request` surfaces, and
    /// advance the PR refresh epoch.
    pub fn invalidate_pr(&self, pr: &PullRequestRef) {
        if let Some(service) = &self.service {
            service.invalidate(pr);
        }
        let _ = self.pr_invalidated.send(pr.clone());
        self.bump_refresh_epoch();
    }

    /// Invalidate every visible linked PR for `thread_id` and every visible linked PR across
    /// threads whose canonical `cwd` matches (e.g. after a push).
    pub fn invalidate_linked_for_cwd(&self, cwd: &Path, thread_id: Option<&ThreadId>) {
        let mut refs = Vec::new();
        let canonical = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
        {
            let map = self
                .thread_prs
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(tid) = thread_id
                && let Some(links) = map.get(tid)
            {
                for link in links.iter().filter(|l| !l.dismissed) {
                    let r = link.pr_ref();
                    if !refs.contains(&r) {
                        refs.push(r);
                    }
                }
            }
            for links in map.values() {
                for link in links.iter().filter(|l| !l.dismissed) {
                    let link_canon =
                        std::fs::canonicalize(&link.cwd).unwrap_or_else(|_| link.cwd.clone());
                    if link_canon == canonical {
                        let r = link.pr_ref();
                        if !refs.contains(&r) {
                            refs.push(r);
                        }
                    }
                }
            }
        }
        for r in refs {
            self.invalidate_pr(&r);
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum PersistedThreadPrs {
    Many(Vec<LinkedPullRequest>),
    One(Box<LinkedPullRequest>),
}

pub(super) fn load_thread_prs(data_dir: &Path) -> HashMap<ThreadId, Vec<LinkedPullRequest>> {
    let path = data_dir.join(THREAD_PRS_FILE);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return HashMap::new();
    };
    let Ok(raw) = serde_json::from_str::<HashMap<ThreadId, PersistedThreadPrs>>(&text) else {
        return HashMap::new();
    };
    let mut loaded = HashMap::with_capacity(raw.len());
    for (tid, entry) in raw {
        let items = match entry {
            PersistedThreadPrs::Many(list) => list,
            PersistedThreadPrs::One(single) => vec![*single],
        };
        let mut deduped: Vec<LinkedPullRequest> = Vec::with_capacity(items.len());
        for item in items {
            let key = item.identity_key();
            if let Some(existing) = deduped.iter_mut().find(|l| l.identity_key() == key) {
                *existing = item;
            } else {
                deduped.push(item);
            }
        }
        if !deduped.is_empty() {
            loaded.insert(tid, deduped);
        }
    }
    loaded
}

pub(super) static THREAD_PRS_SAVE_SEQ: AtomicU64 = AtomicU64::new(0);

pub(super) fn save_thread_prs(
    data_dir: &Path,
    map: &HashMap<ThreadId, Vec<LinkedPullRequest>>,
) -> std::io::Result<()> {
    let bytes = serde_json::to_vec_pretty(map)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    std::fs::create_dir_all(data_dir)?;
    let path = data_dir.join(THREAD_PRS_FILE);
    let seq = THREAD_PRS_SAVE_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = data_dir.join(format!(
        "{THREAD_PRS_FILE}.tmp.{}.{seq}",
        std::process::id()
    ));
    if let Err(err) = std::fs::write(&tmp, bytes) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(err) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}
