//! One question to a connected socket: does it still answer?
//!
//! A close needs no answer and no bytes, or no answer for [`PROBE_ANSWER_LIMIT_MS`]. The app reports bytes before it
//! ticks at a deadline ([`LinkProbe::on_progress`]), else a probe gets [`KEEPALIVE_PONG_TIMEOUT_MS`] at least.

use super::types::{
    KEEPALIVE_PONG_TIMEOUT_MS, PARALLEL_REPLACEMENT_DELAY_MS, PROBE_ANSWER_LIMIT_MS,
    REPLACEMENT_LIMIT_MS, UPLINK_BUSY_ANSWER_MS,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProbeKind {
    /// From `tick` or a lifecycle change. Any activity since it was sent ends it.
    Routine,
    /// From a wake or a path change. Only an answer ends it: a frame may have arrived before the path died and
    /// waited in a buffer of the phone.
    Recovery,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LinkProbe {
    pub(crate) kind: ProbeKind,
    pub(crate) sent_at_ms: u64,
    /// When the ping that is still unanswered left. Earlier than `sent_at_ms` when a wake took over a ping that was
    /// already on its way.
    pub(crate) asked_at_ms: u64,
    /// How long an answer may take, or `None` for the fixed time alone.
    quick_answer_ms: Option<u64>,
    /// No byte moves it, and a probe that takes over keeps it.
    pub(crate) answer_due_ms: u64,
    /// The deadline of the probe this one took over.
    cap_ms: Option<u64>,
    last_byte_ms: u64,
    /// Until when the app knows that no byte came after `last_byte_ms`.
    quiet_known_until_ms: Option<u64>,
    uplink_busy: bool,
    path_changed_at_ms: Option<u64>,
    /// The dial this supervisor started beside the socket, with its start.
    pub(crate) replacement: Option<(String, u64)>,
    replacement_used: bool,
    /// The probe ran out while another dial was on its way.
    pub(crate) expired_at_ms: Option<u64>,
    /// The other dial met a full node or the data cap: keep the socket for its full time.
    pub(crate) holds_to_limit: bool,
}

impl LinkProbe {
    pub(crate) fn new(kind: ProbeKind, now_ms: u64, quick_answer_ms: Option<u64>) -> Self {
        Self {
            kind,
            sent_at_ms: now_ms,
            asked_at_ms: now_ms,
            quick_answer_ms,
            answer_due_ms: now_ms.saturating_add(PROBE_ANSWER_LIMIT_MS),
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

    /// Takes over from `old`: the earlier deadline of the two holds. True when its ping is young enough to count.
    pub(crate) fn take_over(&mut self, old: &LinkProbe, resend_after_ms: u64) -> bool {
        self.cap_ms = Some(old.slow_due_ms());
        let still_asking = self.sent_at_ms.saturating_sub(old.asked_at_ms) < resend_after_ms;
        if still_asking {
            self.asked_at_ms = old.asked_at_ms;
        }
        still_asking
    }

    /// The [`Self::answer_due_ms`] for the probe after this one. None after silence, or when the app was frozen across it.
    pub(crate) fn inherited_answer_due_ms(&self, now_ms: u64) -> Option<u64> {
        let was_awake = now_ms < self.answer_due_ms.saturating_add(REPLACEMENT_LIMIT_MS);
        (was_awake && self.silence_due_ms() > now_ms).then_some(self.answer_due_ms)
    }

    /// The path changed: another dial is due at once, also when one was started on the old path.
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

    /// A frame arrived. True when it ends the probe.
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

    /// When the socket counts as dead if the app knows that no bytes came.
    pub(crate) fn quick_due_ms(&self) -> Option<u64> {
        let answer = self.quick_answer_ms?;
        let wait = if self.uplink_busy {
            UPLINK_BUSY_ANSWER_MS
        } else {
            answer
        };
        Some(self.last_byte_ms.saturating_add(wait))
    }

    /// When the socket counts as dead whatever the app knows.
    pub(crate) fn slow_due_ms(&self) -> u64 {
        self.silence_due_ms().min(self.answer_due_ms)
    }

    fn silence_due_ms(&self) -> u64 {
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

    /// When the socket closes although another dial is still on its way.
    pub(crate) fn limit_ms(&self) -> Option<u64> {
        self.expired_at_ms
            .map(|at| at.saturating_add(REPLACEMENT_LIMIT_MS))
    }

    /// When a dial beside the socket is due, unless one was started already.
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

    /// Every time at which `tick` may have something to do.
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
