//! Shared pieces of the Cycle 08 harness: the scratch folder full runs use, result lines and
//! nearest-rank percentiles.

use std::path::{Path, PathBuf};

/// A scratch folder under ~/.cache/goat2/scratch/c08/<name>: emptied when opened, removed when
/// dropped (also when a test panics). Without a home folder it falls back to a temp dir.
pub struct Scratch {
    dir: tempfile::TempDir,
}

impl Scratch {
    pub fn open(name: &str) -> Self {
        let root = std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|home| home.join(".cache/goat2/scratch/c08"))
            .unwrap_or_else(std::env::temp_dir);
        let stale = root.join(name);
        if stale.exists() {
            std::fs::remove_dir_all(&stale).unwrap();
        }
        std::fs::create_dir_all(&root).unwrap();
        let dir = tempfile::Builder::new()
            .prefix(&format!("{name}-"))
            .tempdir_in(&root)
            .unwrap();
        Self { dir }
    }

    pub fn path(&self) -> &Path {
        self.dir.path()
    }
}

/// One machine-readable result line.
pub fn result(scenario: &str, metric: &str, value: f64, unit: &str, slo: &str, pass: bool) {
    println!(
        "C08RESULT {}",
        serde_json::json!({"scenario": scenario, "metric": metric, "value": value, "unit": unit, "slo": slo, "pass": pass})
    );
}

/// Nearest-rank percentile (`p` in 0..=100) of unsorted samples: the ceil(p/100 * N)-th smallest.
pub fn percentile(samples: &[f64], p: f64) -> f64 {
    assert!(!samples.is_empty(), "no samples");
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    let rank = ((p / 100.0) * sorted.len() as f64).ceil().max(1.0) as usize;
    sorted[rank.min(sorted.len()) - 1]
}

/// Milliseconds of a duration.
pub fn ms(d: std::time::Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// The process's resident set (Linux VmRSS), in MiB.
#[cfg(target_os = "linux")]
pub fn rss_mib() -> f64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let kib: f64 = status
        .lines()
        .find_map(|line| {
            line.strip_prefix("VmRSS:")
                .map(|rest| rest.split_whitespace().next().unwrap().parse().unwrap())
        })
        .expect("VmRSS missing");
    kib / 1024.0
}

/// An env override for a full run's size (e.g. C08_B_SECS).
pub fn env_u64(name: &str, default: u64) -> u64 {
    match std::env::var(name) {
        Ok(value) => value.parse().unwrap_or_else(|_| panic!("invalid {name}")),
        Err(_) => default,
    }
}
