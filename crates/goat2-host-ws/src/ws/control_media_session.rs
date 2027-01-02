//! Per-connection WebSocket media streaming, takeover queue wiring, and revocation loop.

use super::*;

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum InboundControlCommand {
    TakeControl {
        #[serde(default)]
        req_id: Option<String>,
        #[serde(default)]
        surface: Option<String>,
    },
    ReleaseControl {
        #[serde(default)]
        req_id: Option<String>,
        #[serde(default)]
        surface: Option<String>,
    },
    Input {
        #[serde(default)]
        req_id: Option<String>,
        #[serde(default)]
        surface: Option<String>,
        event: LiveViewInputEvent,
    },
    Ping,
}

pub(super) async fn run_control_media_socket(
    socket: WebSocket,
    state: ControlMediaState,
    meta: BoundTicketMeta,
    _host_slot: PreviewHostSlot,
) {
    let Some(preview_surface) = preview_surface_of(meta.surface) else {
        return;
    };
    let thread_id = ThreadId::from(meta.thread_id.as_str());
    let tab_id = meta
        .target_id
        .as_deref()
        .filter(|s| !s.is_empty())
        .and_then(|s| serde_json::from_value::<ScreenRelayTabId>(json!(s)).ok());

    let queue = DualMediaQueue::new(meta.surface);
    let Ok(_session_guard) = state.hub.register_session(
        meta.session_id.clone(),
        meta.thread_id.clone(),
        Arc::clone(&queue),
    ) else {
        let (mut sink, _) = socket.split();
        let _ = send_revoked_close(&mut sink, "session_revoked").await;
        return;
    };

    // Dedicated lossless control Tx forwarding LiveViewControlQueue replies straight into
    // DualMediaQueue (NEVER touching `/ws`!).
    let (ctrl_tx_raw, mut ctrl_rx_raw) = mpsc::unbounded_channel::<Outgoing>();
    let ctrl_tx = Tx::new(ctrl_tx_raw, 256 * 1024);
    let ctrl_queue_for_fwd = Arc::clone(&queue);
    let ctrl_fwd_task = tokio::spawn(async move {
        while let Some(outgoing) = ctrl_rx_raw.recv().await {
            let text = outgoing.into_text();
            if !text.is_empty() {
                ctrl_queue_for_fwd.push_signal(ControlSignal::JsonText(text));
            }
        }
    });

    let conn_id = alloc_control_conn_id(&state.host, preview_surface);
    let remote_viewer = meta
        .is_remote
        .then_some(goat2_contracts::LiveViewRemoteViewer::Machine);
    let control_queue =
        LiveViewControlQueue::spawn(Arc::clone(&state.host), ctrl_tx, conn_id, remote_viewer);
    let conn_alive = Arc::new(AtomicBool::new(true));

    // For remote sessions only, attach a strictly lock-free `on_lowered` listener that flips
    // `revoked` + bumps generation + notifies waiters (never blocks or locks under settings write).
    let _fence_listener = if meta.is_remote {
        state.host.live_access().map(|fence| {
            let q = Arc::clone(&queue);
            let target_access_surface = live_access::surface_of(preview_surface);
            let revoker = control_queue.surface_revoker();
            fence.on_lowered(move |changed_surface| {
                if changed_surface == target_access_surface {
                    q.trigger_revoke_lockfree();
                    revoker(changed_surface);
                }
            })
        })
    } else {
        None
    };

    let (mut sink, mut stream) = socket.split();

    // Re-check remote LiveAccessFence AFTER registering `_fence_listener` to close any TOCTOU
    // window where access was lowered during the async WebSocket upgrade handshake.
    if meta.is_remote
        && let Err(_denied) =
            live_access::admit(&*state.host, preview_surface, LiveAccessMode::View)
    {
        queue.trigger_revoke_lockfree();
        let _ = send_revoked_close(&mut sink, "live_access_lowered").await;
        conn_alive.store(false, Ordering::SeqCst);
        control_queue.revoke_all_thread_tokens();
        ctrl_fwd_task.abort();
        queue.close();
        return;
    }

    // Subscribe directly to existing Desktop LiveFramesHub or BrowserLiveFramesHub so all privacy
    // masking (`DisplayMaskPolicy`, `undelivered_private`, `LiveStateSignal`) is inherited 100%.
    let (gate_signal, producer_task) = spawn_frame_producer(
        Arc::clone(&state.host),
        Arc::clone(&queue),
        &meta,
        &thread_id,
    );

    let writer_queue = Arc::clone(&queue);
    let writer_signal = gate_signal.clone();
    #[cfg(test)]
    let before_binary_send = state.before_binary_send.clone();

    let writer_task = tokio::spawn(async move {
        while let Some(item) = writer_queue.next_item().await {
            match item {
                OutboundMediaItem::Revoked { reason } => {
                    writer_queue.clear_slot_atomic();
                    let _ = send_revoked_close(&mut sink, &reason).await;
                    break;
                }
                OutboundMediaItem::Signal(signal) => {
                    if writer_queue.is_revoked() {
                        writer_queue.clear_slot_atomic();
                        let _ = send_revoked_close(&mut sink, "session_revoked").await;
                        break;
                    }
                    let q_gen = writer_queue.generation();
                    let is_private_wipe = matches!(signal, ControlSignal::PrivateWipe { .. });
                    let msg = match &signal {
                        ControlSignal::JsonText(text) => Message::Text(text.clone().into()),
                        ControlSignal::Unavailable { reason, seq, .. } => Message::Text(
                            json!({
                                "type": "unavailable",
                                "reason": reason,
                                "seq": seq,
                            })
                            .to_string()
                            .into(),
                        ),
                        _ => match encode_signal_envelope(&signal) {
                            Some(bin) => Message::Binary(bin.into()),
                            None => continue,
                        },
                    };
                    let sent = tokio::select! {
                        biased;
                        () = writer_queue.wait_revoked() => {
                            // Never flush `sink` after cancelling an in-flight `sink.send`.
                            writer_queue.clear_slot_atomic();
                            break;
                        }
                        res = sink.send(msg) => res,
                    };
                    if sent.is_err() {
                        break;
                    }
                    if is_private_wipe {
                        writer_queue.confirm_private_delivered(q_gen);
                    }
                }
                OutboundMediaItem::BinaryFrame {
                    bytes,
                    gate_generation,
                    queue_generation,
                    carry_private_wipe,
                } => {
                    #[cfg(test)]
                    if let Some(hook) = &before_binary_send {
                        hook();
                    }
                    // Pre-send checks (nothing buffered in `sink` yet, safe to send `4401` or skip).
                    if writer_queue.is_revoked() {
                        writer_queue.clear_slot_atomic();
                        let _ = send_revoked_close(&mut sink, "session_revoked").await;
                        break;
                    }
                    if writer_queue.generation() != queue_generation
                        || writer_signal
                            .as_ref()
                            .is_some_and(|sig| sig.generation() != gate_generation)
                    {
                        if carry_private_wipe {
                            writer_queue.push_private_wipe(meta.surface, 0, 0);
                        } else {
                            writer_queue.note_frame_skipped();
                        }
                        continue;
                    }
                    // Mid-send cancellation: if revocation or gate bump wins while `sink.send`
                    // may have buffered the pixel frame inside tungstenite, NEVER reuse or flush
                    // `sink` (which could flush the cancelled pixel frame onto TCP). Break and
                    // drop `sink` immediately; the reader loop selects on `writer_task` and tears
                    // down the WebSocket so the client immediately wipes any displayed frame.
                    let send_outcome = tokio::select! {
                        biased;
                        () = writer_queue.wait_revoked_or_stale(queue_generation) => Err(()),
                        () = wait_gate_closed_opt(writer_signal.as_ref(), gate_generation) => Err(()),
                        res = sink.send(Message::Binary(bytes.into())) => res.map_err(|_| ()),
                    };
                    match send_outcome {
                        Ok(()) => {
                            if carry_private_wipe {
                                writer_queue.confirm_private_delivered(queue_generation);
                            }
                        }
                        Err(()) => {
                            writer_queue.clear_slot_atomic();
                            break;
                        }
                    }
                }
            }
        }
    });
    tokio::pin!(writer_task);

    // Inbound takeover control reader loop (max 16 KiB messages).
    // Selects on `writer_task` completion so a closed/aborted writer immediately tears down the WS.
    let mut seq_req: u64 = 0;
    let mut writer_finished = false;
    loop {
        let next_msg = tokio::select! {
            biased;
            () = queue.wait_revoked() => break,
            _ = &mut writer_task => {
                writer_finished = true;
                break;
            }
            msg = stream.next() => msg,
        };
        let Some(Ok(msg)) = next_msg else {
            break;
        };
        match msg {
            Message::Text(text) => {
                if text.len() > MAX_INBOUND_WS_BYTES {
                    queue.push_signal(ControlSignal::JsonText(
                        json!({"type":"error","code":"frame_too_large"}).to_string(),
                    ));
                    continue;
                }
                let Ok(raw_value) = serde_json::from_str::<serde_json::Value>(text.as_str()) else {
                    queue.push_signal(ControlSignal::JsonText(
                        json!({"type":"error","code":"invalid_request"}).to_string(),
                    ));
                    continue;
                };
                let is_phone_surface = raw_value.get("surface").is_some_and(|v| {
                    v.as_u64() == Some(u64::from(ControlMediaSurface::Phone.as_u8()))
                        || v.as_str().is_some_and(|s| {
                            s == "2"
                                || ControlMediaSurface::parse(s) == Some(ControlMediaSurface::Phone)
                        })
                });
                if is_phone_surface {
                    queue.push_signal(ControlSignal::JsonText(
                        json!({"type":"error","code":"not_allowed","reason":"phone_surface_refused"})
                            .to_string(),
                    ));
                    continue;
                }
                let Ok(cmd) = serde_json::from_value::<InboundControlCommand>(raw_value) else {
                    queue.push_signal(ControlSignal::JsonText(
                        json!({"type":"error","code":"invalid_request"}).to_string(),
                    ));
                    continue;
                };
                seq_req = seq_req.saturating_add(1);
                let fallback_req_id = format!("cmr_{seq_req}");
                match cmd {
                    InboundControlCommand::Ping => {
                        queue.push_signal(ControlSignal::JsonText(
                            json!({"type":"pong"}).to_string(),
                        ));
                    }
                    InboundControlCommand::TakeControl { req_id, surface } => {
                        if surface
                            .as_deref()
                            .and_then(ControlMediaSurface::parse)
                            .is_some_and(|s| s == ControlMediaSurface::Phone)
                        {
                            queue.push_signal(ControlSignal::JsonText(
                                json!({"type":"error","code":"not_allowed","reason":"phone_surface_refused"}).to_string(),
                            ));
                            continue;
                        }
                        let ticket = if meta.is_remote {
                            match live_access::admit(
                                &*state.host,
                                preview_surface,
                                LiveAccessMode::Control,
                            ) {
                                Ok(t) => t,
                                Err(denied) => {
                                    queue.push_signal(ControlSignal::JsonText(
                                        json!({"type":"error","code":"permission_denied","reason":denied.reason()}).to_string(),
                                    ));
                                    continue;
                                }
                            }
                        } else {
                            None
                        };
                        control_queue.enqueue_take(
                            req_id.unwrap_or(fallback_req_id),
                            ticket,
                            Arc::clone(&conn_alive),
                            thread_id.clone(),
                            preview_surface,
                            tab_id.clone(),
                        );
                    }
                    InboundControlCommand::ReleaseControl { req_id, surface } => {
                        if surface
                            .as_deref()
                            .and_then(ControlMediaSurface::parse)
                            .is_some_and(|s| s == ControlMediaSurface::Phone)
                        {
                            queue.push_signal(ControlSignal::JsonText(
                                json!({"type":"error","code":"not_allowed","reason":"phone_surface_refused"}).to_string(),
                            ));
                            continue;
                        }
                        control_queue.enqueue_release(
                            req_id.unwrap_or(fallback_req_id),
                            thread_id.clone(),
                            preview_surface,
                            tab_id.clone(),
                        );
                    }
                    InboundControlCommand::Input {
                        req_id,
                        surface,
                        event,
                    } => {
                        if surface
                            .as_deref()
                            .and_then(ControlMediaSurface::parse)
                            .is_some_and(|s| s == ControlMediaSurface::Phone)
                        {
                            queue.push_signal(ControlSignal::JsonText(
                                json!({"type":"error","code":"not_allowed","reason":"phone_surface_refused"}).to_string(),
                            ));
                            continue;
                        }
                        let ticket = if meta.is_remote {
                            match live_access::admit(
                                &*state.host,
                                preview_surface,
                                LiveAccessMode::Control,
                            ) {
                                Ok(t) => t,
                                Err(denied) => {
                                    queue.push_signal(ControlSignal::JsonText(
                                        json!({"type":"error","code":"permission_denied","reason":denied.reason()}).to_string(),
                                    ));
                                    continue;
                                }
                            }
                        } else {
                            None
                        };
                        control_queue.enqueue_input(
                            req_id.unwrap_or(fallback_req_id),
                            ticket,
                            thread_id.clone(),
                            preview_surface,
                            tab_id.clone(),
                            event,
                        );
                    }
                }
            }
            Message::Close(_) => break,
            Message::Ping(_) | Message::Pong(_) | Message::Binary(_) => {}
        }
    }

    // Synchronous cleanup: mark connection dead, release all held takeover leases, stop producer.
    conn_alive.store(false, Ordering::SeqCst);
    control_queue.revoke_all_thread_tokens();
    let _ = control_queue.release_thread_now(&thread_id, preview_surface, tab_id);
    if let Some(task) = producer_task {
        task.abort();
    }
    ctrl_fwd_task.abort();
    queue.close();
    if !writer_finished {
        let _ = tokio::time::timeout(CLOSE_SEND_TIMEOUT, writer_task).await;
    }
}

fn alloc_control_conn_id(host: &Arc<dyn WsHost>, surface: PreviewFrameSurface) -> u64 {
    match surface {
        PreviewFrameSurface::Browser => host
            .browser_preview_frames()
            .map(|h| h.alloc_control_conn_id())
            .unwrap_or_else(super::super::conn_support::next_live_view_conn_id),
        PreviewFrameSurface::Desktop => super::super::conn_support::next_live_view_conn_id(),
    }
}

fn spawn_frame_producer(
    host: Arc<dyn WsHost>,
    queue: Arc<DualMediaQueue>,
    meta: &BoundTicketMeta,
    thread_id: &ThreadId,
) -> (
    Option<Arc<LiveStateSignal>>,
    Option<tokio::task::JoinHandle<()>>,
) {
    let surface = meta.surface;
    match surface {
        ControlMediaSurface::Desktop => {
            let Some(hub) = host.preview_frames() else {
                queue.push_signal(ControlSignal::Unavailable {
                    surface,
                    reason: "unsupported".to_owned(),
                    seq: 0,
                    cadence_stage: 0,
                });
                return (None, None);
            };
            let watch = crate::cua::live_frames::PreviewFrameWatch {
                thread_id: thread_id.clone(),
                bundle_id: meta.bundle_id.clone(),
                target: meta.target_id.clone(),
                ask: crate::cua::live_frames::ViewerAsk::clamped(
                    meta.max_width,
                    meta.frame_interval_ms,
                ),
            };
            let mut rx = hub.subscribe(watch);
            let signal = rx.state_signal();
            let handle = tokio::spawn(async move {
                let mut cadence = AdaptiveCadence::new();
                let mut seq: u32 = 0;
                let mut last_viewport: Option<(u32, u32)> = None;
                let started = Instant::now();
                while let Some((event, gate_gen, carry_private)) = rx.next_stamped().await {
                    forward_preview_event(
                        &queue,
                        &mut cadence,
                        &mut seq,
                        &mut last_viewport,
                        started,
                        surface,
                        event,
                        gate_gen,
                        carry_private,
                    );
                }
            });
            (Some(signal), Some(handle))
        }
        ControlMediaSurface::Browser => {
            let Some(hub) = host.browser_preview_frames() else {
                queue.push_signal(ControlSignal::Unavailable {
                    surface,
                    reason: "unsupported".to_owned(),
                    seq: 0,
                    cadence_stage: 0,
                });
                return (None, None);
            };
            let watch = crate::screen::live_frames::BrowserPreviewWatch {
                thread_id: thread_id.clone(),
                tab_id: meta.target_id.clone(),
                ask: crate::screen::live_frames::BrowserViewerAsk::negotiated(
                    meta.max_width,
                    meta.frame_interval_ms,
                    meta.frame_cap,
                ),
                local_owner: !meta.is_remote,
            };
            let mut rx = hub.subscribe(watch);
            let signal = rx.state_signal();
            let handle = tokio::spawn(async move {
                let mut cadence = AdaptiveCadence::new();
                let mut seq: u32 = 0;
                let mut last_viewport: Option<(u32, u32)> = None;
                let mut last_gate = None;
                let started = Instant::now();
                while let Some((event, gate_gen, carry_private)) = rx.next_stamped().await {
                    // The picture before a gate change may never have been sent: the same one counts anew.
                    if last_gate.replace(gate_gen) != Some(gate_gen) {
                        cadence.reset();
                    }
                    let is_picture = matches!(event, PreviewFrameEvent::Frame { .. });
                    let dropped = queue.dropped_frames();
                    forward_preview_event(
                        &queue,
                        &mut cadence,
                        &mut seq,
                        &mut last_viewport,
                        started,
                        surface,
                        event,
                        gate_gen,
                        carry_private,
                    );
                    if is_picture {
                        rx.picture_offered(queue.dropped_frames() != dropped);
                    }
                }
            });
            (Some(signal), Some(handle))
        }
        ControlMediaSurface::Phone => (None, None),
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "maps one stamped PreviewFrameEvent into DualMediaQueue with cadence, viewport, and seq state"
)]
pub(super) fn forward_preview_event(
    queue: &DualMediaQueue,
    cadence: &mut AdaptiveCadence,
    seq: &mut u32,
    last_viewport: &mut Option<(u32, u32)>,
    started: Instant,
    surface: ControlMediaSurface,
    event: PreviewFrameEvent,
    gate_gen: u64,
    carry_private: bool,
) {
    match event {
        PreviewFrameEvent::Unavailable {
            reason: PreviewFrameNoPicture::Private,
        } => {
            *seq = seq.saturating_add(1);
            *last_viewport = None;
            cadence.reset();
            queue.push_private_wipe(surface, *seq, cadence.stage().as_u8());
        }
        PreviewFrameEvent::Unavailable { reason } => {
            *seq = seq.saturating_add(1);
            *last_viewport = None;
            cadence.reset();
            let reason_str = serde_json::to_value(reason)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_else(|| "captureFailed".to_owned());
            queue.push_signal(ControlSignal::Unavailable {
                surface,
                reason: reason_str,
                seq: *seq,
                cadence_stage: cadence.stage().as_u8(),
            });
        }
        PreviewFrameEvent::Frame {
            width,
            height,
            viewport_width,
            viewport_height,
            mime,
            data,
            ..
        } => {
            let Ok(raw_bytes) = base64::engine::general_purpose::STANDARD.decode(&data) else {
                if carry_private {
                    *seq = seq.saturating_add(1);
                    cadence.reset();
                    queue.push_private_wipe(surface, *seq, cadence.stage().as_u8());
                }
                return;
            };
            if carry_private {
                cadence.reset();
            }
            if matches!(
                cadence.observe_payload(&raw_bytes),
                DedupDecision::Duplicate { .. }
            ) && !carry_private
            {
                return;
            }
            if let (Some(vw), Some(vh)) = (viewport_width, viewport_height)
                && *last_viewport != Some((vw, vh))
            {
                *last_viewport = Some((vw, vh));
                queue.push_signal(ControlSignal::JsonText(
                    json!({
                        "type": "viewport",
                        "viewportWidth": vw,
                        "viewportHeight": vh,
                    })
                    .to_string(),
                ));
            }
            *seq = seq.saturating_add(1);
            let elapsed_ms = started.elapsed().as_millis().min(u128::from(u32::MAX)) as u32;
            let flags = FLAG_KEYFRAME;
            let width_u16 = width.min(u32::from(u16::MAX)) as u16;
            let height_u16 = height.min(u32::from(u16::MAX)) as u16;
            if let Ok(env) = ControlMediaFrameEnvelope::media(
                surface,
                match mime {
                    PreviewFrameMime::ImageJpeg => ControlMediaCodec::Jpeg,
                    PreviewFrameMime::ImageWebp => ControlMediaCodec::Webp,
                },
                flags,
                *seq,
                width_u16,
                height_u16,
                elapsed_ms,
                cadence.stage().as_u8(),
                raw_bytes,
            ) && let Ok(encoded) = env.encode()
            {
                queue.push_binary_frame(encoded, gate_gen, carry_private);
            } else if carry_private {
                cadence.reset();
                queue.push_private_wipe(surface, *seq, cadence.stage().as_u8());
            }
        }
    }
}

async fn wait_gate_closed_opt(signal: Option<&Arc<LiveStateSignal>>, expected_gen: u64) {
    let Some(sig) = signal else {
        std::future::pending::<()>().await;
        return;
    };
    loop {
        let notified = sig.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if sig.generation() != expected_gen {
            return;
        }
        notified.await;
    }
}

async fn send_revoked_close<S, E>(sink: &mut S, reason: &str) -> Result<(), ()>
where
    S: futures_util::Sink<Message, Error = E> + Unpin,
{
    let frame = CloseFrame {
        code: CONTROL_MEDIA_CLOSE_REVOKED,
        reason: reason.to_owned().into(),
    };
    let _ = tokio::time::timeout(CLOSE_SEND_TIMEOUT, sink.send(Message::Close(Some(frame)))).await;
    let _ = tokio::time::timeout(CLOSE_SEND_TIMEOUT, sink.flush()).await;
    Ok(())
}
