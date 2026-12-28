//! Public webhooks follow the Hub.
//!
//! An archive never carries a webhook: its secrets, its address and the deliveries that wait for it belong to one
//! computer at a time. So once a move is installed, the computer that held the Hub hands each portable one over through
//! [webhook_transfer]: it holds the address at the relay, exports, and the new Hub stages and activates. The relay's
//! binding decides who has it, whatever answer gets lost in between.
//!
//! The old Hub asks first which chats the new one installed, before it touches anything. A computer from before this
//! does not know the question, and the webhooks stay where they are, as they always did. While a webhook is on its way
//! its senders get a retryable 503, so a move that does not get through in time is called off.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use goat2_contracts::ThreadId;
use goat2_control::state::HubState;
use goat2_host_ports::scheduled_tasks::webhook_transfer::WebhookTaskSnapshot;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::time::Instant;

use super::webhook_transfer::{
    MovePorts, PortableTransferRequest, PortableWebhookBundle, TransferError,
    abort_portable_export, activate_portable_webhook, export_portable_webhook, now_ms,
    open_exports, stage_portable_webhook,
};
use super::{Mesh, Request, Result, archive, enabled, json, member, node, state, transfer};
use crate::bot::HostBots as _;
use crate::core::Host;

/// How long a webhook may be on its way before it is called back.
const PATIENCE: Duration = Duration::from_secs(120);
/// The next look at webhooks that could not go, and at whether there are new ones.
const REST: Duration = Duration::from_secs(30);
/// The next try for one that the new Hub or this computer refused.
const REFUSED: Duration = Duration::from_secs(30 * 60);
/// Room for the request around a bundle.
const ENVELOPE: usize = 4096;

/// What the old Hub sends the new one. A computer from before this refuses it as an unknown request.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Message {
    cluster: String,
    ask: Ask,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Ask {
    /// Which of these chats came with the installed Hub.
    Chats { threads: BTreeSet<ThreadId> },
    /// Stage and activate one webhook.
    Take {
        bundle: Box<PortableWebhookBundle>,
        /// How long its owner lets a relay keep deliveries, when that is not the default.
        offline_ttl_secs: Option<u32>,
    },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Reply {
    Chats {
        threads: BTreeSet<ThreadId>,
    },
    Taken {},
    /// It may work later.
    NotYet {
        reason: String,
    },
    /// It never will as it is.
    Refused {
        reason: String,
    },
}

/// The public webhooks of this computer.
#[derive(Debug, Default)]
pub(super) struct Moves {
    /// Set once their ingress runs.
    ports: OnceLock<MovePorts>,
    tried: Mutex<Tried>,
}

/// What this computer tried since the Hub last moved.
#[derive(Debug, Default)]
struct Tried {
    generation: u64,
    next: Option<Instant>,
    on_the_way: BTreeMap<String, Instant>,
    refused: BTreeMap<String, Instant>,
}

impl Moves {
    pub(super) fn start(&self, ports: MovePorts) {
        let _ = self.ports.set(ports);
    }

    pub(super) fn ports(&self) -> Option<&MovePorts> {
        self.ports.get()
    }

    fn tried(&self) -> MutexGuard<'_, Tried> {
        self.tried.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Whether it is time for another look.
    fn due(&self, generation: u64) -> bool {
        let mut tried = self.tried();
        if tried.generation != generation {
            *tried = Tried {
                generation,
                ..Tried::default()
            };
        }
        let now = Instant::now();
        tried.refused.retain(|_, until| *until > now);
        tried.next.is_none_or(|next| next <= now)
    }

    fn rest(&self) {
        self.tried().next = Some(Instant::now() + REST);
    }

    fn refuse(&self, webhook: &str) {
        let mut tried = self.tried();
        tried.on_the_way.remove(webhook);
        let until = Instant::now() + REFUSED;
        tried.refused.insert(webhook.to_owned(), until);
    }

    fn overdue(&self, webhook: &str) -> bool {
        let mut tried = self.tried();
        let since = tried.on_the_way.entry(webhook.to_owned());
        since.or_insert_with(Instant::now).elapsed() > PATIENCE
    }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| "webhook move interrupted".into())
}

/// The id by which relays and transfers know a computer: its Pen id.
fn pen_id(mesh: &Mesh, ports: &MovePorts, device: &str) -> Option<String> {
    #[cfg(test)]
    if let Some(id) = ports.pen_ids.get(device) {
        return Some(id.clone());
    }
    let _ = ports;
    mesh.peers.get(device).cloned()
}

/// Part of each pass of the coordinator.
pub(super) async fn follow(host: &Host) {
    if enabled(host)
        && let Err(reason) = drive(host).await
    {
        tracing::debug!(%reason, "public webhooks wait to follow the Hub");
    }
}

/// Cheap unless this computer holds a webhook that belongs with the Hub.
async fn drive(host: &Host) -> Result<()> {
    let moves = &host.bot_services().auto_hub.webhooks;
    let Some(ports) = moves.ports().cloned() else {
        return Ok(());
    };
    let hub = state(host).await?;
    if !hub.ready() || !moves.due(hub.generation) {
        return Ok(());
    }
    moves.rest();
    let mesh = Mesh::current(host)?;
    let target = (hub.owner != mesh.me)
        .then(|| pen_id(&mesh, &ports, &hub.owner))
        .flatten();
    let dir = host.options().data_dir.clone();
    // The Hub moved on, or came back, while a webhook was on its way to somebody else.
    let exports = {
        let dir = dir.clone();
        blocking(move || open_exports(&dir)).await?
    };
    for export in exports.map_err(|e| e.to_string())? {
        if Some(&export.target) != target.as_ref() {
            call_back(host, &ports, export.webhook_id, export.transfer_id).await?;
        }
    }
    let Some(target) = target else {
        return Ok(());
    };
    let found = {
        let (host, ports) = (host.clone(), ports.clone());
        blocking(move || archive::portable_webhooks(&host, &ports.gateway)).await??
    };
    let refused: BTreeSet<String> = moves.tried().refused.keys().cloned().collect();
    let webhooks: BTreeMap<String, ThreadId> = found
        .into_iter()
        .filter(|(webhook, _)| !refused.contains(webhook))
        .collect();
    if webhooks.is_empty() {
        return Ok(());
    }
    let threads = webhooks.values().cloned().collect();
    let reply = ask(host, &mesh, &hub.owner, Ask::Chats { threads }).await?;
    let Reply::Chats { threads } = reply else {
        return Err("the new Hub did not answer about its chats".into());
    };
    let mut unfinished = false;
    for (webhook, thread) in webhooks {
        if threads.contains(&thread) {
            unfinished |= !hand_over(host, &mesh, &hub.owner, &target, &ports, &webhook).await?;
        }
    }
    if unfinished {
        // With the coordinator's next pass.
        moves.tried().next = None;
    }
    Ok(())
}

/// One try to move one webhook. False when it is still on its way.
async fn hand_over(
    host: &Host,
    mesh: &Mesh,
    owner: &str,
    target: &str,
    ports: &MovePorts,
    webhook: &str,
) -> Result<bool> {
    let moves = &host.bot_services().auto_hub.webhooks;
    let overdue = moves.overdue(webhook);
    let dir = host.options().data_dir.clone();
    let exported = {
        let (dir, ports) = (dir.clone(), ports.clone());
        let (webhook, target) = (webhook.to_owned(), target.to_owned());
        blocking(move || export(&dir, &ports, &webhook, &target)).await?
    };
    let (transfer_id, bundle) = match exported {
        Ok(Some(exported)) => exported,
        // An earlier try had got through.
        Ok(None) => {
            moves.tried().on_the_way.remove(webhook);
            tracing::info!(webhook_id = %webhook, "a public webhook moved to the new Hub");
            return Ok(true);
        }
        Err(error) if is_passing(error) && !overdue => {
            tracing::debug!(webhook_id = %webhook, %error, "a public webhook waits to move");
            return Ok(false);
        }
        Err(error) => {
            tracing::warn!(webhook_id = %webhook, %error, "a public webhook stays on this computer");
            for export in open_exports(&dir).map_err(|e| e.to_string())? {
                if export.webhook_id == webhook {
                    call_back(host, ports, export.webhook_id, export.transfer_id).await?;
                }
            }
            moves.refuse(webhook);
            return Ok(true);
        }
    };
    let answer = match clean(host, bundle) {
        Err(reason) => Reply::Refused { reason },
        Ok(bundle) => {
            let offline_ttl_secs = ports.offline_ttl(webhook);
            let take = Ask::Take {
                bundle: Box::new(bundle),
                offline_ttl_secs,
            };
            let size = serde_json::to_vec(&take).map_or(usize::MAX, |bytes| bytes.len());
            if size + ENVELOPE > goat2_host_peer::rpc::FLEET_HUB_MAX_BYTES {
                Reply::Refused {
                    reason: "too much is waiting for it to move at once".into(),
                }
            } else {
                // An answer that got lost says nothing. The relay does, with the next try.
                ask(host, mesh, owner, take)
                    .await
                    .unwrap_or_else(|reason| Reply::NotYet { reason })
            }
        }
    };
    let (reason, back) = match answer {
        Reply::Taken {} => {
            let (dir, ports, id) = (dir.clone(), ports.clone(), transfer_id.clone());
            // Retires the copy here on the relay's word, not on the new Hub's.
            let retired = blocking(move || {
                ports.recover(&dir);
                open_exports(&dir).map(|open| open.iter().all(|e| e.transfer_id != id))
            });
            if matches!(retired.await?, Ok(true)) {
                moves.tried().on_the_way.remove(webhook);
                tracing::info!(webhook_id = %webhook, "a public webhook moved to the new Hub");
                return Ok(true);
            }
            (
                "the relay does not confirm the move yet".to_owned(),
                overdue,
            )
        }
        Reply::Refused { reason } => (reason, true),
        Reply::NotYet { reason } => (reason, overdue),
        Reply::Chats { .. } => ("an answer to another question".to_owned(), overdue),
    };
    if !back {
        tracing::debug!(webhook_id = %webhook, %reason, "a public webhook is on its way");
        return Ok(false);
    }
    tracing::warn!(webhook_id = %webhook, %reason, "a public webhook stays on this computer");
    call_back(host, ports, webhook.to_owned(), transfer_id).await?;
    moves.refuse(webhook);
    Ok(true)
}

/// Whether the same try can work a little later.
fn is_passing(error: TransferError) -> bool {
    matches!(
        error,
        TransferError::Draining
            | TransferError::RelayUnavailable
            | TransferError::PeerKeyUnavailable
            | TransferError::IdentityUnavailable
            | TransferError::Gateway
            | TransferError::ScheduledTasks
            | TransferError::Io
    )
}

/// Exports a webhook, or goes on with the export under way. None when the new Hub has it already. Blocking.
fn export(
    dir: &std::path::Path,
    ports: &MovePorts,
    webhook: &str,
    target: &str,
) -> std::result::Result<Option<(String, PortableWebhookBundle)>, TransferError> {
    let open = || {
        let found = open_exports(dir)?
            .into_iter()
            .find(|e| e.webhook_id == webhook);
        Ok::<_, TransferError>(found)
    };
    let under_way = open()?.is_some();
    if under_way {
        ports.recover(dir);
        // Retired: the webhook left with it.
        let route = ports.gateway.public_route(webhook);
        if open()?.is_none() && route.map_err(|_| TransferError::Gateway)?.is_none() {
            return Ok(None);
        }
    }
    let transfer_id = open()?.map_or_else(
        || format!("hub-{}", uuid::Uuid::new_v4()),
        |export| export.transfer_id,
    );
    let route = ports.gateway.public_route(webhook);
    let route = route
        .map_err(|_| TransferError::Gateway)?
        .ok_or(TransferError::TaskNotFound)?;
    let request = PortableTransferRequest {
        transfer_id: transfer_id.clone(),
        task_id: webhook.to_owned(),
        target_hub_node_id: target.to_owned(),
        old_hub_epoch: route.hub_epoch,
        now_ms: now_ms(),
        portable_webhooks: route.portable,
    };
    let bundle = export_portable_webhook(
        dir,
        &ports.gateway,
        &request,
        &*ports.relay,
        &*ports.signer,
        &*ports.keys,
    )?;
    Ok(Some((transfer_id, bundle)))
}

/// The person's text travels as an archive's does: without anything that looks like a secret.
fn clean(host: &Host, mut bundle: PortableWebhookBundle) -> Result<PortableWebhookBundle> {
    let task = &mut bundle.task.task;
    task.title = archive::clean(host, &task.title)?;
    task.prompt = archive::clean(host, &task.prompt)?;
    Ok(bundle)
}

/// Takes a webhook back. The relay decides: when the target was faster, the copy here is retired instead.
async fn call_back(
    host: &Host,
    ports: &MovePorts,
    webhook: String,
    transfer_id: String,
) -> Result<()> {
    let (dir, ports) = (host.options().data_dir.clone(), ports.clone());
    blocking(move || {
        let back =
            abort_portable_export(&dir, &ports.gateway, &webhook, &transfer_id, &*ports.relay);
        if let Err(error) = back {
            tracing::debug!(webhook_id = %webhook, %error, "a public webhook could not be called back yet");
            ports.recover(&dir);
        }
    })
    .await
}

async fn ask(host: &Host, mesh: &Mesh, owner: &str, ask: Ask) -> Result<Reply> {
    let cluster = node(host)?.lineage().id.clone();
    let message = Message { cluster, ask };
    mesh.ask(host, owner, Request::Webhook(message)).await
}

/// Answers the computer that held the Hub before.
pub(super) async fn receive(
    host: &Host,
    mesh: &Mesh,
    peer: &str,
    Message { cluster, ask }: Message,
) -> Result<Value> {
    member(&*node(host)?, peer, &cluster)?;
    let hub = state(host).await?;
    if hub.owner != mesh.me || !hub.ready() || host.bot_runtime().bot_writes_frozen(host) {
        return Err("this computer is not the installed Hub".into());
    }
    let ports = host.bot_services().auto_hub.webhooks.ports().cloned();
    let ports = ports.ok_or("public webhooks are not running here")?;
    let chats = installed_chats(host, &hub).await?;
    match ask {
        Ask::Chats { threads } => json(Reply::Chats {
            threads: threads
                .into_iter()
                .filter(|thread| chats.contains_key(thread))
                .collect(),
        }),
        Ask::Take {
            mut bundle,
            offline_ttl_secs,
        } => {
            if Some(&bundle.old_hub_node_id) != pen_id(mesh, &ports, peer).as_ref() {
                return Err("another computer's webhook".into());
            }
            bind(&mut bundle.task, &chats)?;
            let dir = host.options().data_dir.clone();
            let taken = blocking(move || {
                ports.set_offline_ttl(&bundle.config.webhook_id, offline_ttl_secs)?;
                stage_portable_webhook(
                    &dir,
                    &ports.gateway,
                    &bundle,
                    true,
                    &*ports.relay,
                    &*ports.signer,
                    &*ports.keys,
                )?;
                activate_portable_webhook(
                    &dir,
                    &ports.gateway,
                    &bundle.transfer_id,
                    &*ports.relay,
                    &*ports.signer,
                    &*ports.keys,
                    now_ms(),
                )
            });
            json(match taken.await? {
                Ok(_) => Reply::Taken {},
                Err(error) if is_passing(error) || error == TransferError::Fenced => {
                    Reply::NotYet {
                        reason: error.to_string(),
                    }
                }
                Err(error) => Reply::Refused {
                    reason: error.to_string(),
                },
            })
        }
    }
}

/// The chats of the Hub installed here, by their ids on the computer it came from.
async fn installed_chats(host: &Host, hub: &HubState) -> Result<BTreeMap<ThreadId, ThreadId>> {
    let Some(operation) = transfer::installed_operation(hub) else {
        return Ok(BTreeMap::new());
    };
    let host = host.clone();
    blocking(move || archive::installed_chats(&host, &operation)).await?
}

/// Binds an imported routine to the installed chat, and drops what names something on the other computer, as for every
/// routine in an archive.
fn bind(snapshot: &mut WebhookTaskSnapshot, chats: &BTreeMap<ThreadId, ThreadId>) -> Result<()> {
    let here = |thread: &str| chats.get(&ThreadId::new(thread)).map(ToString::to_string);
    let task = &mut snapshot.task;
    let bound = task.bound_thread_id.as_deref().and_then(here);
    task.bound_thread_id = Some(bound.ok_or("the webhook's chat is not in this Hub")?);
    for run in task.last_run.iter_mut().chain(&mut task.recent_runs) {
        if let Some(thread) = run.thread_id.as_deref().and_then(here) {
            run.thread_id = Some(thread);
        }
    }
    for admission in &mut snapshot.admissions {
        if let Some(thread) = admission.target_thread_id.as_deref().and_then(here) {
            admission.target_thread_id = Some(thread);
        }
    }
    task.project_id = String::new();
    task.creator_model_selection = None;
    task.creator_runtime_mode = None;
    task.creator_cwd = None;
    task.creator_project_id = None;
    Ok(())
}

#[cfg(test)]
#[path = "webhook_move_tests.rs"]
mod tests;
