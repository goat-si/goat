//! 1-hop mobile socket slot topology (`Home` + ephemeral `Direct` <= `MAX_ACTIVE_MOBILE_SOCKETS`,
//! plus at most 1 global extra racer <= `MAX_RACING_MOBILE_SOCKETS`).

use crate::contracts::AppLifecyclePhase;

use super::events::{SocketEvictionReason, SocketRole};
use super::types::RouteKind;

#[derive(Debug, Clone)]
pub(crate) struct ActiveSlot {
    pub(crate) role: SocketRole,
    pub(crate) environment_id: String,
    pub(crate) socket_id: String,
    pub(crate) route_kind: RouteKind,
    pub(crate) connected: bool,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct DirectCloseTimer {
    pub(crate) deadline_ms: u64,
    pub(crate) reason: SocketEvictionReason,
    pub(crate) settle_pending: bool,
}

/// Eviction descriptor returned to [`super::governor::ConnectionGovernor`] for state & event updates.
#[derive(Debug, Clone)]
pub(crate) struct EvictedSlot {
    pub(crate) slot: ActiveSlot,
    pub(crate) reason: SocketEvictionReason,
    /// True when only the global extra racer was evicted (host's primary slot stays intact).
    pub(crate) racer_only: bool,
}

/// Enforces `home + direct <= max_active_sockets` and global `racer <= MAX_RACING_MOBILE_SOCKETS` (1)
/// from dial time through connection, idle, switch-grace, and background settlement.
#[derive(Debug)]
pub(crate) struct SlotGovernor {
    max_active_sockets: u32,
    pub(crate) home_host_id: Option<String>,
    pub(crate) focused_host_id: Option<String>,
    pub(crate) home_slot: Option<ActiveSlot>,
    pub(crate) direct_slot: Option<ActiveSlot>,
    pub(crate) racer_slot: Option<ActiveSlot>,
    pub(crate) direct_timer: Option<DirectCloseTimer>,
}

impl SlotGovernor {
    pub(crate) fn new(max_active_sockets: u32) -> Self {
        Self {
            max_active_sockets,
            home_host_id: None,
            focused_host_id: None,
            home_slot: None,
            direct_slot: None,
            racer_slot: None,
            direct_timer: None,
        }
    }

    pub(crate) fn max_active_sockets(&self) -> u32 {
        self.max_active_sockets
    }

    /// Total reserved + connected + racing sockets currently held by the governor.
    pub(crate) fn active_count(&self) -> u32 {
        u32::from(self.home_slot.is_some())
            + u32::from(self.direct_slot.is_some())
            + u32::from(self.racer_slot.is_some())
    }

    pub(crate) fn home_host_id(&self) -> Option<&str> {
        self.home_host_id.as_deref()
    }

    pub(crate) fn focused_host_id(&self) -> Option<&str> {
        self.focused_host_id.as_deref()
    }

    pub(crate) fn has_home_slot(&self) -> bool {
        self.home_slot.is_some()
    }

    pub(crate) fn has_direct_slot(&self) -> bool {
        self.direct_slot.is_some()
    }

    pub(crate) fn has_racer_slot(&self) -> bool {
        self.racer_slot.is_some()
    }

    pub(crate) fn holds_slot(&self, environment_id: &str) -> bool {
        self.home_slot
            .as_ref()
            .is_some_and(|s| s.environment_id == environment_id)
            || self
                .direct_slot
                .as_ref()
                .is_some_and(|s| s.environment_id == environment_id)
    }

    pub(crate) fn resolve_role(&self, environment_id: &str) -> SocketRole {
        if self.max_active_sockets == 1 {
            return SocketRole::Home;
        }
        if let Some(home) = &self.home_host_id {
            return if home == environment_id {
                SocketRole::Home
            } else {
                SocketRole::Direct
            };
        }
        match &self.home_slot {
            None => SocketRole::Home,
            Some(slot) if slot.environment_id == environment_id => SocketRole::Home,
            Some(_) => SocketRole::Direct,
        }
    }

    pub(crate) fn set_home_host(&mut self, environment_id: Option<String>) -> Vec<EvictedSlot> {
        self.home_host_id = environment_id.clone();
        let mut evicted = Vec::new();
        if let (Some(home_id), Some(direct)) = (&environment_id, &self.direct_slot)
            && &direct.environment_id == home_id
        {
            self.evict_slot(
                SocketRole::Direct,
                SocketEvictionReason::Replaced,
                &mut evicted,
            );
        }
        evicted
    }

    /// Reserve primary slot (and optional single global racer) BEFORE emitting dial commands.
    pub(crate) fn reserve_for_dial(
        &mut self,
        environment_id: &str,
        primary_socket_id: &str,
        primary_route_kind: RouteKind,
        racer: Option<(&str, RouteKind)>,
        is_upgrade_beside_active: bool,
    ) -> (SocketRole, Vec<EvictedSlot>) {
        let role = self.resolve_role(environment_id);
        let mut evicted = Vec::new();

        if is_upgrade_beside_active && self.holds_slot(environment_id) {
            let held_role = self.held_role(environment_id).unwrap_or(role);
            self.replace_racer(
                Some(make_slot(
                    held_role,
                    environment_id,
                    primary_socket_id,
                    primary_route_kind,
                    false,
                )),
                SocketEvictionReason::Replaced,
                &mut evicted,
            );
            return (held_role, evicted);
        }

        let primary = make_slot(
            role,
            environment_id,
            primary_socket_id,
            primary_route_kind,
            false,
        );
        match role {
            SocketRole::Home => {
                if self
                    .direct_slot
                    .as_ref()
                    .is_some_and(|d| d.environment_id == environment_id)
                {
                    self.evict_slot(
                        SocketRole::Direct,
                        SocketEvictionReason::Replaced,
                        &mut evicted,
                    );
                }
                if self
                    .home_slot
                    .as_ref()
                    .is_some_and(|h| h.environment_id != environment_id)
                {
                    self.evict_slot(
                        SocketRole::Home,
                        SocketEvictionReason::Replaced,
                        &mut evicted,
                    );
                }
                if self.home_host_id.is_none() {
                    self.home_host_id = Some(environment_id.to_owned());
                }
                self.home_slot = Some(primary);
            }
            SocketRole::Direct => {
                if self
                    .direct_slot
                    .as_ref()
                    .is_some_and(|d| d.environment_id != environment_id)
                {
                    self.evict_slot(
                        SocketRole::Direct,
                        SocketEvictionReason::Replaced,
                        &mut evicted,
                    );
                }
                self.direct_timer = None;
                self.direct_slot = Some(primary);
            }
        }

        if let Some((racer_id, racer_kind)) = racer {
            self.replace_racer(
                Some(make_slot(role, environment_id, racer_id, racer_kind, false)),
                SocketEvictionReason::Replaced,
                &mut evicted,
            );
        } else if self
            .racer_slot
            .as_ref()
            .is_some_and(|r| r.environment_id == environment_id)
        {
            self.replace_racer(None, SocketEvictionReason::Replaced, &mut evicted);
        }

        (role, evicted)
    }

    /// Confirm `socket_id` against its reserved slot role (never recalculating role across Home
    /// changes or clearing an unrelated racer).
    pub(crate) fn confirm_connected(
        &mut self,
        environment_id: &str,
        socket_id: &str,
        route_kind: RouteKind,
        lifecycle: AppLifecyclePhase,
        now_ms: u64,
    ) -> Vec<EvictedSlot> {
        let mut evicted = Vec::new();
        if let Some(home) = &mut self.home_slot
            && home.environment_id == environment_id
            && home.socket_id == socket_id
        {
            home.route_kind = route_kind;
            home.connected = true;
            if self
                .racer_slot
                .as_ref()
                .is_some_and(|r| r.environment_id == environment_id && r.role == SocketRole::Home)
            {
                self.racer_slot = None;
            }
            return evicted;
        }
        if let Some(direct) = &mut self.direct_slot
            && direct.environment_id == environment_id
            && direct.socket_id == socket_id
        {
            direct.route_kind = route_kind;
            direct.connected = true;
            if self
                .racer_slot
                .as_ref()
                .is_some_and(|r| r.environment_id == environment_id && r.role == SocketRole::Direct)
            {
                self.racer_slot = None;
            }
            self.arm_direct_timer(lifecycle, now_ms);
            return evicted;
        }
        if self
            .racer_slot
            .as_ref()
            .is_some_and(|r| r.environment_id == environment_id && r.socket_id == socket_id)
            && let Some(mut promoted) = self.racer_slot.take()
        {
            promoted.route_kind = route_kind;
            promoted.connected = true;
            self.place_confirmed_slot(promoted, lifecycle, now_ms, &mut evicted);
            return evicted;
        }
        let role = self
            .held_role(environment_id)
            .unwrap_or_else(|| self.resolve_role(environment_id));
        let slot = make_slot(role, environment_id, socket_id, route_kind, true);
        self.place_confirmed_slot(slot, lifecycle, now_ms, &mut evicted);
        evicted
    }

    pub(crate) fn primary_slot_socket(&self, environment_id: &str) -> Option<(String, RouteKind)> {
        if let Some(h) = &self.home_slot
            && h.environment_id == environment_id
        {
            return Some((h.socket_id.clone(), h.route_kind));
        }
        if let Some(d) = &self.direct_slot
            && d.environment_id == environment_id
        {
            return Some((d.socket_id.clone(), d.route_kind));
        }
        None
    }

    pub(crate) fn slot_role_for(&self, environment_id: &str, socket_id: &str) -> SocketRole {
        if self
            .home_slot
            .as_ref()
            .is_some_and(|h| h.environment_id == environment_id && h.socket_id == socket_id)
        {
            SocketRole::Home
        } else if self
            .direct_slot
            .as_ref()
            .is_some_and(|d| d.environment_id == environment_id && d.socket_id == socket_id)
        {
            SocketRole::Direct
        } else {
            self.held_role(environment_id)
                .unwrap_or_else(|| self.resolve_role(environment_id))
        }
    }

    fn held_role(&self, environment_id: &str) -> Option<SocketRole> {
        if self
            .home_slot
            .as_ref()
            .is_some_and(|h| h.environment_id == environment_id)
        {
            Some(SocketRole::Home)
        } else if self
            .direct_slot
            .as_ref()
            .is_some_and(|d| d.environment_id == environment_id)
        {
            Some(SocketRole::Direct)
        } else {
            None
        }
    }

    fn place_confirmed_slot(
        &mut self,
        slot: ActiveSlot,
        lifecycle: AppLifecyclePhase,
        now_ms: u64,
        evicted: &mut Vec<EvictedSlot>,
    ) {
        match slot.role {
            SocketRole::Home => {
                if self
                    .home_slot
                    .as_ref()
                    .is_some_and(|h| h.environment_id != slot.environment_id)
                {
                    self.evict_slot(SocketRole::Home, SocketEvictionReason::Replaced, evicted);
                }
                if self.home_host_id.is_none() {
                    self.home_host_id = Some(slot.environment_id.clone());
                }
                self.home_slot = Some(slot);
            }
            SocketRole::Direct => {
                if self
                    .direct_slot
                    .as_ref()
                    .is_some_and(|d| d.environment_id != slot.environment_id)
                {
                    self.evict_slot(SocketRole::Direct, SocketEvictionReason::Replaced, evicted);
                }
                self.direct_slot = Some(slot);
                self.arm_direct_timer(lifecycle, now_ms);
            }
        }
    }

    /// Release a single terminated socket; promotes a surviving racer for the same host into the slot.
    pub(crate) fn release_socket(&mut self, environment_id: &str, socket_id: &str) {
        if self
            .racer_slot
            .as_ref()
            .is_some_and(|r| r.environment_id == environment_id && r.socket_id == socket_id)
        {
            self.racer_slot = None;
            return;
        }
        if self
            .home_slot
            .as_ref()
            .is_some_and(|h| h.environment_id == environment_id && h.socket_id == socket_id)
        {
            self.home_slot = None;
            if self
                .racer_slot
                .as_ref()
                .is_some_and(|r| r.environment_id == environment_id && r.role == SocketRole::Home)
            {
                self.home_slot = self.racer_slot.take();
            }
            return;
        }
        if self
            .direct_slot
            .as_ref()
            .is_some_and(|d| d.environment_id == environment_id && d.socket_id == socket_id)
        {
            self.direct_slot = None;
            self.direct_timer = None;
            if self
                .racer_slot
                .as_ref()
                .is_some_and(|r| r.environment_id == environment_id && r.role == SocketRole::Direct)
            {
                self.direct_slot = self.racer_slot.take();
            }
        }
    }

    /// Clear every pending (unconnected) slot or racer when entering background restrictions.
    pub(crate) fn clear_pending_dials(&mut self) -> Vec<ActiveSlot> {
        let mut cancelled = Vec::new();
        if self.racer_slot.as_ref().is_some_and(|r| !r.connected)
            && let Some(r) = self.racer_slot.take()
        {
            cancelled.push(r);
        }
        if self.home_slot.as_ref().is_some_and(|h| !h.connected)
            && let Some(h) = self.home_slot.take()
        {
            cancelled.push(h);
        }
        if self.direct_slot.as_ref().is_some_and(|d| !d.connected)
            && let Some(d) = self.direct_slot.take()
        {
            self.direct_timer = None;
            cancelled.push(d);
        }
        cancelled
    }

    pub(crate) fn clear_host(&mut self, environment_id: &str) {
        if self
            .home_slot
            .as_ref()
            .is_some_and(|s| s.environment_id == environment_id)
        {
            self.home_slot = None;
        }
        if self
            .direct_slot
            .as_ref()
            .is_some_and(|s| s.environment_id == environment_id)
        {
            self.direct_slot = None;
            self.direct_timer = None;
        }
        if self
            .racer_slot
            .as_ref()
            .is_some_and(|s| s.environment_id == environment_id)
        {
            self.racer_slot = None;
        }
    }

    pub(crate) fn remove_host(&mut self, environment_id: &str) -> Vec<EvictedSlot> {
        let mut evicted = Vec::new();
        if self
            .home_slot
            .as_ref()
            .is_some_and(|s| s.environment_id == environment_id)
        {
            self.evict_slot(
                SocketRole::Home,
                SocketEvictionReason::HostRemoved,
                &mut evicted,
            );
        }
        if self
            .direct_slot
            .as_ref()
            .is_some_and(|s| s.environment_id == environment_id)
        {
            self.evict_slot(
                SocketRole::Direct,
                SocketEvictionReason::HostRemoved,
                &mut evicted,
            );
        }
        if self
            .racer_slot
            .as_ref()
            .is_some_and(|s| s.environment_id == environment_id)
        {
            self.replace_racer(None, SocketEvictionReason::HostRemoved, &mut evicted);
        }
        if self.home_host_id.as_deref() == Some(environment_id) {
            self.home_host_id = None;
        }
        if self.focused_host_id.as_deref() == Some(environment_id) {
            self.focused_host_id = None;
        }
        evicted
    }

    fn replace_racer(
        &mut self,
        next: Option<ActiveSlot>,
        reason: SocketEvictionReason,
        out: &mut Vec<EvictedSlot>,
    ) {
        if let Some(old) = self.racer_slot.take() {
            out.push(EvictedSlot {
                slot: old,
                reason,
                racer_only: true,
            });
        }
        self.racer_slot = next;
    }

    pub(crate) fn evict_slot(
        &mut self,
        role: SocketRole,
        reason: SocketEvictionReason,
        out: &mut Vec<EvictedSlot>,
    ) {
        let slot = match role {
            SocketRole::Home => self.home_slot.take(),
            SocketRole::Direct => {
                self.direct_timer = None;
                self.direct_slot.take()
            }
        };
        let Some(slot) = slot else {
            return;
        };
        if self
            .racer_slot
            .as_ref()
            .is_some_and(|r| r.environment_id == slot.environment_id && r.role == role)
        {
            self.replace_racer(None, reason, out);
        }
        out.push(EvictedSlot {
            slot,
            reason,
            racer_only: false,
        });
    }
}

fn make_slot(
    role: SocketRole,
    environment_id: &str,
    socket_id: &str,
    route_kind: RouteKind,
    connected: bool,
) -> ActiveSlot {
    ActiveSlot {
        role,
        environment_id: environment_id.to_owned(),
        socket_id: socket_id.to_owned(),
        route_kind,
        connected,
    }
}
