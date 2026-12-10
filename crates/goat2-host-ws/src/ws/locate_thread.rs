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

/// Machines a [ThreadLocation] names in owners or unreachable (the contract's wire cap, subscribe.rs).
const MAX_PEERS: usize = 16;
const CACHE_CAP: usize = 512;
/// Overall wall-clock budget for one locate fan-out.
const LOCATE_DEADLINE: Duration = Duration::from_secs(8);
/// Per-machine probe budget (dial, hello, one thread answer).
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);

/// Probes one locate runs at once: one per 12 candidates, between 4 and 8, so 100 machines are asked in about 13
/// rounds inside [LOCATE_DEADLINE].
fn probe_concurrency(candidates: usize) -> usize {
    candidates.div_ceil(12).clamp(4, 8)
}

/// Peer streams all running locates may hold at once. The probe path (PenPeerDialer::open_rpc_stream) opens Pen
/// streams without the mesh dial gate, so this keeps the total where it was before the width grew (4 probes times
/// the admitted locates); a probe waits here outside its own [PROBE_TIMEOUT].
static LOCATE_DIALS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(32);

/// The order machines are asked in, best first: a machine whose card projection already knows the thread, then
/// machines with running or waiting work, then online ones, then the rest; within a rank the most recently seen
/// first, then node id. A fleet of 100 is asked in this order inside [LOCATE_DEADLINE] instead of being refused.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ProbeRank {
    rank: u8,
    newest_first: std::cmp::Reverse<Option<String>>,
    node_id: String,
}

fn fleet_rank(entry: &goat2_contracts::FleetMachine) -> ProbeRank {
    // Either signal counts: host-maintained work counts, or the sample's admission (running + waiting).
    let busy = entry
        .work
        .as_ref()
        .is_some_and(|w| w.running.saturating_add(w.attention) > 0)
        || entry
            .sample
            .as_ref()
            .is_some_and(|s| s.admission.running.saturating_add(s.admission.waiting) > 0);
    let rank = if busy {
        1
    } else if entry.status.state == goat2_contracts::MachineState::Online {
        2
    } else {
        3
    };
    ProbeRank {
        rank,
        newest_first: std::cmp::Reverse(entry.status.last_seen_at.clone()),
        node_id: entry.status.machine.node_id.clone(),
    }
}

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
        if value.unreachable.is_some() || value.unreachable_omitted.is_some() {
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

/// The answer: owners and unreachable machines sorted by node id; `unreachable` keeps its first [MAX_PEERS] entries
/// (the caller passes them best ranked first) and `unreachableOmitted` counts the rest.
fn fold(
    id: ThreadId,
    mut owners: Vec<MachineRef>,
    mut unreachable: Vec<MachineRef>,
) -> ThreadLocation {
    let mut seen = std::collections::BTreeSet::new();
    unreachable.retain(|m| seen.insert(m.node_id.clone()));
    let omitted = unreachable.len().saturating_sub(MAX_PEERS);
    unreachable.truncate(MAX_PEERS);
    owners.sort_by(|a, b| a.node_id.cmp(&b.node_id));
    owners.dedup_by(|a, b| a.node_id == b.node_id);
    unreachable.sort_by(|a, b| a.node_id.cmp(&b.node_id));
    owners.truncate(MAX_PEERS);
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
        unreachable_omitted: (omitted > 0).then(|| u32::try_from(omitted).unwrap_or(u32::MAX)),
        outcome,
    }
}

/// The read key's arguments: the locate frame without its reqId.
fn read_args(frame: &ClientFrame) -> serde_json::Result<serde_json::Value> {
    let mut args = serde_json::to_value(frame)?;
    if let Some(object) = args.as_object_mut() {
        object.remove("reqId");
    }
    Ok(args)
}

/// The answer to a locate frame that could not be turned into read-key arguments.
fn unreadable(req_id: String) -> HostFrame {
    HostFrame::command_err(
        req_id,
        crate::api::command_error(
            crate::api::Reason::InvalidRequest,
            "this thread location request could not be read",
        ),
    )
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
    let Ok(args) = read_args(frame) else {
        return unreadable(req_id.clone());
    };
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
    let args = read_args(&frame);
    let ClientFrame::LocateThread {
        req_id,
        client_request_id,
        thread_id,
    } = frame
    else {
        unreachable!()
    };
    let Ok(args) = args else {
        return unreadable(req_id);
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
            unreachable_omitted: None,
        });
    }
    let mut candidates: BTreeMap<String, (ProbeRank, MachineRef)> = BTreeMap::new();
    if let Some(Ok(fleet)) = host.fleet() {
        for entry in fleet.machines {
            let rank = fleet_rank(&entry);
            let machine = entry.status.machine;
            candidates.insert(machine.node_id.clone(), (rank, machine));
        }
    }
    let mut owners = Vec::new();
    if let Some(cards) = host.remote_cards() {
        for (machine, held) in cards.thread_machines(&id) {
            let machine = (*machine).clone();
            if held {
                owners.push(machine.clone());
            }
            let rank = ProbeRank {
                rank: 0,
                newest_first: std::cmp::Reverse(None),
                node_id: machine.node_id.clone(),
            };
            candidates.insert(machine.node_id.clone(), (rank, machine));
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
    // Every candidate is asked, best first (a fleet of 100: no refusal, no fixed first 16); what the deadline leaves
    // unanswered is reported as unreachable, best ranked first within the wire cap.
    let mut candidates: Vec<(ProbeRank, MachineRef)> = candidates.into_values().collect();
    candidates.sort_by(|a, b| a.0.cmp(&b.0));
    let order: BTreeMap<String, ProbeRank> = candidates
        .iter()
        .map(|(rank, m)| (m.node_id.clone(), rank.clone()))
        .collect();
    let concurrency = probe_concurrency(candidates.len());
    let mut pending: BTreeMap<_, _> = candidates
        .iter()
        .map(|(_, m)| (m.node_id.clone(), m.clone()))
        .collect();
    let dialer = host.peer_dialer();
    let mut results = stream::iter(candidates.into_iter().map(|(_, machine)| {
        let dialer = dialer.clone();
        let id = id.clone();
        async move {
            let held = match dialer {
                Some(dialer) => match LOCATE_DIALS.acquire().await {
                    Ok(_permit) => timeout(PROBE_TIMEOUT, probe(&*dialer, &machine, &id))
                        .await
                        .ok()
                        .flatten(),
                    Err(_) => None,
                },
                None => None,
            };
            (machine, held)
        }
    }))
    .buffer_unordered(concurrency);
    let deadline = Instant::now() + LOCATE_DEADLINE;
    let mut unreachable = Vec::new();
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
    unreachable.sort_by(|a, b| order.get(&a.node_id).cmp(&order.get(&b.node_id)));
    // fold keeps the best ranked MAX_PEERS and counts the rest (the person learns how many more did not answer).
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

    fn fleet_entry(
        node: &str,
        state: &str,
        running: Option<u32>,
        seen: Option<&str>,
    ) -> goat2_contracts::FleetMachine {
        let mut status =
            serde_json::json!({"machine": {"nodeId": node, "name": node}, "state": state});
        if let Some(seen) = seen {
            status["lastSeenAt"] = serde_json::json!(seen);
        }
        let mut entry = serde_json::json!({"status": status});
        if let Some(running) = running {
            entry["work"] = serde_json::json!({"running": running, "attention": 0, "agents": []});
        }
        serde_json::from_value(entry).unwrap()
    }

    /// Fleet of 100 (owner 2026-12-05, docs/lanes/goat2_fleet_scale_100.md H9): machines with running or waiting work
    /// are asked first, then online ones by most recent sighting, then the rest; the probe width grows with the fleet.
    #[test]
    fn a_fleet_of_100_is_asked_busy_first_then_online_newest_first() {
        let mut entries = Vec::new();
        for n in 0..100u32 {
            let node = format!("m{n:03}");
            let entry = match n % 10 {
                0 => fleet_entry(&node, "online", Some(2), Some("2026-12-05T00:00:00Z")),
                9 => fleet_entry(&node, "offline", None, Some("2026-12-05T09:00:00Z")),
                _ => fleet_entry(
                    &node,
                    "online",
                    Some(0),
                    Some(&format!("2026-12-05T0{}:00:00Z", n % 10)),
                ),
            };
            entries.push(entry);
        }
        let mut ranked: Vec<_> = entries.iter().map(fleet_rank).collect();
        ranked.sort();
        let busy: Vec<_> = ranked[..10].iter().map(|r| r.node_id.clone()).collect();
        assert_eq!(
            busy,
            (0..10)
                .map(|n| format!("m{:03}", n * 10))
                .collect::<Vec<_>>()
        );
        assert!(ranked[..10].iter().all(|r| r.rank == 1));
        assert!(ranked[10..90].iter().all(|r| r.rank == 2));
        assert_eq!(ranked[10].node_id, "m008", "newest online sighting first");
        assert!(
            ranked[90..].iter().all(|r| r.rank == 3),
            "offline machines last"
        );
        assert_eq!(probe_concurrency(3), 4);
        assert_eq!(probe_concurrency(23), 4);
        assert_eq!(probe_concurrency(100), 8);
        assert_eq!(probe_concurrency(1000), 8);
    }

    /// Fleet of 100 (docs/lanes/goat2_fleet_scale_100.md H9 fix-forward): 99 machines that did not answer come back
    /// as the 16 best ranked by name plus a count of the 83 others, never a silent cut; such an answer is not cached.
    #[test]
    fn unreachable_past_the_wire_cap_is_counted_and_keeps_the_best_ranked() {
        let ranked: Vec<_> = (0..99u32)
            .map(|n| machine(&format!("z{:03}", 98 - n)))
            .collect();
        let mut with_repeat = ranked.clone();
        with_repeat.push(machine("z098"));
        let found = fold(id("t"), vec![], with_repeat);
        assert_eq!(found.outcome, ThreadLocationOutcome::NotFound);
        let listed = found.unreachable.clone().unwrap();
        assert_eq!(listed.len(), MAX_PEERS);
        assert_eq!(
            listed[0].node_id, "z083",
            "the 16 best ranked, sorted by node id"
        );
        assert_eq!(listed[15].node_id, "z098");
        assert_eq!(found.unreachable_omitted, Some(83));
        let wire = serde_json::to_value(&found).unwrap();
        assert_eq!(wire["unreachableOmitted"], 83);
        let cache = Cache::default();
        cache.put(&found);
        assert!(cache.get(&id("t")).is_none());
        let under = fold(id("u"), vec![], ranked[..16].to_vec());
        assert_eq!(under.unreachable_omitted, None);
        assert!(
            serde_json::to_value(&under)
                .unwrap()
                .get("unreachableOmitted")
                .is_none()
        );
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
