//! Planning a cleanup on this host: which managed worktrees the rules reach (v1 `cleanWorktrees`'s
//! decision part), from the host's cards, live threads, other GOAT homes and merged pull requests.

use std::collections::HashSet;

use super::*;

/// Plans every managed linked worktree in `facts` (v1 `cleanWorktrees`'s decision part) without
/// re-scanning git: used by both [`plan`] and `inventory::host_list_worktrees`.
/// With `progress` (a cleanup run) the candidates join the run's total and each kept decision
/// counts as checked as soon as it is made.
pub(crate) async fn plan_facts(
    host: &crate::core::Host,
    git: &Git,
    ctx: &InventoryContext,
    facts: &[WorktreeFacts],
    rules: &WorktreeCleanupRules,
    now: i64,
    progress: Option<&Progress>,
) -> Vec<Decision> {
    let cards = host.store().cards();
    let by_id: HashMap<&str, &ThreadCard> = cards.iter().map(|c| (c.id.as_str(), c)).collect();
    let live = live_threads(host);
    let homes = other_homes::read_async(host.options().data_dir.clone()).await;
    let terminals = host.files_state().terminals().open_terminals().await;
    let candidates: Vec<&WorktreeFacts> = facts
        .iter()
        .filter(|f| !f.entry.main && f.entry.managed && !f.entry.missing)
        .collect();
    if let Some(p) = progress {
        p.add_total(candidates.len());
    }
    let paths = ThreadPaths::resolve(&ctx.threads).await;
    let ownerless_paths: Vec<PathBuf> = candidates
        .iter()
        .filter(|f| {
            paths
                .within(&ctx.threads, &f.entry.path)
                .iter()
                .all(|t| !by_id.contains_key(t.thread_id.as_str()))
        })
        .map(|f| f.entry.path.clone())
        .collect();
    let restorable = if ownerless_paths.is_empty() {
        Some(Default::default())
    } else {
        restorable_folders(host.options().data_dir.clone(), now).await
    };
    let ages = folder_ages(ownerless_paths, now).await;
    // v1 rankWorktrees: newest activity first; a worktree no thread uses ranks by its folder's age.
    let mut ranked: Vec<(PathBuf, i64)> = candidates
        .iter()
        .map(|f| {
            let holders = paths.within(&ctx.threads, &f.entry.path);
            let at = holders
                .iter()
                .filter_map(|t| by_id.get(t.thread_id.as_str()).copied())
                .map(activity_at)
                .max()
                .unwrap_or_else(|| now - ages.get(&f.entry.path).copied().unwrap_or(0));
            (f.entry.path.clone(), at)
        })
        .collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let rank_of: HashMap<PathBuf, usize> = ranked
        .iter()
        .enumerate()
        .map(|(i, (p, _))| (p.clone(), i))
        .collect();
    let snapshot_covers =
        rules.worktree_snapshot_changes && !keep_any_local_files(&rules.worktree_keep_when);
    // Step 1 (lane WC R5): every rule that needs no git, in candidate order. A worktree a rule
    // reaches waits for step 2 with its reason, or with the default-branch check it still needs.
    enum Slot<'a> {
        Done(Box<Decision>),
        Pending(Box<PendingCheck<'a>>),
    }
    let mut slots: Vec<Slot> = Vec::with_capacity(candidates.len());
    for facts in candidates {
        let holders = paths.within(&ctx.threads, &facts.entry.path);
        let owners: Vec<&ThreadCard> = holders
            .iter()
            .filter_map(|t| by_id.get(t.thread_id.as_str()).copied())
            .collect();
        let owner = owners.first().map(|c| (*c).clone());
        let keep = |why: &str| {
            Slot::Done(Box::new(Decision {
                facts: facts.clone(),
                owner: owner.clone(),
                remove: None,
                keep: why.to_string(),
                merged_pr: None,
            }))
        };
        if owners.len() > 1 {
            slots.push(keep(&format!("shared by {} threads", owners.len())));
            continue;
        }
        if owners.iter().any(|c| c.pinned_at.is_some()) {
            slots.push(keep("thread is pinned"));
            continue;
        }
        if holders.iter().any(|t| t.busy) || holders.iter().any(|t| live.contains(&t.thread_id)) {
            slots.push(keep("thread is running or has pending work"));
            continue;
        }
        if facts.holds_project {
            slots.push(keep("contains a project checkout"));
            continue;
        }
        let path = &facts.entry.path;
        if let Some(why) = homes.reason(path).or_else(|| terminals.reason(path)) {
            slots.push(keep(&why));
            continue;
        }
        let rank = rank_of.get(&facts.entry.path).copied();
        // Why it stays when no rule reaches it (or the default-branch check answers no).
        let no_rule = || match (owners.first(), rules.worktree_after_days) {
            (Some(card), Some(d)) => format!(
                "inactive for {} of {d} days",
                (now - activity_at(card)).max(0) / DAY_MS
            ),
            (Some(card), None)
                if rules.worktree_unchanged
                    && card.settled_at.is_none()
                    && card.archived_at.is_none() =>
            {
                "not settled".into()
            }
            _ => "no rule applies".into(),
        };
        let reason: Option<Reason> = match owners.first() {
            // No thread uses it (its thread was deleted, or made by hand): never younger than 1 h.
            None => {
                let age = ages.get(&facts.entry.path).copied().unwrap_or(0);
                if age < HOUR_MS {
                    slots.push(keep("made less than an hour ago and no thread uses it"));
                    continue;
                }
                if rules.worktree_on_delete {
                    Some(Reason::Rule("no thread uses it".into()))
                } else if rules
                    .worktree_keep_recent
                    .is_some_and(|k| rank.is_some_and(|r| r >= k as usize))
                {
                    Some(Reason::Rule(format!(
                        "beyond the most recent {} worktrees",
                        rules.worktree_keep_recent.unwrap_or(0)
                    )))
                } else {
                    None
                }
            }
            Some(card) => {
                let activity = activity_at(card);
                let old = rules
                    .worktree_after_days
                    .is_some_and(|d| activity < now - i64::from(d) * DAY_MS);
                let settled_for = card
                    .settled_at
                    .as_deref()
                    .and_then(ms_of)
                    .map(|s| now - s.max(activity));
                let settled = settled_for.is_some_and(|f| {
                    rules
                        .worktree_settled_after_days
                        .is_some_and(|d| f >= i64::from(d) * DAY_MS)
                });
                let unchanged_applies = rules.worktree_unchanged
                    && (card.settled_at.is_some() || card.archived_at.is_some());
                if old {
                    Some(Reason::Rule(format!(
                        "inactive for {} days",
                        (now - activity) / DAY_MS
                    )))
                } else if settled {
                    Some(Reason::Rule(format!(
                        "settled for {} days",
                        settled_for.unwrap_or(0) / DAY_MS
                    )))
                } else if card.archived_at.is_some() && rules.worktree_on_archive {
                    Some(Reason::Rule("thread was archived".into()))
                } else if let Some(k) = rules.worktree_keep_recent
                    && rank.is_some_and(|r| r >= k as usize)
                {
                    Some(Reason::Rule(format!(
                        "beyond the most recent {k} worktrees"
                    )))
                } else if let Some(pr) = rules
                    .worktree_on_merge
                    .then(|| {
                        let branch = facts.entry.branch.as_deref();
                        host.forge().merged_pr_for_card(card, path, branch)
                    })
                    .flatten()
                {
                    Some(Reason::Merged(
                        pr.number,
                        pr.merged_at.as_deref().and_then(ms_of),
                    ))
                } else if unchanged_applies {
                    // Plain `merge-base --is-ancestor` matches brand-new zero-commit worktrees
                    // branched from origin/<default>, so it belongs strictly to `worktree_unchanged`
                    // (v1 storageCleanup.ts:681-724). Checked in step 2.
                    Some(Reason::Unchanged)
                } else {
                    None
                }
            }
        };
        match reason {
            None => slots.push(keep(&no_rule())),
            Some(reason) => slots.push(Slot::Pending(Box::new(PendingCheck {
                facts,
                owner,
                reason,
                no_rule: no_rule(),
                restorable: owners.is_empty()
                    && restorable.as_ref().is_none_or(|folders| {
                        folders.contains(&super::super::inventory::real(path))
                    }),
            }))),
        }
    }
    if let Some(p) = progress {
        for slot in &slots {
            if matches!(slot, Slot::Done(_)) {
                p.checked(&StorageCleanupOutcome::Kept);
            }
        }
    }
    // Step 2 (R4, R6): what each repository says once, then the checks of each worktree a rule
    // reached, at most two at once (one while the host is under pressure), in candidate order.
    let pending: Vec<&PendingCheck> = slots
        .iter()
        .filter_map(|s| match s {
            Slot::Pending(p) => Some(p.as_ref()),
            Slot::Done(_) => None,
        })
        .collect();
    let repos =
        RepoFacts::read_all_for_repos_root(git, ctx.managed_repos_root.as_deref(), &pending).await;
    let concurrency = if matches!(host.pressure().level, crate::pressure::Level::Ok) {
        2
    } else {
        1
    };
    // Built up front as boxed futures: a stream adapter's closure trips the async-fn Send check.
    type Check<'a> = std::pin::Pin<Box<dyn std::future::Future<Output = Decision> + Send + 'a>>;
    let checks: Vec<Check> = pending
        .into_iter()
        .map(|p| {
            let repo = repos.get(&p.facts.entry.repository);
            let keep_when = &rules.worktree_keep_when;
            let repo_git = goat2_host_worktree::managed_repo::git_for_verified_repos_root(
                git,
                ctx.managed_repos_root.as_deref(),
                &p.facts.entry.repository,
            );
            Box::pin(async move {
                let decision = p.check(&repo_git, repo, keep_when, snapshot_covers).await;
                if let Some(progress) = progress
                    && decision.remove.is_none()
                {
                    progress.checked(&StorageCleanupOutcome::Kept);
                }
                decision
            }) as Check
        })
        .collect();
    let checked: Vec<Decision> = stream::iter(checks).buffered(concurrency).collect().await;
    let mut checked = checked.into_iter();
    slots
        .into_iter()
        .filter_map(|slot| match slot {
            Slot::Done(d) => Some(*d),
            Slot::Pending(_) => checked.next(),
        })
        .collect()
}

/// The folders of deleted threads that can still be restored. None: the receipts could not be read, so any
/// folder may belong to one.
async fn restorable_folders(data_dir: PathBuf, now: i64) -> Option<HashSet<PathBuf>> {
    use goat2_host_ports::thread_actions::{is_receipt_expired, read_delete_receipts};
    let read = tokio::task::spawn_blocking(move || {
        let receipts = read_delete_receipts(&data_dir)
            .inspect_err(|error| tracing::warn!(%error, "delete receipts not read"))
            .ok()?;
        let open = receipts
            .into_iter()
            .filter(|r| r.restored_at.is_none() && !is_receipt_expired(r, now));
        let folders = open.filter_map(|r| r.worktree_path);
        Some(
            folders
                .map(|path| super::super::inventory::real(std::path::Path::new(&path)))
                .collect(),
        )
    });
    read.await.ok().flatten()
}

/// Plans every managed linked worktree of the projects' repositories (v1 `cleanWorktrees`'s
/// decision part): which would be removed now and why, and why the others stay.
/// The scan reads no worktree's status (GOAT 1 #3757 / PR #4032): the rules decide from the
/// threads and folder ages, and only a worktree they reach reads its commits and local changes.
pub async fn plan(
    host: &crate::core::Host,
    rules: &WorktreeCleanupRules,
    now: i64,
) -> Result<Vec<Decision>, String> {
    plan_with(host, rules, now, None).await
}

pub(super) async fn plan_with(
    host: &crate::core::Host,
    rules: &WorktreeCleanupRules,
    now: i64,
    progress: Option<&Progress>,
) -> Result<Vec<Decision>, String> {
    let git = Git::default();
    let ctx = host_context(host).map_err(|e| e.to_string())?;
    let facts = scan_with(&git, &ctx, None, false)
        .await
        .map_err(|e| e.to_string())?;
    Ok(plan_facts(host, &git, &ctx, &facts, rules, now, progress).await)
}
