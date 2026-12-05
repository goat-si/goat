use std::time::Duration;

pub(super) fn next_delay(active: bool) -> Duration {
    Duration::from_secs(if active { 60 } else { 300 })
}

/// Align maintenance to the shared five-second grid, always after the current read.
pub(super) fn next_deadline(
    origin: tokio::time::Instant,
    now: tokio::time::Instant,
    active: bool,
) -> tokio::time::Instant {
    let nominal = now + next_delay(active);
    let remainder = nominal.duration_since(origin).as_nanos() % Duration::from_secs(5).as_nanos();
    nominal
        + Duration::from_nanos(if remainder == 0 {
            0
        } else {
            (Duration::from_secs(5).as_nanos() - remainder) as u64
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_cadence_skips_missed_ticks() {
        assert_eq!(next_delay(true), Duration::from_secs(60));
        assert_eq!(next_delay(false), Duration::from_secs(300));
        let origin = tokio::time::Instant::now();
        assert_eq!(
            next_deadline(origin, origin + Duration::from_secs(501), true),
            origin + Duration::from_secs(565)
        );
        assert_eq!(
            next_deadline(origin, origin, false),
            origin + Duration::from_secs(300)
        );
    }
}
