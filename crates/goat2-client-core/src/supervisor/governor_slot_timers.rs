//! Deterministic direct-socket idle, switch-grace, background, and resume-settle timer logic.

use crate::contracts::AppLifecyclePhase;

use super::events::{SocketEvictionReason, SocketRole};
use super::governor_slots::{DirectCloseTimer, EvictedSlot, SlotGovernor};
use super::types::{
    DIRECT_SOCKET_BACKGROUND_CLOSE_MS, DIRECT_SOCKET_SWITCH_GRACE_MS, MOBILE_RESUME_SETTLE_MS,
};

const NATIVE_BACKGROUND_MARK_TOLERANCE_MS: u64 = 1_000;

impl SlotGovernor {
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
                && direct.connected
            {
                self.arm_direct_timer(lifecycle, now_ms);
            }
            return;
        }
        self.focused_host_id = environment_id.clone();
        if let Some(direct) = &self.direct_slot
            && direct.connected
        {
            if environment_id.as_deref() == Some(direct.environment_id.as_str()) {
                self.arm_direct_timer(lifecycle, now_ms);
            } else if !is_bg {
                self.set_direct_timer(
                    now_ms.saturating_add(DIRECT_SOCKET_SWITCH_GRACE_MS),
                    SocketEvictionReason::SwitchGrace,
                );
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
            && direct.connected
            && direct.environment_id == environment_id
            && direct.socket_id == socket_id
            && !is_bg
            && let Some(existing) = self.direct_timer
            && existing.reason == SocketEvictionReason::Idle
        {
            self.arm_direct_timer(lifecycle, now_ms);
            if let Some(updated) = &mut self.direct_timer
                && updated.reason == SocketEvictionReason::Idle
            {
                updated.deadline_ms = updated.deadline_ms.max(existing.deadline_ms);
            }
        }
    }

    pub(crate) fn on_lifecycle_change(&mut self, phase: AppLifecyclePhase, now_ms: u64) {
        if !self.direct_slot.as_ref().is_some_and(|d| d.connected) {
            return;
        }
        match phase {
            AppLifecyclePhase::Background => self.set_direct_timer(
                now_ms.saturating_add(DIRECT_SOCKET_BACKGROUND_CLOSE_MS),
                SocketEvictionReason::Background,
            ),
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
    ) -> Vec<EvictedSlot> {
        let mut evicted = Vec::new();
        if lifecycle == AppLifecyclePhase::Background
            && let Some(timer) = self.direct_timer
            && timer.reason == SocketEvictionReason::Background
            && now_ms.saturating_add(NATIVE_BACKGROUND_MARK_TOLERANCE_MS) >= timer.deadline_ms
        {
            self.evict_slot(
                SocketRole::Direct,
                SocketEvictionReason::Background,
                &mut evicted,
            );
        }
        evicted
    }

    pub(crate) fn tick_direct_timer(&mut self, now_ms: u64) -> Vec<EvictedSlot> {
        let mut evicted = Vec::new();
        let Some(mut timer) = self.direct_timer else {
            return evicted;
        };
        if now_ms < timer.deadline_ms {
            return evicted;
        }
        if timer.reason == SocketEvictionReason::Background && !timer.settle_pending {
            timer.settle_pending = true;
            timer.deadline_ms = now_ms.saturating_add(MOBILE_RESUME_SETTLE_MS);
            self.direct_timer = Some(timer);
            return evicted;
        }
        self.evict_slot(SocketRole::Direct, timer.reason, &mut evicted);
        evicted
    }

    pub(crate) fn arm_direct_timer(&mut self, lifecycle: AppLifecyclePhase, now_ms: u64) {
        let Some(direct) = &self.direct_slot else {
            self.direct_timer = None;
            return;
        };
        if !direct.connected {
            self.direct_timer = None;
            return;
        }
        if lifecycle == AppLifecyclePhase::Background {
            self.set_direct_timer(
                now_ms.saturating_add(DIRECT_SOCKET_BACKGROUND_CLOSE_MS),
                SocketEvictionReason::Background,
            );
        } else if self
            .focused_host_id
            .as_deref()
            .is_some_and(|f| f != direct.environment_id)
        {
            self.set_direct_timer(
                now_ms.saturating_add(DIRECT_SOCKET_SWITCH_GRACE_MS),
                SocketEvictionReason::SwitchGrace,
            );
        } else {
            self.set_direct_timer(
                now_ms.saturating_add(direct.route_kind.direct_idle_close_ms()),
                SocketEvictionReason::Idle,
            );
        }
    }

    fn set_direct_timer(&mut self, deadline_ms: u64, reason: SocketEvictionReason) {
        self.direct_timer = Some(DirectCloseTimer {
            deadline_ms,
            reason,
            settle_pending: false,
        });
    }
}
