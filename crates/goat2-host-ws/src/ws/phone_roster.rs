//! A paired phone can read Bot Home through a secondary, without acquiring the
//! secondary's general Settings privileges. Both desktops verify their live Pen
//! binding and the same applied owner before releasing any roster data.

use super::*;
use goat2_contracts::{
    BotProfile, BotRole, CommandValue, MachineRef, PoolMainBot, PoolOwner, PoolOwnerPhase,
};
use goat2_host_core::mcp::remote_dispatch::FleetHubGrant;
use goat2_host_mesh::caller_authority::CallerAuthority;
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

fn local_owner(host: &dyn WsHost) -> Option<PoolOwner> {
    let status = host.host_status()?;
    let owner = status.pool_owner?;
    (status.pool_main.is_none() && ready(&owner, &host.this_machine()?.node_id)).then_some(owner)
}

fn remote_owner(host: &dyn WsHost, device: &str) -> Option<(PoolOwner, PoolMainBot)> {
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
        let obj = row.as_object_mut()?;
        let id = obj.get("botId")?.as_str()?;
        if obj.contains_key("archivedAt") || !owner.roster.values().any(|allowed| allowed == id) {
            continue;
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
                    | "chatTabs"
            )
        });
        let mut bot: BotProfile = serde_json::from_value(row.take()).ok()?;
        bot.default_model_selection.options = None;
        bot.chat_tabs.retain(|tab| tab.closed_at.is_none());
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

#[cfg(test)]
#[path = "phone_roster_tests.rs"]
mod tests;
