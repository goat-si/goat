//! Alert each coordinator once per critical stretch after [HOLD_MS], respecting [QUIET_MS]
//! per machine across stretches. Failed deliveries stay due while the stretch lasts.

use std::collections::{BTreeMap, BTreeSet};

pub const HOLD_MS: u64 = 10_000;
pub const QUIET_MS: u64 = 15 * 60_000;

/// A thread with active children, and the machines it depends on: its own and theirs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Coordinator {
    pub thread_id: String,
    pub machines: BTreeSet<String>,
}

/// One coordinator to tell about the machines in `machines`, each with when its critical stretch began.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueAlert {
    pub thread_id: String,
    pub machines: Vec<(String, u64)>,
}

#[derive(Debug, Default)]
pub struct OverloadAlerts {
    critical_since: BTreeMap<String, u64>,
    /// When each coordinator was last told about a machine, and for which stretch.
    told: BTreeMap<(String, String), Told>,
}

#[derive(Debug, Clone, Copy)]
struct Told {
    at: u64,
    stretch: u64,
}

impl OverloadAlerts {
    /// Records which machines are critical at `now`. A machine no longer named has ended its stretch.
    pub fn observe(&mut self, critical: &BTreeSet<String>, now: u64) {
        self.critical_since
            .retain(|machine, _| critical.contains(machine));
        for machine in critical {
            self.critical_since.entry(machine.clone()).or_insert(now);
        }
        let current = &self.critical_since;
        self.told.retain(|(_, machine), told| {
            now.saturating_sub(told.at) < QUIET_MS || current.get(machine) == Some(&told.stretch)
        });
    }

    pub fn any_held(&self, now: u64) -> bool {
        self.critical_since
            .values()
            .any(|since| now.saturating_sub(*since) >= HOLD_MS)
    }

    /// The alerts `coordinators` have not had yet. One alert names every machine that is due.
    pub fn due(&self, coordinators: &[Coordinator], now: u64) -> Vec<DueAlert> {
        coordinators
            .iter()
            .filter_map(|coordinator| {
                let machines: Vec<(String, u64)> = coordinator
                    .machines
                    .iter()
                    .filter_map(|machine| {
                        let since = *self.critical_since.get(machine)?;
                        if now.saturating_sub(since) < HOLD_MS {
                            return None;
                        }
                        let key = (coordinator.thread_id.clone(), machine.clone());
                        self.told
                            .get(&key)
                            .is_none_or(|told| {
                                told.stretch != since && now.saturating_sub(told.at) >= QUIET_MS
                            })
                            .then(|| (machine.clone(), since))
                    })
                    .collect();
                (!machines.is_empty()).then(|| DueAlert {
                    thread_id: coordinator.thread_id.clone(),
                    machines,
                })
            })
            .collect()
    }

    /// `alert` reached its thread at `now`.
    pub fn delivered(&mut self, alert: &DueAlert, now: u64) {
        for (machine, stretch) in &alert.machines {
            self.told.insert(
                (alert.thread_id.clone(), machine.clone()),
                Told {
                    at: now,
                    stretch: *stretch,
                },
            );
        }
    }
}

#[cfg(test)]
#[path = "overload_alert_tests.rs"]
mod tests;
