//! goat2-fleet (PRD part4/plan.md, crate table): this device's measurement and, in later
//! slices, its fleet projection. Knows only goat2-contracts; goat2-host wires it. Slice A (lane
//! R-E, reviewed by lane E): the host's platform reads moved here unchanged ([probe]); the host's
//! pressure monitor reads through [probe::read].

pub mod probe;

pub use probe::Reading;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_machine_reads() {
        let dir = tempfile::tempdir().unwrap();
        let r = probe::read(dir.path());
        if cfg!(any(target_os = "macos", target_os = "linux")) {
            assert!(r.load_per_core.is_some());
            assert!(r.cpu_utilization.is_some_and(|c| (0.0..=1.0).contains(&c)));
            assert!(
                r.memory_free_ratio()
                    .is_some_and(|m| (0.0..=1.0).contains(&m))
            );
            assert!(r.memory_total_bytes.is_some_and(|t| t > 0));
            assert!(r.memory_available_bytes <= r.memory_total_bytes);
            assert!(r.disk_available_bytes.is_some_and(|d| d > 0));
            assert!(r.disk_total_bytes >= r.disk_available_bytes);
        }
    }
}
