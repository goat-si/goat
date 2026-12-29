//! Internal state, runtime management, and `PenTransportManager` implementation details.

use std::collections::HashMap;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use goat2_mobile_transport::pen::client::{
    BoundedOutboundQueue, InboundBinaryProcessor, MAX_WS_FRAME_BYTES, OutboundWsFrame,
    SocketNegotiationState,
};
use goat2_mobile_transport::pen::failback::{FailbackClock, FailbackScheduler, RelayProber};
use goat2_mobile_transport::pen::pathrace::{DirectAddrCache, RelayWinnerCache};
use goat2_mobile_transport::pen::wire::close_code;
use goat2_mobile_transport::svc::tunnel_v2::{TunnelStats, Tunnels};
use tokio::runtime::{Builder as RuntimeBuilder, Handle, Runtime};
use tokio::sync::{Notify, watch};
use zeroize::Zeroizing;

use crate::error::redact_error_message;

use super::callback_dispatch::CallbackOrderGate;
use super::codec::{Z1Processor, is_device_stream_route, is_speech_route, parse_open_options};
use super::direct_hints::{CachedDial, PenDirectHintCache, pen_direct_hint_cache_open};
use super::lifecycle::{finish_socket_once, finish_socket_once_async, run_socket_lifecycle};
use super::progress::InboundProgress;
use super::terminal_binary::TerminalBinaryNegotiation;
use super::{
    MAX_CONFIG_SOCKETS, PenOpenOptions, PenPathKind, PenSocketListener, PenTransportConfig,
    PenTransportError, PenTransportManager, PenTransportStats, RUNTIME_SHUTDOWN_TIMEOUT,
};

/// Upper bound on concurrent blocking callback threads spawned by the internal Tokio runtime so
/// 20+ connected hosts can deliver callbacks concurrently without starving the 2 async I/O
/// workers or exceeding mobile thread budgets.
pub(super) const MAX_CALLBACK_BLOCKING_THREADS: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SlotPhase {
    Pending,
    Active,
    Closed,
}

pub(super) struct SocketSlot {
    pub(super) socket_id: String,
    pub(super) generation: u64,
    pub(super) is_speech: bool,
    pub(super) is_device_stream: bool,
    pub(super) listener: Arc<dyn PenSocketListener>,
    pub(super) phase: Mutex<SlotPhase>,
    pub(super) path_kind: Mutex<PenPathKind>,
    pub(super) callback_gate: Mutex<CallbackOrderGate>,
    pub(super) closed: AtomicBool,
    pub(super) cancel: Arc<Notify>,
    pub(super) canceled_flag: Arc<AtomicBool>,
    /// Level-triggered cancellation channel so `reader_task` and pre-dial waits never miss a
    /// pre-cancelled or mid-callback wakeup.
    pub(super) cancel_tx: watch::Sender<bool>,
    pub(super) cancel_rx: watch::Receiver<bool>,
    pub(super) outbound: Arc<BoundedOutboundQueue>,
    /// Serializes multi-frame outbound headroom checks and enqueues per socket.
    pub(super) outbound_write_lock: Mutex<()>,
    pub(super) negotiation: Arc<Mutex<SocketNegotiationState>>,
    pub(super) terminal_binary: Mutex<TerminalBinaryNegotiation>,
    pub(super) inbound: Arc<InboundProgress>,
    /// The relay that carries the socket (`None` before it opened or on a direct path).
    pub(super) relay: Mutex<Option<String>>,
    /// Level-triggered signal set once a failback move claimed this socket (terminal close 4000).
    pub(super) redial_tx: watch::Sender<bool>,
    pub(super) redial_rx: watch::Receiver<bool>,
    /// The socket's terminal cause once something claimed it ahead of its close (a failback move). First wins:
    /// every finish path reports it (finish_socket_once), whichever path finishes the socket.
    pub(super) terminal: Mutex<Option<(u16, String)>>,
}

impl SocketSlot {
    pub(super) fn trigger_cancel(&self) {
        self.canceled_flag.store(true, Ordering::Release);
        let _ = self.cancel_tx.send(true);
        self.cancel.notify_waiters();
    }
}

pub(super) struct ManagerState {
    pub(super) slots: HashMap<String, Arc<SocketSlot>>,
    pub(super) pending_opens: u64,
    pub(super) active_sockets: u64,
    pub(super) total_opened: u64,
    pub(super) total_closed: u64,
    pub(super) shutdown: bool,
    pub(super) runtime: Option<Runtime>,
}

pub(super) struct ManagerInner {
    pub(super) config: PenTransportConfig,
    pub(super) state: Mutex<ManagerState>,
    pub(super) winners: RelayWinnerCache,
    /// Per-node admission generations (and, without a hint store, the in-memory hints).
    pub(super) direct_cache: Arc<DirectAddrCache>,
    /// Shared process cache, when Rust owns the hint file this launch.
    pub(super) hint_store: Option<Arc<PenDirectHintCache>>,
    pub(super) binary_processor: Option<Arc<dyn InboundBinaryProcessor>>,
    /// Moves sockets that landed on a relay other than the node's primary back to it.
    pub(super) failback: FailbackScheduler,
    pub(super) failback_paused: AtomicBool,
    /// The relay tunnels this manager's dials share (one per relay, node and channel); retired process-wide.
    pub(super) tunnels: Tunnels,
    pub(super) total_text_frames_in: AtomicU64,
    pub(super) total_binary_frames_in: AtomicU64,
    pub(super) total_frames_out: AtomicU64,
    pub(super) listener_failures: AtomicU64,
    pub(super) panics_caught: AtomicU64,
}

impl ManagerInner {
    // Only terminal cleanup may recover the guard to drain listeners and the runtime.
    pub(super) fn checked_state(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, ManagerState>, PenTransportError> {
        self.state.lock().map_err(|_| PenTransportError::Poisoned)
    }

    pub(super) fn ensure_runtime_handle(&self) -> Result<Handle, PenTransportError> {
        let mut guard = self.checked_state()?;
        if guard.shutdown {
            return Err(PenTransportError::ShutDown);
        }
        if let Some(ref rt) = guard.runtime {
            return Ok(rt.handle().clone());
        }
        let rt = RuntimeBuilder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(MAX_CALLBACK_BLOCKING_THREADS)
            .thread_name("goat-pen-rs")
            .enable_all()
            .build()
            .map_err(|e| PenTransportError::Internal {
                reason: format!("failed to build tokio runtime: {e}"),
            })?;
        let handle = rt.handle().clone();
        guard.runtime = Some(rt);
        Ok(handle)
    }

    pub(super) fn record_listener_failure(&self, panicked: bool) {
        self.listener_failures.fetch_add(1, Ordering::Relaxed);
        if panicked {
            self.panics_caught.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub(super) fn build(
        config: PenTransportConfig,
        binary_processor: Option<Arc<dyn InboundBinaryProcessor>>,
        hint_store: Option<Arc<PenDirectHintCache>>,
    ) -> Self {
        Self::build_with_failback(
            config,
            binary_processor,
            hint_store,
            FailbackScheduler::system(),
        )
    }

    pub(super) fn build_with_failback(
        config: PenTransportConfig,
        binary_processor: Option<Arc<dyn InboundBinaryProcessor>>,
        hint_store: Option<Arc<PenDirectHintCache>>,
        failback: FailbackScheduler,
    ) -> Self {
        Self {
            config,
            state: Mutex::new(ManagerState {
                slots: HashMap::new(),
                pending_opens: 0,
                active_sockets: 0,
                total_opened: 0,
                total_closed: 0,
                shutdown: false,
                runtime: None,
            }),
            winners: RelayWinnerCache::new(),
            direct_cache: Arc::new(DirectAddrCache::new()),
            hint_store,
            binary_processor,
            failback,
            failback_paused: AtomicBool::new(false),
            tunnels: Tunnels::default(),
            total_text_frames_in: AtomicU64::new(0),
            total_binary_frames_in: AtomicU64::new(0),
            total_frames_out: AtomicU64::new(0),
            listener_failures: AtomicU64::new(0),
            panics_caught: AtomicU64::new(0),
        }
    }
}

impl PenTransportManager {
    /// Rust-only constructor allowing a custom `InboundBinaryProcessor` (e.g. bridging Stage 1's
    /// `goat2_client_ffi::zstd_bridge::decode_z1` once merged, or test processors).
    pub fn with_binary_processor(
        config: PenTransportConfig,
        processor: Arc<dyn InboundBinaryProcessor>,
    ) -> Result<Arc<Self>, PenTransportError> {
        config.validate()?;
        Ok(Arc::new(Self {
            inner: Arc::new(ManagerInner::build(config, Some(processor), None)),
        }))
    }

    /// Rust-only helper to negotiate `client_ws.zstd/1` (plus optional SchemaBinary) on an open
    /// socket ONLY when an `InboundBinaryProcessor` with `supports_zstd() == true` is installed.
    pub fn offer_zstd_for_socket(
        &self,
        socket_id: &str,
        req_id: String,
        include_schema_binary: bool,
    ) -> Result<(), PenTransportError> {
        let supports = self
            .inner
            .binary_processor
            .as_ref()
            .is_some_and(|p| p.supports_zstd());
        if !supports {
            return Err(PenTransportError::NotNegotiated {
                reason: "zstd binary processor is not installed".into(),
            });
        }
        let slot = self.lookup_active_slot(socket_id)?;
        if slot.is_speech || slot.is_device_stream {
            return Err(PenTransportError::InvalidArgument {
                reason: "client_ws.zstd/1 is not supported on speech or device-stream sockets"
                    .into(),
            });
        }
        let frame = {
            let mut neg = slot.negotiation.lock().unwrap_or_else(|e| e.into_inner());
            let mut term = slot
                .terminal_binary
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if term.has_offered_or_granted() {
                return Err(PenTransportError::InvalidArgument {
                    reason: "transport already offered".into(),
                });
            }
            let frame = neg
                .record_zstd_offer(req_id.clone(), include_schema_binary)
                .map_err(|e| PenTransportError::InvalidArgument {
                    reason: e.to_string(),
                })?;
            term.record_external_offer(req_id.clone());
            term.record_zstd_offer();
            frame
        };
        if let Err(e) = slot.outbound.try_push(OutboundWsFrame::Text(frame)) {
            // The offer never left: take it back cleanly across both negotiation states.
            let mut neg = slot.negotiation.lock().unwrap_or_else(|e| e.into_inner());
            let mut term = slot
                .terminal_binary
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            *neg = SocketNegotiationState::default();
            term.withdraw_offer(&req_id);
            return Err(PenTransportError::QueueFull {
                reason: e.to_string(),
            });
        }
        self.inner.total_frames_out.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    /// Rust-only: counters of this manager's relay tunnels (tests and diagnostics).
    pub fn tunnel_stats(&self) -> TunnelStats {
        self.inner.tunnels.stats()
    }

    /// Rust-only: whether this manager's probe found that `relay_url` offers tunnels (its pong came back).
    pub fn relay_tunnel_supported(&self, relay_url: &str) -> bool {
        self.inner.tunnels.supported(relay_url)
    }

    /// Rust-only: whether a relay won this manager's last race with direct candidates to `node_id` (tests).
    pub fn relay_won_last(&self, node_id: &str) -> bool {
        self.inner.winners.relay_won_last(node_id)
    }

    /// Rust-only constructor with an injected failback clock and relay prober (tests drive a manual clock; the
    /// UniFFI constructors use the system clock and the WebSocket prober).
    pub fn with_failback(
        config: PenTransportConfig,
        clock: Arc<dyn FailbackClock>,
        prober: Arc<dyn RelayProber>,
    ) -> Result<Arc<Self>, PenTransportError> {
        config.validate()?;
        Ok(Arc::new(Self {
            inner: Arc::new(ManagerInner::build_with_failback(
                config,
                None,
                None,
                FailbackScheduler::new(clock, prober),
            )),
        }))
    }

    /// Rust-only: the relay that carries an open socket (`None` when unknown, direct or closed).
    pub fn socket_relay(&self, socket_id: &str) -> Option<String> {
        let slot = self.lookup_active_slot(socket_id).ok()?;
        slot.relay.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Rust-only hook for the app's background quiesce: pausing stops every failback timer and probe; resuming
    /// starts them again.
    pub fn set_failback_paused(&self, paused: bool) {
        self.inner.failback_paused.store(paused, Ordering::Release);
        self.inner.failback.set_paused(paused);
    }

    /// Rust-only diagnostic for tests/lifecycle: whether background quiesce has paused failback.
    #[doc(hidden)]
    pub fn is_failback_paused(&self) -> bool {
        self.inner.failback_paused.load(Ordering::Acquire)
    }

    /// Rust-only: nodes with a failback schedule now (sockets on a relay other than the node's primary).
    pub fn failback_watched_nodes(&self) -> usize {
        self.inner.failback.watched_nodes()
    }

    #[cfg(test)]
    pub(crate) fn insert_test_active_slot(&self, socket_id: &str, is_speech: bool) {
        self.insert_test_slot_with_flags(socket_id, is_speech, false);
    }

    #[cfg(test)]
    pub(crate) fn insert_test_slot_with_flags(
        &self,
        socket_id: &str,
        is_speech: bool,
        is_device_stream: bool,
    ) {
        struct NoopListener;
        impl PenSocketListener for NoopListener {
            fn on_open(
                &self,
                _: String,
                _: u64,
                _: PenPathKind,
            ) -> Result<(), super::PenListenerError> {
                Ok(())
            }
            fn on_text_frame(
                &self,
                _: String,
                _: u64,
                _: String,
            ) -> Result<(), super::PenListenerError> {
                Ok(())
            }
            fn on_binary_frame(
                &self,
                _: String,
                _: u64,
                _: Vec<u8>,
            ) -> Result<(), super::PenListenerError> {
                Ok(())
            }
            fn on_close(&self, _: super::PenCloseEvent) -> Result<(), super::PenListenerError> {
                Ok(())
            }
        }
        let (cancel_tx, cancel_rx) = watch::channel(false);
        let (redial_tx, redial_rx) = watch::channel(false);
        let slot = Arc::new(SocketSlot {
            socket_id: socket_id.to_owned(),
            generation: 1,
            is_speech,
            is_device_stream,
            listener: Arc::new(NoopListener),
            phase: Mutex::new(SlotPhase::Active),
            path_kind: Mutex::new(PenPathKind::Direct),
            callback_gate: Mutex::new(CallbackOrderGate::default()),
            closed: AtomicBool::new(false),
            cancel: Arc::new(Notify::new()),
            canceled_flag: Arc::new(AtomicBool::new(false)),
            cancel_tx,
            cancel_rx,
            outbound: Arc::new(BoundedOutboundQueue::new()),
            outbound_write_lock: Mutex::new(()),
            negotiation: Arc::new(Mutex::new(SocketNegotiationState::default())),
            terminal_binary: Mutex::new(TerminalBinaryNegotiation::default()),
            inbound: Arc::default(),
            relay: Mutex::new(None),
            redial_tx,
            redial_rx,
            terminal: Mutex::new(None),
        });
        let mut st = self.inner.state.lock().expect("manager state lock");
        st.slots.insert(socket_id.to_owned(), slot);
        st.active_sockets += 1;
    }

    pub(super) fn lookup_active_slot(
        &self,
        socket_id: &str,
    ) -> Result<Arc<SocketSlot>, PenTransportError> {
        let guard = self.inner.checked_state()?;
        if guard.shutdown {
            return Err(PenTransportError::ShutDown);
        }
        let slot = guard.slots.get(socket_id).cloned().ok_or_else(|| {
            PenTransportError::SocketNotFound {
                socket_id: socket_id.to_owned(),
            }
        })?;
        drop(guard);
        let phase = *slot.phase.lock().unwrap_or_else(|e| e.into_inner());
        if phase != SlotPhase::Active {
            return Err(PenTransportError::SocketNotFound {
                socket_id: socket_id.to_owned(),
            });
        }
        Ok(slot)
    }

    pub(super) fn new_inner(config: PenTransportConfig) -> Result<Arc<Self>, PenTransportError> {
        guard_ffi(None, || {
            config.validate()?;
            let hint_store = match config.direct_hints_path.as_deref() {
                Some(path) => {
                    let cache = pen_direct_hint_cache_open(path.to_owned(), config.channel)
                        .map_err(|e| PenTransportError::InvalidArgument {
                            reason: redact_error_message(&e.to_string()),
                        })?;
                    crate::pen_http_media_ffi::set_shared_direct_hint_cache(
                        config.channel,
                        Arc::clone(&cache),
                    );
                    Some(cache)
                }
                None => None,
            };
            Ok(Arc::new(Self {
                inner: Arc::new(ManagerInner::build(
                    config,
                    Some(Arc::new(Z1Processor)),
                    hint_store,
                )),
            }))
        })
    }

    pub(super) fn new_with_direct_hint_cache_inner(
        config: PenTransportConfig,
        cache: Arc<PenDirectHintCache>,
    ) -> Result<Arc<Self>, PenTransportError> {
        guard_ffi(None, || {
            config.validate()?;
            Ok(Arc::new(Self {
                inner: Arc::new(ManagerInner::build(
                    config,
                    Some(Arc::new(Z1Processor)),
                    Some(cache),
                )),
            }))
        })
    }

    pub(super) fn open_socket_inner(
        &self,
        mut options: PenOpenOptions,
        listener: Arc<dyn PenSocketListener>,
    ) -> Result<(), PenTransportError> {
        let local_noise_key_b64 = Zeroizing::new(std::mem::take(&mut options.local_noise_key_b64));
        let local_sign_key_b64 = Zeroizing::new(std::mem::take(&mut options.local_sign_key_b64));
        guard_ffi(Some(&self.inner.panics_caught), || {
            let epoch = self.inner.direct_cache.current_epoch(&options.node_id);
            let admission = self
                .inner
                .hint_store
                .as_ref()
                .map(|cache| cache.admit(&options.node_id));
            let (dial_opts, identity) = parse_open_options(
                &options,
                &local_noise_key_b64,
                &local_sign_key_b64,
                &self.inner.config,
                &self.inner.direct_cache,
                admission.is_some(),
            )?;
            let shared = admission.map(|(cache, token)| {
                CachedDial::begin(cache, token, epoch, &dial_opts, &identity)
            });
            let handle = self.inner.ensure_runtime_handle()?;

            let is_speech = is_speech_route(&options.ws_path);
            let is_device_stream = is_device_stream_route(&options.ws_path);
            let (cancel_tx, cancel_rx) = watch::channel(false);
            let (redial_tx, redial_rx) = watch::channel(false);
            let slot = Arc::new(SocketSlot {
                socket_id: options.socket_id.clone(),
                generation: options.generation,
                is_speech,
                is_device_stream,
                listener,
                phase: Mutex::new(SlotPhase::Pending),
                path_kind: Mutex::new(PenPathKind::Unknown),
                callback_gate: Mutex::new(CallbackOrderGate::default()),
                closed: AtomicBool::new(false),
                cancel: Arc::new(Notify::new()),
                canceled_flag: Arc::new(AtomicBool::new(false)),
                cancel_tx,
                cancel_rx,
                outbound: Arc::new(BoundedOutboundQueue::new()),
                outbound_write_lock: Mutex::new(()),
                negotiation: Arc::new(Mutex::new(SocketNegotiationState::default())),
                terminal_binary: Mutex::new(TerminalBinaryNegotiation::default()),
                inbound: Arc::default(),
                relay: Mutex::new(None),
                redial_tx,
                redial_rx,
                terminal: Mutex::new(None),
            });

            {
                let mut guard = self.inner.checked_state()?;
                if guard.shutdown {
                    return Err(PenTransportError::ShutDown);
                }
                if guard.slots.contains_key(&options.socket_id) {
                    return Err(PenTransportError::SocketAlreadyExists {
                        socket_id: options.socket_id,
                    });
                }
                let max_total_sockets = if self.inner.config.enforce_socket_cap {
                    (self.inner.config.max_active_sockets as usize).min(MAX_CONFIG_SOCKETS as usize)
                } else {
                    MAX_CONFIG_SOCKETS as usize
                };
                if guard.slots.len() >= max_total_sockets {
                    return Err(PenTransportError::CapExceeded {
                        reason: format!("total socket limit ({max_total_sockets}) reached"),
                    });
                }
                if guard.pending_opens >= self.inner.config.max_pending_opens as u64 {
                    return Err(PenTransportError::CapExceeded {
                        reason: format!(
                            "pending opens cap ({}) reached",
                            self.inner.config.max_pending_opens
                        ),
                    });
                }
                if self.inner.config.enforce_socket_cap
                    && (guard.active_sockets + guard.pending_opens)
                        >= self.inner.config.max_active_sockets as u64
                {
                    return Err(PenTransportError::CapExceeded {
                        reason: format!(
                            "active socket cap ({}) reached",
                            self.inner.config.max_active_sockets
                        ),
                    });
                }
                guard
                    .slots
                    .insert(options.socket_id.clone(), Arc::clone(&slot));
                guard.pending_opens += 1;
            }

            let inner = Arc::clone(&self.inner);
            let slot_for_worker = Arc::clone(&slot);
            let inner_for_sup = Arc::clone(&self.inner);
            let slot_for_sup = Arc::clone(&slot);

            let worker_handle = handle.spawn(async move {
                run_socket_lifecycle(inner, slot_for_worker, dial_opts, identity, epoch, shared)
                    .await;
            });

            // Supervise the worker task so any unexpected panic still settles `on_close(1011)` and
            // decrements counters instead of leaking a pending/active socket forever.
            handle.spawn(async move {
                if let Err(join_err) = worker_handle.await
                    && join_err.is_panic()
                {
                    inner_for_sup.panics_caught.fetch_add(1, Ordering::Relaxed);
                    finish_socket_once_async(
                        &inner_for_sup,
                        &slot_for_sup,
                        1011,
                        "internal transport panic".into(),
                        false,
                        None,
                        Some("internal transport task panicked".into()),
                    )
                    .await;
                }
            });

            Ok(())
        })
    }

    pub(super) fn cancel_open_inner(
        &self,
        socket_id: String,
        generation: u64,
    ) -> Result<bool, PenTransportError> {
        guard_ffi(Some(&self.inner.panics_caught), || {
            let slot = {
                let guard = self.inner.checked_state()?;
                guard.slots.get(&socket_id).cloned()
            };
            let Some(slot) = slot else {
                return Ok(false);
            };
            if generation != 0 && slot.generation != generation {
                return Ok(false);
            }
            finish_socket_once(
                &self.inner,
                &slot,
                close_code::NORMAL,
                "canceled".into(),
                true,
                None,
                None,
            );
            Ok(true)
        })
    }

    pub(super) fn send_text_inner(
        &self,
        socket_id: String,
        text: String,
    ) -> Result<(), PenTransportError> {
        guard_ffi(Some(&self.inner.panics_caught), || {
            if text.len() > MAX_WS_FRAME_BYTES {
                return Err(PenTransportError::InvalidArgument {
                    reason: format!("text frame exceeds {MAX_WS_FRAME_BYTES} bytes"),
                });
            }
            let slot = self.lookup_active_slot(&socket_id)?;
            let _write_guard = slot
                .outbound_write_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            slot.inbound.observe_request(&text);
            slot.outbound
                .try_push(OutboundWsFrame::Text(text))
                .map_err(|e| PenTransportError::QueueFull {
                    reason: e.to_string(),
                })?;
            self.inner.total_frames_out.fetch_add(1, Ordering::Relaxed);
            Ok(())
        })
    }

    pub(super) fn send_binary_inner(
        &self,
        socket_id: String,
        data: Vec<u8>,
    ) -> Result<(), PenTransportError> {
        guard_ffi(Some(&self.inner.panics_caught), || {
            // Match GoatPen SendSpeech. Machine frames must use the negotiated schema path.
            const MAX_PCM_BYTES: usize = 16 * 1024;
            let slot = self.lookup_active_slot(&socket_id)?;
            if !slot.is_speech
                || data.is_empty()
                || data.len() > MAX_PCM_BYTES
                || !data.len().is_multiple_of(2)
            {
                return Err(PenTransportError::InvalidArgument {
                    reason: "invalid PCM16 speech frame".into(),
                });
            }
            let _write_guard = slot
                .outbound_write_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            slot.outbound
                .try_push(OutboundWsFrame::Binary(data))
                .map_err(|e| PenTransportError::QueueFull {
                    reason: e.to_string(),
                })?;
            self.inner.total_frames_out.fetch_add(1, Ordering::Relaxed);
            Ok(())
        })
    }

    pub(super) fn offer_schema_binary_inner(
        &self,
        socket_id: String,
        req_id: String,
    ) -> Result<(), PenTransportError> {
        guard_ffi(Some(&self.inner.panics_caught), || {
            let slot = self.lookup_active_slot(&socket_id)?;
            if slot.is_speech || slot.is_device_stream {
                return Err(PenTransportError::InvalidArgument {
                    reason: "SchemaBinary is not supported on speech or device-stream sockets"
                        .into(),
                });
            }
            let frame = {
                let mut neg = slot.negotiation.lock().unwrap_or_else(|e| e.into_inner());
                let mut term = slot
                    .terminal_binary
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if term.has_offered_or_granted() {
                    return Err(PenTransportError::InvalidArgument {
                        reason: "transport already offered".into(),
                    });
                }
                let frame = neg
                    .record_schema_binary_offer(req_id.clone())
                    .map_err(|e| PenTransportError::InvalidArgument {
                        reason: e.to_string(),
                    })?;
                term.record_external_offer(req_id.clone());
                frame
            };
            if let Err(e) = slot.outbound.try_push(OutboundWsFrame::Text(frame)) {
                let mut neg = slot.negotiation.lock().unwrap_or_else(|e| e.into_inner());
                let mut term = slot
                    .terminal_binary
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                *neg = SocketNegotiationState::default();
                term.withdraw_offer(&req_id);
                return Err(PenTransportError::QueueFull {
                    reason: e.to_string(),
                });
            }
            self.inner.total_frames_out.fetch_add(1, Ordering::Relaxed);
            Ok(())
        })
    }

    pub(super) fn send_schema_binary_inner(
        &self,
        socket_id: String,
        text: String,
    ) -> Result<(), PenTransportError> {
        guard_ffi(Some(&self.inner.panics_caught), || {
            let slot = self.lookup_active_slot(&socket_id)?;
            let encoded = {
                let neg = slot.negotiation.lock().unwrap_or_else(|e| e.into_inner());
                slot.inbound.observe_request(&text);
                neg.encode_schema_binary_control(text).map_err(|e| {
                    PenTransportError::NotNegotiated {
                        reason: e.to_string(),
                    }
                })?
            };
            slot.outbound
                .try_push(OutboundWsFrame::Binary(encoded))
                .map_err(|e| PenTransportError::QueueFull {
                    reason: e.to_string(),
                })?;
            self.inner.total_frames_out.fetch_add(1, Ordering::Relaxed);
            Ok(())
        })
    }

    pub(super) fn close_socket_inner(
        &self,
        socket_id: String,
        code: u16,
        reason: String,
    ) -> Result<bool, PenTransportError> {
        guard_ffi(Some(&self.inner.panics_caught), || {
            let slot = {
                let guard = self.inner.checked_state()?;
                guard.slots.get(&socket_id).cloned()
            };
            let Some(slot) = slot else {
                return Ok(false);
            };
            let close_code_val = if code == 0 { close_code::NORMAL } else { code };
            let phase = *slot.phase.lock().unwrap_or_else(|e| e.into_inner());
            if phase == SlotPhase::Pending {
                finish_socket_once(
                    &self.inner,
                    &slot,
                    close_code_val,
                    reason,
                    close_code_val == close_code::NORMAL,
                    None,
                    None,
                );
                return Ok(true);
            }
            // Active socket: best-effort enqueue Close frame; if queue full, force-close immediately.
            let push_res = slot.outbound.try_push(OutboundWsFrame::Close {
                code: close_code_val,
                reason: reason.clone(),
            });
            if push_res.is_err() {
                finish_socket_once(
                    &self.inner,
                    &slot,
                    close_code_val,
                    reason,
                    close_code_val == close_code::NORMAL,
                    None,
                    None,
                );
            }
            Ok(true)
        })
    }

    pub(super) fn socket_path_inner(&self, socket_id: String) -> PenPathKind {
        guard_ffi(Some(&self.inner.panics_caught), || {
            let slot = {
                let guard = self.inner.checked_state()?;
                guard.slots.get(&socket_id).cloned()
            };
            Ok(slot
                .map(|s| *s.path_kind.lock().unwrap_or_else(|e| e.into_inner()))
                .unwrap_or(PenPathKind::Unknown))
        })
        .unwrap_or(PenPathKind::Unknown)
    }

    pub(super) fn stats_inner(&self) -> PenTransportStats {
        guard_ffi(Some(&self.inner.panics_caught), || {
            let guard = self.inner.checked_state()?;
            Ok(PenTransportStats {
                active_sockets: guard.active_sockets,
                pending_opens: guard.pending_opens,
                total_opened: guard.total_opened,
                total_closed: guard.total_closed,
                total_text_frames_in: self.inner.total_text_frames_in.load(Ordering::Relaxed),
                total_binary_frames_in: self.inner.total_binary_frames_in.load(Ordering::Relaxed),
                total_frames_out: self.inner.total_frames_out.load(Ordering::Relaxed),
                listener_failures: self.inner.listener_failures.load(Ordering::Relaxed),
                panics_caught: self.inner.panics_caught.load(Ordering::Relaxed),
                direct_hint_cache: self.inner.hint_store.is_some(),
                runtime_started: guard.runtime.is_some(),
                shutdown: guard.shutdown,
            })
        })
        .unwrap_or(PenTransportStats {
            active_sockets: 0,
            pending_opens: 0,
            total_opened: 0,
            total_closed: 0,
            total_text_frames_in: 0,
            total_binary_frames_in: 0,
            total_frames_out: 0,
            listener_failures: 0,
            panics_caught: 1,
            direct_hint_cache: self.inner.hint_store.is_some(),
            runtime_started: false,
            shutdown: true,
        })
    }

    pub(super) fn shutdown_inner(&self) {
        let _ = guard_ffi(Some(&self.inner.panics_caught), || {
            let (drained_slots, runtime) = {
                let mut guard = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
                guard.shutdown = true;
                let slots: Vec<Arc<SocketSlot>> = guard.slots.values().cloned().collect();
                let rt = guard.runtime.take();
                (slots, rt)
            };

            for slot in drained_slots {
                finish_socket_once(
                    &self.inner,
                    &slot,
                    1001,
                    "transport shutdown".into(),
                    false,
                    None,
                    None,
                );
            }

            if let Some(rt) = runtime {
                shutdown_runtime_safely(rt);
            }
            Ok(())
        });
    }
}

impl Drop for PenTransportManager {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn shutdown_runtime_safely(rt: Runtime) {
    if Handle::try_current().is_ok() {
        // Never call `Runtime::shutdown_timeout` from inside a Tokio worker thread (Tokio panics).
        let slot = Arc::new(Mutex::new(Some(rt)));
        let worker_slot = Arc::clone(&slot);
        if std::thread::Builder::new()
            .name("goat-pen-rs-drop".into())
            .spawn(move || {
                if let Some(rt) = worker_slot.lock().unwrap_or_else(|e| e.into_inner()).take() {
                    rt.shutdown_timeout(RUNTIME_SHUTDOWN_TIMEOUT);
                }
            })
            .is_err()
            && let Some(rt) = slot.lock().unwrap_or_else(|e| e.into_inner()).take()
        {
            rt.shutdown_background();
        }
    } else {
        rt.shutdown_timeout(RUNTIME_SHUTDOWN_TIMEOUT);
    }
}

pub(super) fn guard_ffi<T, F>(panics: Option<&AtomicU64>, f: F) -> Result<T, PenTransportError>
where
    F: FnOnce() -> Result<T, PenTransportError>,
{
    match std::panic::catch_unwind(AssertUnwindSafe(f)) {
        Ok(res) => res,
        Err(_) => {
            if let Some(counter) = panics {
                counter.fetch_add(1, Ordering::Relaxed);
            }
            Err(PenTransportError::Internal {
                reason: "panic caught at FFI boundary".into(),
            })
        }
    }
}
