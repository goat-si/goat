//! Starting and stopping a watch: pull_request.watch / unwatch, the UI toggles and the unlink that
//! also unwatches. Split out of core/pr_watch.rs (Wave F).

use super::*;

pub async fn watching(
    host: &Host,
    thread: &ThreadId,
    pr: &PullRequestRef,
) -> std::io::Result<bool> {
    let _lock = host.inner.forge.lock_pr_watch().await;
    Ok(read(&path(host))?.iter().any(|w| same(w, thread, pr)))
}

/// A link `pull_request.watch` adds for a pull request the thread has not linked yet. [register]
/// commits it together with the watch, after the pull request was read and found watchable, so a
/// watch that fails to start leaves no link behind.
pub struct NewLink {
    pub summary: goat2_contracts::PullRequestSummary,
    /// The thread's stored entry for this pull request (none, or an unlink tombstone) when the
    /// watch decided to add the link. [register] adds it only if that entry is unchanged under its
    /// commit lock, so a link or unlink made meanwhile is never overwritten.
    pub expected: Option<crate::forge::host::LinkedPullRequest>,
    /// Writes the link to the MCP link file and returns how to take that write back; runs under
    /// `pr_watch_lock`.
    pub persist: Box<dyn FnOnce() -> std::io::Result<Undo> + Send>,
}

/// Takes back one link write of a watch start that failed later.
pub type Undo = Box<dyn FnOnce() -> std::io::Result<()> + Send>;

/// Take back the link a failed watch start made: the MCP link file entry (when written) and the
/// forge's linked pull request, put back as it was before. The returned message says when taking a
/// write back failed too, so the error never claims a clean state it does not have.
fn undo_link(
    host: &Host,
    thread: &ThreadId,
    pr: &PullRequestRef,
    prior: Option<crate::forge::host::LinkedPullRequest>,
    file: Option<Undo>,
    mut message: String,
) -> String {
    if let Some(file) = file
        && let Err(err) = file()
    {
        message.push_str(&format!(
            "; taking the link back out of pr-links.json also failed: {err}"
        ));
    }
    if let Err(err) = host.forge().restore_thread_pr_link(thread, pr, prior) {
        message.push_str(&format!("; taking the link back also failed: {err}"));
    }
    message
}

pub async fn register(
    host: &Host,
    caller: &crate::api::Caller,
    thread: ThreadId,
    cwd: PathBuf,
    pr: PullRequestRef,
    url: String,
    link: Option<NewLink>,
) -> Result<bool, String> {
    // A stored or thread folder from another machine polls through the host's own credentials.
    let cwd = host.forge().credential_context_cwd(&cwd).await;
    let already_watching = {
        let _lock = host.inner.forge.lock_pr_watch().await;
        if !eligible(host.inner.store.card(&thread).as_ref()) {
            return Err(format!(
                "Thread {thread} is settled or archived and cannot watch pull requests."
            ));
        }
        read(&path(host))
            .map_err(|e| e.to_string())?
            .iter()
            .any(|w| same(w, &thread, &pr))
    };
    if already_watching && link.is_none() {
        return Ok(true);
    }
    #[cfg(any(test, feature = "test-support"))]
    write_faults::reach("register.before_snapshot", &host.options().data_dir).await;
    let prepared = if already_watching {
        None
    } else {
        let (detail, activity, approvals) = snapshot(host, &cwd, &pr).await?;
        if detail.summary.state != PullRequestState::Open {
            return Err("Only open pull requests can be watched".to_owned());
        }
        let mut cursor = cursor(&detail, Some(&activity), None)?;
        cursor.workflow_approvals_required = approvals;
        if approvals.is_some() {
            cursor.approval_head = detail.head_sha.clone();
            cursor.approval_checks = approval_check_states(&detail);
        }
        Some((detail, cursor))
    };
    // Lock order: the caller's fence first, then pr_watch_lock. The actor awaits pr_watch_lock in
    // end_thread (Stop/Organize/settle) while thread_stop holds a caller's fence across another
    // actor's Stop, so taking pr_watch_lock first and then a fence can deadlock the host.
    let _fence = host
        .fence(caller)
        .await
        .map_err(|_| "calling run ended while starting the watch".to_owned())?;
    let _lock = host.inner.forge.lock_pr_watch().await;
    if !eligible(host.inner.store.card(&thread).as_ref()) {
        return Err(format!(
            "Thread {thread} is settled or archived and cannot watch pull requests."
        ));
    }
    // Recheck the link decision under the commit lock: if someone linked the pull request
    // meanwhile the watch keeps that link; if it was unlinked meanwhile the newer unlink wins.
    let link = match link {
        Some(link) => {
            let current = host.forge().thread_pr_link_entry(&thread, &pr);
            if current == link.expected {
                Some(link)
            } else if current.as_ref().is_some_and(|entry| !entry.dismissed) {
                None
            } else {
                return Err(
                    "Pull request was unlinked from this thread while the watch was starting; link it again before watching."
                        .to_owned(),
                );
            }
        }
        None => None,
    };
    // A new link clears an unlink tombstone, as pull_request.link does.
    if link.is_none()
        && host
            .forge()
            .is_pr_dismissed(&thread, &pr.host, &pr.repository, pr.number)
    {
        return Err(
            "Pull request was unlinked from this thread; link it again before watching.".to_owned(),
        );
    }
    if host
        .runtime_of(&caller.thread_id)
        .is_some_and(|runtime| runtime.stopping)
    {
        return Err("calling run is stopping; the watch was not started".to_owned());
    }
    let mut watches = read(&path(host)).map_err(|e| e.to_string())?;
    let prepared = if watches.iter().any(|w| same(w, &thread, &pr)) {
        None
    } else {
        match prepared {
            Some(prepared) => Some(prepared),
            None => {
                return Err(
                    "The watch on this pull request ended while it was being started; try again."
                        .to_owned(),
                );
            }
        }
    };
    // The writes run link store, link file, watch file; the watch file is the commit point and a
    // failure at any write takes the earlier ones back.
    let linked = link.is_some();
    let mut undo = None;
    if let Some(link) = link {
        let prior = host.forge().thread_pr_link_entry(&thread, &pr);
        host.forge()
            .try_link_thread_pr(thread.clone(), cwd.clone(), link.summary)
            .map_err(|e| format!("Failed to persist pull request link: {e}"))?;
        match (link.persist)() {
            Ok(file) => undo = Some((prior, file)),
            Err(err) => {
                return Err(undo_link(
                    host,
                    &thread,
                    &pr,
                    prior,
                    None,
                    format!("Failed to persist pull request link: {err}"),
                ));
            }
        }
    }
    let Some((detail, cursor)) = prepared else {
        drop(_lock);
        drop(_fence);
        if linked {
            host.refresh_pr_card(&thread);
        }
        return Ok(true);
    };
    let checks_waiting_since_ms = detail
        .checks
        .as_ref()
        .filter(|c| c.is_empty())
        .map(|_| chrono::Utc::now().timestamp_millis());
    let no_checks_reported = checks_waiting_since_ms.is_none();
    let checks_pending = compute_checks_pending(&detail, no_checks_reported);
    let generation = crate::util::new_id("pr-watch");
    // Before the watch is on disk, so it never wakes the thread without a known cause. The run is the caller's.
    (host.bot_runtime()).work_started(host, &caller.thread_id, Some(&caller.run_id), &generation);
    watches.push(Watch {
        generation,
        thread_id: thread.clone(),
        cwd: cwd.clone(),
        pr: pr.clone(),
        url,
        cursor,
        pending: None,
        failures: 0,
        retry_at_ms: 0,
        comment_wakes: 0,
        checks_waiting_since_ms,
        no_checks_reported,
        delivered_wakes: Vec::new(),
        started_at: Some(crate::util::now_rfc3339()),
        checks_pending,
        retained_context: Vec::new(),
    });
    if let Err(err) = save_and_sync(host, &watches) {
        let message = format!("Failed to save the pull request watch: {err}");
        return Err(match undo {
            Some((prior, file)) => undo_link(host, &thread, &pr, prior, Some(file), message),
            None => message,
        });
    }
    host.forge()
        .update_linked_pr_summary(&thread, cwd.clone(), detail.summary);
    drop(_lock);
    drop(_fence);
    host.forge().invalidate_pr(&crate::forge::PullRequestRef {
        cwd,
        host: pr.host,
        repository: pr.repository,
        number: pr.number,
    });
    host.refresh_pr_card(&thread);
    Ok(false)
}

/// UI watch start (`ClientFrame::WatchThreadPullRequest { watching: true }`): starts an explicit
/// watch on an open PR for a live, non-archived, non-settled thread without requiring an active
/// MCP run fence.
pub async fn register_ui(
    host: &Host,
    thread: ThreadId,
    cwd: PathBuf,
    pr: PullRequestRef,
    url: Option<String>,
) -> Result<bool, Refused> {
    // A thread folder from another machine (or none) watches through the host's own credentials.
    let cwd = host.forge().credential_context_cwd(&cwd).await;
    {
        let _lock = host.inner.forge.lock_pr_watch().await;
        if !eligible(host.inner.store.card(&thread).as_ref()) {
            return Err(Refused::passing(
                Reason::NotAllowed,
                "Thread is settled or archived and cannot watch pull requests.",
            ));
        }
        if read(&path(host))
            .map_err(|e| Refused::passing(Reason::Internal, e.to_string()))?
            .iter()
            .any(|w| same(w, &thread, &pr))
        {
            return Ok(true);
        }
    }
    let (detail, activity, approvals) = snapshot(host, &cwd, &pr)
        .await
        .map_err(|e| Refused::passing(Reason::NotAvailable, e))?;
    if detail.summary.state != PullRequestState::Open {
        return Err(Refused::passing_error(CommandError {
            code: AgentSurfaceErrorCode::FailedPrecondition,
            reason: "failed_precondition".to_owned(),
            message: "Only open pull requests can be watched.".to_owned(),
            retryable: false,
            details: None,
        }));
    }
    let mut cursor = cursor(&detail, Some(&activity), None)
        .map_err(|e| Refused::passing(Reason::NotAvailable, e))?;
    cursor.workflow_approvals_required = approvals;
    if approvals.is_some() {
        cursor.approval_head = detail.head_sha.clone();
        cursor.approval_checks = approval_check_states(&detail);
    }
    let watch_url = url
        .filter(|u| goat2_contracts::valid_pr_url(u, &pr))
        .unwrap_or_else(|| detail.summary.url.clone());
    // Link and watch commit atomically under pr_watch_lock so a concurrent unlink cannot
    // tombstone the PR between link and watch save and leave a hidden live watch.
    let already_watching = {
        let _lock = host.inner.forge.lock_pr_watch().await;
        if !eligible(host.inner.store.card(&thread).as_ref()) {
            return Err(Refused::passing(
                Reason::NotAllowed,
                "Thread is settled or archived and cannot watch pull requests.",
            ));
        }
        let mut watches =
            read(&path(host)).map_err(|e| Refused::passing(Reason::Internal, e.to_string()))?;
        let prior = host.forge().thread_pr_link_entry(&thread, &pr);
        host.forge()
            .try_link_thread_pr(thread.clone(), cwd.clone(), detail.summary.clone())
            .map_err(crate::forge::ws::map_forge_error)?;
        if watches.iter().any(|w| same(w, &thread, &pr)) {
            true
        } else {
            let checks_waiting_since_ms = detail
                .checks
                .as_ref()
                .filter(|c| c.is_empty())
                .map(|_| chrono::Utc::now().timestamp_millis());
            let no_checks_reported = checks_waiting_since_ms.is_none();
            let checks_pending = compute_checks_pending(&detail, no_checks_reported);
            let generation = crate::util::new_id("pr-watch");
            (host.bot_runtime()).work_started(host, &thread, None, &generation);
            watches.push(Watch {
                generation,
                thread_id: thread.clone(),
                cwd: cwd.clone(),
                pr: pr.clone(),
                url: watch_url,
                cursor,
                pending: None,
                failures: 0,
                retry_at_ms: 0,
                comment_wakes: 0,
                checks_waiting_since_ms,
                no_checks_reported,
                delivered_wakes: Vec::new(),
                started_at: Some(crate::util::now_rfc3339()),
                checks_pending,
                retained_context: Vec::new(),
            });
            if let Err(err) = save_and_sync(host, &watches) {
                let message = undo_link(
                    host,
                    &thread,
                    &pr,
                    prior,
                    None,
                    format!("Failed to save the pull request watch: {err}"),
                );
                return Err(Refused::passing(Reason::Internal, message));
            }
            false
        }
    };
    host.forge().invalidate_pr(&crate::forge::PullRequestRef {
        cwd,
        host: pr.host,
        repository: pr.repository,
        number: pr.number,
    });
    host.refresh_pr_card(&thread);
    Ok(already_watching)
}

pub async fn unregister_without_caller(
    host: &Host,
    thread: &ThreadId,
    pr: &PullRequestRef,
) -> std::io::Result<bool> {
    let (removed, ids, cwd_opt) = {
        let _lock = host.inner.forge.lock_pr_watch().await;
        let mut watches = read(&path(host))?;
        let before = watches.len();
        let cwd_opt = watches
            .iter()
            .find(|w| same(w, thread, pr))
            .map(|w| w.cwd.clone());
        let ids: Vec<&Watch> = watches.iter().filter(|w| same(w, thread, pr)).collect();
        let ids = {
            let kept: Vec<Watch> = watches
                .iter()
                .filter(|w| !same(w, thread, pr))
                .cloned()
                .collect();
            cancel_ids(ids, &kept)
        };
        watches.retain(|w| !same(w, thread, pr));
        let removed = before != watches.len();
        if removed {
            save_and_sync(host, &watches)?;
        }
        (removed, ids, cwd_opt)
    };
    if !ids.is_empty()
        && (host.runtime_of(thread).is_some()
            || host.inner.store.card(thread).is_some_and(|c| {
                c.status == goat2_contracts::ThreadStatus::Queued || c.active_run_id.is_some()
            }))
    {
        let _ = commands::ask(host, thread, |tx| Msg::CancelWatchWakes(ids, tx)).await;
    }
    if removed {
        host.forge().invalidate_pr(&crate::forge::PullRequestRef {
            cwd: cwd_opt.unwrap_or_default(),
            host: pr.host.clone(),
            repository: pr.repository.clone(),
            number: pr.number,
        });
        host.refresh_pr_card(thread);
        crate::thread_actions::timers::settle_thread_if_due(host, thread).await;
    }
    Ok(removed)
}

/// UI watch stop (`ClientFrame::WatchThreadPullRequest { watching: false }`).
pub async fn unregister_ui(
    host: &Host,
    thread: &ThreadId,
    pr: &PullRequestRef,
) -> Result<bool, Refused> {
    unregister_without_caller(host, thread, pr)
        .await
        .map_err(|e| Refused::passing(Reason::Internal, e.to_string()))
}

/// Atomically stop any active PR watch and tombstone the thread PR link under `pr_watch_lock`
/// (v1 `Orchestrator.ts:3335-3347`). Persists watch removal before tombstoning so a watch-file
/// I/O error fails closed without leaving a hidden live watch on a tombstoned PR, and restores
/// the watch best-effort if tombstoning fails.
pub async fn unlink_thread_pr_and_unwatch(
    host: &Host,
    thread: &ThreadId,
    pr: &PullRequestRef,
) -> Result<bool, Refused> {
    let (unlinked, removed_watch, ids, cwd_opt) = {
        let _lock = host.inner.forge.lock_pr_watch().await;
        let mut watches =
            read(&path(host)).map_err(|e| Refused::passing(Reason::Internal, e.to_string()))?;
        let mut removed_watches = Vec::new();
        let mut kept_watches = Vec::with_capacity(watches.len());
        for watch in watches.drain(..) {
            if same(&watch, thread, pr) {
                removed_watches.push(watch);
            } else {
                kept_watches.push(watch);
            }
        }
        let removed_watch = !removed_watches.is_empty();
        let cwd_opt = removed_watches.first().map(|w| w.cwd.clone());
        let ids = cancel_ids(&removed_watches, &kept_watches);
        if removed_watch {
            save_and_sync(host, &kept_watches)
                .map_err(|e| Refused::passing(Reason::Internal, e.to_string()))?;
        }
        let unlinked = match host.forge().unlink_thread_pr(thread, pr) {
            Ok(unlinked) => unlinked,
            Err(err) => {
                if removed_watch {
                    kept_watches.extend(removed_watches);
                    if let Err(restore_err) = save_and_sync(host, &kept_watches) {
                        tracing::warn!(
                            thread = %thread,
                            error = %restore_err,
                            "failed to restore PR watch after unlink persistence failure"
                        );
                    }
                }
                return Err(crate::forge::ws::map_forge_error(err).into());
            }
        };
        (unlinked, removed_watch, ids, cwd_opt)
    };
    if !ids.is_empty()
        && (host.runtime_of(thread).is_some()
            || host.inner.store.card(thread).is_some_and(|c| {
                c.status == goat2_contracts::ThreadStatus::Queued || c.active_run_id.is_some()
            }))
    {
        let _ = commands::ask(host, thread, |tx| Msg::CancelWatchWakes(ids, tx)).await;
    }
    if removed_watch {
        host.forge().invalidate_pr(&crate::forge::PullRequestRef {
            cwd: cwd_opt.unwrap_or_default(),
            host: pr.host.clone(),
            repository: pr.repository.clone(),
            number: pr.number,
        });
    }
    host.refresh_pr_card(thread);
    if unlinked || removed_watch {
        crate::thread_actions::timers::settle_thread_if_due(host, thread).await;
    }
    Ok(unlinked)
}

pub async fn unregister(
    host: &Host,
    caller: &crate::api::Caller,
    thread: &ThreadId,
    pr: Option<&PullRequestRef>,
) -> std::io::Result<bool> {
    // Lock order: fence first, then pr_watch_lock (see register).
    let _fence = host
        .fence(caller)
        .await
        .map_err(|_| std::io::Error::other("calling run ended while stopping the watch"))?;
    let _lock = host.inner.forge.lock_pr_watch().await;
    let mut watches = read(&path(host))?;
    let before = watches.len();
    let ids: Vec<&Watch> = watches
        .iter()
        .filter(|w| &w.thread_id == thread && pr.is_none_or(|pr| same(w, thread, pr)))
        .collect();
    let keep = |w: &Watch| &w.thread_id != thread || pr.is_some_and(|pr| !same(w, thread, pr));
    let ids = {
        let kept: Vec<Watch> = watches.iter().filter(|w| keep(w)).cloned().collect();
        cancel_ids(ids, &kept)
    };
    watches.retain(keep);
    let removed = before != watches.len();
    if removed {
        save_and_sync(host, &watches)?;
    }
    drop(_lock);
    drop(_fence);
    if !ids.is_empty() {
        commands::ask(host, thread, |tx| Msg::CancelWatchWakes(ids, tx))
            .await
            .map_err(|e| std::io::Error::other(e.message))?;
    }
    if removed {
        host.forge().bump_refresh_epoch();
        host.refresh_pr_card(thread);
        crate::thread_actions::timers::settle_thread_if_due(host, thread).await;
    }
    Ok(removed)
}
