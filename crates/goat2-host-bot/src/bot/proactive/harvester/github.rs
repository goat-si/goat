use super::*;

pub(super) async fn harvest_github(
    host: &Host,
    store: &ProactiveStore,
    settings: &ProactiveBotSettings,
    manual: bool,
    now_ms: i64,
    batch: &mut HarvestBatch,
) {
    let Ok(projects_svc) = host.forge_state().projects().as_ref() else {
        return;
    };
    let mut seen_repos: HashSet<(String, String)> = HashSet::new();
    let mut repo_targets = Vec::new();
    for proj in projects_svc.list(false) {
        if proj.deleted_at.is_some()
            || settings
                .muted_projects
                .iter()
                .any(|m| m == proj.id.as_str())
        {
            continue;
        }
        let Some(ref ident) = proj.repository_identity else {
            continue;
        };
        let Some((host_name, repo)) = parse_github_remote_host_and_repo(
            ident
                .web_url
                .as_ref()
                .map(|u| u.as_str())
                .unwrap_or(ident.locator.remote_url.as_str()),
        ) else {
            continue;
        };
        if settings
            .muted_repos
            .iter()
            .any(|m| m.eq_ignore_ascii_case(&repo))
        {
            continue;
        }
        let key = (host_name.clone(), repo.clone());
        if seen_repos.insert(key) {
            repo_targets.push((
                host_name,
                repo,
                PathBuf::from(proj.workspace_root.as_str()),
                proj.title.as_str().to_owned(),
                proj.id.as_str().to_owned(),
            ));
            if repo_targets.len() >= MAX_REPOS_PER_SWEEP {
                break;
            }
        }
    }
    if repo_targets.is_empty() {
        return;
    }
    batch.sources_scanned.push("github".into());
    let forge = host.forge();
    let mut hosts = HostBreaker::default();
    // One login read per host and account for this sweep.
    let logins = ForgeCredentialSweep::new();

    for (forge_host, repo, workspace_root, project_name, project_id) in repo_targets {
        if !hosts.may_ask(store, &forge_host, manual, now_ms) {
            continue;
        }
        let source_id = format!("{forge_host}/{repo}");
        let wm = store
            .get_watermark("github_repo", &source_id)
            .ok()
            .flatten()
            .unwrap_or_else(|| SourceWatermark {
                source_kind: "github_repo".into(),
                source_id: source_id.clone(),
                ..Default::default()
            });
        if !manual && wm.backoff_until_ms.is_some_and(|until| now_ms < until) {
            continue;
        }
        let first_run = wm.cursor.is_none();
        let day_ago = rfc3339(now_ms - FIRST_RUN_MS);

        let input = RepoActivityHarvestInput {
            cwd: Some(workspace_root.clone()),
            host: forge_host.clone(),
            repository: repo.clone(),
            watermark_iso: wm.cursor.clone().or_else(|| Some(day_ago.clone())),
            pr_watermark_iso: None,
            issue_watermark_iso: None,
            limit: Some(30),
            include_releases_and_runs: true,
        };
        let mut harvest = match forge.harvest_repo_activity_with(input, &logins).await {
            Ok(h) => {
                hosts.answered(&forge_host);
                h
            }
            // The whole host is out for a while: the other repositories on it are not tried.
            Err(error) if hosts.stops(&forge_host, &error, now_ms, batch) => continue,
            Err(_) => {
                let failures = wm.consecutive_failures.saturating_add(1);
                let backoff_ms = (5_000i64 << failures.min(6)).min(300_000);
                let failed_wm = SourceWatermark {
                    consecutive_failures: failures,
                    backoff_until_ms: Some(now_ms + backoff_ms),
                    updated_at_ms: now_ms,
                    ..wm
                };
                batch.pending_watermarks.push(failed_wm);
                continue;
            }
        };

        let viewer = harvest.viewer_login.as_deref();
        let slug = sanitize_slug(&project_name);
        if first_run {
            let prs = harvest.pull_requests.len();
            harvest
                .pull_requests
                .drain(..prs.saturating_sub(MAX_FIRST_RUN_ITEMS_PER_REPO));
            let room = MAX_FIRST_RUN_ITEMS_PER_REPO - harvest.pull_requests.len();
            let issues = harvest.issues.len();
            harvest.issues.drain(..issues.saturating_sub(room));
        }
        // Releases and runs carry their own ids, so the ledger drops repeats; only age is checked.
        let since = (now_ms - FIRST_RUN_MS).min(if first_run {
            i64::MAX
        } else {
            wm.updated_at_ms
        });
        push_releases(&harvest.releases, &repo, &project_id, since, batch);
        push_failed_runs(&harvest.workflow_runs, &repo, &project_id, since, batch);

        let mut last_cursor_iso = wm.cursor.clone().or(Some(day_ago));
        let mut tie_ids: Vec<String> = wm.cursor_tie_ids.clone();
        let mut open_pr_targets: Vec<(u64, String, String, String)> = Vec::new();
        let mut pr_count = 0usize;

        for pr in &harvest.pull_requests {
            let pr_tie = format!("pr:{}", pr.number);
            if wm.cursor.as_deref() == Some(pr.updated_at.as_str())
                && wm.cursor_tie_ids.iter().any(|t| t == &pr_tie)
            {
                continue;
            }
            if pr_count >= MAX_PRS_PER_REPO {
                batch.incomplete_sources.push(format!("github:{repo}"));
                break;
            }
            pr_count += 1;

            let is_owner = viewer.is_some_and(|v| v.eq_ignore_ascii_case(&pr.author_login));
            let review_requested = viewer.is_some_and(|v| {
                pr.requested_reviewers
                    .iter()
                    .any(|r| r.eq_ignore_ascii_case(v))
            });
            let pr_state = match pr.state.as_str() {
                "merged" => StructuredPrState::Merged,
                "closed" => StructuredPrState::Closed,
                _ => StructuredPrState::Open,
            };
            if pr_state == StructuredPrState::Open
                && (is_owner || review_requested)
                && open_pr_targets.len() < MAX_OPEN_PRS_TO_WATCH
            {
                open_pr_targets.push((
                    pr.number,
                    pr.head_sha.clone(),
                    pr.title.clone(),
                    pr.html_url.clone(),
                ));
            }

            let (urgency, why) = if review_requested && pr_state == StructuredPrState::Open {
                (
                    ProactiveUrgencyTier::Nudge,
                    "Your review was requested on this pull request",
                )
            } else if pr_state == StructuredPrState::Merged {
                (
                    ProactiveUrgencyTier::Digest,
                    "Pull request merged since last check",
                )
            } else {
                (
                    ProactiveUrgencyTier::Digest,
                    "Pull request updated since last check",
                )
            };

            let state_hash =
                sha256_hex(format!("{}:{}:{}", pr.state, pr.head_sha, pr.updated_at).as_bytes());
            let updated_ms = parse_rfc3339_ms(&pr.updated_at).unwrap_or(now_ms);
            batch.items.push(ProactiveBriefingItem {
                cause_key: format!("gh_pr:{repo}#{}:{}", pr.number, &state_hash[..12]),
                source_kind: ProactiveSourceKind::Github,
                urgency,
                title: format!("PR #{}: {}", pr.number, truncate_chars(&pr.title, 88)),
                summary: format!(
                    "State: {}{} · by @{}",
                    pr.state,
                    if pr.draft { " (draft)" } else { "" },
                    pr.author_login
                ),
                source_label: format!("{repo} #{}", pr.number),
                mute_source_id: repo.clone(),
                updated_at_ms: updated_ms,
                thread_id: None,
                external_url: Some(pr.html_url.clone()),
                repo: Some(repo.clone()),
                project_id: Some(project_id.clone()),
                draft_id: None,
                why_surfaced: why.into(),
                watch: None,
            });

            batch
                .project_memory_updates
                .entry(slug.clone())
                .or_default()
                .push(StructuredProjectActivity::GithubPr {
                    repo: repo.clone(),
                    number: pr.number,
                    state: pr_state,
                    ci: StructuredCiState::Unknown,
                    review: StructuredReviewState::Pending,
                    updated_date: iso_date_prefix(&pr.updated_at),
                });

            advance_iso_cursor(&mut last_cursor_iso, &mut tie_ids, &pr.updated_at, &pr_tie);
        }

        let mut issue_count = 0usize;
        for issue in &harvest.issues {
            let issue_tie = format!("issue:{}", issue.number);
            if wm.cursor.as_deref() == Some(issue.updated_at.as_str())
                && wm.cursor_tie_ids.iter().any(|t| t == &issue_tie)
            {
                continue;
            }
            if issue_count >= MAX_ISSUES_PER_REPO {
                batch.incomplete_sources.push(format!("github:{repo}"));
                break;
            }
            issue_count += 1;

            let assigned_owner = viewer.is_some_and(|v| {
                issue
                    .assignee_logins
                    .iter()
                    .any(|a| a.eq_ignore_ascii_case(v))
            });
            let state_hash = sha256_hex(format!("{}:{}", issue.state, issue.updated_at).as_bytes());
            let updated_ms = parse_rfc3339_ms(&issue.updated_at).unwrap_or(now_ms);
            batch.items.push(ProactiveBriefingItem {
                cause_key: format!("gh_issue:{repo}#{}:{}", issue.number, &state_hash[..12]),
                source_kind: ProactiveSourceKind::Github,
                urgency: if assigned_owner && issue.state == "open" {
                    ProactiveUrgencyTier::Nudge
                } else {
                    ProactiveUrgencyTier::Digest
                },
                title: format!(
                    "Issue #{}: {}",
                    issue.number,
                    truncate_chars(&issue.title, 84)
                ),
                summary: format!(
                    "State: {}{} · by @{}",
                    issue.state,
                    if assigned_owner {
                        " · assigned to you"
                    } else {
                        ""
                    },
                    issue.author_login
                ),
                source_label: format!("{repo} #{}", issue.number),
                mute_source_id: repo.clone(),
                updated_at_ms: updated_ms,
                thread_id: None,
                external_url: Some(issue.html_url.clone()),
                repo: Some(repo.clone()),
                project_id: Some(project_id.clone()),
                draft_id: None,
                why_surfaced: if assigned_owner {
                    "Issue assigned to you updated".into()
                } else {
                    "Repository issue updated".into()
                },
                watch: None,
            });

            batch
                .project_memory_updates
                .entry(slug.clone())
                .or_default()
                .push(StructuredProjectActivity::GithubIssue {
                    repo: repo.clone(),
                    number: issue.number,
                    open: issue.state == "open",
                    assigned_owner,
                    updated_date: iso_date_prefix(&issue.updated_at),
                });

            advance_iso_cursor(
                &mut last_cursor_iso,
                &mut tie_ids,
                &issue.updated_at,
                &issue_tie,
            );
        }

        // Same-SHA CI check & review watch fingerprints (P1-4): catches late CI/review changes
        // even when head_sha did not change!
        let mut prev_fps: HashMap<u64, StoredOpenPrFingerprint> = wm
            .open_pr_fps_json
            .as_deref()
            .and_then(|raw| serde_json::from_str(raw).ok())
            .unwrap_or_default();
        if !open_pr_targets.is_empty() {
            let watch_targets: Vec<(PathBuf, PullRequestRef)> = open_pr_targets
                .iter()
                .filter_map(|(num, _, _, _)| {
                    let n = u32::try_from(*num).ok().and_then(NonZeroU32::new)?;
                    Some((
                        workspace_root.clone(),
                        PullRequestRef {
                            host: forge_host.clone(),
                            repository: repo.clone(),
                            number: n,
                        },
                    ))
                })
                .collect();
            if let Ok(reads) = forge
                .pull_request_watch_sweep_fingerprints_with(&watch_targets, &logins)
                .await
            {
                for ((_, pr_ref), read) in watch_targets.iter().zip(reads) {
                    let WatchFingerprintRead::Found(fp) = read else {
                        continue;
                    };
                    let pr_num = u64::from(pr_ref.number.get());
                    let prev = prev_fps.get(&pr_num);
                    let status_changed = prev.is_some_and(|p| p.status_fp != fp.status);
                    let remarks_changed = prev.is_some_and(|p| p.remarks_fp != fp.remarks);
                    let meta = open_pr_targets.iter().find(|(n, _, _, _)| *n == pr_num);
                    if (status_changed || remarks_changed)
                        && let Some((_, head_sha, pr_title, pr_url)) = meta
                    {
                        let kind = if status_changed { "ci" } else { "review" };
                        let hash = if status_changed {
                            &fp.status
                        } else {
                            &fp.remarks
                        };
                        let short_hash = &hash[..hash.len().min(12)];
                        batch.items.push(ProactiveBriefingItem {
                            cause_key: format!("gh_pr_{kind}:{repo}#{pr_num}:{short_hash}"),
                            source_kind: ProactiveSourceKind::Github,
                            urgency: ProactiveUrgencyTier::Nudge,
                            title: format!(
                                "PR #{pr_num} {kind} update: {}",
                                truncate_chars(pr_title, 72)
                            ),
                            summary: if status_changed {
                                format!(
                                    "CI / merge status changed on commit {}",
                                    &head_sha[..head_sha.len().min(7)]
                                )
                            } else {
                                "New review or comment activity on your open PR".into()
                            },
                            source_label: format!("{repo} #{pr_num}"),
                            mute_source_id: repo.clone(),
                            updated_at_ms: now_ms,
                            thread_id: None,
                            external_url: Some(pr_url.clone()),
                            repo: Some(repo.clone()),
                            project_id: Some(project_id.clone()),
                            draft_id: None,
                            why_surfaced: format!(
                                "Detected same-SHA {kind} state change on open PR"
                            ),
                            watch: None,
                        });
                    }
                    let head_sha = meta.map(|(_, s, _, _)| s.clone()).unwrap_or_default();
                    prev_fps.insert(
                        pr_num,
                        StoredOpenPrFingerprint {
                            status_fp: fp.status,
                            remarks_fp: fp.remarks,
                            head_sha,
                        },
                    );
                }
            }
        }

        if harvest.prs_truncated || harvest.issues_truncated {
            batch.incomplete_sources.push(format!("github:{repo}"));
        }

        let updated_wm = SourceWatermark {
            source_kind: "github_repo".into(),
            source_id,
            epoch: None,
            cursor: last_cursor_iso,
            cursor_tie_ids: tie_ids,
            etag: None,
            state_fingerprint: wm.state_fingerprint,
            open_pr_fps_json: serde_json::to_string(&prev_fps).ok(),
            consecutive_failures: 0,
            backoff_until_ms: None,
            updated_at_ms: now_ms,
        };
        batch.pending_watermarks.push(updated_wm);
    }
    hosts.finish(now_ms, batch);
}

fn parse_github_remote_host_and_repo(raw: &str) -> Option<(String, String)> {
    let trimmed = raw.trim().trim_end_matches('/').trim_end_matches(".git");
    if let Ok(parsed) = url::Url::parse(trimmed) {
        let host = parsed.host_str()?.to_owned();
        let segs: Vec<&str> = parsed.path_segments()?.filter(|s| !s.is_empty()).collect();
        if segs.len() >= 2 {
            return Some((host, format!("{}/{}", segs[0], segs[1])));
        }
        return None;
    }
    if let Some((left, path)) = trimmed.split_once(':') {
        let host = left.rsplit('@').next()?.trim();
        let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        if !host.is_empty() && segs.len() >= 2 {
            return Some((host.to_owned(), format!("{}/{}", segs[0], segs[1])));
        }
    }
    None
}
