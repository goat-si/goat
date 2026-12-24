//! Pacing of the unlinked reachability probe (tasks.rs). A machine that is online in Pen but runs no GOAT answers no
//! probe, so each failure in a row doubles its wait up to four probe intervals (15, 30 and 60 s). Coming online, a
//! stream it opens to us and a new observer start it over. A machine that answers is probed at every interval.
use std::collections::HashMap;
use std::time::Duration;

use tokio::time::Instant;

struct Wait {
    member_gen: u64,
    failures: u32,
    until: Instant,
}

#[derive(Default)]
pub(super) struct ProbeWaits(HashMap<String, Wait>);

impl ProbeWaits {
    pub(super) fn due(&self, node: &str, member_gen: u64, now: Instant) -> bool {
        self.0
            .get(node)
            .is_none_or(|wait| wait.member_gen != member_gen || now >= wait.until)
    }

    pub(super) fn failed(&mut self, node: &str, member_gen: u64, interval: Duration, now: Instant) {
        let held = self.0.get(node).filter(|w| w.member_gen == member_gen);
        let failures = held.map_or(0, |w| w.failures).saturating_add(1);
        let until = now + interval * (1 << (failures - 1).min(2));
        self.0.insert(
            node.to_owned(),
            Wait {
                member_gen,
                failures,
                until,
            },
        );
    }

    pub(super) fn clear(&mut self, node: &str) {
        self.0.remove(node);
    }

    pub(super) fn clear_all(&mut self) {
        self.0.clear();
    }
}
