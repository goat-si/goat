//! A thread's linked pull requests and polling PR surfaces.

use super::*;
use crate::forge::pr_watch::model::{Watch, WatchCardState, build_card_states};

/// Host-core's watch store (`core/pr_watch.rs` `FILE`), replaced by rename on every change.
const PR_WATCHES_FILE: &str = "pr-watches.json";

impl ForgeHost {
    /// Read a thread's linked PR(s) (for the PR chip and multi-PR list), optionally discovering or
    /// refreshing them in place without overwriting siblings. `pull_requests` is newest link first;
    /// the stored links stay in link order, which the primary lookups below read from the end.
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
                    let read = if Some(index) == primary {
                        primary_read.take()
                    } else {
                        others.next().map(|refresh| match refresh {
                            LinkedRefresh::Kept(summary) => Ok((summary, None)),
                            LinkedRefresh::Read(result) => result.map(|summary| (summary, None)),
                        })
                    };
                    // The loop below logs a failed read and keeps the cached summary.
                    let result = read.unwrap_or_else(|| {
                        Err(ForgeHostError::Failed(
                            "the linked pull request refresh returned no result".into(),
                        ))
                    });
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
            let pull_requests: Vec<PullRequestSummary> = refreshed
                .into_iter()
                .rev()
                .map(|(summary, _)| summary)
                .collect();
            let status = ThreadPullRequestStatus {
                pull_request: Some(primary_summary),
                detail: primary_detail,
                pull_requests: Some(pull_requests),
            };
            return Ok(self.with_watching(thread_id, status));
        }
        let linked = self.linked_thread_prs(thread_id);
        let Some(primary) = primary_linked_pr(&linked).map(|link| link.summary.clone()) else {
            return Ok(ThreadPullRequestStatus {
                pull_request: None,
                detail: None,
                pull_requests: None,
            });
        };
        let pull_requests: Vec<PullRequestSummary> =
            linked.into_iter().rev().map(|l| l.summary).collect();
        let status = ThreadPullRequestStatus {
            pull_request: Some(primary),
            detail: None,
            pull_requests: Some(pull_requests),
        };
        Ok(self.with_watching(thread_id, status))
    }

    /// Set `watching` on every summary of `status` from the watch store as it is now. The answer
    /// alone carries it: the stored links never do.
    fn with_watching(
        &self,
        thread_id: &ThreadId,
        mut status: ThreadPullRequestStatus,
    ) -> ThreadPullRequestStatus {
        let watches = self.thread_watches(thread_id);
        let summaries = status
            .pull_request
            .iter_mut()
            .chain(status.detail.iter_mut().map(|detail| &mut detail.summary))
            .chain(status.pull_requests.iter_mut().flatten());
        for summary in summaries {
            let key = pr_identity_key(&summary.host, &summary.repository, summary.number);
            summary.watching = watches.as_ref().map(|watches| {
                watches
                    .iter()
                    .any(|w| pr_identity_key(&w.host, &w.repository, w.number) == key)
            });
        }
        status
    }

    /// The thread's active watches, or `None` when the watch store cannot be read. Read without
    /// yielding, as host-core reads it: a yield here lets the refresh frame a watch command causes
    /// overtake that command's reply.
    fn thread_watches(&self, thread_id: &ThreadId) -> Option<Vec<WatchCardState>> {
        let read = match std::fs::read(self.data_dir.join(PR_WATCHES_FILE)) {
            Ok(bytes) => {
                serde_json::from_slice::<Vec<Watch>>(&bytes).map_err(std::io::Error::other)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(error),
        };
        match read {
            Ok(watches) => Some(
                build_card_states(&watches)
                    .remove(thread_id)
                    .unwrap_or_default(),
            ),
            Err(error) => {
                tracing::warn!(thread_id = %thread_id, error = %error, "failed to read pull request watches");
                None
            }
        }
    }

    /// Open a visibility lease on `request` for `subscribe_pull_request` (handles both scoped
    /// production `ForgeService` and fake test `ForgeService` without panicking).
    pub async fn open_pr_surface(
        &self,
        request: PullRequestRef,
    ) -> Result<PrSurfaceLease, ForgeHostError> {
        let Some(service) = &self.service else {
            return Err(ForgeHostError::Disabled(
                "forge service is not configured on this host".to_owned(),
            ));
        };
        let surface_id = if service.is_scoped() {
            let (source, _) = self
                .resolve_credential_source(Some(&request.host), Some(request.repository.as_str()))
                .await?;
            service.open_scoped_surface(
                request.clone(),
                ExecutionContext {
                    execution: LOCAL_EXECUTION_CONTEXT.to_owned(),
                    operation: ForgeOperation::PullRequestDetail,
                },
                source,
            )?
        } else {
            service.open_surface(request.clone())
        };
        self.active_surfaces.fetch_add(1, Ordering::SeqCst);
        Ok(PrSurfaceLease {
            service: Some(service.clone()),
            surface_id: Some(surface_id),
            active_surfaces: self.active_surfaces.clone(),
            request,
        })
    }
}

#[cfg(test)]
mod watching_tests {
    use super::*;
    use crate::forge::{ForgeBackend, ForgeBackendError, protocol};
    use serde_json::{Value, json};

    fn summary(number: u32) -> PullRequestSummary {
        serde_json::from_value(json!({
            "host": "github.com", "repository": "Acme/Goat", "number": number,
            "url": format!("https://github.com/Acme/Goat/pull/{number}"), "state": "open",
            "title": format!("PR {number}"), "headBranch": format!("feat/{number}"),
            "baseBranch": "main", "isDraft": false, "updatedAt": null,
            "syncedAt": "2026-12-22T00:00:00Z",
        }))
        .unwrap()
    }

    /// One pr-watches.json row as host-core's watch store writes it.
    fn watch(thread: &str, number: u32) -> Value {
        json!({
            "generation": format!("g-{thread}-{number}"), "thread_id": thread, "cwd": "/tmp",
            "pr": { "host": "GitHub.com", "repository": "acme/goat", "number": number },
            "url": format!("https://github.com/acme/goat/pull/{number}"),
            "cursor": {
                "head": null, "checks": null, "remarks_through": "", "remark_ids": [],
                "state": "open", "mergeability": null, "conflicting": false,
            },
            "pending": null, "failures": 0, "retry_at_ms": 0,
        })
    }

    async fn read(forge: &ForgeHost, thread: &ThreadId) -> Value {
        serde_json::to_value(
            forge
                .thread_pull_request(thread, None, false)
                .await
                .unwrap(),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn thread_pull_request_reports_live_watching_per_linked_pull_request() {
        let data = tempfile::tempdir().unwrap();
        let file = data.path().join("pr-watches.json");
        let forge = ForgeHost::open(
            data.path().to_path_buf(),
            Some(ForgeHostConfig::default()),
            None,
        );
        let thread = ThreadId::new("th-watching");
        for number in [1, 2] {
            forge.link_thread_pr(thread.clone(), data.path().to_path_buf(), summary(number));
        }

        // No watch file yet: known not to be watched.
        let status = read(&forge, &thread).await;
        assert_eq!(status["pullRequest"]["watching"], json!(false));

        // Another thread's watch on #1 does not count; the host and repository match in any case.
        let rows = json!([watch("th-other", 1), watch("th-watching", 2)]);
        std::fs::write(&file, rows.to_string()).unwrap();
        let status = read(&forge, &thread).await;
        assert_eq!(status["pullRequest"]["number"], json!(2));
        assert_eq!(status["pullRequest"]["watching"], json!(true));
        assert_eq!(status["pullRequests"][0]["watching"], json!(true));
        assert_eq!(status["pullRequests"][1]["watching"], json!(false));

        // Unwatching shows at the next read, and the overlay is never stored with the link.
        std::fs::write(&file, "[]").unwrap();
        let status = read(&forge, &thread).await;
        assert_eq!(status["pullRequest"]["watching"], json!(false));
        let links = serde_json::to_value(
            forge
                .linked_thread_prs(&thread)
                .iter()
                .map(|link| &link.summary)
                .collect::<Vec<_>>(),
        )
        .unwrap();
        assert!(links[0].get("watching").is_none());

        // An unreadable watch file is unknown, so the field is absent.
        std::fs::write(&file, "not json").unwrap();
        let status = read(&forge, &thread).await;
        assert!(status["pullRequest"].get("watching").is_none());
    }

    struct FreshReads;

    #[async_trait::async_trait]
    impl ForgeBackend for FreshReads {
        async fn read_pull_request(
            &self,
            request: &PullRequestRef,
        ) -> Result<PullRequestSummary, ForgeBackendError> {
            Ok(PullRequestSummary {
                title: "fresh".into(),
                ..summary(request.number.get())
            })
        }

        async fn read_detail(
            &self,
            request: &PullRequestRef,
        ) -> Result<protocol::PullRequestDetail, ForgeBackendError> {
            Ok(protocol::PullRequestDetail {
                merge_queue: None,
                merge_queue_removal: None,
                closing_issues: None,
                maintainer_can_modify: None,
                can_edit_maintainer_edits: None,
                summary: self.read_pull_request(request).await?,
                body: None,
                head_sha: None,
                reviewers: None,
                checks: None,
                merge_state_status: None,
                behind_by: None,
                merge_capabilities: None,
            })
        }
    }

    #[tokio::test]
    async fn thread_pull_request_reports_watching_on_summaries_read_from_the_forge() {
        let data = tempfile::tempdir().unwrap();
        let config = ForgeHostConfig {
            service: Some(ForgeService::new(Arc::new(FreshReads))),
            ..Default::default()
        };
        let forge = ForgeHost::open(data.path().to_path_buf(), Some(config), None);
        let thread = ThreadId::new("th-watching");
        for number in [1, 2] {
            forge.link_thread_pr(thread.clone(), data.path().to_path_buf(), summary(number));
        }
        let rows = json!([watch("th-watching", 2)]);
        std::fs::write(data.path().join("pr-watches.json"), rows.to_string()).unwrap();

        let status = read(&forge, &thread).await;
        assert_eq!(status["pullRequest"]["title"], json!("fresh"));
        assert_eq!(status["pullRequest"]["watching"], json!(true));
        assert_eq!(status["detail"]["summary"]["watching"], json!(true));
        assert_eq!(status["pullRequests"][0]["watching"], json!(true));
        assert_eq!(status["pullRequests"][1]["watching"], json!(false));
        // The refreshed summaries were stored without it.
        for link in forge.linked_thread_prs(&thread) {
            assert_eq!(link.summary.watching, None);
        }
    }
}
