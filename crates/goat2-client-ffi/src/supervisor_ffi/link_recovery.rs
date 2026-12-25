//! Wake, path change and link health on [`SupervisorHandle`].
//!
//! The supervisor decides about the hosts. The relay and direct links below them follow one signal of the process
//! ([`Liveness`]), so both are told here in one call.

use goat2_client_core::supervisor::LinkRecoveryReport;
use goat2_mobile_transport::liveness::{Liveness, LivenessMode, PROBE_ANSWER_MIN};
use goat2_mobile_transport::pen::pathrace::forget_paths;
use goat2_mobile_transport::svc::http_pool::evict_process_pools;
use goat2_mobile_transport::svc::tunnel_v2::{
    open_process_tunnels, retire_process_tunnels, retire_stale_process_tunnels,
};

use super::handle::SupervisorHandle;
use super::types::{
    FfiSupervisorError, FfiSupervisorLifecyclePhase, FfiSupervisorSocketEventDisposition,
};
use super::types_link_health::{FfiLinkHealth, FfiLinkObservation, FfiLinkRecoveryReport};

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// The links of the process ping often only while the app is in front.
pub(super) fn follow_lifecycle(phase: FfiSupervisorLifecyclePhase) {
    Liveness::process().set_mode(match phase {
        FfiSupervisorLifecyclePhase::Active | FfiSupervisorLifecyclePhase::Foregrounding => {
            LivenessMode::Foreground
        }
        FfiSupervisorLifecyclePhase::Resigning | FfiSupervisorLifecyclePhase::Background => {
            LivenessMode::Quiet
        }
    });
}

/// What happened to the links of the process.
struct LinksReport {
    tunnels_retired: usize,
    links_probed: usize,
    idle_http_sessions_closed: usize,
}

impl LinksReport {
    fn with(self, hosts: LinkRecoveryReport) -> FfiLinkRecoveryReport {
        FfiLinkRecoveryReport {
            sockets_probed: hosts.sockets_probed,
            dials_restarted: hosts.dials_restarted,
            hosts_redialed: hosts.hosts_redialed,
            tunnels_retired: count(self.tunnels_retired),
            links_probed: count(self.links_probed),
            idle_http_sessions_closed: count(self.idle_http_sessions_closed),
        }
    }
}

#[uniffi::export]
impl SupervisorHandle {
    /// While the app is active and visible: a ping after 10 s of silence, and a wait for the answer that follows the
    /// link. Off by default, and never in the background.
    pub fn set_foreground_keepalive_enabled(
        &self,
        enabled: bool,
        now_ms: u64,
    ) -> Result<(), FfiSupervisorError> {
        self.mutate(|sup| {
            sup.set_foreground_keepalive_enabled(enabled, now_ms);
            Ok(())
        })
    }

    /// Queue a second dial beside a socket that has to answer after a wake or a path change. Only for an app that dials
    /// every `DialSocket` and can hold two sockets of one host. Off by default.
    pub fn set_parallel_replacement_enabled(
        &self,
        enabled: bool,
        now_ms: u64,
    ) -> Result<(), FfiSupervisorError> {
        self.mutate(|sup| {
            sup.set_parallel_replacement_enabled(enabled, now_ms);
            Ok(())
        })
    }

    /// The app came to the front. Sets the lifecycle to Active, asks every socket and link for an answer, takes stale
    /// tunnels out of use and dials what waits. The relay's data cap (4430) still holds. Call `take_commands` after it.
    pub fn on_foreground_wake(
        &self,
        now_ms: u64,
    ) -> Result<FfiLinkRecoveryReport, FfiSupervisorError> {
        self.mutate(|sup| {
            // Before a new dial can start, so that none takes a stale tunnel.
            follow_lifecycle(FfiSupervisorLifecyclePhase::Active);
            let (_, tunnels_retired) = retire_stale_process_tunnels();
            let links = LinksReport {
                tunnels_retired,
                links_probed: Liveness::process().probe(PROBE_ANSWER_MIN),
                idle_http_sessions_closed: 0,
            };
            Ok(links.with(sup.on_foreground_wake(now_ms)))
        })
    }

    /// A usable network path exists and is another one than before. As a wake, and everything that belongs to the old path
    /// goes: relay winners, tunnels, idle HTTP sessions and dials. In the background it sends nothing. Call
    /// `take_commands` after it.
    pub fn on_network_path_change(
        &self,
        now_ms: u64,
    ) -> Result<FfiLinkRecoveryReport, FfiSupervisorError> {
        self.mutate(|sup| {
            // A handle starts in front, and no lifecycle call may have come before the first path change.
            follow_lifecycle(sup.lifecycle_phase().into());
            forget_paths();
            let tunnels_retired = open_process_tunnels();
            retire_process_tunnels();
            let liveness = Liveness::process();
            liveness.forget_silence();
            let links = LinksReport {
                tunnels_retired,
                links_probed: liveness.probe(PROBE_ANSWER_MIN),
                idle_http_sessions_closed: evict_process_pools(),
            };
            Ok(links.with(sup.on_network_path_change(now_ms)))
        })
    }

    /// The last byte on the socket came `idle_ms` ago, and whether much that was sent is still unanswered
    /// (`PenTransportManager.socket_link_health` has both). Call it before `tick` at a deadline: a socket closes early
    /// only when no byte came either.
    pub fn on_inbound_progress(
        &self,
        environment_id: String,
        socket_id: String,
        idle_ms: u64,
        uplink_busy: bool,
        now_ms: u64,
    ) -> Result<FfiSupervisorSocketEventDisposition, FfiSupervisorError> {
        self.mutate(|sup| {
            Ok(sup
                .on_inbound_progress(&environment_id, &socket_id, idle_ms, uplink_busy, now_ms)
                .into())
        })
    }

    /// The host answered a question that was asked at or after the last `ProbeSocket`: a `client_pong` with the id that
    /// `send_client_ping` returned for it. Only this ends a check after a wake or a path change. The answer to an older ping
    /// may have waited in a buffer and proves nothing.
    pub fn on_keepalive_pong(
        &self,
        environment_id: String,
        socket_id: String,
        now_ms: u64,
    ) -> Result<FfiSupervisorSocketEventDisposition, FfiSupervisorError> {
        self.mutate(|sup| {
            Ok(sup
                .on_keepalive_pong(&environment_id, &socket_id, now_ms)
                .into())
        })
    }

    /// The app catches up on what it missed, or is done.
    pub fn set_host_syncing(
        &self,
        environment_id: String,
        syncing: bool,
        now_ms: u64,
    ) -> Result<(), FfiSupervisorError> {
        self.mutate(|sup| Ok(sup.set_host_syncing(&environment_id, syncing, now_ms)?))
    }

    /// For an app that dials on its own: what it saw on one socket. Starts nothing and returns the health. A host that this
    /// handle connects ignores it.
    pub fn report_link_observation(
        &self,
        environment_id: String,
        socket_id: String,
        observation: FfiLinkObservation,
        now_ms: u64,
    ) -> Result<FfiLinkHealth, FfiSupervisorError> {
        self.mutate(|sup| {
            Ok(sup
                .report_link_observation(&environment_id, &socket_id, observation.into(), now_ms)?
                .into())
        })
    }

    pub fn link_health(
        &self,
        environment_id: String,
        now_ms: u64,
    ) -> Result<FfiLinkHealth, FfiSupervisorError> {
        Ok(self
            .read(|sup| sup.link_health(&environment_id, now_ms))??
            .into())
    }

    /// Every host of the catalog.
    pub fn all_link_health(&self, now_ms: u64) -> Result<Vec<FfiLinkHealth>, FfiSupervisorError> {
        let all = self.read(|sup| sup.all_link_health(now_ms))?;
        Ok(all.into_iter().map(Into::into).collect())
    }

    /// When `tick` has something to do next. Read it again after every call that changes this handle.
    pub fn next_deadline_ms(&self, now_ms: u64) -> Result<Option<u64>, FfiSupervisorError> {
        self.read(|sup| sup.next_deadline_ms(now_ms))
    }
}
