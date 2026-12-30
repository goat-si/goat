//! One core attach: the attach task, its output pump and the label watcher.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};

use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc};

use super::super::client::{HcClient, HcError, StreamEvent};
use super::super::frame;
use super::super::history::BoundedHistory;
use super::super::lease::LeaseClock;
use super::{
    ATTACH_HISTORY_LINES, Attached, AttachedState, CREDIT_BATCH, LIVE_EVENTS, Owner, Registry,
    SuspendPolicy, TerminalError, TerminalEvent,
};

pub(super) struct AttachTask {
    pub(super) client: HcClient,
    pub(super) address: String,
    pub(super) thread_id: String,
    pub(super) cwd: String,
    pub(super) mirror: bool,
    pub(super) cols: u16,
    pub(super) rows: u16,
    pub(super) owner: Owner,
    pub(super) registry: Arc<Mutex<Registry>>,
    pub(super) attaching: Arc<tokio::sync::Mutex<()>>,
    pub(super) epoch: u64,
    pub(super) history_lines: usize,
    pub(super) history_bytes: usize,
    pub(super) suspend_policy: Arc<SuspendPolicy>,
    pub(super) lease_clock: Arc<dyn LeaseClock>,
    pub(super) lease_epoch_seed: u64,
}

pub(super) async fn attach_task(t: AttachTask) -> Result<Arc<Attached>, TerminalError> {
    let _one_at_a_time = t.attaching.lock().await;
    if let Some(found) = t
        .registry
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .attached
        .get(&t.address)
        && found.exited().is_none()
    {
        return Ok(found.clone());
    }
    let features = t.client.features();
    let mut params = json!({"terminal": t.address, "cols": t.cols, "rows": t.rows, "history": ATTACH_HISTORY_LINES});
    if features.size_control {
        params["size_control"] = json!(true);
    } else {
        params["resize_notifications"] = json!(true);
    }
    let reply = match t.client.call("terminal.attach", params).await {
        Ok(reply) => reply,
        // A kept terminal between its lost program and the new shell ("retry after the restarted
        // event"): the ended attach and its last output stand until the core says `restarted`.
        Err(HcError::Rpc { kind, .. })
            if kind == "unavailable"
                && let Some(ended) = t
                    .registry
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .attached
                    .get(&t.address)
                    .cloned() =>
        {
            return Ok(ended);
        }
        Err(e) => return Err(e.into()),
    };
    let channel = reply
        .get("channel")
        .and_then(Value::as_u64)
        .and_then(|c| u32::try_from(c).ok())
        .ok_or_else(|| HcError::Protocol(format!("attach reply without a channel: {reply}")))?;
    let stream = t.client.open_stream(channel);
    let control = {
        let mut registry = t
            .registry
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let control = registry.control_for(&t.address, t.lease_epoch_seed);
        // Reset streaming OSC and DEC 9001 parser state on a fresh attach while preserving
        // monotonic lease epochs.
        control
            .program_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .reset_parser();
        control
            .dec9001
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .reset();
        control
    };
    let attached = Arc::new_cyclic(|me| Attached {
        id: t.epoch,
        me: me.clone(),
        suspend_policy: t.suspend_policy.clone(),
        suspend_wake: Arc::default(),
        thread_id: t.thread_id,
        cwd: t.cwd,
        mirror: t.mirror,
        channel,
        resize_notifications: reply["resize_notifications"] == true,
        size_control: features.size_control && reply["size_control"] == true,
        client: t.client.clone(),
        revoked: AtomicBool::new(false),
        ready: AtomicBool::new(false),
        restart_seen: AtomicBool::new(false),
        state: Mutex::new(AttachedState {
            history: BoundedHistory::new(t.history_lines, t.history_bytes),
            epoch: t.epoch,
            exited: None,
            size: (t.cols, t.rows),
            size_seq: 0,
            last_seq: 0,
            output_seq: 0,
            handled: 0,
            leads: None,
            queued: Default::default(),
            next_queued: 0,
            suspend: Default::default(),
        }),
        events: broadcast::channel(LIVE_EVENTS).0,
        resize_order: tokio::sync::Mutex::new(()),
        control,
        lease_clock: t.lease_clock.clone(),
    });
    {
        let mut registry = t
            .registry
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        registry.ended.retain(|a| a != &t.address);
        registry
            .attached
            .insert(t.address.clone(), attached.clone());
    }
    tokio::spawn(pump(
        t.address.clone(),
        Arc::downgrade(&attached),
        stream,
        Arc::downgrade(&t.registry),
    ));
    // Labels may have changed between the check and the attach; events cover changes from here on.
    let checked = t
        .client
        .call("terminal.get", json!({"terminal": t.address}))
        .await;
    if !checked
        .as_ref()
        .is_ok_and(|record| t.owner.info(record).is_some())
    {
        t.registry
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .revoke(&t.address);
        // Refuse the unchecked attach, but preserve a connection loss for the WS retry loop.
        return Err(match checked {
            Err(error) => error.into(),
            Ok(_) => TerminalError::NotOwned(t.address),
        });
    }
    // A revoke that ran meanwhile set `revoked`; `live()` checks it too.
    attached.ready.store(true, Ordering::Release);
    Ok(attached)
}

async fn pump(
    address: String,
    attached: Weak<Attached>,
    mut stream: mpsc::UnboundedReceiver<StreamEvent>,
    registry: Weak<Mutex<Registry>>,
) {
    let mut credit = 0usize;
    while let Some(event) = stream.recv().await {
        let Some(attached) = attached.upgrade() else {
            return;
        };
        match event {
            StreamEvent::Data(bytes) => {
                let n = bytes.len();
                {
                    let mut state = attached
                        .state
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    state.handled += 1;
                    // Checked under the lock `revoke` takes, so no output follows its `Exited`.
                    if state.exited.is_some() {
                        continue;
                    }
                    let start = state.history.position();
                    state.history.append(&bytes);
                    let end = state.history.position();
                    let seq = state.take_seq();
                    state.output_seq = seq;
                    // Serialize each change and its event with native and hc reports.
                    let mut ps = attached
                        .control
                        .program_state
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    let changed = ps.feed_bytes(&bytes);
                    let _ = attached
                        .control
                        .dec9001
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .feed(&bytes);
                    let _ = attached.events.send(TerminalEvent::Output {
                        epoch: state.epoch,
                        start,
                        end,
                        seq,
                        data: Arc::new(bytes),
                    });
                    if changed {
                        let _ = attached.events.send(TerminalEvent::ProgramStateChanged {
                            state: ps.effective_status(),
                        });
                    }
                    drop(ps);
                    // Output into a terminal nobody watches restarts its idle time.
                    attached.touch_and_arm(&mut state);
                }
                credit += n;
                if credit >= CREDIT_BATCH {
                    let _ = attached
                        .client
                        .send_frame(
                            attached.channel,
                            frame::CREDIT,
                            &u32::try_from(credit).unwrap_or(u32::MAX).to_le_bytes(),
                        )
                        .await;
                    credit = 0;
                }
            }
            StreamEvent::Facts(_) => {
                // Metadata is not PTY output.
                attached
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .handled += 1;
            }
            StreamEvent::Resize { cols, rows } | StreamEvent::SizeControl { cols, rows, .. } => {
                let mut state = attached
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                state.handled += 1;
                let leads = match event {
                    StreamEvent::SizeControl { leads, .. } => Some(leads),
                    _ => state.leads,
                };
                if state.exited.is_none() {
                    state.applied(&attached.events, (cols, rows), leads);
                }
            }
            StreamEvent::Closed(reason) => {
                {
                    let mut state = attached
                        .state
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if state.exited.is_none() {
                        let seq = state.end(&reason);
                        let _ = attached.events.send(TerminalEvent::Exited { reason, seq });
                        attached.ended_arm(&mut state);
                    }
                }
                if let Some(registry) = registry.upgrade() {
                    registry
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .ended(&address, &attached);
                }
                return;
            }
        }
    }
}

/// Detaches any terminal that stops carrying this host's labels (herdr-core `labels` events; a
/// `missed` snapshot is checked the same way).
pub(super) async fn watch_labels(
    mut stream: mpsc::UnboundedReceiver<StreamEvent>,
    channel: u32,
    client: super::super::client::WeakHcClient,
    owner: Owner,
    registry: Weak<Mutex<Registry>>,
    finished: Arc<tokio::sync::watch::Sender<u64>>,
) {
    let bump = || finished.send_modify(|n| *n = n.wrapping_add(1));
    let mut pending = Vec::new();
    let mut credit = 0usize;
    while let Some(event) = stream.recv().await {
        let StreamEvent::Data(bytes) = event else {
            if matches!(event, StreamEvent::Closed(_)) {
                bump();
                return;
            }
            continue;
        };
        // The event stream is credit-limited like an attach: return what was read.
        credit += bytes.len();
        if credit >= CREDIT_BATCH {
            let Some(client) = client.upgrade() else {
                return;
            };
            let _ = client
                .send_frame(
                    channel,
                    frame::CREDIT,
                    &u32::try_from(credit).unwrap_or(u32::MAX).to_le_bytes(),
                )
                .await;
            credit = 0;
        }
        const MAX_LABEL_PENDING_BYTES: usize = 1024 * 1024;
        pending.extend_from_slice(&bytes);
        let mut cursor = 0usize;
        while let Some(rel) = pending[cursor..].iter().position(|&b| b == b'\n') {
            let line_end = cursor + rel;
            let line = &pending[cursor..line_end];
            cursor = line_end + 1;
            let Ok(message) = serde_json::from_slice::<Value>(line) else {
                continue;
            };
            let Some(registry) = registry.upgrade() else {
                return;
            };
            let params = &message["params"];
            match message["method"].as_str() {
                Some("event") if params["type"] == "labels" => {
                    if let Some(address) = params["terminal"].as_str()
                        && owner
                            .thread_of_labels(params["data"].get("labels"))
                            .is_none()
                    {
                        registry
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .revoke(address);
                    }
                }
                Some("event") if params["type"] == "restarted" => {
                    let ended = params["terminal"].as_str().and_then(|address| {
                        registry
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .attached
                            .get(address)
                            .cloned()
                    });
                    // Remembered on the attach: the stream may see it before or after the close.
                    if let Some(ended) = ended {
                        ended.restart_seen.store(true, Ordering::Release);
                        let _ = ended.events.send(TerminalEvent::Restarted);
                    }
                }
                Some("event") if params["type"] == "status" => {
                    let attached = params["terminal"].as_str().and_then(|address| {
                        registry
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .attached
                            .get(address)
                            .cloned()
                    });
                    if let Some(attached) = attached {
                        let mut ps = attached
                            .control
                            .program_state
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        if ps.apply_hc_status_event(&params["data"]) {
                            let _ = attached.events.send(TerminalEvent::ProgramStateChanged {
                                state: ps.effective_status(),
                            });
                        }
                    }
                }
                Some("event") if params["type"] == "finished" => {
                    bump();
                    let attached = params["terminal"].as_str().and_then(|address| {
                        registry
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .attached
                            .get(address)
                            .cloned()
                    });
                    if let Some(attached) = attached {
                        let _ = attached.events.send(TerminalEvent::Finished {
                            reason: params["data"].clone(),
                        });
                    }
                }
                Some("missed") => {
                    bump();
                    let owned: Vec<&str> = params["terminals"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|r| owner.info(r).is_some())
                        .filter_map(|r| r["address"].as_str())
                        .collect();
                    let mut registry = registry
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    let gone: Vec<String> = registry
                        .attached
                        .iter()
                        .filter(|(a, att)| att.exited().is_none() && !owned.contains(&a.as_str()))
                        .map(|(a, _)| a.clone())
                        .collect();
                    for address in gone {
                        registry.revoke(&address);
                    }
                }
                _ => {}
            }
        }
        if cursor == pending.len() {
            pending.clear();
            if pending.capacity() > 64 * 1024 {
                pending.shrink_to(8192);
            }
        } else if cursor > 0 {
            pending.drain(..cursor);
        }
        if pending.len() > MAX_LABEL_PENDING_BYTES {
            // Discard an oversized unterminated line so `pending` cannot grow unboundedly.
            pending.clear();
            pending.shrink_to(8192);
        }
    }
}
