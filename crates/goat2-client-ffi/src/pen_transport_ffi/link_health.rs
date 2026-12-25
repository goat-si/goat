//! How one Pen socket does: the round trip to the host and to the relay, and whether a check runs.

use std::collections::VecDeque;
use std::sync::atomic::Ordering;

use goat2_client_core::supervisor::{LinkPhase, RttEstimator, shows_slow_notice};
use goat2_mobile_transport::liveness::{Liveness, PROBE_ANSWER_CAUTIOUS, PROBE_ANSWER_MIN};
use goat2_mobile_transport::pen::client::OutboundWsFrame;
use goat2_mobile_transport::svc::tunnel_v2::{
    retire_process_tunnels, retire_stale_process_tunnels,
};
use serde_json::json;

use super::manager::guard_ffi;
use super::progress::InboundProgress;
use super::{PenPathKind, PenTransportError, PenTransportManager};
use crate::supervisor_ffi::FfiLinkPhase;

/// Pings that wait for their answer. A host that answers none gets no longer list.
const MAX_WAITING_PINGS: usize = 8;
/// Longer than any `client_pong`.
const MAX_PONG_BYTES: usize = 512;

/// One open Pen socket right now. A socket that closed has none: `SupervisorHandle.link_health` tells about the host then.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPenSocketLinkHealth {
    pub socket_id: String,
    pub generation: u64,
    pub path: PenPathKind,
    /// Connected, Probing or Degraded.
    pub phase: FfiLinkPhase,
    pub phase_elapsed_ms: u64,
    /// The way to the host and back, from `client_ping`.
    pub host_smoothed_rtt_ms: Option<u64>,
    pub host_last_rtt_ms: Option<u64>,
    /// The way to the relay and back, or to the host on a direct path.
    pub link_smoothed_rtt_ms: Option<u64>,
    /// Since the last byte.
    pub idle_ms: u64,
    /// Much that was sent is still unanswered: an answer may take 30 s.
    pub uplink_busy: bool,
    pub show_slow_notice: bool,
}

/// What [`pen_retire_stale_tunnels`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiStaleTunnelReport {
    pub tunnel_sets: u32,
    pub tunnels_retired: u32,
    pub links_probed: u32,
}

/// The `client_ping`s of one socket. Times are milliseconds on the clock of [`InboundProgress`].
#[derive(Debug, Default)]
pub(super) struct HostPings {
    last_id: u32,
    waiting: VecDeque<(u32, u64)>,
    rtt: RttEstimator,
    settled_at_ms: u64,
}

impl HostPings {
    pub(super) fn opened(&mut self, now_ms: u64) {
        self.settled_at_ms = now_ms;
    }

    pub(super) fn sent(&mut self, now_ms: u64) -> u32 {
        self.last_id = self.last_id.wrapping_add(1);
        if self.waiting.len() == MAX_WAITING_PINGS {
            self.waiting.pop_front();
        }
        self.waiting.push_back((self.last_id, now_ms));
        self.last_id
    }

    fn not_sent(&mut self, id: u32) {
        self.waiting.retain(|(waiting, _)| *waiting != id);
    }

    pub(super) fn answered(&mut self, id: u32, now_ms: u64) {
        let Some(at) = self.waiting.iter().position(|(waiting, _)| *waiting == id) else {
            return;
        };
        let (_, sent_ms) = self.waiting[at];
        // The host answers in order: older ones are lost.
        self.waiting.drain(..=at);
        let was_degraded = self.rtt.degraded_since_ms().is_some();
        self.rtt.record(now_ms.saturating_sub(sent_ms), now_ms);
        if was_degraded && self.rtt.degraded_since_ms().is_none() {
            self.settled_at_ms = now_ms;
        }
    }
}

#[cfg(test)]
impl HostPings {
    pub(super) fn waiting(&self) -> usize {
        self.waiting.len()
    }

    pub(super) fn last_rtt_ms(&self) -> Option<u64> {
        self.rtt.last_ms()
    }
}

impl InboundProgress {
    /// Records the round trip when `text` answers a ping of this socket.
    pub(super) fn observe_pong(&self, text: &str) {
        if text.len() > MAX_PONG_BYTES || !text.contains("client_pong") {
            return;
        }
        let Ok(frame) = serde_json::from_str::<serde_json::Value>(text) else {
            return;
        };
        if frame["type"] == "client_pong"
            && let Some(id) = frame["id"].as_u64().and_then(|id| u32::try_from(id).ok())
        {
            self.host().answered(id, self.now_ms());
        }
    }

    fn link_health(
        &self,
        socket_id: String,
        generation: u64,
        path: PenPathKind,
    ) -> FfiPenSocketLinkHealth {
        let (now_ms, link, host) = (self.now_ms(), self.link(), self.host());
        let (phase, phase_elapsed_ms) = if let Some(ms) = link.and_then(|l| l.probing_ms) {
            (LinkPhase::Probing, ms)
        } else if let Some(since) = host.rtt.degraded_since_ms() {
            (LinkPhase::Degraded, now_ms.saturating_sub(since))
        } else {
            (
                LinkPhase::Connected,
                now_ms.saturating_sub(host.settled_at_ms),
            )
        };
        FfiPenSocketLinkHealth {
            socket_id,
            generation,
            path,
            phase: phase.into(),
            phase_elapsed_ms,
            host_smoothed_rtt_ms: host.rtt.smoothed_ms(),
            host_last_rtt_ms: host.rtt.last_ms(),
            link_smoothed_rtt_ms: link.and_then(|l| l.smoothed_rtt_ms),
            idle_ms: self.snapshot(generation).idle_ms,
            uplink_busy: link.is_some_and(|l| l.uplink_busy),
            show_slow_notice: shows_slow_notice(phase, phase_elapsed_ms),
        }
    }
}

/// [`super::pen_retire_tunnels`]: apps also call it for one slow host, so the other links get a longer wait.
pub(super) fn retire_tunnels() -> usize {
    let sets = retire_process_tunnels();
    Liveness::process().probe(PROBE_ANSWER_CAUTIOUS);
    sets
}

/// Takes the relay tunnels out of use that were silent for too long or lie across a sleep of the device, and asks every link
/// of the process for an answer. A dead one ends after 3.5 s, with all its sessions. In the background it asks nothing.
#[uniffi::export]
pub fn pen_retire_stale_tunnels() -> FfiStaleTunnelReport {
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    std::panic::catch_unwind(|| {
        let (sets, retired) = retire_stale_process_tunnels();
        FfiStaleTunnelReport {
            tunnel_sets: count(sets),
            tunnels_retired: count(retired),
            links_probed: count(Liveness::process().probe(PROBE_ANSWER_MIN)),
        }
    })
    .unwrap_or(FfiStaleTunnelReport {
        tunnel_sets: 0,
        tunnels_retired: 0,
        links_probed: 0,
    })
}

#[uniffi::export]
impl PenTransportManager {
    /// `nil` when no socket with this id is open.
    pub fn socket_link_health(&self, socket_id: String) -> Option<FfiPenSocketLinkHealth> {
        guard_ffi(Some(&self.inner.panics_caught), || {
            let slot = self.lookup_active_slot(&socket_id)?;
            let path = *slot.path_kind.lock().unwrap_or_else(|e| e.into_inner());
            Ok(slot.inbound.link_health(socket_id, slot.generation, path))
        })
        .ok()
    }

    /// `offer_transport_capabilities` that can offer `client-ping/1` too. A host takes the first offer of a socket only. A
    /// managed socket of `NativeClientHandle` sends its own, with `client-ping/1`, so this is for other sockets.
    #[allow(clippy::too_many_arguments)]
    pub fn offer_transport_capabilities_with_ping(
        &self,
        socket_id: String,
        req_id: String,
        include_zstd: bool,
        include_schema_binary: bool,
        include_terminal_binary: bool,
        include_client_ping: bool,
    ) -> Result<(), PenTransportError> {
        self.offer_transport_capabilities_inner(
            socket_id,
            req_id,
            include_zstd,
            include_schema_binary,
            include_terminal_binary,
            include_client_ping,
        )
    }

    /// Whether the host answers `client_ping` on this socket.
    pub fn is_client_ping_granted(&self, socket_id: String) -> bool {
        guard_ffi(Some(&self.inner.panics_caught), || {
            let slot = self.lookup_active_slot(&socket_id)?;
            let term = slot
                .terminal_binary
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            Ok(term.is_client_ping_granted())
        })
        .unwrap_or(false)
    }

    /// Asks the host for an answer and returns the id that its `client_pong` will carry. Refused without the grant.
    pub fn send_client_ping(&self, socket_id: String) -> Result<u32, PenTransportError> {
        guard_ffi(Some(&self.inner.panics_caught), || {
            let slot = self.lookup_active_slot(&socket_id)?;
            let granted = slot
                .terminal_binary
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_client_ping_granted();
            if !granted {
                return Err(PenTransportError::NotNegotiated {
                    reason: "the host did not grant client-ping/1".into(),
                });
            }
            // Recorded before it leaves, so its answer never comes first.
            let now_ms = slot.inbound.now_ms();
            let id = slot.inbound.host().sent(now_ms);
            let frame = json!({"type": "client_ping", "id": id, "clientTsMs": now_ms}).to_string();
            if let Err(e) = slot.outbound.try_push(OutboundWsFrame::Text(frame)) {
                slot.inbound.host().not_sent(id);
                return Err(PenTransportError::QueueFull {
                    reason: e.to_string(),
                });
            }
            self.inner.total_frames_out.fetch_add(1, Ordering::Relaxed);
            Ok(id)
        })
    }
}

impl PenTransportManager {
    /// The one offer of a managed socket.
    pub(crate) fn offer_for_managed_socket(
        &self,
        socket_id: &str,
        req_id: String,
        include_schema_binary: bool,
    ) -> Result<(), PenTransportError> {
        self.offer_transport_capabilities_inner(
            socket_id.to_owned(),
            req_id,
            true,
            include_schema_binary,
            false,
            true,
        )
    }
}
