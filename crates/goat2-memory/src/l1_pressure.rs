//! L1 prompt-slot pressure and the spacing rule for the zero-LLM Pressure Dream.
//!
//! Shared L1 files (`USER.md`, `MEMORY.md`) are injected into every session through fixed prompt
//! slots. When a slot fills past [`L1_PRESSURE_THRESHOLD_PERMILLE`] the host admits a deterministic
//! Pressure Dream (dedup and budget demotion only) without waiting for the normal idle cadence, at
//! most once per [`PRESSURE_DREAM_SPACING`].

use std::path::Path;
use std::time::Duration;

use chrono::{DateTime, Utc};
use goat2_contracts::limits::MEMORY_L1_FILE_MAX_BYTES;

use crate::context::{L1SlotOccupancy, shared_l1_slot_occupancy};

/// Slot fill (per mille of its budget) at which a Pressure Dream is admitted.
pub const L1_PRESSURE_THRESHOLD_PERMILLE: usize = 800;
/// Fill (per mille) a Pressure Dream demotes dream-owned bullets down to.
pub const L1_PRESSURE_TARGET_PERMILLE: usize = 700;
/// Minimum spacing between two Pressure Dreams.
pub const PRESSURE_DREAM_SPACING: Duration = Duration::from_secs(3_600);

/// Pressure of one shared L1 file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct L1Pressure {
    pub path: &'static str,
    /// Filtered prompt characters against the slot budget, per mille.
    pub slot_permille: usize,
    /// Raw file bytes against the L1 file byte cap, per mille.
    pub bytes_permille: usize,
}

impl L1Pressure {
    /// The higher of the slot and byte pressure, per mille.
    pub fn permille(&self) -> usize {
        self.slot_permille.max(self.bytes_permille)
    }

    pub fn is_over_threshold(&self) -> bool {
        self.permille() >= L1_PRESSURE_THRESHOLD_PERMILLE
    }
}

/// Converts one slot occupancy reading into pressure.
pub fn l1_pressure_from_occupancy(occ: &L1SlotOccupancy) -> L1Pressure {
    L1Pressure {
        path: occ.path,
        slot_permille: permille(occ.filtered_chars, occ.chars_budget),
        bytes_permille: permille(occ.raw_bytes, MEMORY_L1_FILE_MAX_BYTES),
    }
}

/// Pressure of the shared `USER.md` and `MEMORY.md` files under `root`.
pub fn measure_shared_l1_pressure(root: &Path) -> Vec<L1Pressure> {
    shared_l1_slot_occupancy(root)
        .iter()
        .map(l1_pressure_from_occupancy)
        .collect()
}

/// The highest pressure among `readings` (0 when empty).
pub fn max_pressure_permille(readings: &[L1Pressure]) -> usize {
    readings.iter().map(L1Pressure::permille).max().unwrap_or(0)
}

/// `(max_chars, target_chars)` a Pressure Dream demotes with for a slot budget of `chars_budget`.
pub fn pressure_demotion_budget(chars_budget: usize) -> (usize, usize) {
    (
        chars_budget * L1_PRESSURE_THRESHOLD_PERMILLE / 1000,
        chars_budget * L1_PRESSURE_TARGET_PERMILLE / 1000,
    )
}

/// Whether another Pressure Dream may start.
///
/// Both clocks must agree: the persisted wall-clock stamp of the last admission (`persisted_last`,
/// survives restarts) must be at least `spacing` old, and the in-process monotonic time since the
/// last admission (`monotonic_since_last`, immune to wall-clock changes) must be absent or at least
/// `spacing`. A persisted stamp in the future (clock rolled back after admission) fails closed.
pub fn pressure_spacing_ok(
    now: DateTime<Utc>,
    persisted_last: Option<DateTime<Utc>>,
    monotonic_since_last: Option<Duration>,
    spacing: Duration,
) -> bool {
    if monotonic_since_last.is_some_and(|elapsed| elapsed < spacing) {
        return false;
    }
    let Some(last) = persisted_last else {
        return true;
    };
    let Ok(spacing) = chrono::Duration::from_std(spacing) else {
        return false;
    };
    last <= now && now.signed_duration_since(last) >= spacing
}

fn permille(used: usize, budget: usize) -> usize {
    if budget == 0 {
        return 0;
    }
    used.saturating_mul(1000) / budget
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn slot_pressure_uses_filtered_prompt_chars() {
        let dir = tempfile::tempdir().unwrap();
        // 1,700 visible chars plus metadata comment lines the prompt never shows.
        let mut user = String::new();
        for i in 0..17 {
            user.push_str(&format!(
                "<!-- mem:m{i:02} provenance:dream_verified@2026-06-01 -->\n"
            ));
            user.push_str(&format!("- {}{i:02}\n", "x".repeat(96)));
        }
        fs::write(dir.path().join("USER.md"), &user).unwrap();
        let readings = measure_shared_l1_pressure(dir.path());
        assert_eq!(readings.len(), 1);
        let r = &readings[0];
        assert_eq!(r.path, "USER.md");
        // 17 lines of 100 chars joined by 16 newlines.
        assert_eq!(r.slot_permille, (17 * 100 + 16) * 1000 / 2000);
        assert!(r.is_over_threshold());
    }

    #[test]
    fn unverified_slot_counts_only_its_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let body = format!(
            "---\nprovenance: unverified\n---\n{}",
            "- unverified line\n".repeat(120)
        );
        fs::write(dir.path().join("MEMORY.md"), &body).unwrap();
        let r = &measure_shared_l1_pressure(dir.path())[0];
        assert_eq!(r.slot_permille, 0);
        assert_eq!(
            r.bytes_permille,
            body.len() * 1000 / MEMORY_L1_FILE_MAX_BYTES
        );
    }

    #[test]
    fn byte_cap_is_a_separate_trigger() {
        let occ = L1SlotOccupancy {
            path: "MEMORY.md",
            filtered_chars: 100,
            chars_budget: 2_500,
            raw_bytes: MEMORY_L1_FILE_MAX_BYTES,
        };
        let p = l1_pressure_from_occupancy(&occ);
        assert_eq!(p.slot_permille, 40);
        assert_eq!(p.permille(), 1000);
        assert!(p.is_over_threshold());
        assert_eq!(max_pressure_permille(&[p]), 1000);
        assert_eq!(max_pressure_permille(&[]), 0);
    }

    #[test]
    fn below_threshold_is_not_pressure() {
        let occ = L1SlotOccupancy {
            path: "USER.md",
            filtered_chars: 1_599,
            chars_budget: 2_000,
            raw_bytes: 1_599,
        };
        assert!(!l1_pressure_from_occupancy(&occ).is_over_threshold());
    }

    #[test]
    fn demotion_budget_is_80_to_70_percent() {
        assert_eq!(pressure_demotion_budget(2_000), (1_600, 1_400));
        assert_eq!(pressure_demotion_budget(2_500), (2_000, 1_750));
    }

    #[test]
    fn spacing_needs_both_clocks() {
        let now = at("2026-12-09T12:00:00Z");
        let hour = PRESSURE_DREAM_SPACING;
        assert!(pressure_spacing_ok(now, None, None, hour));
        assert!(pressure_spacing_ok(
            now,
            Some(at("2026-12-09T11:00:00Z")),
            None,
            hour
        ));
        assert!(!pressure_spacing_ok(
            now,
            Some(at("2026-12-09T11:30:00Z")),
            None,
            hour
        ));
        // Monotonic guard refuses even when the wall clock says an hour passed.
        assert!(!pressure_spacing_ok(
            now,
            Some(at("2026-12-09T10:00:00Z")),
            Some(Duration::from_secs(60)),
            hour
        ));
        assert!(pressure_spacing_ok(
            now,
            None,
            Some(Duration::from_secs(3_600)),
            hour
        ));
    }

    #[test]
    fn future_stamp_fails_closed() {
        let now = at("2026-12-09T12:00:00Z");
        for stamp in [
            "2026-12-09T12:00:01Z",
            "2026-12-09T14:00:00Z",
            "2027-12-09T12:00:00Z",
        ] {
            assert!(!pressure_spacing_ok(
                now,
                Some(at(stamp)),
                None,
                PRESSURE_DREAM_SPACING
            ));
        }
    }
}
