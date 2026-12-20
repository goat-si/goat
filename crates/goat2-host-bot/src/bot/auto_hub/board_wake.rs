//! Remote board push wakes, sending side (Board W2 C05, P0-06). A board waiter or mention of a thread
//! this host launched on another machine is offered to the durable outbox
//! ([goat2_host_peer::board_wake::BoardWakeOutbox]) before it is sent as `board_push_wake`; only the
//! receiver's answer takes it out, and then the board closes the waiter or marks the mention accepted.
//! The store's pending waiters and deliveries are the source: every pass reconciles from them, so a
//! wake committed just before a crash is offered again, and one the receiver already has is answered
//! as a duplicate there. Nothing long-polls over Pen 2.
//!
//! It lives with the Hub because the Hub decides which machine may wake for a Hub bot's board: only
//! the Ready Pool owner, and not while its bot writes are frozen (a move's cutover). Elsewhere those
//! wakes stay held, and each one carries the Hub generation it was sent under, so a receiver that
//! has seen the successor refuses an older Hub's late wakes.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use goat2_board::WakeConfirm;
use goat2_contracts::{BoardId, PoolOwnerPhase, ThreadId};
use goat2_host_core::mcp::remote_dispatch::{open_and_handshake_peer_rpc, rpc_round_trip};
use goat2_host_peer::board_wake::{BoardWakeOutbox, DeadReason, OutboxEntry};
use goat2_host_peer::peer::PeerCapability;
use goat2_host_peer::rpc::{
    BoardPeerError, BoardPushWake, BoardWakeAuthority, BoardWakeCause, PeerRpcBody,
    board_client_check, board_lost, board_response,
};
use goat2_host_ports::board::{BoardEffects, BoardStore as _, PostOutcome, TombstoneOutcome};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::api::WsHost as _;
use crate::core::Host;

/// Longest pause between passes; a committed wake or mention starts one at once.
const TICK: Duration = Duration::from_secs(5);
/// One push wake, from dial to answer.
const SEND_WAIT: Duration = Duration::from_secs(20);
/// How long a mention keeps trying to reach a member on another machine.
const MENTION_TTL_MS: u64 = 24 * 60 * 60 * 1000;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// Sends one board frame to the Pen member `node` within `wait`. A peer that does not advertise
/// `board/1` is sent nothing ([BoardPeerError::UnsupportedPeer]).
pub async fn board_peer_rpc(
    host: &Host,
    node: &str,
    body: PeerRpcBody,
    wait: Duration,
) -> Result<Value, BoardPeerError> {
    let ask = async {
        let svc = host.remote_dispatch();
        let mut client = open_and_handshake_peer_rpc(&svc, node)
            .await
            .map_err(board_lost)?;
        board_client_check(node, &client.peer_node_id, &client.capabilities)?;
        if let PeerRpcBody::BoardCall { call, .. } = &body {
            call.check_capabilities(&client.capabilities)?;
        }
        let deadline = tokio::time::Instant::now() + wait;
        board_response(rpc_round_trip(&mut client, body, deadline).await)
    };
    tokio::time::timeout(wait, ask).await.unwrap_or_else(|_| {
        Err(BoardPeerError::Unreachable {
            message: "no answer in time".to_owned(),
        })
    })
}

struct Nudge(Arc<tokio::sync::Notify>);

impl BoardEffects for Nudge {
    fn post_committed(&self, _: &BoardId, outcome: &PostOutcome) {
        if !outcome.woken.is_empty() || !outcome.deliveries.is_empty() {
            self.0.notify_one();
        }
    }

    fn tombstoned(&self, _: &BoardId, _: &TombstoneOutcome) {
        self.0.notify_one();
    }
}

/// Host start: the pass runs now, after every committed wake or mention, and every [TICK].
pub(crate) fn start(host: &Host) {
    let nudge = Arc::new(tokio::sync::Notify::new());
    let listener = host
        .board()
        .effects()
        .register(Arc::new(Nudge(nudge.clone())));
    let weak = host.downgrade();
    let task = tokio::spawn(async move {
        loop {
            let Some(host) = weak.upgrade() else { return };
            if host.is_shutting_down() {
                host.board().effects().unregister(listener);
                return;
            }
            if let Err(error) = pass(&host).await {
                tracing::debug!(%error, "board wake outbox pending");
            }
            drop(host);
            tokio::select! {
                _ = tokio::time::sleep(TICK) => {}
                _ = nudge.notified() => {}
            }
        }
    });
    host.track(&task);
}

/// A thread this host launched on another machine, and the board of the thread that launched it.
struct Child {
    node: String,
    board: BoardId,
    origin: ThreadId,
    thread: ThreadId,
}

fn remote_children(host: &Host) -> Vec<Child> {
    let svc = host.remote_dispatch();
    let state = svc.state.lock().unwrap_or_else(|p| p.into_inner());
    state
        .persisted
        .dispatched
        .values()
        .filter_map(|d| {
            Some(Child {
                node: d.remote_peer_node_id.clone(),
                board: BoardId::for_owner(&d.origin_thread_id),
                origin: d.origin_thread_id.clone(),
                thread: d.remote_thread_id.clone()?,
            })
        })
        .collect()
}

/// Whether this machine may wake for a Hub bot's board now, and the authority it sends under: with
/// the automatic Hub, only the Ready Pool owner, under its cluster and generation (a machine that
/// handed its bots on holds their wakes, since its old boards are copies); otherwise while its bot
/// writes are not frozen.
fn hub_authority(host: &Host) -> (bool, Option<BoardWakeAuthority>) {
    if host.bot_runtime().bot_writes_frozen(host) {
        return (false, None);
    }
    if !super::enabled(host) {
        return (true, None);
    }
    let me = host.this_machine().map(|m| m.node_id);
    let owner = host.host_status().and_then(|s| s.pool_owner);
    match owner {
        Some(o) if o.phase == PoolOwnerPhase::Ready && Some(&o.node_id) == me.as_ref() => {
            let digest = Sha256::digest(o.cluster_id.as_bytes());
            let scope = format!("hub:{}", &format!("{digest:x}")[..32]);
            let generation = o.generation;
            (true, Some(BoardWakeAuthority { scope, generation }))
        }
        _ => (false, None),
    }
}

/// One pass: offer what the boards still want, sweep, then send what is due.
pub(crate) async fn pass(host: &Host) -> Result<(), String> {
    let (may_wake, authority) = hub_authority(host);
    let now = now_ms();
    let outbox = BoardWakeOutbox::at(&host.options().data_dir);
    // A merged wake whose own push wake was dead-lettered offers what it folded on its own again.
    let box_ = outbox.clone();
    let dead: BTreeSet<String> = (tokio::task::spawn_blocking(move || box_.dead()).await)
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default()
        .into_iter()
        .map(|d| d.wake.wake_id)
        .collect();
    let (mut offered, mut covered, mut wanted, mut held) = (
        Vec::new(),
        BTreeSet::new(),
        BTreeSet::new(),
        BTreeSet::new(),
    );
    for child in remote_children(host) {
        if !covered.insert((child.board.clone(), child.thread.clone())) {
            continue;
        }
        let bot = host
            .store()
            .card(&child.origin)
            .is_some_and(|c| c.bot_id.is_some());
        if bot && !may_wake {
            held.insert(child.board.clone());
        }
        let key = child.board.clone();
        // One wake per thread ([goat2_board::merge_wakes]): a mention that also satisfies a parked
        // board.wait is sent once, and the waiter is closed with it ([send]).
        let pending = host
            .board()
            .with_store(move |s| match s.summary(&key)? {
                Some(_) => Ok(Some(s.owed_wakes(&key)?)),
                None => Ok(None),
            })
            .await;
        let Ok(Some(wakes)) = pending else {
            covered.remove(&(child.board.clone(), child.thread.clone()));
            continue;
        };
        let auth = if bot { authority.clone() } else { None };
        // `send`: offer it; otherwise it is only still wanted (a wake folded into another one is
        // not offered, but one an earlier pass already queued is not withdrawn either).
        let mut offer = |cause, expires, send: bool| {
            let wake = BoardPushWake::new(
                child.board.clone(),
                child.thread.clone(),
                cause,
                expires,
                auth.clone(),
            );
            wanted.insert(wake.wake_id.clone());
            if send {
                offered.push((child.node.clone(), wake));
            }
        };
        for wake in wakes.into_iter().filter(|w| w.thread == child.thread) {
            let Some((cause, expires)) = cause_of(&wake.confirm, now) else {
                continue;
            };
            // A folded waiter is offered on its own once this wake's own push wake is dead.
            let primary_dead = dead.contains(&BoardPushWake::id_for(&child.thread, &cause));
            offer(cause, expires, true);
            for (cause, expires) in wake.also.iter().filter_map(|c| cause_of(c, now)) {
                offer(cause, expires, primary_dead);
            }
        }
    }
    let access = host.memory().peer_access();
    let box_ = outbox.clone();
    let due = tokio::task::spawn_blocking(move || -> std::io::Result<Vec<OutboxEntry>> {
        for (node, wake) in offered {
            if let Err(error) = box_.enqueue(&node, wake, now) {
                tracing::warn!(%error, "board wake not kept; the board offers it again");
                break;
            }
        }
        box_.sweep(now, |e| {
            if access
                .as_ref()
                .is_some_and(|a| !a.peer_may(&e.node, PeerCapability::RemoteDispatch))
            {
                return Some(DeadReason::Revoked);
            }
            let pair = (e.wake.board_id.clone(), e.wake.thread_id.clone());
            (covered.contains(&pair) && !wanted.contains(&e.wake.wake_id))
                .then_some(DeadReason::Withdrawn)
        })?;
        box_.due(now)
    })
    .await
    .map_err(|_| "board wake outbox interrupted")?
    .map_err(|e| e.to_string())?;
    for entry in due {
        // A Hub bot's board wakes only from the Ready owner, whichever way the wake got here
        // (offered now, or moved in with the board before this machine became Ready).
        let owner = entry.wake.board_id.owner_thread_id();
        let bot = owner
            .and_then(|t| host.store().card(&t))
            .is_some_and(|c| c.bot_id.is_some());
        if !held.contains(&entry.wake.board_id) && (may_wake || !bot) {
            send(host, &outbox, entry).await?;
        }
    }
    Ok(())
}

async fn send(host: &Host, outbox: &BoardWakeOutbox, entry: OutboxEntry) -> Result<(), String> {
    let wake = entry.wake;
    let body = PeerRpcBody::BoardPushWake { wake: wake.clone() };
    let sent = board_peer_rpc(host, &entry.node, body, SEND_WAIT).await;
    let verdict = match &sent {
        Ok(_) => None,
        Err(BoardPeerError::UnsupportedPeer) => Some(DeadReason::Unsupported),
        Err(e) if !e.retryable() => Some(match e.reason() {
            "stale_generation" => DeadReason::Stale,
            "expired" => DeadReason::Expired,
            _ => DeadReason::Refused,
        }),
        Err(_) => None,
    };
    let (outbox, id, delivered) = (outbox.clone(), wake.wake_id.clone(), sent.is_ok());
    tokio::task::spawn_blocking(move || match (delivered, verdict) {
        (true, _) => outbox.acked(&id).map(drop),
        (false, Some(reason)) => outbox.dead_letter(&id, reason, now_ms()).map(drop),
        (false, None) => outbox.retry(&id, now_ms()).map(drop),
    })
    .await
    .map_err(|_| "board wake outbox interrupted")?
    .map_err(|e| e.to_string())?;
    if !delivered {
        return Ok(());
    }
    // The receiver holds its receipt: the board stops offering this wake, and the waiters folded
    // into it first, so what a crash leaves owed is this wake's own id.
    let board = wake.board_id.clone();
    host.board()
        .with_store(move |s| {
            let merged = (s.owed_wakes(&board)?.into_iter())
                .find(|w| w.thread == wake.thread_id && is_cause(&w.confirm, &wake.cause));
            if let Some(merged) = merged {
                s.confirm_folded(&merged)?;
            }
            match wake.cause {
                BoardWakeCause::Waiter { waiter_id, .. } => {
                    s.close_waiter(&board, &waiter_id, "woken_remote").map(drop)
                }
                BoardWakeCause::Delivery {
                    event_id,
                    member_id,
                    ..
                } => s.mark_accepted(&board, &event_id, &member_id).map(drop),
            }
        })
        .await
        .map_err(|e| e.to_string())
}

/// The push wake cause of a board wake's confirm, and when it stops being sent.
fn cause_of(confirm: &WakeConfirm, now: u64) -> Option<(BoardWakeCause, u64)> {
    match confirm {
        WakeConfirm::Waiter(waiter) | WakeConfirm::Timeout(waiter) => {
            let cause = BoardWakeCause::Waiter {
                waiter_id: waiter.waiter_id.clone(),
                after_seq: waiter.after_seq,
            };
            Some((cause, waiter.expires_at_ms))
        }
        WakeConfirm::Delivery(d) => {
            let cause = BoardWakeCause::Delivery {
                event_id: d.event_id.clone(),
                member_id: d.member_id.clone(),
                urgent: d.urgent,
            };
            Some((cause, now.saturating_add(MENTION_TTL_MS)))
        }
        WakeConfirm::Doorbell => None,
    }
}

/// Whether a board wake's own confirm is the one a push wake was sent for.
fn is_cause(confirm: &WakeConfirm, cause: &BoardWakeCause) -> bool {
    match (confirm, cause) {
        (
            WakeConfirm::Waiter(w) | WakeConfirm::Timeout(w),
            BoardWakeCause::Waiter { waiter_id, .. },
        ) => w.waiter_id == *waiter_id,
        (
            WakeConfirm::Delivery(d),
            BoardWakeCause::Delivery {
                event_id,
                member_id,
                ..
            },
        ) => d.event_id == *event_id && d.member_id == *member_id,
        _ => false,
    }
}

#[cfg(test)]
#[path = "board_wake_tests.rs"]
mod tests;
