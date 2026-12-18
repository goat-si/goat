//! 1-hop mobile socket slot topology (`Home` + ephemeral `Direct` <= `MAX_ACTIVE_MOBILE_SOCKETS`)
//! and deterministic idle/switch-grace/background/settle timers.

use crate::contracts::AppLifecyclePhase;

use super::events::{SocketEvictionReason, SocketRole};
use super::types::{
    DIRECT_SOCKET_BACKGROUND_CLOSE_MS, DIRECT_SOCKET_SWITCH_GRACE_MS, MOBILE_RESUME_SETTLE_MS,
    RouteKind,
};

const NATIVE_BACKGROUND_MARK_TOLERANCE_MS: u64 = 1_000;

#[derive(Debug, Clone)]
pub(crate) struct ActiveSlot {
    pub(crate) role: SocketRole,
    pub(crate) environment_id: String,
    pub(crate) socket_id: String,
    pub(crate) route_kind: RouteKind,
}

#[derive(Debug, Clone, Copy)]
struct DirectCloseTimer {
    deadline_ms: u64,
    reason: SocketEvictionReason,
    settle_pending: bool,
}

/// Eviction descriptor returned to [`super::governor::ConnectionGovernor`] for state & event updates.
#[derive(Debug, Clone)]
pub(crate) struct EvictedSlot {
    pub(crate) slot: ActiveSlot,
    pub(crate) reason: SocketEvictionReason,
}

/// Enforces `active_mobile_sockets <= max_active_sockets` (1 Home + max 1 Direct) and Direct timers.
#[derive(Debug)]
pub(crate) struct SlotGovernor {
    max_active_sockets: u32,
    home_host_id: Option<String>,
    focused_host_id: Option<String>,
    home_slot: Option<ActiveSlot>,
    direct_slot: Option<ActiveSlot>,
    direct_timer: Option<DirectCloseTimer>,
}

impl SlotGovernor {
    pub(crate) fn new(max_active_sockets: u32) -> Self {
        Self {
            max_active_sockets,
            home_host_id: None,
            focused_host_id: None,
            home_slot: None,
            direct_slot: None,
            direct_timer: None,
        }
    }

    pub(crate) fn active_count(&self) -> u32 {
        u32::from(self.home_slot.is_some()) + u32::from(self.direct_slot.is_some())
    }

    pub(crate) fn home_host_id(&self) -> Option<&str> {
        self.home_host_id.as_deref()
    }

    pub(crate) fn focused_host_id(&self) -> Option<&str> {
        self.focused_host_id.as_deref()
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

    pub(crate) fn set_home_host(&mut self, environment_id: Option<String>) -> Option<EvictedSlot> {
        self.home_host_id = environment_id.clone();
        if let (Some(home_id), Some(direct)) = (&environment_id, &self.direct_slot)
            && &direct.environment_id == home_id
        {
            return self.evict(SocketRole::Direct, SocketEvictionReason::Replaced);
        }
        None
    }

    pub(crate) fn focus_host(
        &mut self,
        environment_id: Option<String>,
        lifecycle: AppLifecyclePhase,
        is_bg: bool,
        now_ms: u64,
    ) {
        if self.focused_host_id == environment_id {
            if let (Some(id), Some(direct)) = (&environment_id, &self.direct_slot)
                && &direct.environment_id == id
            {
                self.arm_direct_timer(lifecycle, now_ms);
            }
            return;
        }
        self.focused_host_id = environment_id.clone();
        if let Some(direct) = &self.direct_slot {
            if environment_id.as_deref() == Some(direct.environment_id.as_str()) {
                self.arm_direct_timer(lifecycle, now_ms);
            } else if !is_bg {
                self.direct_timer = Some(DirectCloseTimer {
                    deadline_ms: now_ms.saturating_add(DIRECT_SOCKET_SWITCH_GRACE_MS),
                    reason: SocketEvictionReason::SwitchGrace,
                    settle_pending: false,
                });
            }
        }
    }

    pub(crate) fn prepare_for_dial(
        &mut self,
        environment_id: &str,
    ) -> (SocketRole, Vec<EvictedSlot>) {
        let role = self.resolve_role(environment_id);
        let mut evicted = Vec::new();
        match role {
            SocketRole::Home => {
                if let Some(direct) = &self.direct_slot
                    && direct.environment_id == environment_id
                    && let Some(ev) = self.evict(SocketRole::Direct, SocketEvictionReason::Replaced)
                {
                    evicted.push(ev);
                }
                if let Some(home) = &self.home_slot
                    && home.environment_id != environment_id
                    && let Some(ev) = self.evict(SocketRole::Home, SocketEvictionReason::Replaced)
                {
                    evicted.push(ev);
                }
            }
            SocketRole::Direct => {
                if let Some(direct) = &self.direct_slot
                    && direct.environment_id != environment_id
                    && let Some(ev) = self.evict(SocketRole::Direct, SocketEvictionReason::Replaced)
                {
                    evicted.push(ev);
                }
            }
        }
        (role, evicted)
    }

    pub(crate) fn occupy(
        &mut self,
        environment_id: &str,
        socket_id: &str,
        route_kind: RouteKind,
        lifecycle: AppLifecyclePhase,
        now_ms: u64,
    ) -> Option<EvictedSlot> {
        let role = self.resolve_role(environment_id);
        let slot = ActiveSlot {
            role,
            environment_id: environment_id.to_owned(),
            socket_id: socket_id.to_owned(),
            route_kind,
        };
        match role {
            SocketRole::Home => {
                let evicted = if self
                    .home_slot
                    .as_ref()
                    .is_some_and(|prev| prev.environment_id != environment_id)
                {
                    self.evict(SocketRole::Home, SocketEvictionReason::Replaced)
                } else {
                    None
                };
                if self.home_host_id.is_none() {
                    self.home_host_id = Some(environment_id.to_owned());
                }
                self.home_slot = Some(slot);
                evicted
            }
            SocketRole::Direct => {
                let evicted = if self
                    .direct_slot
                    .as_ref()
                    .is_some_and(|prev| prev.environment_id != environment_id)
                {
                    self.evict(SocketRole::Direct, SocketEvictionReason::Replaced)
                } else {
                    None
                };
                self.direct_slot = Some(slot);
                self.arm_direct_timer(lifecycle, now_ms);
                evicted
            }
        }
    }

    pub(crate) fn touch_direct_idle(
        &mut self,
        environment_id: &str,
        socket_id: &str,
        lifecycle: AppLifecyclePhase,
        is_bg: bool,
        now_ms: u64,
    ) {
        if let Some(direct) = &self.direct_slot
            && direct.environment_id == environment_id
            && direct.socket_id == socket_id
            && !is_bg
            && self
                .direct_timer
                .is_some_and(|t| t.reason == SocketEvictionReason::Idle)
        {
            self.arm_direct_timer(lifecycle, now_ms);
        }
    }

    pub(crate) fn on_lifecycle_change(&mut self, phase: AppLifecyclePhase, now_ms: u64) {
        if self.direct_slot.is_none() {
            return;
        }
        match phase {
            AppLifecyclePhase::Background => {
                self.direct_timer = Some(DirectCloseTimer {
                    deadline_ms: now_ms.saturating_add(DIRECT_SOCKET_BACKGROUND_CLOSE_MS),
                    reason: SocketEvictionReason::Background,
                    settle_pending: false,
                });
            }
            AppLifecyclePhase::Foregrounding | AppLifecyclePhase::Active => {
                self.arm_direct_timer(phase, now_ms);
            }
            AppLifecyclePhase::Resigning => {}
        }
    }

    pub(crate) fn on_background_quiesce(
        &mut self,
        lifecycle: AppLifecyclePhase,
        now_ms: u64,
    ) -> Option<EvictedSlot> {
        if lifecycle == AppLifecyclePhase::Background
            && let Some(timer) = self.direct_timer
            && timer.reason == SocketEvictionReason::Background
            && now_ms.saturating_add(NATIVE_BACKGROUND_MARK_TOLERANCE_MS) >= timer.deadline_ms
        {
            return self.evict(SocketRole::Direct, SocketEvictionReason::Background);
        }
        None
    }

    pub(crate) fn tick_direct_timer(&mut self, now_ms: u64) -> Option<EvictedSlot> {
        let mut timer = self.direct_timer?;
        if now_ms < timer.deadline_ms {
            return None;
        }
        if timer.reason == SocketEvictionReason::Background && !timer.settle_pending {
            timer.settle_pending = true;
            timer.deadline_ms = now_ms.saturating_add(MOBILE_RESUME_SETTLE_MS);
            self.direct_timer = Some(timer);
            return None;
        }
        self.evict(SocketRole::Direct, timer.reason)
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
    }

    pub(crate) fn remove_host(&mut self, environment_id: &str) -> Vec<EvictedSlot> {
        let mut evicted = Vec::new();
        if self
            .home_slot
            .as_ref()
            .is_some_and(|s| s.environment_id == environment_id)
            && let Some(ev) = self.evict(SocketRole::Home, SocketEvictionReason::HostRemoved)
        {
            evicted.push(ev);
        }
        if self
            .direct_slot
            .as_ref()
            .is_some_and(|s| s.environment_id == environment_id)
            && let Some(ev) = self.evict(SocketRole::Direct, SocketEvictionReason::HostRemoved)
        {
            evicted.push(ev);
        }
        if self.home_host_id.as_deref() == Some(environment_id) {
            self.home_host_id = None;
        }
        if self.focused_host_id.as_deref() == Some(environment_id) {
            self.focused_host_id = None;
        }
        evicted
    }

    fn arm_direct_timer(&mut self, lifecycle: AppLifecyclePhase, now_ms: u64) {
        let Some(direct) = &self.direct_slot else {
            self.direct_timer = None;
            return;
        };
        if lifecycle == AppLifecyclePhase::Background {
            self.direct_timer = Some(DirectCloseTimer {
                deadline_ms: now_ms.saturating_add(DIRECT_SOCKET_BACKGROUND_CLOSE_MS),
                reason: SocketEvictionReason::Background,
                settle_pending: false,
            });
            return;
        }
        if let Some(focused) = &self.focused_host_id
            && focused != &direct.environment_id
        {
            self.direct_timer = Some(DirectCloseTimer {
                deadline_ms: now_ms.saturating_add(DIRECT_SOCKET_SWITCH_GRACE_MS),
                reason: SocketEvictionReason::SwitchGrace,
                settle_pending: false,
            });
            return;
        }
        self.direct_timer = Some(DirectCloseTimer {
            deadline_ms: now_ms.saturating_add(direct.route_kind.direct_idle_close_ms()),
            reason: SocketEvictionReason::Idle,
            settle_pending: false,
        });
    }

    fn evict(&mut self, role: SocketRole, reason: SocketEvictionReason) -> Option<EvictedSlot> {
        let slot = match role {
            SocketRole::Home => self.home_slot.take(),
            SocketRole::Direct => {
                self.direct_timer = None;
                self.direct_slot.take()
            }
        }?;
        Some(EvictedSlot { slot, reason })
    }
}
