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

mod subscription;
use crate::api::{Reason, WsHost, command_error};
use subscription::run;
#[cfg(all(test, unix))]
use subscription::through_link;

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

#[cfg(all(test, unix))]
#[path = "ws_tests.rs"]
mod tests;
