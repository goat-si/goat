//! Stable notification projection; the watch value itself retains every raw reading.
use crate::pressure::{Level, ReasonCause, Settings, Snapshot};

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Key {
    level: Level,
    hard_hold: bool,
    disk_level: Level,
    reasons: Vec<(ReasonCause, Level)>,
    resources_ready: bool,
    load: Option<i64>,
    cpu: Option<i64>,
    memory: Option<i64>,
    memory_total: Option<u64>,
    disk_free_gib: Option<u64>,
    disk_total: Option<u64>,
    stall: Option<u8>,
}

fn bucket(value: Option<f64>, width: f64) -> Option<i64> {
    value
        .filter(|v| v.is_finite())
        .map(|v| (v / width).floor() as i64)
}

impl Key {
    pub(super) fn new(
        snapshot: &Snapshot,
        reading: Option<&goat2_fleet::Reading>,
        ready: bool,
        settings: &Settings,
    ) -> Self {
        let mut reasons: Vec<_> = snapshot
            .reasons
            .iter()
            .map(|r| (r.cause, r.level))
            .collect();
        reasons.sort_unstable();
        reasons.dedup();
        let threshold = settings.critical_event_loop_delay_ms;
        Self {
            level: snapshot.level,
            hard_hold: snapshot.hard_hold,
            disk_level: snapshot.disk_level,
            reasons,
            resources_ready: ready,
            load: bucket(snapshot.load_per_core, 0.25),
            // Multiply by 20 rather than divide by an inexact 0.05.
            cpu: reading
                .and_then(|r| r.cpu_utilization)
                .filter(|v| v.is_finite())
                .map(|v| (v * 20.0).floor() as i64),
            // Integer arithmetic keeps exact byte-ratio boundaries stable.
            memory: reading.and_then(|r| match (r.memory_available_bytes, r.memory_total_bytes) {
                (Some(free), Some(total)) if total > 0 => {
                    Some(((u128::from(free.min(total)) * 20) / u128::from(total)) as i64)
                }
                _ => None,
            }),
            memory_total: reading.and_then(|r| r.memory_total_bytes),
            disk_free_gib: snapshot.disk_available_bytes.map(|v| v / (1 << 30)),
            disk_total: snapshot.disk_total_bytes,
            stall: snapshot.event_loop_delay_ms.map(|ms| {
                if ms >= threshold.saturating_mul(3) {
                    3
                } else if ms >= threshold {
                    2
                } else if ms >= threshold / 2 {
                    1
                } else {
                    0
                }
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    #[test]
    fn boundaries_and_known_values_are_distinct() {
        let s = Snapshot::quiet(SystemTime::now());
        let settings = Settings::default();
        let key =
            |reading: &goat2_fleet::Reading, ready| Key::new(&s, Some(reading), ready, &settings);
        let mut r = goat2_fleet::Reading::default();
        assert_ne!(key(&r, false), key(&r, true));
        let unknown = key(&r, true);
        r.cpu_utilization = Some(0.15);
        r.memory_available_bytes = Some(15);
        r.memory_total_bytes = Some(100);
        let exact = key(&r, true);
        assert_ne!(unknown, exact);
        r.cpu_utilization = Some(0.151);
        r.memory_available_bytes = Some(19);
        assert_eq!(exact, key(&r, true));
        r.memory_total_bytes = Some(200);
        assert_ne!(exact, key(&r, true));
        r.cpu_utilization = None;
        assert_ne!(exact, key(&r, true));
    }
}
