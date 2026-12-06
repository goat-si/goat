//! WebSocket glue for `workspace_list_entries` and `subscribe_workspace` (lane P3-F).

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use goat2_contracts::{ClientFrame, CommandError, CommandValue, HostFrame, ThreadId, limits};
use serde_json::Value;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

use super::{Change, FilesService};
use crate::api::{Reason, WsHost, command_error};

pub(crate) type Tx = mpsc::UnboundedSender<crate::ws::Tagged>;

/// Changes inside this window reach the client as one `workspace_changed` (GOAT 2 value: a
/// checkout or build touches many folders at once).
const COALESCE: Duration = Duration::from_millis(100);

/// A running workspace subscription's bounded latest-only folder-set slot (O(1) memory).
type Updates = watch::Sender<Option<(String, Vec<String>)>>;

/// Per-connection workspace subscriptions: `subId` -> the running subscription's update queue.
#[derive(Default)]
pub(crate) struct Conn {
    subs: HashMap<String, (Updates, Arc<AtomicBool>)>,
}

/// A workspace subscription's sender: every frame carries the subscription ([crate::ws::Sub]),
/// and nothing is sent once it was replaced or unsubscribed.
struct SubTx {
    tx: Tx,
    live: Arc<AtomicBool>,
}

impl SubTx {
    fn send(&self, frame: HostFrame) {
        if !self.live.load(Ordering::SeqCst) {
            return;
        }
        if let Ok(value) = serde_json::to_value(frame) {
            let _ = self.tx.send((value, Some(self.live.clone())));
        }
    }
}

fn send(tx: &Tx, frame: HostFrame) {
    if let Ok(value) = serde_json::to_value(frame) {
        let _ = tx.send((value, None));
    }
}

/// Enforces fail-closed thread worktree resolution (commit 6f7dd55) for thread-scoped workspace
/// reads so a preparing, failed, or missing worktree thread never reads or mints assets from the
/// project's main checkout. Blocking: run inside `spawn_blocking`.
fn check_thread_read_cwd(
    host: &dyn WsHost,
    thread_id: Option<&ThreadId>,
    cwd: &str,
) -> Result<(), Box<CommandError>> {
    let Some(tid) = thread_id else {
        return Ok(());
    };
    let Some(card) = host.store().card(tid) else {
        return Err(Box::new(command_error(
            Reason::ThreadNotFound,
            "This thread is not on this machine (it may run on another one); open it there to use files, terminal and Git",
        )));
    };
    let resolved = crate::worktree::wiring::resolve_existing_thread_cwd(&card)
        .map_err(|err| Box::new(command_error(Reason::NotAvailable, err.to_string())))?;
    let is_worktree = card.workspace.as_ref().is_some_and(|w| {
        w.mode == goat2_contracts::ThreadEnvMode::Worktree
            || w.worktree_path
                .as_deref()
                .is_some_and(|p| !p.trim().is_empty())
    });
    if is_worktree && !super::file_io::known_workspace(cwd, &[std::path::PathBuf::from(&resolved)])
    {
        return Err(Box::new(command_error(
            Reason::NotAllowed,
            "cwd does not belong to the specified thread",
        )));
    }
    Ok(())
}

/// Handles a workspace frame; any other frame comes back untouched.
pub(crate) fn handle(
    frame: ClientFrame,
    host: &Arc<dyn WsHost>,
    tx: &Tx,
    conn: &mut Conn,
    spawn_sub: &mut dyn FnMut(String, JoinHandle<()>, Option<Arc<AtomicBool>>),
) -> Option<ClientFrame> {
    // A file read or asset URL reserves its clientRequestId with its arguments (lane C, as
    // handoff_take_over) before it runs: the same key with other arguments, or another command's,
    // is a conflict; an identical repeat reads afresh.
    let reservation = match &frame {
        ClientFrame::WorkspaceReadFile {
            client_request_id, ..
        }
        | ClientFrame::WorkspaceAssetUrl {
            client_request_id, ..
        }
        | ClientFrame::WorkspaceGitStatus {
            client_request_id, ..
        }
        | ClientFrame::WorkspaceSearchEntries {
            client_request_id, ..
        }
        | ClientFrame::WorkspaceSearchContents {
            client_request_id, ..
        }
        | ClientFrame::BrowseDirectory {
            client_request_id, ..
        } => {
            let mut args = serde_json::to_value(&frame).unwrap_or(Value::Null);
            if let Some(obj) = args.as_object_mut() {
                obj.remove("reqId");
            }
            Some((client_request_id.clone(), args))
        }
        _ => None,
    };
    match frame {
        ClientFrame::WorkspaceListEntries {
            req_id,
            cwd,
            directory_path,
            thread_id,
            ..
        } => {
            let (service, internal, tx, host) = (
                host.files(),
                host.files_internal_dir(),
                tx.clone(),
                host.clone(),
            );
            tokio::spawn(async move {
                let listed = tokio::task::spawn_blocking(move || {
                    check_thread_read_cwd(host.as_ref(), thread_id.as_ref(), &cwd)?;
                    service
                        .list_excluding(&cwd, &directory_path, internal.as_deref())
                        .map_err(|e| Box::new(e.to_command_error()))
                })
                .await;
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
                        Ok(Err(e)) => HostFrame::command_err(req_id, *e),
                        Err(e) => HostFrame::command_err(
                            req_id,
                            command_error(Reason::Internal, e.to_string()),
                        ),
                    },
                );
            });
            None
        }
        // A read (lane P3-F): served here, outside the command path, so nothing is cached or
        // replayed for a reused clientRequestId and every frame reads the file afresh.
        ClientFrame::WorkspaceReadFile {
            req_id,
            cwd,
            relative_path,
            allow_missing,
            range,
            thread_id,
            ..
        } => {
            let (internal, tx, host) = (host.files_internal_dir(), tx.clone(), host.clone());
            tokio::spawn(async move {
                if let Some((key, args)) = reservation
                    && let Err(e) = host.reserve_read(&key, args).await
                {
                    send(&tx, HostFrame::command_err(req_id, e));
                    return;
                }
                let Some(budget) = super::file_io::read_budget(&req_id) else {
                    send(
                        &tx,
                        HostFrame::command_err(
                            req_id,
                            command_error(
                                Reason::PayloadTooLarge,
                                "the request id leaves no room for the file",
                            ),
                        ),
                    );
                    return;
                };
                let read = tokio::task::spawn_blocking(move || {
                    check_thread_read_cwd(host.as_ref(), thread_id.as_ref(), cwd.as_str())?;
                    super::file_io::read(
                        cwd.as_str(),
                        &relative_path,
                        allow_missing.unwrap_or(false),
                        range,
                        internal.as_deref(),
                        budget,
                    )
                    .map_err(|failure| Box::new(failure.to_command_error()))
                })
                .await;
                send(
                    &tx,
                    match read {
                        Ok(Ok(file)) => HostFrame::command_ok(
                            req_id,
                            CommandValue {
                                workspace_file: Some(file),
                                ..Default::default()
                            },
                        ),
                        Ok(Err(e)) => HostFrame::command_err(req_id, *e),
                        Err(_) => HostFrame::command_err(
                            req_id,
                            command_error(Reason::Internal, "the file read did not finish"),
                        ),
                    },
                );
            });
            None
        }
        // A URL for a workspace file from the host's asset service (P3-R; v1 FilePreviewPanel.tsx:1015
        // assetEnvironment.createUrl): the file is resolved with the viewer's read rules first, so a
        // refusal carries its v1 ProjectFileFailure tag, then minted. Like a read, never replayed.
        ClientFrame::WorkspaceAssetUrl {
            req_id,
            cwd,
            relative_path,
            thread_id,
            ..
        } => {
            let (tx, host) = (tx.clone(), host.clone());
            tokio::spawn(async move {
                if let Some((key, args)) = reservation
                    && let Err(e) = host.reserve_read(&key, args).await
                {
                    send(&tx, HostFrame::command_err(req_id, e));
                    return;
                }
                let Some(assets) = host.assets() else {
                    send(
                        &tx,
                        HostFrame::command_err(
                            req_id,
                            command_error(
                                Reason::NotAvailable,
                                "workspace asset URLs are not available on this host",
                            ),
                        ),
                    );
                    return;
                };
                let internal = host.files_internal_dir();
                let minted = tokio::task::spawn_blocking(move || {
                    check_thread_read_cwd(host.as_ref(), thread_id.as_ref(), cwd.as_str())?;
                    if crate::assets::is_absolute_media_path(&relative_path) {
                        let tid = thread_id.ok_or_else(|| {
                            Box::new(
                                super::file_io::FileFailure::WorkspacePathOutsideRoot
                                    .to_command_error(),
                            )
                        })?;
                        return assets
                            .mint_thread_media_file(&tid, &relative_path)
                            .map_err(|_| {
                                Box::new(
                                    super::file_io::FileFailure::WorkspacePathOutsideRoot
                                        .to_command_error(),
                                )
                            });
                    }
                    // Resolved here for the v1 reason a refusal carries; mint resolves again with the
                    // same rules but keeps only "outside", so both checks stay.
                    super::file_io::resolve_asset_file(
                        cwd.as_str(),
                        &relative_path,
                        internal.as_deref(),
                    )
                    .map_err(|failure| Box::new(failure.to_command_error()))?;
                    assets
                        .mint(crate::assets::AssetSource::WorkspaceFile {
                            cwd: cwd.as_str().to_owned(),
                            relative_path,
                        })
                        .map_err(|_| {
                            Box::new(
                                super::file_io::FileFailure::OperationFailed.to_command_error(),
                            )
                        })
                })
                .await;
                send(
                    &tx,
                    match minted {
                        Ok(Ok(url)) => HostFrame::command_ok(
                            req_id,
                            CommandValue {
                                asset_url: Some(url),
                                ..Default::default()
                            },
                        ),
                        Ok(Err(e)) => HostFrame::command_err(req_id, *e),
                        Err(_) => HostFrame::command_err(
                            req_id,
                            command_error(Reason::Internal, "the asset URL did not finish"),
                        ),
                    },
                );
            });
            None
        }
        // The tree's git colours (lane P3-F): a read, reserved like workspace_read_file and asked
        // of git afresh every time, on a blocking thread (git may take a while in a big repository).
        ClientFrame::WorkspaceGitStatus { req_id, cwd, .. } => {
            let (service, tx, host) = (host.files(), tx.clone(), host.clone());
            tokio::spawn(async move {
                if let Some((key, args)) = reservation
                    && let Err(e) = host.reserve_read(&key, args).await
                {
                    send(&tx, HostFrame::command_err(req_id, e));
                    return;
                }
                let status =
                    tokio::task::spawn_blocking(move || service.git_status(cwd.as_str())).await;
                send(
                    &tx,
                    match status {
                        Ok(Ok(list)) => HostFrame::command_ok(
                            req_id,
                            CommandValue {
                                workspace_git_status: Some(list),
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
        // Workspace search (lane P3-F; v1 projects.searchEntries / searchContents): reads, reserved
        // like workspace_read_file and answered afresh, on a blocking thread. The host's data folder
        // is left out as for MCP workspace.search. Names come from the workspace's kept index.
        ClientFrame::WorkspaceSearchEntries {
            req_id,
            input,
            thread_id,
            ..
        } => {
            let (service, internal, tx, host) = (
                host.files(),
                host.files_internal_dir(),
                tx.clone(),
                host.clone(),
            );
            tokio::spawn(async move {
                if let Some((key, args)) = reservation
                    && let Err(e) = host.reserve_read(&key, args).await
                {
                    send(&tx, HostFrame::command_err(req_id, e));
                    return;
                }
                let found = tokio::task::spawn_blocking(move || {
                    check_thread_read_cwd(host.as_ref(), thread_id.as_ref(), input.cwd.as_str())?;
                    service
                        .search_entries_indexed(&input, internal.as_deref())
                        .map_err(|failure| Box::new(failure.to_command_error()))
                })
                .await;
                send(
                    &tx,
                    match found {
                        Ok(Ok(result)) => HostFrame::command_ok(
                            req_id,
                            CommandValue {
                                workspace_search_entries: Some(result),
                                ..Default::default()
                            },
                        ),
                        Ok(Err(e)) => HostFrame::command_err(req_id, *e),
                        Err(e) => HostFrame::command_err(
                            req_id,
                            command_error(Reason::Internal, e.to_string()),
                        ),
                    },
                );
            });
            None
        }
        ClientFrame::WorkspaceSearchContents {
            req_id,
            input,
            thread_id,
            ..
        } => {
            let (service, internal, tx, host) = (
                host.files(),
                host.files_internal_dir(),
                tx.clone(),
                host.clone(),
            );
            tokio::spawn(async move {
                if let Some((key, args)) = reservation
                    && let Err(e) = host.reserve_read(&key, args).await
                {
                    send(&tx, HostFrame::command_err(req_id, e));
                    return;
                }
                let found = tokio::task::spawn_blocking(move || {
                    check_thread_read_cwd(host.as_ref(), thread_id.as_ref(), input.cwd.as_str())?;
                    service
                        .search_contents_excluding(&input, internal.as_deref())
                        .map_err(|failure| Box::new(failure.to_command_error()))
                })
                .await;
                send(
                    &tx,
                    match found {
                        Ok(Ok(result)) => HostFrame::command_ok(
                            req_id,
                            CommandValue {
                                workspace_search_contents: Some(result),
                                ..Default::default()
                            },
                        ),
                        Ok(Err(e)) => HostFrame::command_err(req_id, *e),
                        Err(e) => HostFrame::command_err(
                            req_id,
                            command_error(Reason::Internal, e.to_string()),
                        ),
                    },
                );
            });
            None
        }
        // C5-23 browse_directory (P5-U's Add project; v1 filesystem.browse): a read, reserved like
        // workspace_read_file and answered afresh, on a blocking thread (a slow share or symlink).
        ClientFrame::BrowseDirectory {
            req_id,
            partial_path,
            cwd,
            ..
        } => {
            let (tx, host) = (tx.clone(), host.clone());
            tokio::spawn(async move {
                if let Some((key, args)) = reservation
                    && let Err(e) = host.reserve_read(&key, args).await
                {
                    send(&tx, HostFrame::command_err(req_id, e));
                    return;
                }
                let browsed = tokio::task::spawn_blocking(move || {
                    super::browse::browse(&partial_path, cwd.as_deref())
                })
                .await;
                send(
                    &tx,
                    match browsed {
                        Ok(Ok(listing)) => HostFrame::command_ok(
                            req_id,
                            CommandValue {
                                directory_browse: Some(listing),
                                ..Default::default()
                            },
                        ),
                        Ok(Err(e)) => HostFrame::command_err(req_id, e.to_command_error()),
                        Err(_) => HostFrame::command_err(
                            req_id,
                            command_error(Reason::Internal, "browsing did not finish"),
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
            ..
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
            // The running subscription takes the new folder set, unless the subId now names
            // another subscription (its flag was cleared when that one replaced it). A new set does
            // not end the subscription: its queued frames stay live, since the task confirms only
            // folders new to the set and the client is still owed the earlier confirmations.
            let update = match conn
                .subs
                .get(&sub_id)
                .filter(|(_, live)| live.load(Ordering::SeqCst))
            {
                Some((running, _)) => match running.send(Some(update)) {
                    Ok(()) => return None,
                    Err(watch::error::SendError(Some(update))) => update,
                    Err(watch::error::SendError(None)) => unreachable!(),
                },
                None => update,
            };
            let (updates_tx, updates_rx) = watch::channel(None);
            let _ = updates_tx.send(Some(update));
            let live = Arc::new(AtomicBool::new(true));
            conn.subs.insert(sub_id.clone(), (updates_tx, live.clone()));
            let out = SubTx {
                tx: tx.clone(),
                live: live.clone(),
            };
            let handle = tokio::spawn(run(host.files(), sub_id.clone(), updates_rx, out));
            spawn_sub(sub_id, handle, Some(live));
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
    mut updates: watch::Receiver<Option<(String, Vec<String>)>>,
    tx: SubTx,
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
    // Requested folder name -> the name the watch stores it under (`link/` is `link`), as the last
    // resolve that found it said; every comparison with watched or changed folders goes through it.
    let mut aliases: HashMap<String, String> = HashMap::new();
    let mut retry = tokio::time::interval(super::watch::LOST_RETRY);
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
            _ = async { match resync.as_mut() { Some(t) => { t.tick().await; } None => std::future::pending::<()>().await } } => {
                if watching_any {
                    tx.send(HostFrame::WorkspaceChanged { sub_id: sub_id.clone(), directories: Vec::new(), overflow: Some(true) });
                }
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
fn through_link(cwd: &str, wanted: &[String]) -> Option<bool> {
    let root = super::paths::normalize_root(cwd).ok()?;
    if std::fs::canonicalize(&root).ok()? != root {
        return Some(true);
    }
    Some(wanted.iter().filter(|rel| !rel.is_empty()).any(|rel| {
        super::paths::resolve_within_root(&root, rel).is_some_and(|(plain, _)| {
            !std::fs::canonicalize(&plain).is_ok_and(|real| real == plain)
        })
    }))
}

#[cfg(all(test, unix))]
mod tests {
    /// Final review on 85722d4: the retry tick resolved "link" (still at its old target), then a link
    /// in an unopened folder on its path was replaced; caught in between, the link check said "no link"
    /// and the tick stopped, leaving the folder watched at the old target with no warning.
    #[test]
    fn a_wanted_folder_missing_for_a_moment_keeps_the_retry_tick() {
        let work = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(work.path()).unwrap();
        std::fs::create_dir_all(root.join("plain")).unwrap();
        let cwd = root.to_str().unwrap();
        let wanted = |rels: &[&str]| rels.iter().map(|r| (*r).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            super::through_link(cwd, &wanted(&["", "plain"])),
            Some(false)
        );
        assert_eq!(super::through_link(cwd, &wanted(&["", "link"])), Some(true));
        std::os::unix::fs::symlink(root.join("plain"), root.join("link")).unwrap();
        assert_eq!(super::through_link(cwd, &wanted(&["", "link"])), Some(true));
    }

    /// Reviews on 020b81a and 4535504: the resolve that chose the folders tells by itself whether one
    /// came through a link (the workspace's own path included), so a link removed right after it still
    /// counts; no second filesystem read can lose that.
    #[test]
    fn the_resolve_itself_notes_links_even_once_they_are_gone() {
        let work = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(work.path()).unwrap();
        std::fs::create_dir_all(base.join("ws/plain")).unwrap();
        std::os::unix::fs::symlink(base.join("ws/plain"), base.join("ws/link")).unwrap();
        std::os::unix::fs::symlink(base.join("ws"), base.join("rootlink")).unwrap();
        let svc = super::FilesService::new(crate::files::watch::NotifyBackend::factory());
        let rels = |r: &[&str]| r.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let ws = base.join("ws");
        let ws = ws.to_str().unwrap();
        assert!(
            !svc.resolve_watch_noting_links(ws, &rels(&["", "plain"]))
                .linked
        );
        assert!(
            svc.resolve_watch_noting_links(ws, &rels(&["", "link"]))
                .linked
        );
        let via_root = base.join("rootlink");
        let resolved = svc.resolve_watch_noting_links(via_root.to_str().unwrap(), &rels(&[""]));
        assert!(resolved.linked);
        assert_eq!(resolved.folders[""], base.join("ws"));
        // Reviews on 1125d60 and 01a614c: each requested name maps to the name the watch stores, as the
        // resolver itself accepts it (a trailing slash, a detour out of the workspace and back).
        let detour = "../ws/link".to_owned();
        let resolved = svc.resolve_watch_noting_links(ws, &rels(&["link/", &detour, ".", "a/.."]));
        assert_eq!(resolved.names["link/"], "link");
        assert_eq!(resolved.names[&detour], "link");
        assert_eq!(
            resolved.failed,
            rels(&[".", "a/.."]),
            "refused as a listing refuses them"
        );
    }

    #[tokio::test]
    async fn subscribe_workspace_updates_coalesce_in_bounded_slot_without_losing_final_state() {
        use std::sync::Arc;
        use std::time::Duration;
        use tokio::sync::{broadcast, mpsc};

        use crate::api::{
            BotProfile, CardUpdate, Command, CommandReply, StreamingItem, ThreadLive, WsHost,
        };

        struct FilesTestHost {
            files: Arc<super::FilesService>,
        }

        #[async_trait::async_trait]
        impl WsHost for FilesTestHost {
            fn ui_token(&self) -> String {
                "tok".into()
            }
            fn store(&self) -> Arc<dyn crate::store::ThreadStore> {
                unimplemented!("not used in files ws test")
            }
            fn bots(&self) -> Vec<BotProfile> {
                Vec::new()
            }
            fn watch_cards(&self) -> broadcast::Receiver<CardUpdate> {
                broadcast::channel(1).1
            }
            fn watch_thread(
                &self,
                _thread_id: &goat2_contracts::ThreadId,
            ) -> (broadcast::Receiver<ThreadLive>, Vec<StreamingItem>) {
                (broadcast::channel(1).1, Vec::new())
            }
            fn live_streams(
                &self,
                _thread_id: &goat2_contracts::ThreadId,
                _streams: &[u64],
            ) -> std::collections::HashSet<u64> {
                std::collections::HashSet::new()
            }
            fn running_items(
                &self,
                _thread_id: &goat2_contracts::ThreadId,
            ) -> Vec<Arc<goat2_contracts::TurnItem>> {
                Vec::new()
            }
            fn item_is_running(
                &self,
                _thread_id: &goat2_contracts::ThreadId,
                _item: &Arc<goat2_contracts::TurnItem>,
            ) -> bool {
                false
            }
            async fn command(&self, _command: Command) -> CommandReply {
                unimplemented!("not used")
            }
            fn serve_card(&self, card: goat2_contracts::ThreadCard) -> goat2_contracts::ThreadCard {
                card
            }
            fn files(&self) -> Arc<super::FilesService> {
                self.files.clone()
            }
        }

        let work = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(work.path()).unwrap();
        std::fs::create_dir_all(root.join("dir-0")).unwrap();
        std::fs::create_dir_all(root.join("dir-199")).unwrap();
        let cwd = root.to_str().unwrap().to_owned();

        let files = super::FilesService::new(crate::files::watch::NotifyBackend::factory());
        let host: Arc<dyn WsHost> = Arc::new(FilesTestHost { files });
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut conn = super::Conn::default();
        let mut handles = Vec::new();
        let mut spawn_sub = |_id: String, handle: tokio::task::JoinHandle<()>, _live| {
            handles.push(handle);
        };

        // Rapidly burst 200 SubscribeWorkspace updates on the same sub_id before the task runs.
        for i in 0..200 {
            let dir = if i == 199 {
                "dir-199".to_owned()
            } else {
                "dir-0".to_owned()
            };
            let rest = super::handle(
                goat2_contracts::ClientFrame::SubscribeWorkspace {
                    sub_id: "sub-ws-burst".into(),
                    cwd: cwd.clone(),
                    directories: vec![dir],
                    thread_id: None,
                    machine: None,
                },
                &host,
                &tx,
                &mut conn,
                &mut spawn_sub,
            );
            assert!(rest.is_none());
        }
        assert_eq!(
            handles.len(),
            1,
            "updates must reuse single subscription task"
        );

        // The bounded watch slot retains only the latest folder set (O(1) memory).
        let (slot_tx, _) = conn.subs.get("sub-ws-burst").expect("active sub");
        assert_eq!(
            *slot_tx.borrow(),
            Some((cwd.clone(), vec!["dir-199".to_owned()]))
        );

        // Consumer must converge to watching the final directory (`dir-199`).
        let mut saw_final = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            match tokio::time::timeout(Duration::from_millis(500), rx.recv()).await {
                Ok(Some((val, _))) => {
                    if val["type"] == "workspace_watching"
                        && val["subId"] == "sub-ws-burst"
                        && val["directories"]
                            .as_array()
                            .is_some_and(|dirs| dirs.iter().any(|d| d == "dir-199"))
                    {
                        saw_final = true;
                        break;
                    }
                }
                _ => break,
            }
        }
        assert!(
            saw_final,
            "coalesced bounded workspace updates must not lose final watched directory"
        );

        for h in handles {
            h.abort();
        }
    }
}

/// What [reresolve] returns: the subscription, the folders newly watched, the folders still not
/// watched, whether a link was seen (`None`: cannot tell), and the updated name aliases.
type Reresolved = (
    super::WatchSub,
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
    mut owned: super::WatchSub,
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
