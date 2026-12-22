//! Pull request URLs, the link store and pull_request.link/list/watch/unwatch.
//!
//! Split out of `extra_dispatch.rs` (PART_HOT W3 slice 5); items keep their `extra_dispatch::` paths.

use super::*;

// ------------------------------------------------------------------ Pull Requests

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedPrUrl {
    pub host: String,
    pub repository: String,
    pub number: NonZeroU32,
    pub canonical_url: String,
}

/// Parse a GitHub, GitLab, Gitea/Forgejo, or Bitbucket pull/merge request URL.
pub(crate) fn parse_pr_url(raw: &str) -> Result<ParsedPrUrl, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Pull request URL must not be empty.".to_owned());
    }
    let parsed =
        url::Url::parse(trimmed).map_err(|_| format!("Malformed pull request URL: {trimmed}"))?;
    let scheme = parsed.scheme();
    if scheme != "https" && scheme != "http" {
        return Err("Pull request URL must use http or https.".to_owned());
    }
    let host_only = parsed
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or_else(|| "Pull request URL is missing a host.".to_owned())?;
    let authority = match parsed.port() {
        Some(port) => format!("{host_only}:{port}"),
        None => host_only.to_owned(),
    };
    let segments: Vec<&str> = parsed
        .path_segments()
        .map(|s| s.filter(|seg| !seg.is_empty()).collect())
        .unwrap_or_default();

    // Check GitLab style: /<group>[/<subgroup>...]/<repo>/-/merge_requests/<num>
    let mut parsed_parts: Option<(&[&str], &str, &str)> = None;
    for i in 0..segments.len() {
        if segments[i] == "-"
            && i + 2 < segments.len()
            && segments[i + 1] == "merge_requests"
            && i >= 2
        {
            parsed_parts = Some((&segments[..i], "-/merge_requests", segments[i + 2]));
            break;
        }
    }
    // Check GitHub / Gitea / GitLab-short / Bitbucket style: /<owner>/<repo>/(pull|pulls|merge_requests|pull-requests)/<num>
    if parsed_parts.is_none() {
        for i in 2..segments.len() {
            if matches!(
                segments[i],
                "pull" | "pulls" | "merge_requests" | "pull-requests"
            ) && i + 1 < segments.len()
            {
                parsed_parts = Some((&segments[..i], segments[i], segments[i + 1]));
                break;
            }
        }
    }

    let (repo_segments, kind_segment, num_str) = parsed_parts.ok_or_else(|| {
        format!("URL does not match a supported pull/merge request path: {trimmed}")
    })?;
    if repo_segments.len() < 2
        || repo_segments
            .iter()
            .any(|seg| seg.is_empty() || *seg == "." || *seg == "..")
    {
        return Err("Pull request URL has an invalid repository path.".to_owned());
    }
    let num_u32 = num_str
        .parse::<u32>()
        .ok()
        .and_then(NonZeroU32::new)
        .ok_or_else(|| format!("Pull request URL has an invalid pull request number: {num_str}"))?;
    let repository = repo_segments.join("/");
    let canonical_url = format!("{scheme}://{authority}/{repository}/{kind_segment}/{num_u32}");

    Ok(ParsedPrUrl {
        host: authority.to_ascii_lowercase(),
        repository,
        number: num_u32,
        canonical_url,
    })
}

pub(super) fn parse_repo_and_number(
    repository: &str,
    number: u64,
) -> Result<(goat2_contracts::PullRequestRef, String), String> {
    let trimmed = repository.trim().trim_matches('/');
    if trimmed.is_empty() {
        return Err("repository must not be empty.".to_owned());
    }
    let num = u32::try_from(number)
        .ok()
        .and_then(NonZeroU32::new)
        .ok_or_else(|| "number must be a positive 32-bit integer.".to_owned())?;
    let parts: Vec<&str> = trimmed.split('/').filter(|s| !s.is_empty()).collect();
    if parts.len() < 2 || parts.iter().any(|s| *s == "." || *s == "..") {
        return Err("repository must be in 'owner/repo' (or 'host/owner/repo') format.".to_owned());
    }
    let (host, repo) = if parts.len() >= 3 && parts[0].contains('.') {
        (parts[0].to_ascii_lowercase(), parts[1..].join("/"))
    } else {
        ("github.com".to_owned(), parts.join("/"))
    };
    let canonical_url = format!("https://{host}/{repo}/pull/{num}");
    Ok((
        goat2_contracts::PullRequestRef {
            host,
            repository: repo,
            number: num,
        },
        canonical_url,
    ))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub(super) enum PersistedPrLinksEntry {
    Many(Vec<PersistedPrLink>),
    One(Box<PersistedPrLink>),
}

pub(super) fn pr_identity_key(summary: &PullRequestSummary) -> (String, String, u32) {
    (
        summary.host.to_ascii_lowercase(),
        summary.repository.to_ascii_lowercase(),
        summary.number.get(),
    )
}

pub(super) fn load_pr_links(
    data_dir: &Path,
) -> std::io::Result<BTreeMap<String, Vec<PersistedPrLink>>> {
    let path = data_dir.join(PR_LINKS_FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => {
            let raw: BTreeMap<String, PersistedPrLinksEntry> = serde_json::from_str(&text)
                .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
            Ok(raw
                .into_iter()
                .map(|(tid, entry)| match entry {
                    PersistedPrLinksEntry::Many(list) => (tid, list),
                    PersistedPrLinksEntry::One(one) => (tid, vec![*one]),
                })
                .collect())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(err) => Err(err),
    }
}

/// Write one link to pr-links.json and return the entry it replaced, for [restore_pr_link].
pub(super) fn save_pr_link(
    data_dir: &Path,
    entry: PersistedPrLink,
) -> std::io::Result<Option<PersistedPrLink>> {
    let _guard = file_lock().lock().unwrap_or_else(|e| e.into_inner());
    #[cfg(test)]
    crate::core::pr_watch::write_faults::check(&data_dir.join(PR_LINKS_FILE))?;
    let mut map = load_pr_links(data_dir)?;
    let key = pr_identity_key(&entry.summary);
    let list = map.entry(entry.thread_id.to_string()).or_default();
    let prior = if let Some(existing) = list
        .iter_mut()
        .find(|item| pr_identity_key(&item.summary) == key)
    {
        Some(std::mem::replace(existing, entry))
    } else {
        list.push(entry);
        None
    };
    atomic_write_json(&data_dir.join(PR_LINKS_FILE), &map)?;
    Ok(prior)
}

/// Put back the pr-links.json entry [save_pr_link] replaced (`None` removes the link).
pub(super) fn restore_pr_link(
    data_dir: &Path,
    thread_id: &ThreadId,
    key: &(String, String, u32),
    prior: Option<PersistedPrLink>,
) -> std::io::Result<()> {
    let _guard = file_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut map = load_pr_links(data_dir)?;
    let list = map.entry(thread_id.to_string()).or_default();
    let index = list
        .iter()
        .position(|item| &pr_identity_key(&item.summary) == key);
    match (index, prior) {
        (Some(index), Some(prior)) => list[index] = prior,
        (Some(index), None) => {
            list.remove(index);
        }
        (None, Some(prior)) => list.push(prior),
        (None, None) => {}
    }
    if list.is_empty() {
        map.remove(thread_id.as_str());
    }
    atomic_write_json(&data_dir.join(PR_LINKS_FILE), &map)
}

pub(super) fn fallback_pr_summary(parsed: &ParsedPrUrl) -> PullRequestSummary {
    PullRequestSummary {
        host: parsed.host.clone(),
        repository: parsed.repository.clone(),
        number: parsed.number,
        url: parsed.canonical_url.clone(),
        state: PullRequestState::Open,
        title: format!("{}#{}", parsed.repository, parsed.number),
        head_branch: String::new(),
        base_branch: String::new(),
        is_draft: false,
        updated_at: None,
        synced_at: crate::util::now_rfc3339(),
        author: None,
        additions: None,
        deletions: None,
        changed_files: None,
        review_decision: None,
        checks_state: None,
        mergeability: None,
        rebase_required: None,
        labels: None,
        viewer_review_requested: None,
        merged_at: None,
        closed_at: None,
        watching: None,
    }
}

pub(super) fn primary_persisted_pr(list: &[PersistedPrLink]) -> Option<&PersistedPrLink> {
    list.iter()
        .rev()
        .find(|entry| entry.summary.state == PullRequestState::Open)
        .or_else(|| list.last())
}

pub(super) async fn lookup_linked_pr(
    host: &Host,
    thread_id: &ThreadId,
) -> Result<Option<(PathBuf, PullRequestSummary)>, std::io::Error> {
    if let Some(linked) = host.forge().linked_thread_pr(thread_id) {
        return Ok(Some((linked.cwd, linked.summary)));
    }
    let data_dir = host.options().data_dir.clone();
    let tid = thread_id.clone();
    let forge = host.forge().clone();
    tokio::task::spawn_blocking(move || {
        let _guard = file_lock().lock().unwrap_or_else(|e| e.into_inner());
        let links = load_pr_links(&data_dir)?;
        let visible: Vec<PersistedPrLink> = links
            .get(tid.as_str())
            .into_iter()
            .flatten()
            .filter(|entry| {
                !forge.is_pr_dismissed(
                    &tid,
                    &entry.summary.host,
                    &entry.summary.repository,
                    entry.summary.number,
                )
            })
            .cloned()
            .collect();
        Ok(primary_persisted_pr(&visible).map(|entry| (entry.cwd.clone(), entry.summary.clone())))
    })
    .await
    .unwrap_or_else(|e| Err(std::io::Error::other(e.to_string())))
}

pub(super) async fn handle_pr_link(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: PullRequestLinkArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let card = match resolve_thread_target(host, caller, args.thread_id.as_ref()) {
        Ok(c) => c,
        Err(err) => return (*err).into(),
    };
    let parsed_url = match args.url.as_deref() {
        Some(raw_url) => match parse_pr_url(raw_url) {
            Ok(p) => Some(p),
            Err(msg) => return invalid_params(msg),
        },
        None => None,
    };
    if let Err(res) = enforce_extra_write_approval(host, caller, "pull_request.link").await {
        return res;
    }
    let thread_cwd = match crate::worktree::wiring::resolve_thread_cwd(&card).await {
        Ok(path) => PathBuf::from(path),
        Err(err) => {
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "worktree_missing",
                err.to_string(),
                false,
            );
        }
    };
    // A link stores only a folder on this host: a thread folder from another machine (empty,
    // relative or another OS's form) is replaced by the host's own credential context.
    let cwd = host.forge().credential_context_cwd(&thread_cwd).await;
    // Check run liveness before any forge network I/O, then release the fence across the
    // network round-trip so a Stop never blocks on forge latency; re-acquire the fence
    // below before committing the link.
    if let Err(e) = host.fence(caller).await {
        return *e;
    }

    let summary = if let Some(parsed) = parsed_url {
        let pr_ref = goat2_contracts::PullRequestRef {
            host: parsed.host.clone(),
            repository: parsed.repository.clone(),
            number: parsed.number,
        };
        let fetched = if host.forge().serves_forge() {
            host.forge()
                .pull_request_get(cwd.clone(), pr_ref, false, false)
                .await
                .ok()
                .map(|(s, _)| s)
        } else {
            None
        };
        fetched.unwrap_or_else(|| fallback_pr_summary(&parsed))
    } else {
        // Branch discovery needs the thread's own checkout.
        let checkout = crate::forge::host::is_local_folder(&thread_cwd)
            .await
            .then_some(thread_cwd);
        match host
            .forge()
            .thread_pull_request(&card.id, checkout, true)
            .await
        {
            Ok(status) => match status.pull_request {
                // The link stores this summary, and whether it is watched changes later.
                Some(summary) => PullRequestSummary {
                    watching: None,
                    ..summary
                },
                None => {
                    return SurfaceResult::err(
                        ErrorCode::NotFound,
                        "pull_request_not_found",
                        "No open pull request was found for this thread's branch; pass url explicitly to link one.",
                        false,
                    );
                }
            },
            Err(err) => return forge_error_to_surface(err),
        }
    };

    if let Err(error) = persist_pr_link(host, caller, &card, cwd, &summary).await {
        return error;
    }
    let url = summary.url.clone();
    SurfaceResult::ok(json!({
        "linked": true,
        "threadId": card.id,
        "pullRequest": summary,
        "url": url,
    }))
}

/// Commit an already resolved PR under the same run fence and watch lock for
/// explicit links and for a create whose approval includes the link.
pub(super) async fn persist_pr_link(
    host: &Host,
    caller: &Caller,
    card: &ThreadCard,
    cwd: PathBuf,
    summary: &PullRequestSummary,
) -> Result<(), SurfaceResult> {
    let data_dir = host.options().data_dir.clone();
    let _fenced = match host.fence(caller).await {
        Ok(guard) => guard,
        Err(e) => return Err(*e),
    };
    {
        // Both link writes happen under pr_watch_lock: a watch start writes the same two stores
        // and takes its writes back when it fails, so no link write may land between them.
        let _watch_lock = host.forge_state().lock_pr_watch().await;
        if let Err(err) =
            host.forge()
                .try_link_thread_pr(card.id.clone(), cwd.clone(), summary.clone())
        {
            return Err(SurfaceResult::err(
                ErrorCode::Internal,
                "storage_failed",
                format!("Failed to persist pull request link: {err}"),
                true,
            ));
        }
        let persisted = PersistedPrLink {
            thread_id: card.id.clone(),
            cwd,
            summary: summary.clone(),
            linked_at: crate::util::now_rfc3339(),
        };
        let write_res =
            tokio::task::spawn_blocking(move || save_pr_link(&data_dir, persisted)).await;
        if let Err(err) = write_res.unwrap_or_else(|e| Err(std::io::Error::other(e.to_string()))) {
            return Err(SurfaceResult::err(
                ErrorCode::Internal,
                "storage_failed",
                format!("Failed to persist pull request link: {err}"),
                true,
            ));
        }
    }

    host.refresh_pr_card(&card.id);
    Ok(())
}

pub(super) async fn handle_pr_list(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: PullRequestListArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    match args.scope.as_deref() {
        None | Some("linked") => {}
        Some("search") => return pr_search::handle(host, caller, args).await,
        Some(_) => return invalid_params("scope must be \"linked\" or \"search\"."),
    }
    if args.relation.is_some()
        || args.query.is_some()
        || args.repositories.is_some()
        || args.organizations.is_some()
        || args.host.is_some()
        || args.limit.is_some()
    {
        return invalid_params(
            "relation, query, repositories, organizations, host and limit apply to scope \"search\".",
        );
    }
    let offset = match args.cursor.as_deref() {
        Some(raw) => match raw.trim().parse::<usize>() {
            Ok(n) => n,
            Err(_) => return invalid_params("Invalid cursor."),
        },
        None => 0,
    };
    let target_threads = if let Some(ref tid) = args.thread_id {
        match resolve_thread_target(host, caller, Some(tid)) {
            Ok(card) => vec![card.id],
            Err(err) => return (*err).into(),
        }
    } else {
        owned_thread_ids(host, caller)
    };

    let state_filter: Option<HashSet<String>> = args.states.map(|states| {
        states
            .into_iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect()
    });

    let data_dir = host.options().data_dir.clone();
    let persisted_links = match tokio::task::spawn_blocking(move || {
        let _guard = file_lock().lock().unwrap_or_else(|e| e.into_inner());
        load_pr_links(&data_dir)
    })
    .await
    .unwrap_or_else(|e| Err(std::io::Error::other(e.to_string())))
    {
        Ok(links) => links,
        Err(err) => {
            return SurfaceResult::err(
                ErrorCode::Internal,
                "storage_failed",
                format!("Failed to read pull request links: {err}"),
                true,
            );
        }
    };

    let mut rows: Vec<(String, String, Value)> = Vec::new();
    for tid in target_threads {
        let mut summaries: Vec<PullRequestSummary> = Vec::new();
        let mut seen_keys: HashSet<(String, String, u32)> = HashSet::new();

        for linked in host.forge().linked_thread_prs(&tid) {
            if seen_keys.insert(pr_identity_key(&linked.summary)) {
                summaries.push(linked.summary);
            }
        }
        if let Some(persisted) = persisted_links.get(tid.as_str()) {
            for entry in persisted {
                if host.forge().is_pr_dismissed(
                    &tid,
                    &entry.summary.host,
                    &entry.summary.repository,
                    entry.summary.number,
                ) {
                    continue;
                }
                if seen_keys.insert(pr_identity_key(&entry.summary)) {
                    summaries.push(entry.summary.clone());
                }
            }
        }

        for summary in summaries {
            let state_str = serde_json::to_value(&summary.state)
                .ok()
                .and_then(|v| v.as_str().map(str::to_ascii_lowercase))
                .unwrap_or_default();
            if let Some(ref allowed) = state_filter
                && !allowed.is_empty()
                && !allowed.contains(&state_str)
            {
                continue;
            }
            let url = summary.url.clone();
            let pr = goat2_contracts::PullRequestRef {
                host: summary.host.clone(),
                repository: summary.repository.clone(),
                number: summary.number,
            };
            let watching = match crate::core::pr_watch::watching(host, &tid, &pr).await {
                Ok(watching) => watching,
                Err(err) => {
                    return SurfaceResult::err(
                        ErrorCode::Internal,
                        "storage_failed",
                        err.to_string(),
                        true,
                    );
                }
            };
            rows.push((
                tid.to_string(),
                url.clone(),
                json!({
                    "threadId": &tid,
                    "url": &url,
                    "host": &summary.host,
                    "repository": &summary.repository,
                    "number": summary.number,
                    "state": &summary.state,
                    "title": &summary.title,
                    "watching": watching,
                    "pullRequest": &summary,
                }),
            ));
        }
    }
    rows.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let total = rows.len();
    let page_items: Vec<Value> = rows
        .into_iter()
        .skip(offset)
        .take(PR_LIST_PAGE_SIZE)
        .map(|(_, _, v)| v)
        .collect();
    let next_offset = offset.saturating_add(page_items.len());
    let next_cursor = if next_offset < total {
        json!(next_offset.to_string())
    } else {
        Value::Null
    };

    SurfaceResult::ok(json!({
        "pullRequests": page_items,
        "items": page_items,
        "total": total,
        "nextCursor": next_cursor,
    }))
}

pub(super) async fn handle_pr_watch(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: PullRequestWatchArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let card = match resolve_thread_target(host, caller, args.thread_id.as_ref()) {
        Ok(card) => card,
        Err(err) => return (*err).into(),
    };
    if !crate::core::pr_watch::eligible(Some(&card)) {
        return SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "precondition_failed",
            format!(
                "Thread {} is settled or archived and cannot watch pull requests.",
                card.id
            ),
            false,
        );
    }
    // GOAT 1 PullRequestWatchService.ts:51: children leave watching to their parent.
    if card.parent.is_some()
        || host
            .store()
            .card(&caller.thread_id)
            .is_some_and(|caller_card| caller_card.parent.is_some())
    {
        return SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "precondition_failed",
            "This thread is a subagent, so it cannot watch pull requests. Its parent thread owns the pull request: finish your task and report back instead.",
            false,
        );
    }
    let linked = match lookup_linked_pr(host, &card.id).await {
        Ok(linked) => linked,
        Err(err) => {
            return SurfaceResult::err(
                ErrorCode::Internal,
                "storage_failed",
                err.to_string(),
                true,
            );
        }
    };
    let (cwd, summary) = match args.url {
        Some(raw) => match parse_pr_url(&raw) {
            Ok(parsed) => match host
                .forge()
                .linked_thread_prs(&card.id)
                .into_iter()
                .find(|entry| {
                    entry.summary.host.eq_ignore_ascii_case(&parsed.host)
                        && entry
                            .summary
                            .repository
                            .eq_ignore_ascii_case(&parsed.repository)
                        && entry.summary.number == parsed.number
                })
                .map(|entry| (entry.cwd, entry.summary))
                .or_else(|| {
                    linked.filter(|(_, summary)| {
                        summary.host.eq_ignore_ascii_case(&parsed.host)
                            && summary.repository.eq_ignore_ascii_case(&parsed.repository)
                            && summary.number == parsed.number
                    })
                }) {
                Some(found) => found,
                None => match crate::worktree::wiring::resolve_thread_cwd(&card).await {
                    Ok(path) => (PathBuf::from(path), fallback_pr_summary(&parsed)),
                    Err(err) => {
                        return SurfaceResult::err(
                            ErrorCode::Unavailable,
                            "worktree_missing",
                            err.to_string(),
                            false,
                        );
                    }
                },
            },
            Err(msg) => return invalid_params(msg),
        },
        None => match linked {
            Some(linked) => linked,
            None => {
                return SurfaceResult::err(
                    ErrorCode::NotFound,
                    "pull_request_not_found",
                    "No pull request is linked to this thread; pass url.",
                    false,
                );
            }
        },
    };
    // The watch polls from a folder on this host (see handle_pr_link).
    let cwd = host.forge().credential_context_cwd(&cwd).await;
    let pr = goat2_contracts::PullRequestRef {
        host: summary.host.clone(),
        repository: summary.repository.clone(),
        number: summary.number,
    };
    let identity = pr_identity_key(&summary);
    let known_in_memory = host
        .forge()
        .linked_thread_prs(&card.id)
        .iter()
        .any(|entry| pr_identity_key(&entry.summary) == identity);
    let dismissed =
        host.forge()
            .is_pr_dismissed(&card.id, &summary.host, &summary.repository, summary.number);
    let known_persisted = if dismissed {
        false
    } else {
        let data_dir = host.options().data_dir.clone();
        let tid = card.id.clone();
        match tokio::task::spawn_blocking(move || {
            let _guard = file_lock().lock().unwrap_or_else(|e| e.into_inner());
            Ok::<_, std::io::Error>(load_pr_links(&data_dir)?.get(tid.as_str()).is_some_and(
                |entries| {
                    entries
                        .iter()
                        .any(|entry| pr_identity_key(&entry.summary) == identity)
                },
            ))
        })
        .await
        .unwrap_or_else(|e| Err(std::io::Error::other(e.to_string())))
        {
            Ok(known) => known,
            Err(err) => {
                return SurfaceResult::err(
                    ErrorCode::Internal,
                    "storage_failed",
                    err.to_string(),
                    true,
                );
            }
        }
    };
    let new_link = !known_in_memory && !known_persisted;
    if new_link
        && let Err(res) = enforce_extra_write_approval(host, caller, "pull_request.link").await
    {
        return res;
    }
    if let Err(e) = host.fence(caller).await {
        return *e;
    }
    // A new link is committed by the watch registration itself, after the pull request was read
    // and found watchable, so a watch that fails to start leaves no link behind.
    let expected = host.forge().thread_pr_link_entry(&card.id, &pr);
    let link = new_link.then(|| {
        let persisted = PersistedPrLink {
            thread_id: card.id.clone(),
            cwd: cwd.clone(),
            summary: summary.clone(),
            linked_at: crate::util::now_rfc3339(),
        };
        let data_dir = host.options().data_dir.clone();
        crate::core::pr_watch::NewLink {
            summary: summary.clone(),
            expected,
            persist: Box::new(move || {
                let thread_id = persisted.thread_id.clone();
                let key = pr_identity_key(&persisted.summary);
                let prior = save_pr_link(&data_dir, persisted)?;
                let undo: crate::core::pr_watch::Undo =
                    Box::new(move || restore_pr_link(&data_dir, &thread_id, &key, prior));
                Ok(undo)
            }),
        }
    });
    let was_watching = match crate::core::pr_watch::register::register(
        host,
        caller,
        card.id.clone(),
        cwd,
        pr,
        summary.url.clone(),
        link,
    )
    .await
    {
        Ok(value) => value,
        Err(err) => {
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "pull_request_watch_failed",
                err,
                true,
            );
        }
    };
    SurfaceResult::ok(
        json!({ "threadId": card.id, "host": summary.host, "repository": summary.repository, "number": summary.number, "url": summary.url, "watching": true, "wasWatching": was_watching, "wakesOn": ["checks", "reviews", "comments", "merged", "closed", "conflicts", "merge_queue", "rebase"] }),
    )
}

pub(super) async fn handle_pr_unwatch(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: PullRequestUnwatchArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let card = match resolve_thread_target(host, caller, args.thread_id.as_ref()) {
        Ok(card) => card,
        Err(err) => return (*err).into(),
    };
    let pr = if let Some(raw) = args.url {
        match parse_pr_url(&raw) {
            Ok(p) => Some(goat2_contracts::PullRequestRef {
                host: p.host,
                repository: p.repository,
                number: p.number,
            }),
            Err(msg) => return invalid_params(msg),
        }
    } else {
        None
    };
    if let Err(e) = host.fence(caller).await {
        return *e;
    }
    match crate::core::pr_watch::unregister(host, caller, &card.id, pr.as_ref()).await {
        Ok(was_watching) => SurfaceResult::ok(
            json!({ "threadId": card.id, "pullRequest": pr, "watching": false, "wasWatching": was_watching }),
        ),
        Err(err) => {
            SurfaceResult::err(ErrorCode::Internal, "storage_failed", err.to_string(), true)
        }
    }
}
