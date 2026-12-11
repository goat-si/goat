//! The bridge: lease, transport sidecar, flush loop (the settings command is [super::command]).

// discipline-allow: suppression-reason split out of slack_runtime.rs, it shares that module's imports and private items
#[allow(clippy::wildcard_imports)]
use super::*;

/// Acquires the lease, starts the transport’s Socket Mode sidecar and the lease and flush loops
/// (replacing a bridge that runs).
pub(crate) async fn start_bridge(
    host: &Host,
    rt: &Arc<SlackRuntime>,
    connection_id: &str,
    reconnect: bool,
) -> Result<SlackConnectionConfig, String> {
    let _one_start = rt.bridge_ops.lock().await;
    start_bridge_locked(host, rt, connection_id, reconnect).await
}

/// [start_bridge] unless a bridge already runs (host start, scheduled restarts): Ok(None) then.
pub(crate) async fn start_bridge_if_idle(
    host: &Host,
    rt: &Arc<SlackRuntime>,
    connection_id: &str,
    reconnect: bool,
) -> Result<Option<SlackConnectionConfig>, String> {
    let _one_start = rt.bridge_ops.lock().await;
    if rt.running_lease(connection_id).is_some() {
        return Ok(None);
    }
    // A connection turned off while this start waited stays off.
    let manager = rt.manager.clone();
    let id = connection_id.to_owned();
    let enabled = blocking(move || manager.get_connection(&id, now_ms()))
        .await
        .ok()
        .flatten()
        .is_some_and(|c| c.enabled);
    if !enabled {
        return Ok(None);
    }
    start_bridge_locked(host, rt, connection_id, reconnect)
        .await
        .map(Some)
}

pub(super) async fn start_bridge_locked(
    host: &Host,
    rt: &Arc<SlackRuntime>,
    connection_id: &str,
    reconnect: bool,
) -> Result<SlackConnectionConfig, String> {
    if rt.refuses_bridges() {
        return Err("Slack is shutting down on this host".into());
    }
    stop_bridge(rt, connection_id, "restarting").await;
    let manager = rt.manager.clone();
    let holder = rt.holder.clone();
    let id = connection_id.to_owned();
    let (cfg, creds) = blocking(move || {
        let cfg = if reconnect {
            manager.reconnect_connection(&id, &holder, now_ms())?
        } else {
            manager.start_connection(&id, &holder, now_ms())?
        };
        Ok((cfg, manager.socket_credentials(&id)?))
    })
    .await
    .map_err(|err| rt.manager.redact_error(connection_id, &err.to_string()))?;
    let lease = cfg.lease.clone().filter(|l| l.active);
    let (Some(lease), Some(team_id), Some(bot_user_id)) =
        (lease, cfg.team_id.clone(), cfg.bot_user_id.clone())
    else {
        return Err(fail_bridge(rt, connection_id, "owner_missing").await);
    };
    let tracked: Vec<String> = {
        let store = rt.conversations.clone();
        let id = connection_id.to_owned();
        tokio::task::spawn_blocking(move || store.list(&id))
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default()
            .into_iter()
            .map(|c| c.conversation_key)
            .collect()
    };
    let params = json!({
        "connectionId": connection_id,
        "appToken": creds.app_token,
        "botToken": creds.bot_token,
        "botUserId": bot_user_id,
        "teamId": team_id,
        "leaseSeq": lease.lease_seq,
        "leaseExpiresAtMs": lease.expires_at_ms,
        "channelScope": cfg.channel_scope,
        "allowedChannelIds": cfg.allowed_channel_ids,
        "trackedThreadKeys": tracked,
        // Agent session Stop, surface opens and Block Kit clicks reach the host ([agent]).
        "agentEvents": true,
    });
    drop(creds);
    if let Err(err) = rt
        .slot
        .request("slack/start", params, REQUEST_TIMEOUT)
        .await
    {
        let message = rt.manager.redact_error(connection_id, &err.to_string());
        return Err(fail_bridge(rt, connection_id, &message).await);
    }
    let renew = tokio::spawn(lease_loop(
        host.clone(),
        rt.clone(),
        connection_id.to_owned(),
        lease.lease_seq,
    ));
    let flush = tokio::spawn(flush_loop(
        rt.clone(),
        connection_id.to_owned(),
        lease.lease_seq,
    ));
    if rt.refuses_bridges() {
        // Retired before bridge_ops is released: host shutdown (waiting for it) joins them.
        rt.retire([renew, flush]);
        let _ = rt
            .slot
            .request(
                "slack/stop",
                json!({ "connectionId": connection_id, "reason": "host shutting down" }),
                REQUEST_TIMEOUT,
            )
            .await;
        // Its lease is released too: this bridge never registers, so shutdown would not see it.
        let (manager, holder, id) = (
            rt.manager.clone(),
            rt.holder.clone(),
            connection_id.to_owned(),
        );
        let _ = blocking(move || manager.stop_connection(&id, &holder, now_ms())).await;
        return Err("Slack is shutting down on this host".into());
    }
    rt.bridges.lock().expect("slack bridges").insert(
        connection_id.to_owned(),
        Bridge {
            lease_seq: lease.lease_seq,
            tasks: vec![renew, flush],
        },
    );
    // Replies the bot wrote while the bridge was down go out now.
    scan_all(host, rt).await;
    Ok(cfg)
}

/// Releases the lease and records why the bridge could not run.
pub(super) async fn fail_bridge(
    rt: &Arc<SlackRuntime>,
    connection_id: &str,
    reason: &str,
) -> String {
    let manager = rt.manager.clone();
    let holder = rt.holder.clone();
    let id = connection_id.to_owned();
    let why = reason.to_owned();
    let _ = blocking(move || {
        manager.stop_connection(&id, &holder, now_ms())?;
        manager.record_error_status(&id, SlackConnectionStatus::Error, &why)
    })
    .await;
    reason.to_owned()
}

/// Stops the transport’s sidecar and this host's loops for the connection (the lease stays).
pub(crate) async fn stop_bridge(rt: &SlackRuntime, connection_id: &str, reason: &str) {
    let removed = rt
        .bridges
        .lock()
        .expect("slack bridges")
        .remove(connection_id);
    let Some(bridge) = removed else {
        return;
    };
    // Retired before the await below: a shutdown that aborts this caller there still joins them.
    rt.retire(bridge.tasks);
    let _ = rt
        .slot
        .request(
            "slack/stop",
            json!({ "connectionId": connection_id, "reason": reason }),
            REQUEST_TIMEOUT,
        )
        .await;
}

pub(super) async fn lease_loop(
    host: Host,
    rt: Arc<SlackRuntime>,
    connection_id: String,
    lease_seq: u64,
) {
    loop {
        tokio::time::sleep(LEASE_RENEW_EVERY).await;
        let manager = rt.manager.clone();
        let holder = rt.holder.clone();
        let id = connection_id.clone();
        let renewed =
            blocking(move || manager.renew_lease(&id, &holder, lease_seq, now_ms())).await;
        if let Ok(SlackLeaseRenewOutcome::Renewed(state)) = renewed {
            let _ = rt
                .slot
                .request(
                    "slack/lease",
                    json!({
                        "connectionId": connection_id,
                        "leaseSeq": state.lease_seq,
                        "expiresAtMs": state.expires_at_ms,
                    }),
                    REQUEST_TIMEOUT,
                )
                .await;
            continue;
        }
        // Lost (or unreadable): stop sending under the old fence and start again under a new
        // lease. Handled on its own task, because ending this bridge aborts this loop.
        let host = host.clone();
        let owner = rt.clone();
        let id = connection_id.clone();
        rt.spawn_owned(async move {
            lease_lost(&host, &owner, &id, Some(lease_seq), "lease lost").await;
        });
        return;
    }
}

/// The bridge running under `lost_seq` lost its lease: end it (its loops aborted, the transport’s
/// sidecar stopped) and schedule one restart under a new lease. A notice about another lease (a
/// repeated or late one, or one for a bridge already ended) changes nothing. A row a stopped flush
/// had in flight is settled by the next lease.
pub(crate) async fn lease_lost(
    host: &Host,
    rt: &Arc<SlackRuntime>,
    connection_id: &str,
    lost_seq: Option<u64>,
    reason: &str,
) {
    {
        // Compare and stop under bridge_ops, so a bridge a concurrent start registers is never
        // the one stopped for an older lease.
        let _ops = rt.bridge_ops.lock().await;
        if rt.closing() {
            return;
        }
        let current = rt.running_lease(connection_id);
        if current.is_none() || (lost_seq.is_some() && current != lost_seq) {
            return;
        }
        stop_bridge(rt, connection_id, reason).await;
    }
    let manager = rt.manager.clone();
    let id = connection_id.to_owned();
    let why = reason.to_owned();
    let _ = blocking(move || {
        manager.record_error_status(&id, SlackConnectionStatus::Reconnecting, &why)
    })
    .await;
    schedule_restart(host, rt, connection_id);
}

/// One delayed restart per connection, owned by the runtime (shutdown aborts it). It does
/// nothing when the host is closing or a bridge is already running again (a manual reconnect).
pub(crate) fn schedule_restart(host: &Host, rt: &Arc<SlackRuntime>, connection_id: &str) {
    if !rt
        .restarting
        .lock()
        .expect("slack restarts")
        .insert(connection_id.to_owned())
    {
        return;
    }
    let delay = Duration::from_millis(
        rt.restart_delay_ms
            .load(std::sync::atomic::Ordering::SeqCst),
    );
    let host = host.clone();
    let owner = rt.clone();
    let id = connection_id.to_owned();
    let scheduled = rt.spawn_owned(async move {
        tokio::time::sleep(delay).await;
        if owner.refuses_bridges() {
            // Left pending: shutdown takes the runtime, and no later schedule may start one.
            return;
        }
        owner.restarting.lock().expect("slack restarts").remove(&id);
        if let Err(err) = Box::pin(start_bridge_if_idle(&host, &owner, &id, true)).await {
            tracing::warn!(connection = %id, %err, "Slack bridge did not restart");
        }
    });
    if !scheduled {
        rt.restarting
            .lock()
            .expect("slack restarts")
            .remove(connection_id);
    }
}

pub(super) async fn flush_loop(rt: Arc<SlackRuntime>, connection_id: String, lease_seq: u64) {
    loop {
        flush_once(&rt, &connection_id, lease_seq).await;
        tokio::select! {
            () = rt.flush.notified() => {}
            () = tokio::time::sleep(FLUSH_EVERY) => {}
        }
    }
}

/// Posts due outbox rows through the transport, one at a time, under the bridge's lease.
pub(crate) async fn flush_once(rt: &Arc<SlackRuntime>, connection_id: &str, lease_seq: u64) {
    let manager = rt.manager.clone();
    let holder = rt.holder.clone();
    let slot = rt.slot.clone();
    let agent = rt.agent.clone();
    let id = connection_id.to_owned();
    let handle = tokio::runtime::Handle::current();
    let flushed = blocking(move || {
        manager.flush_outbox_with_clock(&id, &holder, lease_seq, FLUSH_BATCH, now_ms, |entry| {
            handle.block_on(post(&slot, &agent, &id, lease_seq, entry))
        })
    })
    .await;
    if let Err(err) = flushed {
        let err = rt.manager.redact_error(connection_id, &err.to_string());
        tracing::debug!(connection = %connection_id, %err, "Slack outbox flush stopped");
    }
}
