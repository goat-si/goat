//! Decisions of threads launched on other machines.
//!
//! Split out of `remote_dispatch.rs` (PART_HOT W3 slice 5); items keep their `remote_dispatch::` paths.

use super::*;

// ------------------------------------------------------------------ Remote decisions

/// What a remote `decision.list` read on other machines: their items (each naming its machine),
/// their damaged threads, and the machines that could not be read (v1
/// `DecisionListResult.unavailableHosts`).
#[derive(Debug, Default)]
pub(crate) struct RemoteDecisions {
    pub items: Vec<goat2_contracts::DecisionItem>,
    pub unreadable: Vec<ThreadId>,
    pub unavailable_hosts: Vec<Value>,
    /// A machine has more items after its page.
    pub truncated: bool,
}

/// A machine where a thread launched workers (`thread.launch` / `task.create` with `host`).
#[derive(Debug, Clone)]
pub(super) struct LaunchMachine {
    node_id: String,
    name: String,
    threads: Vec<ThreadId>,
}

impl RemoteDispatchService {
    /// The machines where `caller` launched threads, from this host's dispatched ledger.
    pub(super) fn launch_machines(&self, caller: &ThreadId) -> Vec<LaunchMachine> {
        let guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let mut out: Vec<LaunchMachine> = Vec::new();
        for d in guard.persisted.dispatched.values() {
            if &d.origin_thread_id != caller {
                continue;
            }
            let Some(thread) = &d.remote_thread_id else {
                continue;
            };
            match out.iter_mut().find(|m| m.node_id == d.remote_peer_node_id) {
                Some(m) if m.threads.contains(thread) => {}
                Some(m) => m.threads.push(thread.clone()),
                None => out.push(LaunchMachine {
                    node_id: d.remote_peer_node_id.clone(),
                    name: d.remote_peer_name.clone(),
                    threads: vec![thread.clone()],
                }),
            }
        }
        out.sort_by(|a, b| a.node_id.cmp(&b.node_id));
        out
    }
}

/// The machine that holds decision `id` for `caller`: None = this host. An explicit `host` wins
/// (this host's name or node id means here); otherwise the caller's launch on another machine
/// that owns the item's thread, else here (where an unknown id is not found).
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP and peer handlers' answer type (moved unchanged)
pub(crate) fn decision_machine(
    host: &Host,
    caller: &Caller,
    id: &str,
    requested: Option<&str>,
) -> Result<Option<String>, SurfaceResult> {
    if requested.is_some() {
        return resolve_target_host(host, requested);
    }
    let Some((thread, _)) = crate::bot::decisions::parse_id(id) else {
        return Ok(None);
    };
    Ok(host
        .inner
        .mesh
        .remote_dispatch()
        .launch_machines(&caller.thread_id)
        .into_iter()
        .find(|m| m.threads.contains(&thread))
        .map(|m| m.node_id))
}

/// One decision RPC to `machine` for `caller`: its run must be live (checked before the network,
/// no fence held across it), and the machine must serve [MESH_CAP_REMOTE_DECISIONS]. Answers the
/// result value and the machine as the handshake proved it.
pub(super) async fn decision_rpc(
    host: &Host,
    caller: &Caller,
    machine: &str,
    body: PeerRpcBody,
) -> Result<(Value, MachineRef), SurfaceResult> {
    verify_caller_active(host, caller).await?;
    let mut client =
        open_and_handshake_peer_rpc(host.inner.mesh.remote_dispatch(), machine).await?;
    if !client.supports_remote_decisions {
        // An older peer would refuse the operation as a bad frame; nothing was sent.
        return Err(SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "remote_outdated",
            format!(
                "Update GOAT 2 on {} to read and answer its threads' decisions from another machine; the person can answer them in its inbox",
                client.peer_name
            ),
            false,
        ));
    }
    client.stamp(caller_brain_stamp(host, caller)?).await?;
    let proved = client.peer_machine.clone();
    let (resp, _, _) = send_peer_rpc(client, body).await?;
    if resp.ok {
        Ok((resp.value.unwrap_or_else(|| json!({})), proved))
    } else {
        Err(resp.into_surface())
    }
}

/// The decision items of a peer's answer, each naming that machine (never what the peer says).
pub(super) fn remote_items(
    value: &Value,
    key: &str,
    machine: &MachineRef,
) -> Option<Vec<goat2_contracts::DecisionItem>> {
    let raw = value.get(key)?.clone();
    let mut items: Vec<goat2_contracts::DecisionItem> = match key {
        "item" => vec![serde_json::from_value(raw).ok()?],
        _ => serde_json::from_value(raw).ok()?,
    };
    for item in &mut items {
        item.machine = Some(machine.clone());
    }
    Some(items)
}

pub(super) fn remote_decision_error(machine: &str) -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::Internal,
        "remote_error",
        format!("{machine} answered with decisions this host cannot read"),
        true,
    )
}

/// `decision.list` on the machines where `caller` launched workers (all of them, or only `only`).
pub(crate) async fn decision_list_launched(
    host: &Host,
    caller: &Caller,
    only: Option<&str>,
    status: Option<goat2_contracts::DecisionStatus>,
    cursor: Option<&str>,
    limit: u32,
) -> RemoteDecisions {
    let mut machines = host
        .inner
        .mesh
        .remote_dispatch()
        .launch_machines(&caller.thread_id);
    if let Some(only) = only {
        machines.retain(|m| m.node_id == only || m.name == only);
        if machines.is_empty() {
            machines.push(LaunchMachine {
                node_id: only.to_owned(),
                name: only.to_owned(),
                threads: Vec::new(),
            });
        }
    }
    let mut out = RemoteDecisions::default();
    if machines.is_empty() {
        return out;
    }
    let mode = match remote_send_ceiling(host, caller) {
        Ok(mode) => mode,
        Err(e) => {
            for m in &machines {
                out.unavailable_hosts.push(unavailable_host(&m.name, &e));
            }
            return out;
        }
    };
    let calls = machines.iter().map(|m| {
        // Each machine answers the same page (after the cursor, at most limit), so the first
        // limit items of all of them together are the page, and none is skipped.
        let body = PeerRpcBody::DecisionList {
            caller_thread_id: caller.thread_id.clone(),
            caller_runtime_mode: mode.clone(),
            status,
            cursor: cursor.map(str::to_owned),
            limit: Some(limit),
        };
        async move { (m, decision_rpc(host, caller, &m.node_id, body).await) }
    });
    for (m, result) in futures_util::future::join_all(calls).await {
        match result {
            Ok((value, machine)) => match remote_items(&value, "items", &machine) {
                Some(items) => {
                    out.items.extend(items);
                    out.truncated |= value.get("truncated") == Some(&Value::Bool(true));
                    if let Some(unreadable) = value
                        .get("unreadable")
                        .and_then(|u| serde_json::from_value::<Vec<ThreadId>>(u.clone()).ok())
                    {
                        out.unreadable.extend(unreadable);
                    }
                }
                None => out
                    .unavailable_hosts
                    .push(unavailable_host(&m.name, &remote_decision_error(&m.name))),
            },
            Err(e) => out.unavailable_hosts.push(unavailable_host(&m.name, &e)),
        }
    }
    out
}

/// v1 `DecisionListResult.unavailableHosts` row.
pub(super) fn unavailable_host(name: &str, e: &SurfaceResult) -> Value {
    match e {
        SurfaceResult::Error { error } => {
            json!({"host": name, "code": error.reason, "message": error.message})
        }
        _ => json!({"host": name, "code": "host_unavailable", "message": "not read"}),
    }
}

/// `decision.read` of an item of a thread `caller` launched on `machine`.
pub(crate) async fn decision_read_remote(
    host: &Host,
    caller: &Caller,
    machine: &str,
    id: String,
) -> SurfaceResult {
    let mode = match remote_send_ceiling(host, caller) {
        Ok(mode) => mode,
        Err(e) => return e,
    };
    let body = PeerRpcBody::DecisionRead {
        caller_thread_id: caller.thread_id.clone(),
        caller_runtime_mode: mode,
        id,
    };
    match decision_rpc(host, caller, machine, body).await {
        Ok((value, proved)) => match remote_items(&value, "item", &proved) {
            Some(mut items) if items.len() == 1 => {
                SurfaceResult::ok(json!({ "item": items.remove(0), "host": proved.name }))
            }
            _ => remote_decision_error(machine),
        },
        Err(e) => e,
    }
}

/// `decision.answer` of an item of a thread `caller` launched on `machine`: that machine checks
/// it against its full stored request with a local parent's rules and records it.
pub(crate) async fn decision_answer_remote(
    host: &Host,
    caller: &Caller,
    machine: &str,
    mut input: goat2_contracts::DecisionAnswerInput,
) -> SurfaceResult {
    let mode = match remote_send_ceiling(host, caller) {
        Ok(mode) => mode,
        Err(e) => return e,
    };
    input.host = None;
    let body = PeerRpcBody::DecisionAnswer {
        caller_thread_id: caller.thread_id.clone(),
        caller_runtime_mode: mode,
        caller_thread_title: host
            .inner
            .store
            .card(&caller.thread_id)
            .map(|c| clamp_chars(&c.title, CARD_TITLE_MAX_CHARS)),
        input,
    };
    match decision_rpc(host, caller, machine, body).await {
        Ok((mut value, proved)) => {
            if let Some(obj) = value.as_object_mut() {
                obj.insert("host".to_owned(), json!(proved.name));
            }
            SurfaceResult::ok(value)
        }
        Err(e) => e,
    }
}

/// The threads `caller_thread_id` on `peer` launched here, each with the mode its decisions may
/// be answered up to: the launch's ceiling and the caller's mode now, the stricter (a local
/// parent's limit is its own mode, [crate::bot::decisions] `caller_limit`).
pub(super) fn launched_here(
    host: &Host,
    peer: &Peer,
    caller_thread_id: &ThreadId,
    caller_mode: &RuntimeMode,
) -> Vec<crate::bot::decisions::Launched> {
    let bindings: Vec<RemoteOriginBinding> = {
        let guard = host
            .inner
            .mesh
            .remote_dispatch()
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        guard
            .persisted
            .origin_bindings
            .values()
            .filter(|b| {
                b.origin_peer_node_id == peer.node_id && &b.origin_thread_id == caller_thread_id
            })
            .cloned()
            .collect()
    };
    bindings
        .into_iter()
        .filter_map(|b| {
            let card = host.inner.store.card(&b.thread_id)?;
            Some(crate::bot::decisions::Launched {
                card,
                limit: strictest_runtime_mode(b.runtime_mode_ceiling, Some(caller_mode.clone())),
                launcher_title: b.origin_thread_title,
            })
        })
        .collect()
}

/// Peer side of a remote `decision.list`: only the launcher's own launches here.
pub(super) async fn handle_remote_decision_list(
    host: &Host,
    peer: &Peer,
    caller_thread_id: ThreadId,
    caller_runtime_mode: RuntimeMode,
    status: Option<goat2_contracts::DecisionStatus>,
    cursor: Option<String>,
    limit: Option<u32>,
) -> SurfaceResult {
    if let Err(e) = authorize_bound_peer(host, peer, &caller_thread_id) {
        return e;
    }
    let launched = launched_here(host, peer, &caller_thread_id, &caller_runtime_mode);
    let host2 = host.clone();
    let read = tokio::task::spawn_blocking(move || {
        crate::bot::decisions::launched_items(
            &host2,
            &launched,
            &caller_thread_id,
            status,
            cursor.as_deref(),
            limit,
        )
    })
    .await;
    match read {
        Ok(Ok((read, truncated))) => SurfaceResult::ok(json!({
            "items": read.items,
            "truncated": truncated,
            "unreadable": read.unreadable,
        })),
        Ok(Err(e)) => *e,
        Err(e) => SurfaceResult::err(ErrorCode::Internal, "internal", e.to_string(), false),
    }
}

/// Peer side of a remote `decision.read`.
pub(super) fn handle_remote_decision_read(
    host: &Host,
    peer: &Peer,
    caller_thread_id: ThreadId,
    caller_runtime_mode: RuntimeMode,
    id: String,
) -> SurfaceResult {
    if let Err(e) = authorize_bound_peer(host, peer, &caller_thread_id) {
        return e;
    }
    let launched = launched_here(host, peer, &caller_thread_id, &caller_runtime_mode);
    match crate::bot::decisions::find_launched(host, &launched, &id) {
        Ok(item) => SurfaceResult::ok(json!({
            "item": crate::bot::decisions::wire_item(item),
        })),
        Err(e) => *e,
    }
}

/// Peer side of a remote `decision.answer`: the launcher answers as a local parent would (never
/// an approval or sign-in, never a question above its mode), recorded with its title and machine.
pub(super) async fn handle_remote_decision_answer(
    host: &Host,
    peer: &Peer,
    caller_thread_id: ThreadId,
    caller_runtime_mode: RuntimeMode,
    caller_thread_title: Option<String>,
    input: goat2_contracts::DecisionAnswerInput,
) -> SurfaceResult {
    if let Err(e) = authorize_bound_peer(host, peer, &caller_thread_id) {
        return e;
    }
    let launched = launched_here(host, peer, &caller_thread_id, &caller_runtime_mode);
    let item = match crate::bot::decisions::find_launched(host, &launched, &input.id) {
        Ok(item) => item,
        Err(e) => return *e,
    };
    let title = launched
        .iter()
        .find_map(|l| l.launcher_title.clone())
        .or(caller_thread_title)
        .map(|t| clamp_chars(&t, CARD_TITLE_MAX_CHARS))
        .unwrap_or_else(|| caller_thread_id.to_string());
    let answerer = format!("{title} on {}", peer.name);
    if let Some(refused) = crate::bot::pool_brain::call_deadline_refusal() {
        return refused;
    }
    crate::bot::decisions::answer_item(host, item, &input, answerer).await
}
