use super::types::{
    KEEPALIVE_PONG_TIMEOUT_MS, PARALLEL_REPLACEMENT_DELAY_MS, REPLACEMENT_LIMIT_MS,
    UPLINK_BUSY_ANSWER_MS,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProbeKind {
    Routine,
    Recovery,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LinkProbe {
    pub(crate) kind: ProbeKind,
    pub(crate) sent_at_ms: u64,
    pub(crate) asked_at_ms: u64,
    quick_answer_ms: Option<u64>,
    cap_ms: Option<u64>,
    last_byte_ms: u64,
    quiet_known_until_ms: Option<u64>,
    uplink_busy: bool,
    path_changed_at_ms: Option<u64>,
    pub(crate) replacement: Option<(String, u64)>,
    replacement_used: bool,
    pub(crate) expired_at_ms: Option<u64>,
    pub(crate) holds_to_limit: bool,
}

impl LinkProbe {
    pub(crate) fn new(kind: ProbeKind, now_ms: u64, quick_answer_ms: Option<u64>) -> Self {
        Self {
            kind,
            sent_at_ms: now_ms,
            asked_at_ms: now_ms,
            quick_answer_ms,
            cap_ms: None,
            last_byte_ms: now_ms,
            quiet_known_until_ms: None,
            uplink_busy: false,
            path_changed_at_ms: None,
            replacement: None,
            replacement_used: false,
            expired_at_ms: None,
            holds_to_limit: false,
        }
    }

    pub(crate) fn is_recovery(&self) -> bool {
        self.kind == ProbeKind::Recovery
    }

    pub(crate) fn take_over(&mut self, old: &LinkProbe, resend_after_ms: u64) -> bool {
        self.cap_ms = Some(old.slow_due_ms());
        let still_asking = self.sent_at_ms.saturating_sub(old.asked_at_ms) < resend_after_ms;
        if still_asking {
            self.asked_at_ms = old.asked_at_ms;
        }
        still_asking
    }

    pub(crate) fn on_path_changed(&mut self, now_ms: u64) {
        self.path_changed_at_ms = Some(now_ms);
        if self.replacement.is_none() {
            self.replacement_used = false;
        }
    }

    pub(crate) fn mark_replacement(&mut self, socket_id: String, now_ms: u64) {
        self.replacement = Some((socket_id, now_ms));
        self.replacement_used = true;
    }

    pub(crate) fn on_activity(&mut self, at_ms: u64) -> bool {
        match self.kind {
            ProbeKind::Routine => at_ms >= self.sent_at_ms,
            ProbeKind::Recovery => {
                self.move_to(at_ms);
                false
            }
        }
    }

    pub(crate) fn on_progress(&mut self, last_byte_ms: u64, uplink_busy: bool, now_ms: u64) {
        self.move_to(last_byte_ms);
        self.uplink_busy = uplink_busy;
        self.quiet_known_until_ms = Some(now_ms);
    }

    fn move_to(&mut self, last_byte_ms: u64) {
        if last_byte_ms > self.last_byte_ms {
            self.last_byte_ms = last_byte_ms;
        }
    }

    pub(crate) fn quick_due_ms(&self) -> Option<u64> {
        let answer = self.quick_answer_ms?;
        let wait = if self.uplink_busy {
            UPLINK_BUSY_ANSWER_MS
        } else {
            answer
        };
        Some(self.last_byte_ms.saturating_add(wait))
    }

    pub(crate) fn slow_due_ms(&self) -> u64 {
        if self.uplink_busy {
            return self.last_byte_ms.saturating_add(UPLINK_BUSY_ANSWER_MS);
        }
        let wait = self
            .quick_answer_ms
            .unwrap_or(0)
            .max(KEEPALIVE_PONG_TIMEOUT_MS);
        let due = self.last_byte_ms.saturating_add(wait);
        match self.cap_ms {
            Some(cap) if self.last_byte_ms == self.sent_at_ms => due.min(cap),
            _ => due,
        }
    }

    pub(crate) fn has_run_out(&self, now_ms: u64) -> bool {
        self.expired_at_ms.is_some()
            || now_ms >= self.slow_due_ms()
            || self.quick_due_ms().is_some_and(|due| {
                now_ms >= due && self.quiet_known_until_ms.is_some_and(|known| known >= due)
            })
    }

    pub(crate) fn limit_ms(&self) -> Option<u64> {
        self.expired_at_ms
            .map(|at| at.saturating_add(REPLACEMENT_LIMIT_MS))
    }

    pub(crate) fn replacement_due_ms(&self) -> Option<u64> {
        if self.replacement_used || !self.is_recovery() {
            return None;
        }
        Some(match self.path_changed_at_ms {
            Some(at) => at,
            None if self.uplink_busy => self.sent_at_ms.saturating_add(UPLINK_BUSY_ANSWER_MS),
            None => self
                .sent_at_ms
                .saturating_add(PARALLEL_REPLACEMENT_DELAY_MS),
        })
    }

    pub(crate) fn deadlines(&self, parallel_replacement: bool) -> Vec<u64> {
        if let Some(limit) = self.limit_ms() {
            return vec![limit];
        }
        let mut due = vec![self.slow_due_ms()];
        due.extend(self.quick_due_ms());
        if parallel_replacement {
            due.extend(self.replacement_due_ms());
        }
        due
    }
}
