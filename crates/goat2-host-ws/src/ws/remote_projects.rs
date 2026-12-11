//! A person's Add project on another machine of this fleet, on the UI socket (lane RP, owner P0
//! 2026-12-07): `browse_directory`, `open_project_folder` and `create_project` that name a machine go to
//! that machine over Pen 2 (`PeerRpcBody::UiProjects`, `ui_remote_panels.add_project/1`); the same frames
//! naming this machine run here as if they named none.
//!
//! Another machine's project list (Remote 9-Surface P1, project scripts on a remote thread): a
//! `subscribe_projects` naming another machine becomes a feed of that machine's own snapshots
//! (`ui_remote_panels.projects/1`), sent as `projects` whenever the list changes; naming this machine is the
//! local feed.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::{ClientFrame, CommandValue, HostFrame, MachineRef, Project};
use goat2_host_peer::remote_projects::{
    clear_projects_feed_machine, clear_projects_machine, projects_feed_machine, projects_machine,
};

use crate::api::{Reason, command_error};
use crate::ws::{Sub, Tx, WsHost, error, send};

/// Remote project feeds one UI connection may hold at once.
const MAX_REMOTE_PROJECT_FEEDS: usize = 8;
/// How often a remote project feed reads the owner's list again.
const FEED_INTERVAL: Duration = Duration::from_secs(3);
/// Consecutive unreachable reads tolerated (retried after [RETRY_INTERVAL]) before the feed ends.
const MAX_UNREACHABLE_READS: u32 = 3;
const RETRY_INTERVAL: Duration = Duration::from_secs(2);

/// This UI connection's remote project feeds by `subId`, each with the generation of its task (a slot is freed when
/// that task ends or is aborted; a replacement under the same id keeps its slot).
#[derive(Default)]
pub(in crate::ws) struct RemoteProjectsConn {
    next_generation: u64,
    feeds: Arc<Mutex<HashMap<String, u64>>>,
}

struct FeedSlot {
    feeds: Arc<Mutex<HashMap<String, u64>>>,
    sub_id: String,
    generation: u64,
}

impl Drop for FeedSlot {
    fn drop(&mut self) {
        let mut feeds = self.feeds.lock().unwrap_or_else(|p| p.into_inner());
        if feeds.get(&self.sub_id) == Some(&self.generation) {
            feeds.remove(&self.sub_id);
        }
    }
}

/// True for the frames [handle_ui_frame] may route: Add project or the project feed, naming a machine.
pub(in crate::ws) fn names_a_machine(frame: &ClientFrame) -> bool {
    projects_machine(frame).is_some() || projects_feed_machine(frame).is_some()
}

fn label(machine: &MachineRef) -> &str {
    if machine.name.trim().is_empty() {
        &machine.node_id
    } else {
        machine.name.trim()
    }
}

/// Routes an Add project frame or a project feed naming another machine to it and answers on `tx` (returns
/// `None`); any other frame comes back (`Some`), with `machine` cleared when it names this machine.
pub(in crate::ws) fn handle_ui_frame(
    mut frame: ClientFrame,
    host: &Arc<dyn WsHost>,
    tx: &Tx,
    conn: &mut RemoteProjectsConn,
    subs: &mut HashMap<String, Sub>,
) -> Option<ClientFrame> {
    if let Some(machine) = projects_feed_machine(&frame).cloned() {
        if !crate::ws::remote_thread::is_remote(&**host, Some(&machine)) {
            clear_projects_feed_machine(&mut frame);
            return Some(frame);
        }
        let ClientFrame::SubscribeProjects { sub_id, .. } = frame else {
            return None;
        };
        // A reused id replaces its feed and keeps its slot.
        subs.remove(&sub_id);
        conn.next_generation = conn.next_generation.wrapping_add(1);
        let generation = conn.next_generation;
        {
            let mut feeds = conn.feeds.lock().unwrap_or_else(|p| p.into_inner());
            if !feeds.contains_key(&sub_id) && feeds.len() >= MAX_REMOTE_PROJECT_FEEDS {
                drop(feeds);
                error(
                    &tx.unbounded(),
                    Some(sub_id),
                    None,
                    "bad_frame",
                    "too many remote project feeds on this connection",
                );
                return None;
            }
            feeds.insert(sub_id.clone(), generation);
        }
        let slot = FeedSlot {
            feeds: conn.feeds.clone(),
            sub_id: sub_id.clone(),
            generation,
        };
        let sub_tx = tx.for_subscription();
        let live = sub_tx.live.clone();
        let (host, id) = (host.clone(), sub_id.clone());
        let handle = goat2_host_mesh::caller_authority::spawn(async move {
            let _slot = slot;
            forward_projects_feed(host, sub_tx, machine, id).await;
        });
        subs.insert(sub_id, Sub::new(handle, None, live));
        return None;
    }
    let Some(machine) = projects_machine(&frame).cloned() else {
        return Some(frame);
    };
    if !crate::ws::remote_thread::is_remote(&**host, Some(&machine)) {
        clear_projects_machine(&mut frame);
        return Some(frame);
    }
    let req_id = match &frame {
        ClientFrame::BrowseDirectory { req_id, .. }
        | ClientFrame::OpenProjectFolder { req_id, .. }
        | ClientFrame::CreateProject { req_id, .. }
        | ClientFrame::CreateDirectory { req_id, .. } => req_id.clone(),
        _ => return Some(frame),
    };
    let (host, tx) = (host.clone(), tx.clone());
    goat2_host_mesh::caller_authority::spawn(async move {
        let reply = match Box::pin(host.remote_projects_rpc(&machine, frame)).await {
            Ok(value) => match serde_json::from_value::<CommandValue>(value) {
                Ok(value) => HostFrame::command_ok(req_id, value),
                Err(_) => HostFrame::command_err(
                    req_id,
                    command_error(
                        Reason::Internal,
                        format!("{} returned an invalid project result", label(&machine)),
                    ),
                ),
            },
            Err(error) => HostFrame::command_err(req_id, error),
        };
        send(&tx, reply);
    });
    None
}

/// Serves one remote `subscribe_projects` until it is unsubscribed: reads `machine`'s own list (one snapshot per
/// read, secrets redacted by the owner) and sends `projects` when it changed. An older machine, a refusal, or a
/// machine unreachable for [MAX_UNREACHABLE_READS] reads in a row ends the feed with one `error` frame.
async fn forward_projects_feed(host: Arc<dyn WsHost>, tx: Tx, machine: MachineRef, sub_id: String) {
    let mut last: Option<Vec<Project>> = None;
    let mut unreachable = 0u32;
    loop {
        let request = ClientFrame::SubscribeProjects {
            sub_id: sub_id.clone(),
            machine: None,
        };
        let wait = match Box::pin(host.remote_projects_rpc(&machine, request)).await {
            Ok(value) => {
                unreachable = 0;
                let Ok(projects) = serde_json::from_value::<Vec<Project>>(
                    value.get("projects").cloned().unwrap_or_default(),
                ) else {
                    error(
                        &tx.unbounded(),
                        Some(sub_id),
                        None,
                        "internal",
                        format!("{} returned an invalid project list", label(&machine)),
                    );
                    return;
                };
                if last.as_ref() != Some(&projects) {
                    last = Some(projects.clone());
                    send(
                        &tx.unbounded(),
                        HostFrame::Projects {
                            sub_id: sub_id.clone(),
                            projects,
                        },
                    );
                }
                FEED_INTERVAL
            }
            Err(err)
                if err.reason == "remote_unreachable"
                    && unreachable + 1 < MAX_UNREACHABLE_READS =>
            {
                unreachable += 1;
                RETRY_INTERVAL
            }
            Err(err) => {
                error(
                    &tx.unbounded(),
                    Some(sub_id),
                    None,
                    &err.reason,
                    &err.message,
                );
                return;
            }
        };
        tokio::time::sleep(wait).await;
    }
}
