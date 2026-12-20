//! A paired phone can read Bot Home through a secondary, without acquiring the
//! secondary's general Settings privileges. Both desktops verify their live Pen
//! binding and the same applied owner before releasing any roster data.
//!
//! The same phone may also change one Pool-mapped bot's model on the Hub through that
//! secondary (and nothing else about the bot): the request and its receipt are bound to
//! the relaying device's grant, the Pool owner, the bot and the model, and the Hub
//! applies it only after its own checks (MESH_CAP_UI_PHONE_BOT_MODEL).

use super::*;
use goat2_contracts::{
    BotId, BotProfile, BotRole, CommandValue, ExpectedPoolOwner, MachineRef, ModelSelection,
    PoolMainBot, PoolOwner, PoolOwnerPhase,
};
use goat2_host_core::mcp::remote_dispatch::FleetHubGrant;
use goat2_host_mesh::caller_authority::CallerAuthority;
use goat2_host_peer::peer::PHONE_BOT_MODEL_REQUEST_PREFIX;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

// Only the peer hop uses this request id namespace. An older peer may answer
// ordinary list_bots, but its unbound reply must never reach a phone.
pub(crate) const REQUEST_PREFIX: &str = "phone-hub-roster-v1:";

pub(super) fn reader(trust: PhoneTrustLevel, scopes: &[String]) -> bool {
    trust == PhoneTrustLevel::Owner && scopes.iter().any(|s| s == "orchestration:read")
}

/// A phone that may change a Hub bot's model: a reader that also holds the settings
/// (ManageSettings) and thread control (ControlThreads) scopes.
pub(super) fn model_writer(trust: PhoneTrustLevel, scopes: &[String]) -> bool {
    reader(trust, scopes)
        && ["settings:write", "orchestration:operate"]
            .iter()
            .all(|need| scopes.iter().any(|s| s == need))
}

/// The bot and model of an `update_bot` that changes nothing else. Exhaustive on purpose: a
/// new `update_bot` field must be decided here before a phone can send it.
fn model_change(frame: &ClientFrame) -> Option<(&BotId, &ModelSelection)> {
    match frame {
        ClientFrame::UpdateBot {
            default_work_machine_id: None,
            fast_routing: None,
            cache_policy: None,
            req_id: _,
            client_request_id: _,
            bot_id,
            name: None,
            purpose: None,
            face: None,
            default_model_selection: Some(model),
            instructions: None,
            exclude_shared_memory: None,
            capabilities: None,
            tools: None,
            connectors: None,
            approved_fallbacks: None,
            runtime_mode: None,
            final_confirm: None,
            machine: _,
            expected_pool_owner: _,
        } => Some((bot_id, model)),
        _ => None,
    }
}

/// Admission on the secondary: a model-only change naming the Hub, with the owner the phone saw.
pub(super) fn phone_model_change(frame: &ClientFrame) -> bool {
    model_change(frame).is_some()
        && matches!(
            frame,
            ClientFrame::UpdateBot {
                machine: Some(_),
                expected_pool_owner: Some(_),
                ..
            }
        )
}

/// Whether `frame` is a remote Hub bot action (`BotChatTab`, `ResetBotMemory`, `ClearSession`
/// naming a machine) routed through [PhoneSession::relay_hub_bot_action].
pub(in crate::ws) fn is_hub_relay_frame(frame: &ClientFrame) -> bool {
    matches!(
        frame,
        ClientFrame::BotChatTab {
            machine: Some(_),
            ..
        } | ClientFrame::ResetBotMemory {
            machine: Some(_),
            ..
        } | ClientFrame::ClearSession {
            machine: Some(_),
            ..
        }
    )
}

/// Live trust & scope admission for a relayed Hub bot action on a listed owner phone.
/// Preserves local scope requirements (`orchestration:operate` for `BotChatTab` and `ClearSession`,
/// `memory:write` for `ResetBotMemory`), `Owner` + `orchestration:read` Hub reader trust, and
/// requires `expected_pool_owner` on `BotChatTab` and `ResetBotMemory`.
pub(in crate::ws) fn hub_relay_admitted(
    frame: &ClientFrame,
    trust: PhoneTrustLevel,
    scopes: &[String],
) -> bool {
    if !reader(trust, scopes) {
        return false;
    }
    match frame {
        ClientFrame::BotChatTab {
            machine: Some(_),
            expected_pool_owner: Some(_),
            ..
        }
        | ClientFrame::ClearSession {
            machine: Some(_), ..
        } => scopes.iter().any(|s| s == "orchestration:operate"),
        ClientFrame::ResetBotMemory {
            machine: Some(_),
            expected_pool_owner: Some(_),
            ..
        } => scopes.iter().any(|s| s == "memory:write"),
        _ => false,
    }
}

/// Fails closed unless `thread_id` is a known Pool-mapped Hub bot thread on `hub_node_id`.
fn is_hub_bot_thread(
    host: &dyn WsHost,
    hub_node_id: &str,
    thread_id: &goat2_contracts::ThreadId,
    owner: &PoolOwner,
) -> bool {
    let Some(remote_cards) = host.remote_cards() else {
        return false;
    };
    let mut matched = false;
    remote_cards.visit_cards(Some(hub_node_id), |_machine, card| {
        if card.id == *thread_id {
            matched = card.kind == goat2_contracts::ThreadKind::Bot
                && card
                    .bot_id
                    .as_ref()
                    .is_some_and(|id| owner.roster.values().any(|mapped| mapped == id.as_str()));
        }
    });
    matched
}

pub(crate) fn same_owner(owner: &PoolOwner, expected: &ExpectedPoolOwner) -> bool {
    owner.node_id == expected.node_id
        && owner.cluster_id == expected.cluster_id
        && owner.generation == expected.generation
        && owner.roster_revision == expected.roster_revision
}

fn stale() -> CommandError {
    crate::api::command_error(
        crate::api::Reason::NotAvailable,
        "The Hub or its bot list changed or is unavailable. Reopen the chat before changing the model.",
    )
}

/// An `update_bot` with an expected Pool owner that is not a paired phone's Hub model change
/// (which [PhoneSession::update_hub_bot_model] consumes first): refused, never accepted and ignored.
pub(crate) fn stray_expected_owner(frame: &ClientFrame) -> Option<CommandError> {
    matches!(
        frame,
        ClientFrame::UpdateBot {
            expected_pool_owner: Some(_),
            ..
        }
    )
    .then(|| {
        crate::api::command_error(
            crate::api::Reason::InvalidRequest,
            "expectedPoolOwner is only accepted for a paired phone's Hub bot model change",
        )
    })
}

fn denied() -> CommandError {
    CommandError {
        code: AgentSurfaceErrorCode::PermissionDenied,
        reason: "not_authorized".into(),
        message: "The current Hub roster is unavailable to this phone.".into(),
        retryable: false,
        details: None,
    }
}

fn ready(owner: &PoolOwner, device: &str) -> bool {
    owner.v == 1 && owner.phase == PoolOwnerPhase::Ready && owner.node_id == device
}

pub(crate) fn local_owner(host: &dyn WsHost) -> Option<PoolOwner> {
    let status = host.host_status()?;
    let owner = status.pool_owner?;
    (status.pool_main.is_none() && ready(&owner, &host.this_machine()?.node_id)).then_some(owner)
}

pub(crate) fn remote_owner(host: &dyn WsHost, device: &str) -> Option<(PoolOwner, PoolMainBot)> {
    let status = host.host_status()?;
    let owner = status.pool_owner?;
    let main = status.pool_main?;
    remote_matches(&host.this_machine()?.node_id, device, &owner, &main).then_some((owner, main))
}

fn remote_matches(local: &str, device: &str, owner: &PoolOwner, main: &PoolMainBot) -> bool {
    local != device
        && ready(owner, device)
        && main.node_id == device
        && owner.roster.values().any(|id| id == main.bot_id.as_str())
}

// A digest is a consistency check, never a grant. The peer independently
// verifies the authenticated caller, account, generation and roster mapping.
fn proof(scope: &str, owner: &PoolOwner, direction: &str) -> Option<String> {
    let mut hash = Sha256::new();
    hash.update(b"goat2/phone-hub-roster/v1\0");
    hash.update(direction.as_bytes());
    hash.update(scope.as_bytes());
    hash.update(serde_json::to_vec(owner).ok()?);
    Some(format!("{:x}", hash.finalize()))
}

// The same consistency check for one model change: it also names the bot and the model.
fn model_proof(
    scope: &str,
    owner: &PoolOwner,
    bot: &BotId,
    model: &ModelSelection,
    direction: &str,
) -> Option<String> {
    let mut hash = Sha256::new();
    hash.update(b"goat2/phone-hub-bot-model/v1\0");
    hash.update(direction.as_bytes());
    hash.update(b"\0");
    hash.update(scope.as_bytes());
    hash.update(b"\0");
    hash.update(serde_json::to_vec(owner).ok()?);
    hash.update(b"\0");
    hash.update(bot.as_str().as_bytes());
    hash.update(b"\0");
    hash.update(serde_json::to_vec(model).ok()?);
    Some(format!("{:x}", hash.finalize()))
}

// Only the fields a BotProfile and its open chats need; model options and settings stay behind.
fn trimmed_profile(row: &mut Value) -> Option<BotProfile> {
    let obj = row.as_object_mut()?;
    if obj.contains_key("archivedAt") {
        return None;
    }
    obj.retain(|k, _| {
        matches!(
            k.as_str(),
            "botId"
                | "role"
                | "name"
                | "purpose"
                | "face"
                | "sessionThreadId"
                | "defaultModelSelection"
                | "defaultWorkMachineId"
                | "chatTabs"
        )
    });
    let mut bot: BotProfile = serde_json::from_value(row.take()).ok()?;
    bot.default_model_selection.options = None;
    bot.chat_tabs.retain(|tab| tab.closed_at.is_none());
    Some(bot)
}

// Do not pass a settings result through. Keep only the fields needed for a
// BotProfile and its open chats. Reject partial or ambiguous active mappings.
fn profiles(
    mut reply: Value,
    owner: &PoolOwner,
    main: Option<&PoolMainBot>,
) -> Option<Vec<BotProfile>> {
    let mut ids = HashSet::new();
    let mut chats = HashSet::new();
    let mut found_main = false;
    let mut bots = Vec::new();
    for row in reply.get_mut("bots")?.as_array_mut()? {
        let obj = row.as_object()?;
        let id = obj.get("botId")?.as_str()?;
        if obj.contains_key("archivedAt") || !owner.roster.values().any(|allowed| allowed == id) {
            continue;
        }
        let bot = trimmed_profile(row)?;
        if !ids.insert(bot.bot_id.clone()) || !bot.open_chats().into_iter().all(|t| chats.insert(t))
        {
            return None;
        }
        if bot.role == BotRole::Main {
            if found_main || main.is_some_and(|m| m.bot_id != bot.bot_id) {
                return None;
            }
            found_main = true;
        }
        bots.push(bot);
    }
    (found_main && ids.len() == owner.roster.len()).then_some(bots)
}

/// Only called for the dedicated peer read, inside the existing settings
/// authorization and secret filter. Fail before reading for a mismatched view.
pub(crate) async fn serve(
    host: &dyn WsHost,
    peer_node: &str,
    request: &str,
    read: impl std::future::Future<Output = Result<Value, CommandError>>,
) -> Result<Value, CommandError> {
    let device = host.peer_device_id(peer_node).ok_or_else(denied)?;
    let grant = FleetHubGrant::for_device(host, &device)
        .await
        .ok_or_else(denied)?;
    let owner = local_owner(host).ok_or_else(denied)?;
    if host
        .pen_links()
        .and_then(|l| l.resolve_bound_device(&device))
        .as_deref()
        != Some(peer_node)
        || proof(grant.scope_digest(), &owner, "request").as_deref() != Some(request)
    {
        return Err(denied());
    }
    let bots = profiles(read.await?, &owner, None).ok_or_else(denied)?;
    let receipt = proof(grant.scope_digest(), &owner, "reply").ok_or_else(denied)?;
    if !grant.verified(host).await || local_owner(host).as_ref() != Some(&owner) {
        return Err(denied());
    }
    Ok(json!({"bots": bots, "phoneRosterProof": receipt}))
}

/// The Hub's side of a phone's model change relayed by a secondary: only called for an
/// `update_bot` carrying [PHONE_BOT_MODEL_REQUEST_PREFIX], inside the existing settings
/// authorization and secret filter. Everything is checked before `apply` runs.
pub(crate) async fn serve_model<F, Fut>(
    host: &dyn WsHost,
    peer_node: &str,
    request: &str,
    frame: ClientFrame,
    apply: F,
) -> Result<Value, CommandError>
where
    F: FnOnce(ClientFrame) -> Fut,
    Fut: std::future::Future<Output = Result<Value, CommandError>>,
{
    let device = host.peer_device_id(peer_node).ok_or_else(denied)?;
    let grant = FleetHubGrant::for_device(host, &device)
        .await
        .ok_or_else(denied)?;
    let owner = local_owner(host).ok_or_else(denied)?;
    // The relaying host clears the machine and never forwards the phone's expectation.
    let relayed = matches!(
        frame,
        ClientFrame::UpdateBot {
            machine: None,
            expected_pool_owner: None,
            ..
        }
    );
    let (bot_id, model) = model_change(&frame)
        .filter(|_| relayed)
        .map(|(bot, model)| (bot.clone(), model.clone()))
        .ok_or_else(denied)?;
    if host
        .pen_links()
        .and_then(|l| l.resolve_bound_device(&device))
        .as_deref()
        != Some(peer_node)
        || !owner.roster.values().any(|id| id == bot_id.as_str())
        || model_proof(grant.scope_digest(), &owner, &bot_id, &model, "request").as_deref()
            != Some(request)
    {
        return Err(denied());
    }
    let receipt =
        model_proof(grant.scope_digest(), &owner, &bot_id, &model, "reply").ok_or_else(denied)?;
    let mut reply = apply(frame).await?;
    let bot = reply
        .get_mut("bot")
        .and_then(trimmed_profile)
        .filter(|bot| bot.bot_id == bot_id)
        .ok_or_else(denied)?;
    if !grant.verified(host).await || local_owner(host).as_ref() != Some(&owner) {
        return Err(denied());
    }
    Ok(json!({"bot": bot, "phoneBotModelProof": receipt}))
}

impl PhoneSession {
    pub(in crate::ws) fn list_hub_bots(
        &self,
        host: &Arc<dyn WsHost>,
        tx: &Tx,
        alive: &Arc<AtomicBool>,
        slots: &Arc<tokio::sync::Semaphore>,
        req_id: &str,
        machine: Option<&MachineRef>,
    ) {
        let Some(machine) = machine.cloned() else {
            send(tx, HostFrame::command_err(req_id, denied()));
            return;
        };
        let Some(view) = remote_owner(host.as_ref(), &machine.node_id) else {
            send(tx, HostFrame::command_err(req_id, denied()));
            return;
        };
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            send(
                tx,
                HostFrame::command_err(
                    req_id,
                    crate::api::command_error(
                        crate::api::Reason::NotAvailable,
                        "Too many pending Hub roster reads",
                    ),
                ),
            );
            return;
        };
        let (host, tx, alive, req_id) =
            (host.clone(), tx.clone(), alive.clone(), req_id.to_owned());
        let (client, phones, gate) = (self.client.clone(), self.phones.clone(), self.gate.clone());
        let allowed = move || {
            alive.load(Ordering::Acquire)
                && !*gate.borrow()
                && matches!(client.as_ref(), PhoneDeliveryClient::Client(c) if !c.account_verified
                    && phones.session_grant(&c.id, &c.noise_pub).is_some_and(|(trust, scopes)| reader(trust, &scopes)))
        };
        tokio::spawn(async move {
            let _permit = permit;
            let result = read_roster(host, machine, view, allowed).await;
            let frame = match result {
                Some(bots) => HostFrame::command_ok(
                    req_id,
                    CommandValue {
                        bots: Some(Box::new(bots)),
                        ..Default::default()
                    },
                ),
                None => HostFrame::command_err(req_id, denied()),
            };
            send(&tx, frame);
        });
    }

    /// A paired phone's model change for a Pool-mapped bot on the Hub this secondary reads
    /// Bot Home from. Admitted by [PhoneSession::frame_allowed] (model only, owner phone with
    /// read, settings and operate scopes); the phone's live grant is read again right before the
    /// request leaves and until its answer is back.
    pub(in crate::ws) fn update_hub_bot_model(
        &self,
        host: &Arc<dyn WsHost>,
        tx: &Tx,
        alive: &Arc<AtomicBool>,
        slots: &Arc<tokio::sync::Semaphore>,
        frame: ClientFrame,
    ) {
        let ClientFrame::UpdateBot {
            req_id,
            client_request_id,
            bot_id,
            default_model_selection: Some(model),
            machine: Some(machine),
            expected_pool_owner: Some(expected),
            ..
        } = frame
        else {
            if let ClientFrame::UpdateBot { req_id, .. } = frame {
                send(tx, HostFrame::command_err(req_id, denied()));
            }
            return;
        };
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            send(
                tx,
                HostFrame::command_err(
                    req_id,
                    crate::api::command_error(
                        crate::api::Reason::NotAvailable,
                        "Too many pending Hub requests",
                    ),
                ),
            );
            return;
        };
        let (host, tx, alive) = (host.clone(), tx.clone(), alive.clone());
        let (client, phones, gate) = (self.client.clone(), self.phones.clone(), self.gate.clone());
        let allowed = move || {
            alive.load(Ordering::Acquire)
                && !*gate.borrow()
                && matches!(client.as_ref(), PhoneDeliveryClient::Client(c) if !c.account_verified
                    && phones.session_grant(&c.id, &c.noise_pub).is_some_and(|(trust, scopes)| model_writer(trust, &scopes)))
        };
        tokio::spawn(async move {
            let _permit = permit;
            let change = ModelChange {
                machine,
                bot_id,
                model,
                key: client_request_id,
            };
            let frame = match relay_hub_bot_model(host, change, &expected, allowed).await {
                Ok(bot) => HostFrame::command_ok(
                    req_id,
                    CommandValue {
                        bot: Some(Box::new(bot)),
                        ..Default::default()
                    },
                ),
                Err(error) => HostFrame::command_err(req_id, error),
            };
            send(&tx, frame);
        });
    }

    /// Relays an admitted owner-phone Hub bot action (`BotChatTab`, `ResetBotMemory`, or
    /// `ClearSession`) to the active Ready Pool Hub, re-verifying the phone's live grant,
    /// `FleetHubGrant`, applied `PoolOwner`, and (for `ClearSession`) the Hub bot-thread invariant.
    pub(in crate::ws) fn relay_hub_bot_action(
        &self,
        host: &Arc<dyn WsHost>,
        tx: &Tx,
        alive: &Arc<AtomicBool>,
        slots: &Arc<tokio::sync::Semaphore>,
        conn_id: u64,
        frame: ClientFrame,
    ) {
        #[derive(Clone, Copy)]
        enum RelayScope {
            Operate,
            MemoryWrite,
        }
        let (req_id, required_scope) = match &frame {
            ClientFrame::BotChatTab {
                req_id,
                machine: Some(_),
                expected_pool_owner: Some(_),
                ..
            }
            | ClientFrame::ClearSession {
                req_id,
                machine: Some(_),
                ..
            } => (req_id.clone(), RelayScope::Operate),
            ClientFrame::ResetBotMemory {
                req_id,
                machine: Some(_),
                expected_pool_owner: Some(_),
                ..
            } => (req_id.clone(), RelayScope::MemoryWrite),
            ClientFrame::BotChatTab { req_id, .. }
            | ClientFrame::ResetBotMemory { req_id, .. }
            | ClientFrame::ClearSession { req_id, .. } => {
                send(tx, HostFrame::command_err(req_id.clone(), denied()));
                return;
            }
            _ => return,
        };
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            send(
                tx,
                HostFrame::command_err(
                    req_id,
                    crate::api::command_error(
                        crate::api::Reason::NotAvailable,
                        "Too many pending Hub requests",
                    ),
                ),
            );
            return;
        };
        let (host, tx, alive_check, conn_alive) =
            (host.clone(), tx.clone(), alive.clone(), alive.clone());
        let (client, phones, gate) = (self.client.clone(), self.phones.clone(), self.gate.clone());
        let allowed = move || {
            alive_check.load(Ordering::Acquire)
                && !*gate.borrow()
                && matches!(client.as_ref(), PhoneDeliveryClient::Client(c) if !c.account_verified
                && phones.session_grant(&c.id, &c.noise_pub).is_some_and(|(trust, scopes)| {
                    reader(trust, &scopes)
                        && match required_scope {
                            RelayScope::Operate => {
                                scopes.iter().any(|s| s == "orchestration:operate")
                            }
                            RelayScope::MemoryWrite => {
                                scopes.iter().any(|s| s == "memory:write")
                            }
                        }
                }))
        };
        tokio::spawn(async move {
            let _permit = permit;
            let result = match &frame {
                ClientFrame::BotChatTab {
                    machine: Some(machine),
                    ..
                }
                | ClientFrame::ResetBotMemory {
                    machine: Some(machine),
                    ..
                } => {
                    let machine = machine.clone();
                    CallerAuthority::new(allowed)
                        .scope(crate::ws::remote_settings::hub_bot::relay(
                            host, machine, frame,
                        ))
                        .await
                }
                ClientFrame::ClearSession {
                    machine: Some(machine),
                    thread_id,
                    ..
                } => {
                    let machine = machine.clone();
                    let thread_id = thread_id.clone();
                    relay_hub_clear_session(
                        host, conn_id, conn_alive, machine, thread_id, frame, allowed,
                    )
                    .await
                }
                _ => Err(denied()),
            };
            let reply = match result {
                Ok(value) => HostFrame::command_ok(req_id, value),
                Err(error) => HostFrame::command_err(req_id, error),
            };
            send(&tx, reply);
        });
    }
}

async fn relay_hub_clear_session(
    host: Arc<dyn WsHost>,
    conn_id: u64,
    conn_alive: Arc<AtomicBool>,
    machine: MachineRef,
    thread_id: goat2_contracts::ThreadId,
    frame: ClientFrame,
    allowed: impl Fn() -> bool + Send + Sync + 'static,
) -> Result<CommandValue, CommandError> {
    let view = remote_owner(host.as_ref(), &machine.node_id)
        .filter(|(owner, _)| is_hub_bot_thread(host.as_ref(), &machine.node_id, &thread_id, owner))
        .ok_or_else(denied)?;
    let grant = FleetHubGrant::for_device(host.as_ref(), &machine.node_id)
        .await
        .ok_or_else(denied)?;
    let check_host = host.clone();
    let check_grant = grant.clone();
    let check_view = view.clone();
    let current = move || {
        allowed()
            && check_grant.current(check_host.as_ref())
            && remote_owner(check_host.as_ref(), &check_view.0.node_id).as_ref()
                == Some(&check_view)
    };
    if !current() {
        return Err(denied());
    }
    CallerAuthority::new(current)
        .scope(async {
            let value = host
                .command_from_phone_connection(conn_id, conn_alive, frame)
                .await?;
            if grant.verified(host.as_ref()).await
                && goat2_host_mesh::caller_authority::still_allowed()
            {
                Ok(value)
            } else {
                Err(denied())
            }
        })
        .await
}

async fn read_roster(
    host: Arc<dyn WsHost>,
    machine: MachineRef,
    view: (PoolOwner, PoolMainBot),
    allowed: impl Fn() -> bool + Send + Sync + 'static,
) -> Option<Vec<BotProfile>> {
    let grant = FleetHubGrant::for_device(host.as_ref(), &machine.node_id).await?;
    let request = proof(grant.scope_digest(), &view.0, "request")?;
    let receipt = proof(grant.scope_digest(), &view.0, "reply")?;
    let frame = ClientFrame::ListBots {
        req_id: format!("{REQUEST_PREFIX}{request}"),
        client_request_id: uuid::Uuid::new_v4().to_string(),
        machine: Some(machine.clone()),
    };
    let check_host = host.clone();
    let check_grant = grant.clone();
    let check_view = view.clone();
    let current = move || {
        allowed()
            && check_grant.current(check_host.as_ref())
            && remote_owner(check_host.as_ref(), &check_view.0.node_id).as_ref()
                == Some(&check_view)
    };
    if !current() {
        return None;
    }
    let authority = CallerAuthority::new(current);
    authority
        .scope(async {
            let (reply, peer) = host.remote_settings_rpc(&machine, frame).await.ok()?;
            let bots = checked_reply(reply, &peer.node_id, &receipt, &view)?;
            (grant.verified(host.as_ref()).await
                && goat2_host_mesh::caller_authority::still_allowed())
            .then_some(bots)
        })
        .await
}

fn checked_reply(
    reply: Value,
    peer: &str,
    receipt: &str,
    view: &(PoolOwner, PoolMainBot),
) -> Option<Vec<BotProfile>> {
    if peer != view.0.node_id || reply.get("phoneRosterProof")?.as_str()? != receipt {
        return None;
    }
    profiles(reply, &view.0, Some(&view.1))
}

/// One relayed model change: the Hub (`machine`), a Pool-mapped bot there, its new model and the
/// phone's request key.
pub struct ModelChange {
    pub machine: MachineRef,
    pub bot_id: BotId,
    pub model: ModelSelection,
    pub key: String,
}

/// The secondary's side of a paired phone's Hub bot model change. Refused unless this host's
/// applied Pool owner is Ready on `machine`, still equals `expected` (the owner the phone saw)
/// and maps `bot_id`; `allowed` (the phone's live grant) and the owner are read again right
/// before the request leaves and until the Hub's receipt is checked. An older Hub answers
/// `remote_outdated` before anything is sent (MESH_CAP_UI_PHONE_BOT_MODEL).
pub async fn relay_hub_bot_model(
    host: Arc<dyn WsHost>,
    change: ModelChange,
    expected: &ExpectedPoolOwner,
    allowed: impl Fn() -> bool + Send + Sync + 'static,
) -> Result<BotProfile, CommandError> {
    let ModelChange {
        machine,
        bot_id,
        model,
        key,
    } = change;
    let view = remote_owner(host.as_ref(), &machine.node_id)
        .filter(|(owner, _)| {
            same_owner(owner, expected) && owner.roster.values().any(|id| id == bot_id.as_str())
        })
        .ok_or_else(stale)?;
    let grant = FleetHubGrant::for_device(host.as_ref(), &machine.node_id)
        .await
        .ok_or_else(denied)?;
    let request = model_proof(grant.scope_digest(), &view.0, &bot_id, &model, "request")
        .ok_or_else(denied)?;
    let receipt =
        model_proof(grant.scope_digest(), &view.0, &bot_id, &model, "reply").ok_or_else(denied)?;
    let frame = ClientFrame::UpdateBot {
        default_work_machine_id: None,
        fast_routing: None,
        cache_policy: None,
        req_id: format!("{PHONE_BOT_MODEL_REQUEST_PREFIX}{request}"),
        client_request_id: key,
        bot_id: bot_id.clone(),
        name: None,
        purpose: None,
        face: None,
        default_model_selection: Some(model),
        instructions: None,
        exclude_shared_memory: None,
        capabilities: None,
        tools: None,
        connectors: None,
        approved_fallbacks: None,
        runtime_mode: None,
        final_confirm: None,
        machine: Some(machine.clone()),
        expected_pool_owner: None,
    };
    let check_host = host.clone();
    let check_grant = grant.clone();
    let check_view = view.clone();
    let current = move || {
        allowed()
            && check_grant.current(check_host.as_ref())
            && remote_owner(check_host.as_ref(), &check_view.0.node_id).as_ref()
                == Some(&check_view)
    };
    if !current() {
        return Err(denied());
    }
    let authority = CallerAuthority::new(current);
    authority
        .scope(async {
            // remote_outdated (an older Hub) and remote_unreachable pass through as they are.
            let (reply, peer) = host.remote_settings_rpc(&machine, frame).await?;
            let bot = checked_model_reply(reply, &peer.node_id, &receipt, &view, &bot_id)
                .ok_or_else(denied)?;
            if grant.verified(host.as_ref()).await
                && goat2_host_mesh::caller_authority::still_allowed()
            {
                Ok(bot)
            } else {
                Err(denied())
            }
        })
        .await
}

fn checked_model_reply(
    mut reply: Value,
    peer: &str,
    receipt: &str,
    view: &(PoolOwner, PoolMainBot),
    bot_id: &BotId,
) -> Option<BotProfile> {
    if peer != view.0.node_id || reply.get("phoneBotModelProof")?.as_str()? != receipt {
        return None;
    }
    reply
        .get_mut("bot")
        .and_then(trimmed_profile)
        .filter(|bot| &bot.bot_id == bot_id)
}

#[cfg(test)]
#[path = "phone_roster_tests.rs"]
mod tests;
