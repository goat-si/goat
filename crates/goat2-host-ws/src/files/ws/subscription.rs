//! Workspace subscription tracking and watch resolution.

use super::*;

pub(super) async fn run(
    service: Arc<FilesService>,
    sub_id: String,
    mut updates: watch::Receiver<Option<(String, Vec<String>)>>,
    tx: SubTx,
) {
    let (sub, mut changes) = service.hub.subscribe();
    let mut sub = Some(sub);
    // Windows only (watch::PERIODIC_RESYNC): its backend can drop an overflow without telling.
    let mut resync = super::super::watch::PERIODIC_RESYNC
        .map(|every| tokio::time::interval_at(tokio::time::Instant::now() + every, every));
    let mut watching_any = false;
    // The newest folder set, re-resolved after changes above an open folder: a retargeted symbolic link
    // keeps its relative name but now leads elsewhere, and must be watched at its new target.
    let mut current: Option<(String, Vec<String>)> = None;
    // Folders of the newest set that could not be watched yet (not there yet, say a workspace made
    // after the tab opened): resolved again every LOST_RETRY while any remain.
    let mut pending: Vec<String> = Vec::new();
    // The workspace itself was opened through a symbolic link: nothing watched sees the link being
    // pointed elsewhere, so the set is resolved again every LOST_RETRY.
    let mut root_via_link = false;
    // Requested folder name -> the name the watch stores it under (`link/` is `link`), as the last
    // resolve that found it said; every comparison with watched or changed folders goes through it.
    let mut aliases: HashMap<String, String> = HashMap::new();
    let mut retry = tokio::time::interval(super::super::watch::LOST_RETRY);
    retry.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = retry.tick(), if !pending.is_empty() || root_via_link => {
                let (Some((cwd, wanted)), Some(owned)) = (current.clone(), sub.take()) else { continue };
                let svc = service.clone();
                let known = aliases.clone();
                let was_pending = pending.clone();
                let joined = tokio::task::spawn_blocking(move || {
                    reresolve(&svc, owned, &cwd, &wanted, known, &was_pending)
                }).await;
                let Ok((owned, added, still, via_link, known)) = joined else { break };
                aliases = known;
                watching_any = !owned.is_empty();
                sub = Some(owned);
                let failures_changed = still != pending;
                pending = still;
                root_via_link = via_link.unwrap_or(root_via_link);
                if !added.is_empty() || failures_changed {
                    // Still-unwatched folders stay named, so the tab keeps its warning until all are back.
                    tx.send(HostFrame::WorkspaceWatching { sub_id: sub_id.clone(), directories: added, failed: (!pending.is_empty()).then(|| pending.clone()) });
                }
            }
            // Armed only while a folder is watched (Perf-R8): with none there is nothing to reread.
            _ = async { match resync.as_mut() { Some(t) => { t.tick().await; } None => std::future::pending::<()>().await } }, if watching_any => {
                tx.send(HostFrame::WorkspaceChanged { sub_id: sub_id.clone(), directories: Vec::new(), overflow: Some(true) });
            }
            changed = updates.changed() => {
                if changed.is_err() {
                    break;
                }
                // Only the newest set matters; the watch slot retains at most one pending set.
                let Some(update) = updates.borrow_and_update().clone() else {
                    continue;
                };
                // Names already asked for in this workspace: a name new to the set is reported as watched
                // even when its folder's watch already ran under another spelling, so the client reads it.
                let asked_before: Vec<String> = match &current {
                    Some((cwd, wanted)) if *cwd == update.0 => wanted.clone(),
                    _ => Vec::new(),
                };
                // Names not watched before this set (pending): reported as watched once they resolve,
                // like new ones, so the caller rereads them.
                let was_pending = pending.clone();
                current = Some(update.clone());
                let Some(mut owned) = sub.take() else { break };
                let svc = service.clone();
                let joined = tokio::task::spawn_blocking(move || {
                    // A link seen by either read keeps the retry tick: the resolve may have seen the
                    // old target and the check below the gap of a link being replaced.
                    let resolved = svc.resolve_watch_noting_links(&update.0, &update.1);
                    let names = resolved.names;
                    let mut failed = resolved.failed;
                    let (added, refused) = owned.set(resolved.folders);
                    failed.extend(refused.iter().flat_map(|s| requested_names(&names, &update.1, s)));
                    let mut added = added.iter().flat_map(|s| requested_names(&names, &update.1, s)).collect::<Vec<_>>();
                    added.extend(names.keys().filter(|rel| (!asked_before.contains(rel) || was_pending.contains(rel)) && !refused.iter().any(|s| names.get(*rel) == Some(s))).cloned());
                    added.sort();
                    added.dedup();
                    failed.sort();
                    failed.dedup();
                    // A name is either watched or failed in one frame, never both.
                    added.retain(|rel| !failed.contains(rel));
                    // Filesystem calls stay off the async workers (a slow mount must not hold one).
                    let via_link = resolved.linked || through_link(&update.0, &update.1).unwrap_or(false);
                    (owned, added, failed, via_link, names)
                }).await;
                let Ok((owned, added, failed, via_link, names)) = joined else { break };
                aliases = names;
                root_via_link = via_link;
                watching_any = !owned.is_empty();
                pending = current.as_ref().map(|(_, wanted)| {
                    let have = owned.folders();
                    // A name that failed to resolve stays pending even if another spelling of it then
                    // installed the watch: the retry tick resolves it and clears the warning it was sent.
                    wanted.iter().filter(|rel| failed.contains(*rel) || !have.contains_key(stored_name(&aliases, rel))).cloned().collect()
                }).unwrap_or_default();
                pending.sort();
                sub = Some(owned);
                tx.send(HostFrame::WorkspaceWatching {
                    sub_id: sub_id.clone(),
                    directories: added,
                    failed: (!failed.is_empty()).then_some(failed),
                });
            }
            change = changes.recv() => {
                let Some(change) = change else { break };
                tokio::time::sleep(COALESCE).await;
                let mut overflow = change == Change::Overflow;
                let mut dirs = std::collections::BTreeSet::new();
                let mut missing = std::collections::BTreeSet::new();
                let mut take = |c: Change| match c {
                    Change::Overflow => overflow = true,
                    Change::Dirs(d) => dirs.extend(d),
                    Change::Missing(d) => missing.extend(d),
                };
                take(change);
                while let Ok(more) = changes.try_recv() { take(more); }
                // A watched folder gone and not watchable again: report it as not watched, and let the
                // retry tick look for it, so the tab never shows a stale listing without a warning.
                if !missing.is_empty() {
                    let before = pending.clone();
                    let wanted: &[String] = current.as_ref().map_or(&[], |(_, wanted)| wanted.as_slice());
                    let missing: Vec<String> = missing.iter().flat_map(|s| requested_names(&aliases, wanted, s)).collect();
                    pending.extend(missing.into_iter().filter(|rel| !before.contains(rel)));
                    pending.sort();
                    pending.dedup();
                    if pending != before {
                        tx.send(HostFrame::WorkspaceWatching { sub_id: sub_id.clone(), directories: Vec::new(), failed: Some(pending.clone()) });
                    }
                    if dirs.is_empty() && !overflow {
                        continue;
                    }
                }
                let below_a_change = current.as_ref().is_some_and(|(_, wanted)| {
                    wanted.iter().map(|rel| stored_name(&aliases, rel)).any(|rel| overflow || dirs.iter().any(|d| rel != d && (d.is_empty() || rel.starts_with(&format!("{d}/")))))
                        // A folder reported missing is named again: watched once more, so clear it.
                        || pending.iter().any(|p| dirs.contains(stored_name(&aliases, p)))
                });
                tx.send(HostFrame::WorkspaceChanged {
                    sub_id: sub_id.clone(),
                    directories: if overflow {
                        Vec::new()
                    } else {
                        // Named as the client asked for them (`link/` stays `link/`).
                        let wanted: &[String] = current.as_ref().map_or(&[], |(_, wanted)| wanted.as_slice());
                        let mut named: Vec<String> = dirs.iter().flat_map(|d| requested_names(&aliases, wanted, d)).collect();
                        named.sort();
                        named.dedup();
                        named
                    },
                    overflow: overflow.then_some(true),
                });
                if below_a_change && let (Some((cwd, wanted)), Some(owned)) = (current.clone(), sub.take()) {
                    let svc = service.clone();
                    let known = aliases.clone();
                    let was_pending = pending.clone();
                    let joined = tokio::task::spawn_blocking(move || {
                        reresolve(&svc, owned, &cwd, &wanted, known, &was_pending)
                    }).await;
                    let Ok((owned, added, still, via_link, known)) = joined else { break };
                    aliases = known;
                    let failures_changed = still != pending;
                    pending = still;
                    root_via_link = via_link.unwrap_or(root_via_link);
                    watching_any = !owned.is_empty();
                    sub = Some(owned);
                    if !added.is_empty() || failures_changed {
                        tx.send(HostFrame::WorkspaceWatching { sub_id: sub_id.clone(), directories: added, failed: (!pending.is_empty()).then(|| pending.clone()) });
                    }
                }
            }
        }
    }
}

/// Whether the workspace or any wanted folder is reached through a symbolic link anywhere on its path
/// (its real path differs from its plain one), including links inside folders the tree has not opened,
/// whose retargeting no watch can see; `None` while the workspace cannot be resolved (the caller then
/// keeps what it knew, so a link removed for a moment is still followed).
/// A wanted folder that does not resolve right now counts as linked: it may be a link caught between
/// its removal and its re-creation (`ln -sf` unlinks first), and answering "no link" then would stop
/// the retry tick for good while the folder is still watched at its old target.
pub(super) fn through_link(cwd: &str, wanted: &[String]) -> Option<bool> {
    let root = super::super::paths::normalize_root(cwd).ok()?;
    if std::fs::canonicalize(&root).ok()? != root {
        return Some(true);
    }
    Some(wanted.iter().filter(|rel| !rel.is_empty()).any(|rel| {
        super::super::paths::resolve_within_root(&root, rel).is_some_and(|(plain, _)| {
            !std::fs::canonicalize(&plain).is_ok_and(|real| real == plain)
        })
    }))
}

/// What [reresolve] returns: the subscription, the folders newly watched, the folders still not
/// watched, whether a link was seen (`None`: cannot tell), and the updated name aliases.
type Reresolved = (
    super::super::WatchSub,
    Vec<String>,
    Vec<String>,
    Option<bool>,
    HashMap<String, String>,
);

/// The name the watch stores a requested folder under, as the last resolve that found it said.
fn stored_name<'a>(aliases: &'a HashMap<String, String>, requested: &'a str) -> &'a str {
    aliases.get(requested).map_or(requested, String::as_str)
}

/// Every requested name of a stored folder name (the names the client knows: `link/` and
/// `../ws/link` may share one watch); none for a folder the current set no longer asks for (an event
/// queued before the set changed), so the client never hears of a folder it did not ask for.
fn requested_names(
    aliases: &HashMap<String, String>,
    wanted: &[String],
    stored: &str,
) -> Vec<String> {
    wanted
        .iter()
        .filter(|rel| stored_name(aliases, rel) == stored)
        .cloned()
        .collect()
}

/// Resolves `wanted` again after a change or on the retry tick. Folders that resolve take their (maybe
/// new) target; folders that no longer resolve are dropped and come back as still-unwatched, so the
/// tab warns and the retry tick keeps trying until they resolve. Returns the subscription, the folders
/// newly watched, the folders still not watched, and `root_is_link`.
fn reresolve(
    service: &FilesService,
    mut owned: super::super::WatchSub,
    cwd: &str,
    wanted: &[String],
    mut aliases: HashMap<String, String>,
    was_pending: &[String],
) -> Reresolved {
    let resolved = service.resolve_watch_noting_links(cwd, wanted);
    let mut next = owned.folders();
    for rel in &resolved.failed {
        next.remove(stored_name(&aliases, rel));
    }
    aliases.extend(resolved.names);
    next.extend(resolved.folders);
    let (added, _) = owned.set(next);
    let mut added: Vec<String> = added
        .iter()
        .flat_map(|s| requested_names(&aliases, wanted, s))
        .collect();
    let have = owned.folders();
    let mut still: Vec<String> = wanted
        .iter()
        .filter(|rel| {
            resolved.failed.contains(*rel) || !have.contains_key(stored_name(&aliases, rel))
        })
        .cloned()
        .collect();
    still.sort();
    // A name that was not watched and now is gets reported as watched (so the caller reads it), even
    // when its folder's watch was already running under another spelling.
    added.extend(
        was_pending
            .iter()
            .filter(|rel| wanted.contains(*rel) && !still.contains(*rel))
            .cloned(),
    );
    added.sort();
    added.dedup();
    // A name is either watched or still failing in one frame, never both.
    added.retain(|rel| !still.contains(rel));
    // A link seen by either read keeps the retry tick (see the update branch in `run`).
    let via_link = if resolved.linked {
        Some(true)
    } else {
        through_link(cwd, wanted)
    };
    (owned, added, still, via_link, aliases)
}
