// Parity-Pair: packages/goat2-client/src/machineInterest.ts
//! One-hop mobile machine-interest folding (`fold_machine_interest`) and active-socket target
//! selection under `MAX_ACTIVE_MOBILE_SOCKETS = 2`.
//!
//! Unifies RN `packages/goat2-client/src/machineInterest.ts` (`Focus > Visible > Summary`,
//! hidden -> `Summary`) with `apps/mobile/src/connection/one-hop-demand.ts` and
//! `mobile-socket-governor.ts` (Socket #1 persistent Home/Standby Hub + <= 1 ephemeral Direct peer
//! or failback probe, with deterministic idle, switch-grace, and background release deadlines).

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::catalog::MAX_HOST_IDENT_BYTES;
use super::events::{SocketEvictionReason, SocketRole};
use super::hub_failover::HubFailoverState;
use super::types::{
    DIRECT_SOCKET_BACKGROUND_CLOSE_MS, DIRECT_SOCKET_LAN_IDLE_CLOSE_MS,
    DIRECT_SOCKET_RELAY_IDLE_CLOSE_MS, DIRECT_SOCKET_SWITCH_GRACE_MS, MAX_CATALOG_HOSTS, RouteKind,
    SupervisorError,
};

/// Wire-level machine interest priority (`Focus > Visible > Summary`).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, Default,
)]
#[serde(rename_all = "snake_case")]
pub enum MachineInterestLevel {
    #[default]
    Summary,
    Visible,
    Focus,
}

/// Pure level-folding rule matching RN `packages/goat2-client/src/machineInterest.ts`:
/// `Focus > Visible > Summary`, and a hidden client holds nothing above `Summary`.
pub fn fold_machine_interest_levels(
    levels: &[MachineInterestLevel],
    hidden: bool,
) -> MachineInterestLevel {
    if hidden {
        return MachineInterestLevel::Summary;
    }
    let mut folded = MachineInterestLevel::Summary;
    for &level in levels {
        if level == MachineInterestLevel::Focus {
            return MachineInterestLevel::Focus;
        }
        if level > folded {
            folded = level;
        }
    }
    folded
}

/// High-level mobile tab driving one-hop demand (`apps/mobile/src/connection/one-hop-demand.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MobileInterestTab {
    #[default]
    Bots,
    Threads,
    Inbox,
    Library,
}

/// Why a host appears in [`FoldedMachineInterestPlan::active_targets`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SocketTargetReason {
    /// Preferred Home Hub serving Socket #1.
    HomeHub,
    /// Standby Hub serving Socket #1 while preferred Hub is unreachable.
    FailoverStandby,
    /// Ephemeral Direct peer (Socket #2) actively demanded by thread/bot/library/focus surface.
    FocusedPeer,
    /// Ephemeral Direct peer kept warm through idle or switch-grace window before release.
    LingeringPeer,
    /// Preferred Hub probed on the free Socket #2 slot while a standby serves Socket #1.
    FailbackProbe,
}

/// Complete UI interest snapshot fed into `ConnectionSupervisor::fold_machine_interest`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineInterestInput {
    /// Active top-level mobile tab (`Bots`, `Threads`, `Inbox`, `Library`).
    pub tab: MobileInterestTab,
    /// True when Settings sheet/screen overlays the current tab (Settings over Threads is not Threads).
    pub settings_open: bool,
    /// Machine bound to the currently pushed screen (thread, bot, terminal, review, notes, files).
    pub route_environment_id: Option<String>,
    /// Explicit user-selected peer focus (e.g. machine picker, opened thread, pairing).
    pub explicit_peer_id: Option<String>,
    /// Persisted Threads-tab focused machine used when returning to the Threads tab.
    pub persisted_focused_environment_id: Option<String>,
    /// Machines currently visible in roster/thread/library cards (folded to `Visible` when not focused).
    pub visible_environment_ids: Vec<String>,
    /// True when the client is hidden/backgrounded (also combined with supervisor lifecycle/visibility).
    pub hidden: bool,
    /// Hybrid-cap mode: only explicit peer picks open Socket #2 (no tab/route implicit peers).
    pub explicit_peers_only: bool,
    /// True to immediately release any lingering/explicit direct peer (`requestPeer(null)` semantics).
    pub clear_direct_peer: bool,
}

/// One desired active socket in the folded `MAX_ACTIVE_MOBILE_SOCKETS = 2` target set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SocketTarget {
    pub environment_id: String,
    pub role: SocketRole,
    pub reason: SocketTargetReason,
    pub release_deadline_ms: Option<u64>,
    pub release_reason: Option<SocketEvictionReason>,
}

/// Per-machine folded interest level emitted for `set_machine_interest` / `open_machine` RPC sync.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FoldedMachineInterest {
    pub environment_id: String,
    pub level: MachineInterestLevel,
    pub open_machine: bool,
}

/// Deterministic folded socket-target and interest plan returned by `fold_machine_interest`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FoldedMachineInterestPlan {
    pub max_active_sockets: u32,
    pub home_hub_id: Option<String>,
    pub direct_peer_id: Option<String>,
    pub failback_probe_id: Option<String>,
    pub active_targets: Vec<SocketTarget>,
    pub evict_environment_ids: Vec<String>,
    pub machine_interests: Vec<FoldedMachineInterest>,
    pub direct_release_deadline_ms: Option<u64>,
    pub direct_release_reason: Option<SocketEvictionReason>,
    pub next_deadline_ms: Option<u64>,
    pub hub_failover: HubFailoverState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DirectDeadline {
    deadline_ms: u64,
    reason: SocketEvictionReason,
    /// True when this peer is still lingering after surface leave or focus switch (expires to None).
    lingering: bool,
}

/// Stateful one-hop demand & interest folder embedded inside [`super::ConnectionSupervisor`].
#[derive(Debug, Default)]
pub(crate) struct MachineInterestFolder {
    active_direct_peer: Option<String>,
    direct_deadline: Option<DirectDeadline>,
    surface_driven_before: bool,
    was_hidden: bool,
    /// Peer explicitly evicted by the governor or steady-state/explicit/background expiry;
    /// suppressed until a new pick, route change, or foreground/visibility resume.
    released_peer: Option<String>,
    /// Peers expired during `tick(now_ms)` awaiting delivery in the next `fold_machine_interest`.
    pending_evictions: Vec<String>,
    last_route_id: Option<String>,
    last_explicit_peer_id: Option<String>,
}

/// Normalized validated form of [`MachineInterestInput`].
pub(crate) struct NormalizedInterestInput {
    pub(crate) tab: MobileInterestTab,
    pub(crate) settings_open: bool,
    pub(crate) route_environment_id: Option<String>,
    pub(crate) explicit_peer_id: Option<String>,
    pub(crate) persisted_focused_environment_id: Option<String>,
    pub(crate) visible_environment_ids: Vec<String>,
    pub(crate) hidden: bool,
    pub(crate) explicit_peers_only: bool,
    pub(crate) clear_direct_peer: bool,
}

pub(crate) fn normalize_interest_input(
    input: MachineInterestInput,
) -> Result<NormalizedInterestInput, SupervisorError> {
    if input.visible_environment_ids.len() > MAX_CATALOG_HOSTS {
        return Err(SupervisorError::InvalidInput {
            field: "visible_environment_ids".into(),
            reason: format!("exceeds maximum catalog size of {MAX_CATALOG_HOSTS}"),
        });
    }
    let route_environment_id = clean_opt_id(input.route_environment_id, "route_environment_id")?;
    let explicit_peer_id = clean_opt_id(input.explicit_peer_id, "explicit_peer_id")?;
    let persisted_focused_environment_id = clean_opt_id(
        input.persisted_focused_environment_id,
        "persisted_focused_environment_id",
    )?;
    let mut seen = BTreeSet::new();
    let mut visible_environment_ids = Vec::with_capacity(input.visible_environment_ids.len());
    for raw in input.visible_environment_ids {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.len() > MAX_HOST_IDENT_BYTES {
            return Err(SupervisorError::InvalidInput {
                field: "visible_environment_ids".into(),
                reason: format!("exceeds {MAX_HOST_IDENT_BYTES} byte limit"),
            });
        }
        if seen.insert(trimmed.to_owned()) {
            visible_environment_ids.push(trimmed.to_owned());
        }
    }
    Ok(NormalizedInterestInput {
        tab: input.tab,
        settings_open: input.settings_open,
        route_environment_id,
        explicit_peer_id,
        persisted_focused_environment_id,
        visible_environment_ids,
        hidden: input.hidden,
        explicit_peers_only: input.explicit_peers_only,
        clear_direct_peer: input.clear_direct_peer,
    })
}

/// Context provided by [`super::ConnectionSupervisor`] during a fold pass.
pub(crate) struct FoldContext<'a> {
    pub(crate) max_active_sockets: u32,
    pub(crate) home_hub_id: Option<&'a str>,
    pub(crate) effective_hidden: bool,
    pub(crate) now_ms: u64,
    pub(crate) is_eligible: &'a dyn Fn(&str) -> bool,
    pub(crate) route_kind_for: &'a dyn Fn(&str) -> RouteKind,
}

/// Output of the peer-selection phase (before combining with failback probe & catalog interest list).
pub(crate) struct PeerFoldDecision {
    pub(crate) direct_peer_id: Option<String>,
    pub(crate) direct_reason: Option<SocketTargetReason>,
    pub(crate) direct_release_deadline_ms: Option<u64>,
    pub(crate) direct_release_reason: Option<SocketEvictionReason>,
    pub(crate) evict_environment_ids: Vec<String>,
    pub(crate) focused_environment_id: Option<String>,
}

impl MachineInterestFolder {
    pub(crate) fn on_peer_evicted(&mut self, environment_id: &str) {
        if self.active_direct_peer.as_deref() == Some(environment_id) {
            self.active_direct_peer = None;
            self.direct_deadline = None;
            self.released_peer = Some(environment_id.to_owned());
        }
    }

    pub(crate) fn on_host_removed(&mut self, environment_id: &str) {
        if self.active_direct_peer.as_deref() == Some(environment_id) {
            self.active_direct_peer = None;
            self.direct_deadline = None;
        }
        if self.released_peer.as_deref() == Some(environment_id) {
            self.released_peer = None;
        }
        self.pending_evictions.retain(|id| id != environment_id);
    }

    /// When [`Self::tick`] lets the direct peer go.
    pub(crate) fn next_deadline_ms(&self) -> Option<u64> {
        self.direct_deadline.as_ref().map(|d| d.deadline_ms)
    }

    pub(crate) fn on_foreground_resumed(&mut self) {
        self.released_peer = None;
    }

    pub(crate) fn on_direct_activity(
        &mut self,
        environment_id: &str,
        route_kind: RouteKind,
        now_ms: u64,
    ) {
        if self.active_direct_peer.as_deref() == Some(environment_id)
            && let Some(deadline) = &mut self.direct_deadline
            && deadline.reason == SocketEvictionReason::Idle
        {
            let idle_ms = idle_close_ms(route_kind);
            deadline.deadline_ms = deadline.deadline_ms.max(now_ms.saturating_add(idle_ms));
        }
    }

    /// Expire any due direct-peer deadline during `ConnectionSupervisor::tick(now_ms)`.
    pub(crate) fn tick(&mut self, now_ms: u64) -> Option<(String, SocketEvictionReason)> {
        let deadline = self.direct_deadline.as_ref()?;
        if now_ms < deadline.deadline_ms {
            return None;
        }
        let reason = deadline.reason;
        let lingering = deadline.lingering;
        self.direct_deadline = None;
        let peer = self.active_direct_peer.take()?;
        let should_suppress = !lingering
            || reason == SocketEvictionReason::Background
            || self.last_explicit_peer_id.as_deref() == Some(peer.as_str());
        if should_suppress {
            self.released_peer = Some(peer.clone());
        }
        if !self.pending_evictions.iter().any(|id| id == &peer) {
            self.pending_evictions.push(peer.clone());
        }
        Some((peer, reason))
    }

    pub(crate) fn fold(
        &mut self,
        input: &NormalizedInterestInput,
        ctx: &FoldContext<'_>,
    ) -> PeerFoldDecision {
        let mut evicted = std::mem::take(&mut self.pending_evictions);
        let prev_active = self.active_direct_peer.clone();

        // Leaving hidden/background state clears governor/background peer suppression (P1-4).
        if self.was_hidden && !ctx.effective_hidden {
            self.released_peer = None;
        }
        self.was_hidden = ctx.effective_hidden;

        // New route or new explicit peer clears any prior governor-eviction suppression.
        let route_changed = input.route_environment_id != self.last_route_id;
        if route_changed {
            self.released_peer = None;
            self.last_route_id = input.route_environment_id.clone();
        }
        let explicit_changed = input.explicit_peer_id != self.last_explicit_peer_id;
        if explicit_changed {
            if input.explicit_peer_id.is_some() {
                self.released_peer = None;
            }
            self.last_explicit_peer_id = input.explicit_peer_id.clone();
        }

        // Prune active direct peer if it is no longer eligible or was promoted to Home Hub.
        if let Some(active) = &self.active_direct_peer
            && (!(ctx.is_eligible)(active) || ctx.home_hub_id == Some(active.as_str()))
        {
            let removed = self.active_direct_peer.take();
            self.direct_deadline = None;
            if let Some(id) = removed
                && ctx.home_hub_id != Some(id.as_str())
            {
                evicted.push(id);
            }
        }

        // Expire any elapsed deadline BEFORE computing next state.
        // Never suppress a brand-new route/explicit pick arriving on this exact fold call.
        if let Some(deadline) = self.direct_deadline.clone()
            && ctx.now_ms >= deadline.deadline_ms
            && let Some(expired) = self.active_direct_peer.take()
        {
            self.direct_deadline = None;
            let freshly_requested = (route_changed
                && input.route_environment_id.as_deref() == Some(expired.as_str()))
                || (explicit_changed
                    && input.explicit_peer_id.as_deref() == Some(expired.as_str()));
            let should_suppress = !freshly_requested
                && (!deadline.lingering
                    || deadline.reason == SocketEvictionReason::Background
                    || input.explicit_peer_id.as_deref() == Some(expired.as_str()));
            if should_suppress {
                self.released_peer = Some(expired.clone());
            }
            evicted.push(expired);
        }

        // Compute logical focused host (may be Home Hub or a remote peer) for interest levels.
        let surface_driven = !input.explicit_peers_only
            && (input.route_environment_id.is_some()
                || (input.tab == MobileInterestTab::Threads && !input.settings_open));

        let raw_focus = if input.clear_direct_peer {
            None
        } else if input.explicit_peers_only {
            input.explicit_peer_id.as_deref()
        } else {
            input
                .route_environment_id
                .as_deref()
                .or(input.explicit_peer_id.as_deref())
                .or_else(|| {
                    if input.tab == MobileInterestTab::Threads && !input.settings_open {
                        input.persisted_focused_environment_id.as_deref()
                    } else {
                        None
                    }
                })
        };

        let eligible_focus = raw_focus
            .filter(|id| (ctx.is_eligible)(id))
            .map(str::to_owned);

        // Hard socket cap == 1: no Direct peer slot exists.
        if ctx.max_active_sockets <= 1 {
            if let Some(old) = self.active_direct_peer.take() {
                self.direct_deadline = None;
                evicted.push(old);
            }
            self.surface_driven_before = surface_driven;
            return PeerFoldDecision {
                direct_peer_id: None,
                direct_reason: None,
                direct_release_deadline_ms: None,
                direct_release_reason: None,
                evict_environment_ids: dedup_preserving_order(evicted),
                focused_environment_id: eligible_focus,
            };
        }

        // Explicit immediate release (`requestPeer(null)`).
        if input.clear_direct_peer {
            if let Some(old) = self.active_direct_peer.take() {
                self.direct_deadline = None;
                evicted.push(old);
            }
            self.surface_driven_before = surface_driven;
            return PeerFoldDecision {
                direct_peer_id: None,
                direct_reason: None,
                direct_release_deadline_ms: None,
                direct_release_reason: None,
                evict_environment_ids: dedup_preserving_order(evicted),
                focused_environment_id: None,
            };
        }

        // Hidden / backgrounded: arm (or preserve) 30 s background close deadline on any active direct peer.
        if ctx.effective_hidden {
            self.surface_driven_before = surface_driven;
            if let Some(active) = self.active_direct_peer.clone() {
                let keep_existing = self
                    .direct_deadline
                    .as_ref()
                    .is_some_and(|d| d.reason == SocketEvictionReason::Background);
                if !keep_existing {
                    let bg_deadline = ctx.now_ms.saturating_add(DIRECT_SOCKET_BACKGROUND_CLOSE_MS);
                    let tightened = self
                        .direct_deadline
                        .as_ref()
                        .filter(|d| d.lingering)
                        .map_or(bg_deadline, |d| d.deadline_ms.min(bg_deadline));
                    self.direct_deadline = Some(DirectDeadline {
                        deadline_ms: tightened,
                        reason: SocketEvictionReason::Background,
                        lingering: true,
                    });
                }
                let deadline = self.direct_deadline.as_ref();
                return PeerFoldDecision {
                    direct_peer_id: Some(active),
                    direct_reason: Some(SocketTargetReason::LingeringPeer),
                    direct_release_deadline_ms: deadline.map(|d| d.deadline_ms),
                    direct_release_reason: deadline.map(|d| d.reason),
                    evict_environment_ids: dedup_preserving_order(evicted),
                    focused_environment_id: eligible_focus,
                };
            }
            return PeerFoldDecision {
                direct_peer_id: None,
                direct_reason: None,
                direct_release_deadline_ms: None,
                direct_release_reason: None,
                evict_environment_ids: dedup_preserving_order(evicted),
                focused_environment_id: eligible_focus,
            };
        }

        // Remote peer demanded by current surface/explicit focus (excluding Home Hub & suppressed peer).
        let wanted_remote = eligible_focus
            .as_deref()
            .filter(|id| ctx.home_hub_id != Some(*id))
            .filter(|id| self.released_peer.as_deref() != Some(*id))
            .map(str::to_owned);

        let focus_is_home = eligible_focus
            .as_deref()
            .is_some_and(|id| ctx.home_hub_id == Some(id));

        match (self.active_direct_peer.clone(), wanted_remote) {
            (_, Some(next_peer)) => {
                let switched = prev_active.as_deref() != Some(next_peer.as_str());
                if let Some(old) = self.active_direct_peer.as_ref()
                    && old != &next_peer
                {
                    evicted.push(old.clone());
                }
                // If a previously tick-expired peer is now freshly re-selected, do not report it as evicted.
                evicted.retain(|id| id != &next_peer);
                self.active_direct_peer = Some(next_peer.clone());
                let idle_ms = idle_close_ms((ctx.route_kind_for)(&next_peer));
                if surface_driven || input.explicit_peers_only {
                    // Active peer on its surface (or explicit-only mode): preserve steady-state idle window
                    // unless we just switched onto this peer or returned from a lingering state.
                    let preserve_idle = !switched
                        && self.direct_deadline.as_ref().is_some_and(|d| {
                            d.reason == SocketEvictionReason::Idle && !d.lingering
                        });
                    if !preserve_idle {
                        self.direct_deadline = Some(DirectDeadline {
                            deadline_ms: ctx.now_ms.saturating_add(idle_ms),
                            reason: SocketEvictionReason::Idle,
                            lingering: false,
                        });
                    }
                } else {
                    // Explicit pick on a non-peer tab (Bots / Inbox / Library): idles out after idle_ms.
                    let preserve_idle = !switched
                        && self
                            .direct_deadline
                            .as_ref()
                            .is_some_and(|d| d.reason == SocketEvictionReason::Idle && d.lingering);
                    if !preserve_idle {
                        self.direct_deadline = Some(DirectDeadline {
                            deadline_ms: ctx.now_ms.saturating_add(idle_ms),
                            reason: SocketEvictionReason::Idle,
                            lingering: true,
                        });
                    }
                }
                self.surface_driven_before = surface_driven;
                let deadline = self.direct_deadline.as_ref();
                PeerFoldDecision {
                    direct_peer_id: Some(next_peer),
                    direct_reason: Some(SocketTargetReason::FocusedPeer),
                    direct_release_deadline_ms: deadline.map(|d| d.deadline_ms),
                    direct_release_reason: deadline.map(|d| d.reason),
                    evict_environment_ids: dedup_preserving_order(evicted),
                    focused_environment_id: eligible_focus,
                }
            }
            (Some(current_peer), None) => {
                // No remote peer currently wanted: check whether focus switched to Home (15s switch-grace),
                // explicit-only mode requests immediate release, or we left a peer-driven surface (60s/300s idle).
                if focus_is_home {
                    let preserve_grace = self
                        .direct_deadline
                        .as_ref()
                        .is_some_and(|d| d.reason == SocketEvictionReason::SwitchGrace);
                    if !preserve_grace {
                        let grace_deadline =
                            ctx.now_ms.saturating_add(DIRECT_SOCKET_SWITCH_GRACE_MS);
                        let tightened = self
                            .direct_deadline
                            .as_ref()
                            .filter(|d| d.lingering)
                            .map_or(grace_deadline, |d| d.deadline_ms.min(grace_deadline));
                        self.direct_deadline = Some(DirectDeadline {
                            deadline_ms: tightened,
                            reason: SocketEvictionReason::SwitchGrace,
                            lingering: true,
                        });
                    }
                } else if input.explicit_peers_only {
                    // Explicit-only mode with explicit_peer_id == None releases immediately (P2-1).
                    self.active_direct_peer = None;
                    self.direct_deadline = None;
                    evicted.push(current_peer);
                    self.surface_driven_before = surface_driven;
                    return PeerFoldDecision {
                        direct_peer_id: None,
                        direct_reason: None,
                        direct_release_deadline_ms: None,
                        direct_release_reason: None,
                        evict_environment_ids: dedup_preserving_order(evicted),
                        focused_environment_id: eligible_focus,
                    };
                } else {
                    // Preserve any existing non-Background lingering deadline (e.g. a tighter 15s SwitchGrace
                    // or already-armed Idle) so leaving to Bots/Inbox/Library never extends a tighter timer (P2-1).
                    let preserve_existing = self.direct_deadline.as_ref().is_some_and(|d| {
                        d.lingering && d.reason != SocketEvictionReason::Background
                    });
                    if !preserve_existing {
                        let idle_ms = idle_close_ms((ctx.route_kind_for)(&current_peer));
                        self.direct_deadline = Some(DirectDeadline {
                            deadline_ms: ctx.now_ms.saturating_add(idle_ms),
                            reason: SocketEvictionReason::Idle,
                            lingering: true,
                        });
                    }
                }

                self.surface_driven_before = surface_driven;
                let deadline = self.direct_deadline.as_ref();
                PeerFoldDecision {
                    direct_peer_id: Some(current_peer),
                    direct_reason: Some(SocketTargetReason::LingeringPeer),
                    direct_release_deadline_ms: deadline.map(|d| d.deadline_ms),
                    direct_release_reason: deadline.map(|d| d.reason),
                    evict_environment_ids: dedup_preserving_order(evicted),
                    focused_environment_id: eligible_focus,
                }
            }
            (None, None) => {
                self.direct_deadline = None;
                self.surface_driven_before = surface_driven;
                PeerFoldDecision {
                    direct_peer_id: None,
                    direct_reason: None,
                    direct_release_deadline_ms: None,
                    direct_release_reason: None,
                    evict_environment_ids: dedup_preserving_order(evicted),
                    focused_environment_id: eligible_focus,
                }
            }
        }
    }
}

pub(crate) fn idle_close_ms(route_kind: RouteKind) -> u64 {
    if route_kind.is_direct() {
        DIRECT_SOCKET_LAN_IDLE_CLOSE_MS
    } else {
        DIRECT_SOCKET_RELAY_IDLE_CLOSE_MS
    }
}

fn clean_opt_id(raw: Option<String>, field: &str) -> Result<Option<String>, SupervisorError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.len() > MAX_HOST_IDENT_BYTES {
        return Err(SupervisorError::InvalidInput {
            field: field.into(),
            reason: format!("exceeds {MAX_HOST_IDENT_BYTES} byte limit"),
        });
    }
    Ok(Some(trimmed.to_owned()))
}

fn dedup_preserving_order(ids: Vec<String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        if seen.insert(id.clone()) {
            out.push(id);
        }
    }
    out
}
