//! Preview frames: the per-subscription frame slot, the preview relay and the cancellable frame write.

use super::*;

pub(super) struct PreviewFrameSlot {
    pub(super) state_signal: Arc<crate::cua::live_frames::LiveStateSignal>,
    pub(super) private_frame: HostFrame,
    pub(super) state: std::sync::Mutex<PreviewFrameSlotState>,
}

#[derive(Default)]
pub(super) struct PreviewFrameSlotState {
    pub(super) pending: Option<(HostFrame, u64)>,
    pub(super) enqueued: bool,
    /// True once a `Private` wipe obligation entered this slot (either via `Private` itself or
    /// carried from `ViewerQueue` alongside a replacement `Frame`) until either `Private` or a
    /// fresh admissible `Frame` is actually written to the socket (`confirm_written`).
    pub(super) undelivered_private: bool,
    pub(super) private_epoch: u64,
}

pub(super) struct PreviewWriteCommit {
    pub(super) slot: Arc<PreviewFrameSlot>,
    pub(super) private_epoch: u64,
}

impl PreviewWriteCommit {
    pub(super) fn confirm(self) {
        let mut st = self.slot.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.private_epoch == self.private_epoch {
            st.undelivered_private = false;
        }
    }
}

impl std::fmt::Debug for PreviewFrameSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreviewFrameSlot").finish_non_exhaustive()
    }
}

/// Starts a live preview frame subscription of this host's own computer-use window for
/// `thread_id` on `tx` (a person's UI socket here, or a peer's `/mesh/panel_stream` for a person on
/// another machine): latest-only slot, JPEGs dropped or cancelled when the control-state generation
/// changes (Pause, Private, Stop, Revoke). Answers bad_frame or Unsupported itself; Some only when
/// a subscription runs.
// discipline-allow: suppression-reason moved unchanged from ws/mod.rs (PART_HOT W3 slice 4); the arguments are the feed inputs.
#[allow(clippy::too_many_arguments)]
pub(super) fn subscribe_preview_frames(
    host: &Arc<dyn WsHost>,
    tx: &Tx,
    sub_id: String,
    thread_id: ThreadId,
    surface: Option<goat2_contracts::PreviewFrameSurface>,
    tab_id: Option<goat2_contracts::screen_relay::ScreenRelayTabId>,
    bundle_id: Option<String>,
    target: Option<String>,
    max_width: Option<u32>,
    frame_interval_ms: Option<u32>,
    frame_cap: Option<goat2_contracts::PreviewFrameCap>,
) -> Option<Sub> {
    if max_width == Some(0) || frame_interval_ms == Some(0) {
        error(
            tx,
            Some(sub_id),
            None,
            "bad_frame",
            "maxWidth and frameIntervalMs must be positive",
        );
        return None;
    }
    match surface.unwrap_or_default() {
        goat2_contracts::PreviewFrameSurface::Browser => {
            let Some(hub) = host.browser_preview_frames() else {
                send(
                    tx,
                    HostFrame::PreviewFrame {
                        sub_id,
                        thread_id,
                        event: goat2_contracts::PreviewFrameEvent::Unavailable {
                            reason: goat2_contracts::PreviewFrameNoPicture::Unsupported,
                        },
                    },
                );
                return None;
            };
            let watch = crate::screen::live_frames::BrowserPreviewWatch {
                thread_id: thread_id.clone(),
                tab_id: tab_id.map(|id| id.as_str().to_owned()),
                ask: crate::screen::live_frames::BrowserViewerAsk::negotiated(
                    max_width,
                    frame_interval_ms,
                    frame_cap,
                ),
            };
            let mut rx = hub.subscribe(watch);
            let slot = PreviewFrameSlot::new(rx.state_signal(), sub_id.clone(), thread_id.clone());
            let tx = tx.tagged();
            let live = tx.live.clone();
            let handle = tokio::spawn(async move {
                while let Some((event, gate_gen, carry_private)) = rx.next_stamped().await {
                    let frame = HostFrame::PreviewFrame {
                        sub_id: sub_id.clone(),
                        thread_id: thread_id.clone(),
                        event,
                    };
                    if slot.put(frame, gate_gen, carry_private) {
                        enqueue(
                            &tx,
                            Outgoing {
                                body: Body::PreviewFrame { slot: slot.clone() },
                                live: None,
                            },
                        );
                    }
                }
            });
            Some(Sub::new(handle, None, live))
        }
        goat2_contracts::PreviewFrameSurface::Desktop => {
            let Some(hub) = host.preview_frames() else {
                send(
                    tx,
                    HostFrame::PreviewFrame {
                        sub_id,
                        thread_id,
                        event: goat2_contracts::PreviewFrameEvent::Unavailable {
                            reason: goat2_contracts::PreviewFrameNoPicture::Unsupported,
                        },
                    },
                );
                return None;
            };
            let watch = crate::cua::live_frames::PreviewFrameWatch {
                thread_id: thread_id.clone(),
                bundle_id,
                target,
                ask: crate::cua::live_frames::ViewerAsk::clamped(max_width, frame_interval_ms),
            };
            let mut rx = hub.subscribe(watch);
            let slot = PreviewFrameSlot::new(rx.state_signal(), sub_id.clone(), thread_id.clone());
            let tx = tx.tagged();
            let live = tx.live.clone();
            let handle = tokio::spawn(async move {
                while let Some((event, gate_gen, carry_private)) = rx.next_stamped().await {
                    let frame = HostFrame::PreviewFrame {
                        sub_id: sub_id.clone(),
                        thread_id: thread_id.clone(),
                        event,
                    };
                    if slot.put(frame, gate_gen, carry_private) {
                        enqueue(
                            &tx,
                            Outgoing {
                                body: Body::PreviewFrame { slot: slot.clone() },
                                live: None,
                            },
                        );
                    }
                }
            });
            Some(Sub::new(handle, None, live))
        }
    }
}

/// The person's side of a remote thread's live preview (H6): the owner gates and captures; this
/// host keeps its own latest-only slot whose gate closes on every refusal the owner sends, so a
/// JPEG still queued or mid-write here when the owner pauses, goes private or stops is dropped
/// or cancelled exactly as a local one would be.
pub(super) struct PreviewRelay {
    pub(super) signal: Arc<crate::cua::live_frames::LiveStateSignal>,
    pub(super) slot: Arc<PreviewFrameSlot>,
}

impl PreviewRelay {
    pub(super) fn new(sub_id: String, thread_id: ThreadId) -> Self {
        let signal = crate::cua::live_frames::LiveStateSignal::new();
        let slot = PreviewFrameSlot::new(signal.clone(), sub_id, thread_id);
        Self { signal, slot }
    }

    /// The stream to the thread's machine is gone (or silent): wipe whatever picture is shown or
    /// pending here, cancelling one mid-write.
    pub(super) fn fail_closed(&self, tx: &Tx) {
        self.put(tx, self.slot.private_frame.clone());
    }

    pub(super) fn put(&self, tx: &Tx, frame: HostFrame) {
        if PreviewFrameSlot::is_refusal(&frame) {
            self.signal.bump();
        }
        // Never the dropping queue: the slot has one wakeup at most, and losing it would lose the
        // wipe that follows (put leaves the slot marked enqueued).
        if self.slot.put(frame, self.signal.generation(), false) {
            enqueue(
                &tx.unbounded(),
                Outgoing {
                    body: Body::PreviewFrame {
                        slot: self.slot.clone(),
                    },
                    live: None,
                },
            );
        }
    }
}

pub(super) enum WriteCancel {
    Relay(tokio::time::Instant),
    PreviewGate(Arc<crate::cua::live_frames::LiveStateSignal>, u64),
}

/// Resolves once the preview control-state generation moves past `expected_gen`.
pub(super) async fn preview_gate_closed(
    signal: &crate::cua::live_frames::LiveStateSignal,
    expected_gen: u64,
) {
    loop {
        let notified = signal.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if signal.generation() != expected_gen {
            return;
        }
        notified.await;
    }
}

pub(super) async fn write_frame_with_cancel<S, E>(
    sink: &mut S,
    text: String,
    cancel: Option<WriteCancel>,
) -> Result<(), ()>
where
    S: futures_util::Sink<Message, Error = E> + Unpin,
{
    match cancel {
        // Expiry wins every poll (biased): a write that becomes ready after the
        // deadline is abandoned with the connection, never completed late.
        Some(WriteCancel::Relay(deadline)) => tokio::select! { biased;
            _ = tokio::time::sleep_until(deadline) => Err(()),
            sent = sink.send(Message::Text(text.into())) => sent.map_err(|_| ()),
        },
        // Gate revocation wins every poll (biased): a backpressured JPEG write whose control-state
        // generation bumps mid-send is abandoned immediately rather than finishing after Stop,
        // Pause, Private, or Revoke.
        Some(WriteCancel::PreviewGate(signal, expected_gen)) => tokio::select! { biased;
            () = preview_gate_closed(&signal, expected_gen) => Err(()),
            sent = sink.send(Message::Text(text.into())) => sent.map_err(|_| ()),
        },
        None => sink.send(Message::Text(text.into())).await.map_err(|_| ()),
    }
}

impl PreviewFrameSlot {
    pub(super) fn new(
        state_signal: Arc<crate::cua::live_frames::LiveStateSignal>,
        sub_id: String,
        thread_id: ThreadId,
    ) -> Arc<Self> {
        Arc::new(Self {
            state_signal,
            private_frame: HostFrame::PreviewFrame {
                sub_id,
                thread_id,
                event: goat2_contracts::PreviewFrameEvent::Unavailable {
                    reason: goat2_contracts::PreviewFrameNoPicture::Private,
                },
            },
            state: std::sync::Mutex::new(PreviewFrameSlotState::default()),
        })
    }

    pub(super) fn is_private_refusal(frame: &HostFrame) -> bool {
        matches!(
            frame,
            HostFrame::PreviewFrame {
                event: goat2_contracts::PreviewFrameEvent::Unavailable {
                    reason: goat2_contracts::PreviewFrameNoPicture::Private,
                },
                ..
            }
        )
    }

    pub(super) fn is_refusal(frame: &HostFrame) -> bool {
        matches!(
            frame,
            HostFrame::PreviewFrame {
                event: goat2_contracts::PreviewFrameEvent::Unavailable { .. },
                ..
            }
        )
    }

    pub(super) fn put(&self, frame: HostFrame, gate_gen: u64, carry_private: bool) -> bool {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if carry_private || Self::is_private_refusal(&frame) {
            st.undelivered_private = true;
            st.private_epoch = st.private_epoch.saturating_add(1);
        }
        // Preserve an undelivered `Private` wipe against subsequent `Paused`/`Stopped`/other
        // refusals — even if a replacement JPEG temporarily sat in `pending` before `Stop`!
        if st.undelivered_private && Self::is_refusal(&frame) {
            st.pending = Some((self.private_frame.clone(), gate_gen));
        } else {
            st.pending = Some((frame, gate_gen));
        }
        if st.enqueued {
            false
        } else {
            st.enqueued = true;
            true
        }
    }

    pub(super) fn take_admitted(
        self: &Arc<Self>,
    ) -> Option<(String, Option<WriteCancel>, Option<PreviewWriteCommit>)> {
        let (frame, gate_gen, undelivered_private, private_epoch) = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.enqueued = false;
            let (frame, gate_gen) = st.pending.take()?;
            (frame, gate_gen, st.undelivered_private, st.private_epoch)
        };
        let is_pixels = matches!(
            &frame,
            HostFrame::PreviewFrame {
                event: goat2_contracts::PreviewFrameEvent::Frame { .. },
                ..
            }
        );
        if is_pixels && self.state_signal.generation() != gate_gen {
            // The replacement JPEG was invalidated (Stop/Pause/Private/Revoke) before writing.
            // If a `Private` wipe obligation was still undelivered, emit `Private` immediately
            // so the card wipes its pre-private image instead of keeping it in stopped state.
            if undelivered_private {
                let text = serde_json::to_string(&self.private_frame)
                    .ok()
                    .map(within_frame_cap)?;
                return Some((
                    text,
                    None,
                    Some(PreviewWriteCommit {
                        slot: self.clone(),
                        private_epoch,
                    }),
                ));
            }
            return None;
        }
        let text = serde_json::to_string(&frame).ok().map(within_frame_cap)?;
        let cancel =
            is_pixels.then(|| WriteCancel::PreviewGate(self.state_signal.clone(), gate_gen));
        let commit =
            (undelivered_private && (is_pixels || Self::is_private_refusal(&frame))).then(|| {
                PreviewWriteCommit {
                    slot: self.clone(),
                    private_epoch,
                }
            });
        Some((text, cancel, commit))
    }
}
