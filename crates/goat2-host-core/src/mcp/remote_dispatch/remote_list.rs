//! Listing remote threads, the fleet-wide list and thread.status.
//!
//! Split out of `remote_dispatch.rs` (PART_HOT W3 slice 5); items keep their `remote_dispatch::` paths.

use super::*;

/// List on one bound peer, without permitting a second-hop target.
pub async fn thread_list_remote(
    host: &Host,
    caller: &Caller,
    peer_host: &str,
    mut args: ThreadListArgs,
) -> SurfaceResult {
    if let Err(e) = verify_caller_active(host, caller).await {
        return e;
    }
    args.host = None;
    args.all_hosts = None;
    let rpc = if args.client_request_id.is_some() {
        let client =
            match open_and_handshake_peer_rpc(host.inner.mesh.remote_dispatch(), peer_host).await {
                Ok(c) => c,
                Err(e) => return e,
            };
        if !client.supports_remote_list_client_request_id {
            let mut socket = client.socket;
            let _ = tokio::time::timeout(Duration::from_millis(500), socket.close(None)).await;
            return SurfaceResult::err(
                ErrorCode::FailedPrecondition,
                "remote_outdated",
                format!(
                    "Peer '{peer_host}' does not support thread.list clientRequestId filtering; update GOAT 2 on that host."
                ),
                false,
            );
        }
        send_peer_rpc(
            client,
            PeerRpcBody::ListThreads {
                caller_thread_id: caller.thread_id.clone(),
                args,
            },
        )
        .await
    } else {
        call_peer_rpc(
            host.inner.mesh.remote_dispatch(),
            peer_host,
            PeerRpcBody::ListThreads {
                caller_thread_id: caller.thread_id.clone(),
                args,
            },
            BrainStamp::NotGated,
        )
        .await
    };
    match rpc {
        Ok((resp, peer_node_id, _)) if resp.ok => {
            let mut value = resp.value.unwrap_or_else(|| json!({}));
            let Some(obj) = value.as_object_mut() else {
                return SurfaceResult::err(
                    ErrorCode::Internal,
                    "invalid_peer_response",
                    "Peer returned an invalid thread list",
                    false,
                );
            };
            obj.insert("host".into(), json!(peer_node_id));
            if let Some(threads) = obj.get_mut("threads").and_then(Value::as_array_mut) {
                for item in threads {
                    if let Some(item) = item.as_object_mut() {
                        item.insert("host".into(), json!(peer_node_id));
                    }
                }
            }
            // Adding the host label must not invalidate the existing 8 KiB page budget.
            while value.to_string().len() > crate::mcp::outbound::MCP_LIST_PAGE_MAX_BYTES {
                let Some(threads) = value.get_mut("threads").and_then(Value::as_array_mut) else {
                    break;
                };
                if threads.len() <= 1 {
                    return SurfaceResult::err(
                        ErrorCode::ResourceExhausted,
                        "payload_too_large",
                        "One remote thread exceeds the response budget",
                        false,
                    );
                }
                threads.pop();
                let last = threads.last().cloned().unwrap_or(Value::Null);
                let returned = threads.len();
                let next =
                    json!({"updatedAt": last["updatedAt"], "id": last["threadId"]}).to_string();
                value["children"] = json!([]);
                value["returned"] = json!(returned);
                value["hasMore"] = json!(true);
                value["truncated"] = json!(true);
                value["truncatedByBudget"] = json!(true);
                value["nextCursor"] = json!(next);
            }
            SurfaceResult::ok(value)
        }
        Ok((resp, _, _)) => resp.into_surface(),
        Err(e) => e,
    }
}

pub(super) async fn handle_remote_list(
    host: &Host,
    peer: &Peer,
    caller_thread_id: ThreadId,
    mut args: ThreadListArgs,
    access: Option<&PeerAccess>,
) -> SurfaceResult {
    if let Err(e) = authorize_bound_peer(host, peer, &caller_thread_id) {
        return e;
    }
    if !access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::RemoteThreads)) {
        return SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "not_authorized",
            "Peer caller is not authorized to list threads",
            false,
        );
    }
    if args.host.is_some() || args.all_hosts == Some(true) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "peer lists cannot target another host",
            false,
        );
    }
    // The remote caller is not a local thread; default to browsing all projects.
    if args.project_id.is_none() && args.all_projects.is_none() {
        args.all_projects = Some(true);
    }
    let caller = Caller {
        thread_id: caller_thread_id,
        run_id: RunId::new("peer-list"),
        process_generation: 0,
        kind: ThreadKind::Bot,
    };
    host.thread_list_with_peer_scope(None, &caller, Some(&peer.node_id), args)
        .await
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct FleetListCursor {
    cursors: std::collections::BTreeMap<String, String>,
}

/// The Pen nodes a `thread.list` with `allHosts` asks, sorted: every bound peer except one this hub hides
/// (#4438), which is neither asked nor reported in `unavailableHosts`.
pub fn all_hosts_peers(host: &Host) -> Vec<String> {
    let mut peers = host
        .inner
        .mesh
        .remote_dispatch()
        .current_dialer()
        .map(|d| d.bound_peers())
        .unwrap_or_default();
    peers.sort();
    peers.dedup();
    host.inner.mesh.with_pen_links(|links| {
        if let Some(links) = links {
            peers.retain(|peer| !links.node_hidden(peer));
        }
    });
    peers
}

/// Merge bounded local and peer pages, retaining a per-host cursor for each consumed item.
pub async fn thread_list_everywhere(
    host: &Host,
    tools: Option<&dyn crate::api::McpHost>,
    caller: &Caller,
    mut args: ThreadListArgs,
) -> SurfaceResult {
    if args.host.is_some() || args.project_id.is_some() || args.all_projects == Some(false) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "allHosts cannot be combined with host, projectId, or allProjects: false",
            false,
        );
    }
    if let Err(e) = verify_caller_active(host, caller).await {
        return e;
    }
    let mut cursor: FleetListCursor = match args.cursor.take() {
        Some(raw) if raw.len() <= 8192 => match serde_json::from_str(&raw) {
            Ok(v) => v,
            Err(_) => {
                return SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "Invalid allHosts cursor",
                    false,
                );
            }
        },
        Some(_) => {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "Invalid allHosts cursor",
                false,
            );
        }
        None => FleetListCursor::default(),
    };
    let limit = args.limit.unwrap_or(20).clamp(1, 100) as usize;
    args.all_hosts = None;
    args.all_projects = Some(true);
    let peers = all_hosts_peers(host);
    if peers.len() > 32 || cursor.cursors.len() > 33 {
        return SurfaceResult::err(
            ErrorCode::ResourceExhausted,
            "too_many_hosts",
            "allHosts supports at most 32 remote hosts",
            false,
        );
    }
    let mut local_args = args.clone();
    local_args.cursor = cursor.cursors.get("").cloned();
    let local = match tools {
        Some(tools) => tools.thread_list(caller, local_args).await,
        None => match host.mcp_tools() {
            Ok(tools) => tools.thread_list(caller, local_args).await,
            Err(refused) => refused,
        },
    };
    let calls = peers.iter().map(|peer| {
        let mut peer_args = args.clone();
        peer_args.cursor = cursor.cursors.get(peer).cloned();
        async move {
            let result = tokio::time::timeout(
                Duration::from_secs(8),
                thread_list_remote(host, caller, peer, peer_args),
            )
            .await;
            (peer.clone(), result)
        }
    });
    let mut results = vec![(String::new(), Ok(local))];
    results.extend(futures_util::future::join_all(calls).await);
    let mut candidates = Vec::<(String, Value)>::new();
    let mut unavailable = Vec::new();
    let mut total = 0u64;
    let mut source_has_more = false;
    let mut source_budget_truncated = false;
    for (source, result) in results {
        match result {
            Ok(SurfaceResult::Ok { value, .. }) => {
                let has_more = value.get("hasMore").and_then(Value::as_bool).unwrap_or(false);
                let Some(items) = value.get("threads").and_then(Value::as_array) else {
                    if !source.is_empty() {
                        unavailable.push(json!({"host": source, "code": "invalid_peer_response", "message": "Host returned an invalid thread list"}));
                        continue;
                    }
                    return SurfaceResult::err(ErrorCode::Internal, "invalid_peer_response", "Host returned an invalid thread list", false);
                };
                if has_more && items.is_empty() {
                    if !source.is_empty() {
                        unavailable.push(json!({"host": source, "code": "invalid_peer_response", "message": "Host returned an empty page with hasMore"}));
                        continue;
                    }
                    return SurfaceResult::err(ErrorCode::Unavailable, "invalid_peer_response", "Host returned an empty page with hasMore", false);
                }
                total = total.saturating_add(value.get("total").and_then(Value::as_u64).unwrap_or(0));
                source_has_more |= has_more;
                source_budget_truncated |= value.get("truncatedByBudget").and_then(Value::as_bool).unwrap_or(false);
                for item in items {
                    let mut item = item.clone();
                    if source.is_empty() {
                        item["host"] = json!(crate::api::WsHost::this_machine(host).map(|m| m.node_id).unwrap_or_else(|| "local".into()));
                    }
                    candidates.push((source.clone(), item));
                }
            }
            Ok(SurfaceResult::Error { error }) if !source.is_empty() => unavailable.push(json!({"host": source, "code": error.reason, "message": clamp_chars(&error.message, 160)})),
            Err(_) if !source.is_empty() => unavailable.push(json!({"host": source, "code": "peer_unreachable", "message": "Host did not answer within 8 seconds"})),
            Ok(other) if source.is_empty() => return other,
            _ => return SurfaceResult::err(ErrorCode::Internal, "invalid_peer_response", "Host returned an invalid thread list", false),
        }
    }
    candidates.sort_by(|a, b| {
        b.1["updatedAt"]
            .as_str()
            .cmp(&a.1["updatedAt"].as_str())
            .then_with(|| a.1["threadId"].as_str().cmp(&b.1["threadId"].as_str()))
            .then_with(|| a.0.cmp(&b.0))
    });
    let candidate_count = candidates.len();
    let mut packed = Vec::new();
    let budget = crate::mcp::outbound::MCP_LIST_PAGE_MAX_BYTES;
    for (source, item) in candidates.into_iter().take(limit) {
        let (Some(updated_at), Some(id)) = (
            item.get("updatedAt").and_then(Value::as_str),
            item.get("threadId").and_then(Value::as_str),
        ) else {
            return SurfaceResult::err(
                ErrorCode::Internal,
                "invalid_peer_response",
                "Host returned a thread without a cursor",
                false,
            );
        };
        let old = cursor.cursors.insert(
            source.clone(),
            json!({"updatedAt": updated_at, "id": id}).to_string(),
        );
        packed.push(item);
        let more = source_has_more || packed.len() < candidate_count;
        let value = json!({"scope": "all_hosts", "threads": packed, "returned": packed.len(), "total": total, "hasMore": more,
            "truncated": more, "truncatedByBudget": false, "nextCursor": serde_json::to_string(&cursor).unwrap_or_default(), "unavailableHosts": unavailable});
        if value.to_string().len() > budget {
            packed.pop();
            if let Some(old) = old {
                cursor.cursors.insert(source, old);
            } else {
                cursor.cursors.remove(&source);
            }
            if packed.is_empty() {
                return SurfaceResult::err(
                    ErrorCode::ResourceExhausted,
                    "payload_too_large",
                    "One thread or the host status list exceeds the response budget",
                    false,
                );
            }
            break;
        }
    }
    let more = source_has_more || packed.len() < candidate_count;
    let value = json!({"scope": "all_hosts", "threads": packed, "returned": packed.len(), "total": total,
        "hasMore": more, "truncated": more, "truncatedByBudget": source_budget_truncated || packed.len() < candidate_count.min(limit),
        "nextCursor": more.then(|| serde_json::to_string(&cursor).unwrap_or_default()), "unavailableHosts": unavailable});
    if value.to_string().len() > budget {
        return SurfaceResult::err(
            ErrorCode::ResourceExhausted,
            "payload_too_large",
            "Host status list exceeds the response budget",
            false,
        );
    }
    SurfaceResult::ok(value)
}

/// `thread.status` MCP handler (local + remote Pen 2).
pub async fn thread_status(host: &Host, caller: &Caller, args: ThreadStatusArgs) -> SurfaceResult {
    let remote_host = match resolve_target_host(host, args.host.as_deref()) {
        Ok(h) => h,
        Err(e) => return e,
    };
    if let Some(peer_host) = remote_host {
        // A remote status is a read of another machine: the caller's run must still be live, as
        // for a remote read (GOAT 1 HostToolAuthorization.ts:21-22 runs for reads too).
        if let Err(e) = verify_caller_active(host, caller).await {
            return e;
        }
        let body = PeerRpcBody::StatusThread {
            caller_thread_id: caller.thread_id.clone(),
            thread_id: args.thread_id,
        };
        return match call_peer_rpc(
            host.inner.mesh.remote_dispatch(),
            &peer_host,
            body,
            BrainStamp::NotGated,
        )
        .await
        {
            Ok((resp, _, peer_name)) => {
                if resp.ok {
                    let mut value = resp.value.unwrap_or_else(|| json!({}));
                    if let Some(obj) = value.as_object_mut() {
                        obj.insert("host".to_owned(), json!(peer_name));
                    }
                    SurfaceResult::ok(value)
                } else {
                    resp.into_surface()
                }
            }
            Err(err) => err,
        };
    }

    let card = match host.readable_local_thread(&args.thread_id) {
        Ok(card) => card,
        Err(e) => return *e,
    };
    SurfaceResult::ok(status_json(host, card))
}
