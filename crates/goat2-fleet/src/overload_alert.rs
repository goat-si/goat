//! When a thread that runs work on several machines is told that one of them is critically overloaded.
//! Pure: the host feeds what it sees and delivers what is due (goat2-host-mcp-dispatch `overload_alerts`).
//!
//! A machine must stay critical for [HOLD_MS], so a single spike tells nobody. A coordinator hears once per
//! critical stretch of a machine, and not again about that machine within [QUIET_MS], however often the
//! level flaps. One that could not be told yet stays due while the stretch lasts.

use std::collections::{BTreeMap, BTreeSet};

/// How long a machine is critical before anyone is told.
pub const HOLD_MS: u64 = 10_000;
/// The least time between two alerts to one coordinator about one machine.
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
    /// The machines critical now, with when that began.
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

    /// Whether any machine has been critical long enough to tell someone.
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
                        // Within the quiet time, and for the stretch it was told about, it knows.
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
