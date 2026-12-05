//! Locate a thread on this host or directly bound peers, without forwarding the query.
use super::{
    WsHost,
    peer::{MESH_CAP_UI_THREAD_VIEW, PEER_THREAD_PATH},
    peer_open::open_capable,
};
use futures_util::{SinkExt, StreamExt, stream};
use goat2_contracts::{
    ClientFrame, CommandValue, HostFrame, MachineRef, ThreadId, ThreadLocation,
    ThreadLocationOutcome,
};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::{Instant, timeout, timeout_at};
use tokio_tungstenite::tungstenite::Message;

const MAX_PEERS: usize = 16;
const CACHE_CAP: usize = 512;

#[derive(Default)]
pub(super) struct Cache(Mutex<VecDeque<(ThreadId, Instant, ThreadLocation)>>);
impl Cache {
    fn get(&self, id: &ThreadId) -> Option<ThreadLocation> {
        let mut entries = self.0.lock().unwrap_or_else(|e| e.into_inner());
        entries.retain(|(_, expiry, _)| *expiry > Instant::now());
        entries
            .iter()
            .find(|(key, _, _)| key == id)
            .map(|(_, _, value)| value.clone())
    }
    fn discard(&self, id: &ThreadId) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|(key, _, _)| key != id);
    }
    fn put(&self, value: &ThreadLocation) {
        let mut entries = self.0.lock().unwrap_or_else(|e| e.into_inner());
        entries.retain(|(key, expiry, _)| *key != value.thread_id && *expiry > Instant::now());
        if value.unreachable.is_some() {
            return;
        }
        let ttl = match value.outcome {
            ThreadLocationOutcome::Remote => Duration::from_secs(60),
            ThreadLocationOutcome::NotFound => Duration::from_secs(30),
            _ => return,
        };
        if entries.len() == CACHE_CAP {
            entries.pop_front();
        }
        entries.push_back((value.thread_id.clone(), Instant::now() + ttl, value.clone()));
    }
}

fn fold(
    id: ThreadId,
    mut owners: Vec<MachineRef>,
    mut unreachable: Vec<MachineRef>,
) -> ThreadLocation {
    owners.sort_by(|a, b| a.node_id.cmp(&b.node_id));
    owners.dedup_by(|a, b| a.node_id == b.node_id);
    unreachable.sort_by(|a, b| a.node_id.cmp(&b.node_id));
    unreachable.dedup_by(|a, b| a.node_id == b.node_id);
    owners.truncate(MAX_PEERS);
    unreachable.truncate(MAX_PEERS);
    let outcome = match owners.len() {
        0 => ThreadLocationOutcome::NotFound,
        1 => ThreadLocationOutcome::Remote,
        _ => ThreadLocationOutcome::Ambiguous,
    };
    ThreadLocation {
        thread_id: id,
        machine: if owners.len() == 1 {
            Some(owners[0].clone())
        } else {
            None
        },
        owners: if owners.len() > 1 { Some(owners) } else { None },
        unreachable: if unreachable.is_empty() {
            None
        } else {
            Some(unreachable)
        },
        outcome,
    }
}

/// Reserve the read key before returning an admission refusal.
pub(super) async fn busy(host: &dyn WsHost, frame: &ClientFrame) -> HostFrame {
    let ClientFrame::LocateThread {
        req_id,
        client_request_id,
        ..
    } = frame
    else {
        unreachable!()
    };
    let mut args = serde_json::to_value(frame).expect("client frame serializes");
    if let Some(object) = args.as_object_mut() {
        object.remove("reqId");
    }
    if let Err(error) = host.reserve_read(client_request_id, args).await {
        return HostFrame::command_err(req_id.clone(), error);
    }
    HostFrame::command_err(
        req_id.clone(),
        goat2_contracts::CommandError {
            code: goat2_contracts::AgentSurfaceErrorCode::ResourceExhausted,
            reason: "busy".into(),
            message: "Too many thread locations are running; try again".into(),
            retryable: true,
            details: None,
        },
    )
}

pub(super) async fn serve(
    host: Arc<dyn WsHost>,
    cache: Arc<Cache>,
    frame: ClientFrame,
) -> HostFrame {
    let mut args = serde_json::to_value(&frame).expect("client frame serializes");
    if let Some(object) = args.as_object_mut() {
        object.remove("reqId");
    }
    let ClientFrame::LocateThread {
        req_id,
        client_request_id,
        thread_id,
    } = frame
    else {
        unreachable!()
    };
    if let Err(error) = host.reserve_read(&client_request_id, args).await {
        return HostFrame::command_err(req_id, error);
    }
    let location = match locate(&*host, &cache, thread_id).await {
        Ok(location) => location,
        Err(error) => return HostFrame::command_err(req_id, error),
    };
    if location.outcome == ThreadLocationOutcome::Remote
        && let Some(machine) = &location.machine
        && let Some(cards) = host.remote_cards()
    {
        cards.pin_thread(&machine.node_id, location.thread_id.clone());
    }
    HostFrame::command_ok(
        req_id,
        CommandValue {
            thread_location: Some(Box::new(location)),
            ..Default::default()
        },
    )
}

async fn locate(
    host: &dyn WsHost,
    cache: &Cache,
    id: ThreadId,
) -> Result<ThreadLocation, goat2_contracts::CommandError> {
    if host.store().card(&id).is_some() {
        return Ok(ThreadLocation {
            thread_id: id,
            outcome: ThreadLocationOutcome::Local,
            machine: None,
            owners: None,
            unreachable: None,
        });
    }
    let mut candidates = BTreeMap::new();
    if let Some(Ok(fleet)) = host.fleet() {
        for entry in fleet.machines {
            let machine = entry.status.machine;
            candidates.insert(machine.node_id.clone(), machine);
        }
    }
    let mut owners = Vec::new();
    if let Some(cards) = host.remote_cards() {
        for (machine, held) in cards.thread_machines(&id) {
            let machine = (*machine).clone();
            if held {
                owners.push(machine.clone());
            }
            candidates.insert(machine.node_id.clone(), machine);
        }
    }
    if owners.is_empty()
        && let Some(found) = cache.get(&id)
    {
        return Ok(found);
    }
    if !owners.is_empty() {
        cache.discard(&id);
    }
    for owner in &owners {
        candidates.remove(&owner.node_id);
    }
    if let Some(local) = host.this_machine() {
        candidates.remove(&local.node_id);
    }
    let mut candidates: Vec<_> = candidates.into_values().collect();
    let unasked = if candidates.len() > MAX_PEERS {
        candidates.split_off(MAX_PEERS)
    } else {
        Vec::new()
    };
    if unasked.len() > MAX_PEERS {
        return Err(goat2_contracts::CommandError {
            code: goat2_contracts::AgentSurfaceErrorCode::ResourceExhausted,
            reason: "too_many_machines".into(),
            message: "Too many linked machines to locate this thread safely".into(),
            retryable: true,
            details: None,
        });
    }
    let mut pending: BTreeMap<_, _> = candidates
        .iter()
        .map(|m| (m.node_id.clone(), m.clone()))
        .collect();
    let dialer = host.peer_dialer();
    let mut results = stream::iter(candidates.into_iter().map(|machine| {
        let dialer = dialer.clone();
        let id = id.clone();
        async move {
            let held = match dialer {
                Some(dialer) => timeout(Duration::from_secs(3), probe(&*dialer, &machine, &id))
                    .await
                    .ok()
                    .flatten(),
                None => None,
            };
            (machine, held)
        }
    }))
    .buffer_unordered(4);
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut unreachable = unasked;
    while let Ok(Some((machine, held))) = timeout_at(deadline, results.next()).await {
        pending.remove(&machine.node_id);
        match held {
            Some(Some(owner)) => owners.push(owner),
            Some(None) => {}
            None => unreachable.push(machine),
        }
    }
    drop(results);
    unreachable.extend(pending.into_values());
    unreachable.truncate(MAX_PEERS);
    let result = fold(id, owners, unreachable);
    cache.put(&result);
    Ok(result)
}

async fn probe(
    dialer: &dyn crate::mcp::remote_dispatch::PeerDialer,
    machine: &MachineRef,
    id: &ThreadId,
) -> Option<Option<MachineRef>> {
    let mut opened = open_capable(dialer, machine, PEER_THREAD_PATH, MESH_CAP_UI_THREAD_VIEW)
        .await
        .ok()?;
    if opened.hello.machine.node_id != machine.node_id {
        return None;
    }
    let sub = "locate";
    let request = serde_json::json!({"type":"subscribe_thread","subId":sub,"threadId":id,"maxTurns":1,"maxBytes":4096,"acceptBatches":true});
    opened
        .socket
        .send(Message::Text(request.to_string().into()))
        .await
        .ok()?;
    let result = loop {
        let message = opened.socket.next().await?.ok()?;
        let Message::Text(text) = message else {
            continue;
        };
        let value: serde_json::Value = serde_json::from_str(&text).ok()?;
        let kind = value.get("type").and_then(|v| v.as_str())?;
        if kind == "ping" {
            let pong = serde_json::json!({"type":"pong","at":value.get("at")?});
            opened
                .socket
                .send(Message::Text(pong.to_string().into()))
                .await
                .ok()?;
            continue;
        }
        if kind == "error" {
            break None;
        }
        if value.get("subId").and_then(|v| v.as_str()) != Some(sub) {
            continue;
        }
        if kind == "thread_reset"
            && value.get("reason").and_then(|v| v.as_str()) == Some("thread_missing")
        {
            break Some(false);
        }
        if matches!(
            kind,
            "thread_reset"
                | "thread_event"
                | "thread_event_batch"
                | "thread_caught_up"
                | "thread_usage"
                | "agent_cursor"
                | "item_started"
                | "text_append"
        ) {
            break Some(true);
        }
    };
    let unsub = serde_json::json!({"type":"unsubscribe","subId":sub});
    let _ = opened
        .socket
        .send(Message::Text(unsub.to_string().into()))
        .await;
    let _ = opened.socket.close(None).await;
    result.map(|held| held.then_some(opened.hello.machine))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn machine(id: &str) -> MachineRef {
        MachineRef {
            node_id: id.into(),
            name: id.into(),
        }
    }
    fn id(s: &str) -> ThreadId {
        serde_json::from_value(serde_json::json!(s)).unwrap()
    }

    #[test]
    fn fold_fails_closed_on_multiple_owners_and_retains_unreachable() {
        let found = fold(
            id("t"),
            vec![machine("b"), machine("a")],
            vec![machine("c")],
        );
        assert_eq!(found.outcome, ThreadLocationOutcome::Ambiguous);
        assert!(found.machine.is_none());
        assert_eq!(found.owners.unwrap(), vec![machine("a"), machine("b")]);
        assert_eq!(found.unreachable.unwrap(), vec![machine("c")]);
        let one = fold(id("t"), vec![machine("a"), machine("a")], vec![]);
        assert_eq!(one.outcome, ThreadLocationOutcome::Remote);
        assert!(one.owners.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn incomplete_remote_is_not_cached_and_complete_remote_expires_after_a_minute() {
        let cache = Cache::default();
        cache.put(&fold(id("partial"), vec![machine("a")], vec![]));
        cache.put(&fold(id("partial"), vec![machine("a")], vec![machine("b")]));
        assert!(cache.get(&id("partial")).is_none());
        cache.put(&fold(id("complete"), vec![machine("a")], vec![]));
        tokio::time::advance(Duration::from_secs(61)).await;
        assert!(cache.get(&id("complete")).is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn cache_expires_and_only_keeps_allowed_results_with_a_fixed_cap() {
        let cache = Cache::default();
        let remote = fold(id("remote"), vec![machine("a")], vec![]);
        cache.put(&remote);
        let missing = fold(id("missing"), vec![], vec![]);
        cache.put(&missing);
        let incomplete = fold(id("incomplete"), vec![], vec![machine("a")]);
        cache.put(&incomplete);
        let ambiguous = fold(id("ambiguous"), vec![machine("a"), machine("b")], vec![]);
        cache.put(&ambiguous);
        assert!(cache.get(&id("incomplete")).is_none());
        assert!(cache.get(&id("ambiguous")).is_none());
        tokio::time::advance(Duration::from_secs(31)).await;
        assert!(cache.get(&id("missing")).is_none());
        assert!(cache.get(&id("remote")).is_some());
        tokio::time::advance(Duration::from_secs(30)).await;
        assert!(cache.get(&id("remote")).is_none());
        for n in 0..=CACHE_CAP {
            cache.put(&fold(id(&format!("t{n}")), vec![], vec![]));
        }
        assert!(cache.get(&id("t0")).is_none());
        assert!(cache.get(&id("t512")).is_some());
    }
}
