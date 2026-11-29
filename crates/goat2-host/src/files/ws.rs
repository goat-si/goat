//! WebSocket glue for `workspace_list_entries` and `subscribe_workspace` (lane P3-F).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{ClientFrame, CommandValue, HostFrame, limits};
use serde_json::Value;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::{Change, FilesService};
use crate::api::{Reason, WsHost, command_error};

pub(crate) type Tx = mpsc::UnboundedSender<Value>;

/// Changes inside this window reach the client as one `workspace_changed` (GOAT 2 value: a
/// checkout or build touches many folders at once).
const COALESCE: Duration = Duration::from_millis(100);

/// Per-connection workspace subscriptions: `subId` -> the running subscription's update queue.
#[derive(Default)]
pub(crate) struct Conn {
    subs: HashMap<String, mpsc::UnboundedSender<(String, Vec<String>)>>,
}

fn send(tx: &Tx, frame: HostFrame) {
    if let Ok(value) = serde_json::to_value(frame) {
        let _ = tx.send(value);
    }
}

/// Handles a workspace frame; any other frame comes back untouched.
pub(crate) fn handle(
    frame: ClientFrame,
    host: &Arc<dyn WsHost>,
    tx: &Tx,
    conn: &mut Conn,
    spawn_sub: &mut dyn FnMut(String, JoinHandle<()>),
) -> Option<ClientFrame> {
    match frame {
        ClientFrame::WorkspaceListEntries {
            req_id,
            cwd,
            directory_path,
            ..
        } => {
            let (service, tx) = (host.files(), tx.clone());
            tokio::spawn(async move {
                let listed =
                    tokio::task::spawn_blocking(move || service.list(&cwd, &directory_path)).await;
                send(
                    &tx,
                    match listed {
                        Ok(Ok(listing)) => HostFrame::command_ok(
                            req_id,
                            CommandValue {
                                workspace_listing: Some(listing),
                                ..Default::default()
                            },
                        ),
                        Ok(Err(e)) => HostFrame::command_err(req_id, e.to_command_error()),
                        Err(e) => HostFrame::command_err(
                            req_id,
                            command_error(Reason::Internal, e.to_string()),
                        ),
                    },
                );
            });
            None
        }
        ClientFrame::SubscribeWorkspace {
            sub_id,
            cwd,
            directories,
        } => {
            if directories.len() > limits::WORKSPACE_WATCH_DIRS_MAX {
                send(
                    tx,
                    HostFrame::Error {
                        sub_id: Some(sub_id),
                        req_id: None,
                        code: "bad_frame".into(),
                        message: format!(
                            "a Files tab may watch at most {} folders",
                            limits::WORKSPACE_WATCH_DIRS_MAX
                        ),
                    },
                );
                return None;
            }
            let update = (cwd, directories);
            let update = match conn.subs.get(&sub_id) {
                Some(running) => match running.send(update) {
                    Ok(()) => return None,
                    Err(mpsc::error::SendError(update)) => update,
                },
                None => update,
            };
            let (updates_tx, updates_rx) = mpsc::unbounded_channel();
            let _ = updates_tx.send(update);
            conn.subs.insert(sub_id.clone(), updates_tx);
            let handle = tokio::spawn(run(host.files(), sub_id.clone(), updates_rx, tx.clone()));
            spawn_sub(sub_id, handle);
            None
        }
        ClientFrame::Unsubscribe { sub_id } => {
            // The connection aborts the task; forget its queue so a reused subId starts a new one.
            conn.subs.remove(&sub_id);
            Some(ClientFrame::Unsubscribe { sub_id })
        }
        other => Some(other),
    }
}

async fn run(
    service: Arc<FilesService>,
    sub_id: String,
    mut updates: mpsc::UnboundedReceiver<(String, Vec<String>)>,
    tx: Tx,
) {
    let (sub, mut changes) = service.hub.subscribe();
    let mut sub = Some(sub);
    // Windows only (watch::PERIODIC_RESYNC): its backend can drop an overflow without telling.
    let mut resync = super::watch::PERIODIC_RESYNC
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
    let mut retry = tokio::time::interval(super::watch::LOST_RETRY);
    retry.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = retry.tick(), if !pending.is_empty() || root_via_link => {
                let (Some((cwd, wanted)), Some(owned)) = (current.clone(), sub.take()) else { continue };
                let svc = service.clone();
                let joined = tokio::task::spawn_blocking(move || {
                    reresolve(&svc, owned, &cwd, &wanted)
                }).await;
                let Ok((owned, added, still, via_link)) = joined else { break };
                watching_any = !owned.is_empty();
                sub = Some(owned);
                let failures_changed = still != pending;
                pending = still;
                root_via_link = via_link.unwrap_or(root_via_link);
                if !added.is_empty() || failures_changed {
                    // Still-unwatched folders stay named, so the tab keeps its warning until all are back.
                    send(&tx, HostFrame::WorkspaceWatching { sub_id: sub_id.clone(), directories: added, failed: (!pending.is_empty()).then(|| pending.clone()) });
                }
            }
            _ = async { match resync.as_mut() { Some(t) => { t.tick().await; } None => std::future::pending::<()>().await } } => {
                if watching_any {
                    send(&tx, HostFrame::WorkspaceChanged { sub_id: sub_id.clone(), directories: Vec::new(), overflow: Some(true) });
                }
            }
            update = updates.recv() => {
                let Some(mut update) = update else { break };
                // Only the newest set matters.
                while let Ok(newer) = updates.try_recv() { update = newer; }
                current = Some(update.clone());
                root_via_link = through_link(&update.0, &update.1).unwrap_or(false);
                let Some(mut owned) = sub.take() else { break };
                let svc = service.clone();
                let joined = tokio::task::spawn_blocking(move || {
                    let (wanted, mut failed) = svc.resolve_watch(&update.0, &update.1);
                    let (added, refused) = owned.set(wanted);
                    failed.extend(refused);
                    failed.sort();
                    (owned, added, failed)
                }).await;
                let Ok((owned, added, failed)) = joined else { break };
                watching_any = !owned.is_empty();
                pending = current.as_ref().map(|(_, wanted)| {
                    let have = owned.folders();
                    wanted.iter().filter(|rel| !have.contains_key(*rel)).cloned().collect()
                }).unwrap_or_default();
                sub = Some(owned);
                send(&tx, HostFrame::WorkspaceWatching {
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
                    pending.extend(missing.iter().filter(|rel| !before.contains(*rel)).cloned());
                    pending.sort();
                    if pending != before {
                        send(&tx, HostFrame::WorkspaceWatching { sub_id: sub_id.clone(), directories: Vec::new(), failed: Some(pending.clone()) });
                    }
                    if dirs.is_empty() && !overflow {
                        continue;
                    }
                }
                let below_a_change = current.as_ref().is_some_and(|(_, wanted)| {
                    wanted.iter().any(|rel| overflow || dirs.iter().any(|d| rel != d && (d.is_empty() || rel.starts_with(&format!("{d}/")))))
                        // A folder reported missing is named again: watched once more, so clear it.
                        || dirs.iter().any(|d| pending.contains(d))
                });
                send(&tx, HostFrame::WorkspaceChanged {
                    sub_id: sub_id.clone(),
                    directories: if overflow { Vec::new() } else { dirs.iter().cloned().collect() },
                    overflow: overflow.then_some(true),
                });
                if below_a_change && let (Some((cwd, wanted)), Some(owned)) = (current.clone(), sub.take()) {
                    let svc = service.clone();
                    let joined = tokio::task::spawn_blocking(move || {
                        reresolve(&svc, owned, &cwd, &wanted)
                    }).await;
                    let Ok((owned, added, still, via_link)) = joined else { break };
                    let failures_changed = still != pending;
                    pending = still;
                    root_via_link = via_link.unwrap_or(root_via_link);
                    watching_any = !owned.is_empty();
                    sub = Some(owned);
                    if !added.is_empty() || failures_changed {
                        send(&tx, HostFrame::WorkspaceWatching { sub_id: sub_id.clone(), directories: added, failed: (!pending.is_empty()).then(|| pending.clone()) });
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
fn through_link(cwd: &str, wanted: &[String]) -> Option<bool> {
    let root = super::paths::normalize_root(cwd).ok()?;
    if std::fs::canonicalize(&root).ok()? != root {
        return Some(true);
    }
    Some(wanted.iter().filter(|rel| !rel.is_empty()).any(|rel| {
        super::paths::resolve_within_root(&root, rel)
            .is_some_and(|(plain, _)| std::fs::canonicalize(&plain).is_ok_and(|real| real != plain))
    }))
}

/// Resolves `wanted` again after a change or on the retry tick. Folders that resolve take their (maybe
/// new) target; folders that no longer resolve are dropped and come back as still-unwatched, so the
/// tab warns and the retry tick keeps trying until they resolve. Returns the subscription, the folders
/// newly watched, the folders still not watched, and `root_is_link`.
fn reresolve(
    service: &FilesService,
    mut owned: super::WatchSub,
    cwd: &str,
    wanted: &[String],
) -> (super::WatchSub, Vec<String>, Vec<String>, Option<bool>) {
    let (resolved, gone) = service.resolve_watch(cwd, wanted);
    let mut next = owned.folders();
    for rel in &gone {
        next.remove(rel);
    }
    next.extend(resolved);
    let (added, _) = owned.set(next);
    let have = owned.folders();
    let mut still: Vec<String> = wanted
        .iter()
        .filter(|rel| !have.contains_key(*rel))
        .cloned()
        .collect();
    still.sort();
    (owned, added, still, through_link(cwd, wanted))
}
