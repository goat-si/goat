//! A thread's linked pull requests and polling PR surfaces.

use super::*;

impl ForgeHost {
    /// Read a thread's linked PR(s) (for the PR chip and multi-PR list), optionally discovering or
    /// refreshing them in place without overwriting siblings.
    pub async fn thread_pull_request(
        &self,
        thread_id: &ThreadId,
        thread_cwd: Option<PathBuf>,
        refresh: bool,
    ) -> Result<ThreadPullRequestStatus, ForgeHostError> {
        let mut linked = self.linked_thread_prs(thread_id);
        if refresh
            && let Some(cwd) = thread_cwd.as_deref()
            && let Ok(status) = read_git_status(&self.git, cwd).await
            && status.is_repo
            && status.has_upstream
            && let Some(branch) = status.ref_name.as_deref()
            && (linked.is_empty()
                || linked
                    .iter()
                    .any(|l| l.summary.head_branch == branch || l.summary.base_branch == branch))
        {
            self.invalidate_discovery_cache(cwd, Some(branch));
            if let Ok(discovered) = self.discover_open_prs_cached(cwd, branch).await
                && !discovered.is_empty()
            {
                let touched = self.link_discovered_prs(thread_id, cwd, discovered, None);
                if !touched.is_empty() {
                    linked = self.linked_thread_prs(thread_id);
                }
            }
        }
        if linked.is_empty() {
            return Ok(ThreadPullRequestStatus {
                pull_request: None,
                detail: None,
                pull_requests: None,
            });
        }
        if self.service.is_some() {
            // Only the primary (newest open) pull request's detail is shown, so only it is read in
            // full; the others go through the batched fingerprint, and merged or closed ones are
            // kept as linked (linked_refresh.rs).
            // With no open one, the newest linked PR is shown; its detail is read only on an
            // explicit refresh (a merged or closed PR does not change).
            let primary = linked
                .iter()
                .rposition(|entry| entry.summary.state == PullRequestState::Open)
                .or_else(|| refresh.then(|| linked.len() - 1));
            let others: Vec<_> = linked
                .iter()
                .enumerate()
                .filter(|(index, _)| Some(*index) != primary)
                .map(|(_, entry)| (entry.cwd.clone(), entry.summary.clone()))
                .collect();
            let primary_read = async {
                match primary.map(|index| &linked[index]) {
                    Some(entry) => {
                        let pr_ref = goat2_contracts::PullRequestRef {
                            host: entry.summary.host.clone(),
                            repository: entry.summary.repository.clone(),
                            number: entry.summary.number,
                        };
                        Some(
                            self.pull_request_get(entry.cwd.clone(), pr_ref, true, refresh)
                                .await,
                        )
                    }
                    None => None,
                }
            };
            // One after the other: together they would exceed THREAD_PR_FETCH_CONCURRENCY.
            let others = self
                .refresh_linked_summaries(thread_id, others, refresh)
                .await;
            let mut primary_read = primary_read.await;
            let mut others = others.into_iter();
            let fetched: Vec<_> = linked
                .into_iter()
                .enumerate()
                .map(|(index, entry)| {
                    let result = if Some(index) == primary {
                        primary_read.take().expect("primary read")
                    } else {
                        match others.next().expect("linked refresh per entry") {
                            LinkedRefresh::Kept(summary) => Ok((summary, None)),
                            LinkedRefresh::Read(result) => result.map(|summary| (summary, None)),
                        }
                    };
                    (entry, result)
                })
                .collect();

            let mut refreshed: Vec<(PullRequestSummary, Option<PullRequestDetail>)> =
                Vec::with_capacity(fetched.len());
            let mut updates: Vec<(PathBuf, PullRequestSummary)> = Vec::new();
            for (entry, result) in fetched {
                match result {
                    Ok((summary, detail)) => {
                        if summary != entry.summary {
                            updates.push((entry.cwd, summary.clone()));
                        }
                        refreshed.push((summary, detail));
                    }
                    Err(ForgeHostError::Unavailable(_) | ForgeHostError::RateLimited { .. }) => {
                        // Fall back to the cached linked summary if forge helper/credential is
                        // unavailable or the forge is paused for quota (one note per pause, not per PR).
                        refreshed.push((entry.summary, None));
                    }
                    Err(err) => {
                        // Never let one stale/deleted/unreachable linked PR discard sibling updates
                        // or fail the thread's multi-PR answer; fall back to its cached summary.
                        tracing::warn!(
                            thread_id = %thread_id,
                            pr_number = entry.summary.number.get(),
                            error = %err,
                            "linked PR refresh failed; keeping cached summary"
                        );
                        refreshed.push((entry.summary, None));
                    }
                }
            }
            if !updates.is_empty() {
                let changed = match self.mutate_thread_prs(|map| {
                    let mut dirty = false;
                    if let Some(entries) = map.get_mut(thread_id) {
                        for (cwd, summary) in updates {
                            let key =
                                pr_identity_key(&summary.host, &summary.repository, summary.number);
                            if let Some(slot) = entries
                                .iter_mut()
                                .find(|l| !l.dismissed && l.identity_key() == key)
                            {
                                slot.cwd = cwd;
                                slot.summary = summary;
                                dirty = true;
                            }
                        }
                    }
                    (dirty, dirty)
                }) {
                    Ok(dirty) => dirty,
                    Err(err) => {
                        tracing::warn!(error = %err, "failed to persist refreshed PR summaries");
                        false
                    }
                };
                if changed {
                    self.bump_refresh_epoch();
                }
            }
            // Drop any PR that was concurrently unlinked or forgotten while refresh was awaiting.
            let visible_keys: std::collections::HashSet<(String, String, NonZeroU32)> = self
                .linked_thread_prs(thread_id)
                .into_iter()
                .map(|l| l.identity_key())
                .collect();
            refreshed.retain(|(summary, _)| {
                visible_keys.contains(&pr_identity_key(
                    &summary.host,
                    &summary.repository,
                    summary.number,
                ))
            });
            if refreshed.is_empty() {
                return Ok(ThreadPullRequestStatus {
                    pull_request: None,
                    detail: None,
                    pull_requests: None,
                });
            }
            let primary_idx = refreshed
                .iter()
                .rposition(|(summary, _)| summary.state == PullRequestState::Open)
                .unwrap_or(refreshed.len() - 1);
            let primary_summary = refreshed[primary_idx].0.clone();
            let primary_detail = refreshed[primary_idx].1.clone();
            let pull_requests: Vec<PullRequestSummary> =
                refreshed.into_iter().map(|(summary, _)| summary).collect();
            return Ok(ThreadPullRequestStatus {
                pull_request: Some(primary_summary),
                detail: primary_detail,
                pull_requests: Some(pull_requests),
            });
        }
        let linked = self.linked_thread_prs(thread_id);
        if linked.is_empty() {
            return Ok(ThreadPullRequestStatus {
                pull_request: None,
                detail: None,
                pull_requests: None,
            });
        }
        let primary = primary_linked_pr(&linked)
            .expect("linked is non-empty")
            .summary
            .clone();
        let pull_requests: Vec<PullRequestSummary> =
            linked.into_iter().map(|l| l.summary).collect();
        Ok(ThreadPullRequestStatus {
            pull_request: Some(primary),
            detail: None,
            pull_requests: Some(pull_requests),
        })
    }

    /// Open a visibility lease on `request` for `subscribe_pull_request` (handles both scoped
    /// production `ForgeService` and fake test `ForgeService` without panicking).
    pub async fn open_pr_surface(
        &self,
        request: PullRequestRef,
    ) -> Result<PrSurfaceLease, ForgeHostError> {
        self.open_pr_surface_scoped(request)
            .await
            .map(|(lease, _)| lease)
    }

    /// [`Self::open_pr_surface`] plus the opaque credential scope the surface reads under
    /// (`None` when the credential could not be read now): surface polls share a group only
    /// within one scope.
    pub(super) async fn open_pr_surface_scoped(
        &self,
        request: PullRequestRef,
    ) -> Result<(PrSurfaceLease, Option<String>), ForgeHostError> {
        let Some(service) = &self.service else {
            return Err(ForgeHostError::Disabled(
                "forge service is not configured on this host".to_owned(),
            ));
        };
        let (surface_id, scope) = if service.is_scoped() {
            let (source, _) = self
                .resolve_credential_source(Some(&request.host), Some(request.repository.as_str()))
                .await?;
            let scope = source
                .snapshot()
                .await
                .ok()
                .map(|snapshot| snapshot.identity().watch_scope_key());
            let id = service.open_scoped_surface(
                request.clone(),
                ExecutionContext {
                    execution: LOCAL_EXECUTION_CONTEXT.to_owned(),
                    operation: ForgeOperation::PullRequestDetail,
                },
                source,
            )?;
            (id, scope)
        } else {
            (
                service.open_surface(request.clone()),
                Some("fake".to_owned()),
            )
        };
        self.active_surfaces.fetch_add(1, Ordering::SeqCst);
        Ok((
            PrSurfaceLease {
                service: Some(service.clone()),
                surface_id: Some(surface_id),
                active_surfaces: self.active_surfaces.clone(),
                request,
            },
            scope,
        ))
    }
}
