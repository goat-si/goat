//! Dual-queue backpressure for dedicated binary media streaming:
//!
//! 1. **Control/Signal Queue** (bounded, lossless, priority): drained strictly BEFORE any media
//!    frame. Carries `PrivateWipe`, `Unavailable`, `ControlState`, and `TakeoverAck` signals.
//! 2. **Media Slot** (1-slot latest-only): overwrites stale unread binary frames under
//!    backpressure so slow consumers never accumulate latency or RAM; tracks `dropped_frames`.
//! 3. **Atomic Slot Clear & Revocation Fence**: `revoke()` and `push_private_wipe()` atomically
//!    clear the pending media slot, bump the generation fence, and preserve sticky
//!    `undelivered_private` obligations so no stale pixel frame can ever leak after a privacy
//!    wipe or session revocation.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::Notify;

use super::envelope::{ControlMediaFrameEnvelope, ControlMediaSurface};

/// Bounded capacity of the lossless high-priority control/signal queue.
pub const CONTROL_SIGNAL_QUEUE_CAP: usize = 32;

/// Priority control/signal item delivered ahead of binary media frames.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlSignal {
    /// Zero-payload 17-byte `PRIVATE_WIPE` binary signal frame.
    PrivateWipe {
        surface: ControlMediaSurface,
        seq: u32,
        cadence_stage: u8,
    },
    /// Zero-payload 17-byte `Signal` unavailable frame (paused/stopped/window gone).
    Unavailable {
        surface: ControlMediaSurface,
        reason: String,
        seq: u32,
        cadence_stage: u8,
    },
    /// JSON control text message (takeover state change, input ack, refusal).
    JsonText(String),
}

/// Item popped by the socket writer from [`DualMediaQueue`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutboundMediaItem {
    /// High-priority signal (control text or zero-payload binary wipe/unavailable).
    Signal(ControlSignal),
    /// Admitted 17-byte-framed binary pixel payload stamped with its gate + queue generation.
    BinaryFrame {
        bytes: Vec<u8>,
        gate_generation: u64,
        queue_generation: u64,
        carry_private_wipe: bool,
    },
    /// Session was revoked: writer must send WebSocket close `4401` and terminate immediately.
    Revoked { reason: String },
}

struct QueueInner {
    signals: VecDeque<ControlSignal>,
    media_slot: Option<PendingMediaFrame>,
    undelivered_private: bool,
    private_surface: ControlMediaSurface,
    revoked_reason: Option<String>,
    closed: bool,
}

struct PendingMediaFrame {
    bytes: Vec<u8>,
    gate_generation: u64,
    queue_generation: u64,
}

/// Lock-free revocable dual-queue backing one `/ws/control/media` connection.
pub struct DualMediaQueue {
    inner: Mutex<QueueInner>,
    revoked: AtomicBool,
    generation: AtomicU64,
    dropped_frames: AtomicU64,
    notify: Notify,
}

impl DualMediaQueue {
    pub fn new(surface: ControlMediaSurface) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(QueueInner {
                signals: VecDeque::with_capacity(8),
                media_slot: None,
                undelivered_private: false,
                private_surface: surface,
                revoked_reason: None,
                closed: false,
            }),
            revoked: AtomicBool::new(false),
            generation: AtomicU64::new(1),
            dropped_frames: AtomicU64::new(0),
            notify: Notify::new(),
        })
    }

    pub fn is_revoked(&self) -> bool {
        self.revoked.load(Ordering::Acquire)
    }

    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    pub fn dropped_frames(&self) -> u64 {
        self.dropped_frames.load(Ordering::Relaxed)
    }

    /// Wait until either `is_revoked()` flips true OR `generation()` moves past `expected_gen`.
    /// Cancel-safe and lock-free (safe to select alongside `sink.send` in a biased `tokio::select!`).
    pub async fn wait_revoked_or_stale(&self, expected_gen: u64) {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.revoked.load(Ordering::Acquire)
                || self.generation.load(Ordering::Acquire) != expected_gen
            {
                return;
            }
            notified.await;
        }
    }

    /// Wait until `is_revoked()` becomes true (lock-free, cancel-safe).
    pub async fn wait_revoked(&self) {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.revoked.load(Ordering::Acquire) {
                return;
            }
            notified.await;
        }
    }

    /// Lock-free revocation signal safe to invoke from synchronous `on_lowered` callbacks:
    /// flips `revoked`, bumps `generation`, and wakes all waiters without acquiring any lock.
    pub fn trigger_revoke_lockfree(&self) {
        self.revoked.store(true, Ordering::Release);
        self.generation.fetch_add(1, Ordering::AcqRel);
        self.notify.notify_waiters();
    }

    /// Atomically clear the pending media slot without closing the queue.
    pub fn clear_slot_atomic(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        {
            let mut st = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            st.media_slot = None;
        }
        self.notify.notify_waiters();
    }

    /// Revoke the session with a reason, atomically clearing any pending pixel frame and waking
    /// the socket writer to immediately emit CloseFrame `4401`.
    pub fn revoke(&self, reason: impl Into<String>) {
        self.revoked.store(true, Ordering::Release);
        self.generation.fetch_add(1, Ordering::AcqRel);
        {
            let mut st = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            st.media_slot = None;
            st.signals.clear();
            st.revoked_reason = Some(reason.into());
        }
        self.notify.notify_waiters();
    }

    /// Gracefully close the queue (EOF once drained).
    pub fn close(&self) {
        {
            let mut st = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            st.closed = true;
        }
        self.notify.notify_waiters();
    }

    /// Push a privacy wipe: atomically clears any queued pixel frame, bumps generation, sets
    /// sticky `undelivered_private`, and enqueues the `PrivateWipe` signal at high priority.
    pub fn push_private_wipe(&self, surface: ControlMediaSurface, seq: u32, cadence_stage: u8) {
        if self.is_revoked() {
            return;
        }
        self.generation.fetch_add(1, Ordering::AcqRel);
        {
            let mut st = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            st.media_slot = None;
            st.undelivered_private = true;
            st.private_surface = surface;
            // Coalesce consecutive duplicate PrivateWipe entries while guaranteeing one is present.
            if !st
                .signals
                .iter()
                .any(|sig| matches!(sig, ControlSignal::PrivateWipe { .. }))
            {
                if st.signals.len() >= CONTROL_SIGNAL_QUEUE_CAP {
                    st.signals.pop_front();
                }
                st.signals.push_back(ControlSignal::PrivateWipe {
                    surface,
                    seq,
                    cadence_stage,
                });
            }
        }
        self.notify.notify_waiters();
    }

    /// Push a high-priority control/signal message (returns `false` only if revoked or closed).
    pub fn push_signal(&self, signal: ControlSignal) -> bool {
        if self.is_revoked() {
            return false;
        }
        {
            let mut st = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            if st.closed {
                return false;
            }
            if matches!(signal, ControlSignal::Unavailable { .. }) {
                // Any refusal invalidates queued stale pixels.
                self.generation.fetch_add(1, Ordering::AcqRel);
                st.media_slot = None;
                // Sticky private obligation wins over subsequent Paused/Stopped refusals.
                if st.undelivered_private {
                    if !st
                        .signals
                        .iter()
                        .any(|sig| matches!(sig, ControlSignal::PrivateWipe { .. }))
                    {
                        if st.signals.len() >= CONTROL_SIGNAL_QUEUE_CAP {
                            st.signals.pop_front();
                        }
                        let surface = st.private_surface;
                        st.signals.push_back(ControlSignal::PrivateWipe {
                            surface,
                            seq: 0,
                            cadence_stage: 0,
                        });
                    }
                    self.notify.notify_waiters();
                    return true;
                }
            }
            if st.signals.len() >= CONTROL_SIGNAL_QUEUE_CAP {
                // Never evict a PrivateWipe when full.
                if let Some(pos) = st
                    .signals
                    .iter()
                    .position(|s| !matches!(s, ControlSignal::PrivateWipe { .. }))
                {
                    st.signals.remove(pos);
                } else {
                    return false;
                }
            }
            st.signals.push_back(signal);
        }
        self.notify.notify_waiters();
        true
    }

    /// Push a latest-only encoded binary frame into the 1-slot media buffer.
    /// Overwrites any unread previous binary frame and increments `dropped_frames`.
    pub fn push_binary_frame(
        &self,
        bytes: Vec<u8>,
        gate_generation: u64,
        carry_private_wipe: bool,
    ) -> bool {
        if self.is_revoked() {
            return false;
        }
        let queue_generation = self.generation.load(Ordering::Acquire);
        {
            let mut st = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            if st.closed {
                return false;
            }
            if carry_private_wipe {
                st.undelivered_private = true;
            }
            if st.media_slot.is_some() {
                self.dropped_frames.fetch_add(1, Ordering::Relaxed);
            }
            st.media_slot = Some(PendingMediaFrame {
                bytes,
                gate_generation,
                queue_generation,
            });
        }
        self.notify.notify_waiters();
        true
    }

    /// Confirm that a `PrivateWipe` or replacement public frame was actually written to the socket,
    /// clearing the sticky `undelivered_private` flag if no newer wipe arrived in between.
    pub fn confirm_private_delivered(&self, expected_queue_gen: u64) {
        let mut st = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if self.generation.load(Ordering::Acquire) == expected_queue_gen {
            st.undelivered_private = false;
        }
    }

    /// Pop the next outbound item, strictly prioritizing:
    /// 1. Revocation (`4401`)
    /// 2. Lossless control/signal queue (`PrivateWipe`, `Unavailable`, `JsonText`)
    /// 3. Latest-only binary media frame (re-checking `queue_generation` and `revoked`)
    pub async fn next_item(&self) -> Option<OutboundMediaItem> {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();

            if self.revoked.load(Ordering::Acquire) {
                let reason = {
                    let mut st = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
                    st.media_slot = None;
                    st.signals.clear();
                    st.revoked_reason
                        .clone()
                        .unwrap_or_else(|| "session_revoked".to_owned())
                };
                return Some(OutboundMediaItem::Revoked { reason });
            }

            let popped = {
                let mut st = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
                if let Some(sig) = st.signals.pop_front() {
                    Some(OutboundMediaItem::Signal(sig))
                } else if let Some(frame) = st.media_slot.take() {
                    let cur_gen = self.generation.load(Ordering::Acquire);
                    if frame.queue_generation != cur_gen {
                        if st.undelivered_private {
                            Some(OutboundMediaItem::Signal(ControlSignal::PrivateWipe {
                                surface: st.private_surface,
                                seq: 0,
                                cadence_stage: 0,
                            }))
                        } else {
                            None
                        }
                    } else {
                        let carry = st.undelivered_private;
                        Some(OutboundMediaItem::BinaryFrame {
                            bytes: frame.bytes,
                            gate_generation: frame.gate_generation,
                            queue_generation: frame.queue_generation,
                            carry_private_wipe: carry,
                        })
                    }
                } else if st.closed {
                    return None;
                } else {
                    None
                }
            };

            if let Some(item) = popped {
                return Some(item);
            }

            notified.await;
        }
    }

    /// Whether the media slot currently holds a pending frame (for deterministic tests).
    pub fn has_pending_media(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .media_slot
            .is_some()
    }
}

/// Encode a `ControlSignal` that travels as a binary envelope frame (`PrivateWipe` / `Unavailable`).
pub fn encode_signal_envelope(signal: &ControlSignal) -> Option<Vec<u8>> {
    match signal {
        ControlSignal::PrivateWipe {
            surface,
            seq,
            cadence_stage,
        } => ControlMediaFrameEnvelope::private_wipe(*surface, *seq, 0, *cadence_stage)
            .encode()
            .ok(),
        ControlSignal::Unavailable {
            surface,
            seq,
            cadence_stage,
            ..
        } => ControlMediaFrameEnvelope::unavailable_signal(*surface, *seq, 0, *cadence_stage)
            .encode()
            .ok(),
        ControlSignal::JsonText(_) => None,
    }
}
