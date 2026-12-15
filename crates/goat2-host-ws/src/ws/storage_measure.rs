//! Bounded, local-only measurement of the host's own data directory.
use std::path::PathBuf;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::{
    sync::OnceLock,
    time::{Duration, Instant},
};

use goat2_contracts::{StorageMeasurement, StorageMeasurementStatus};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use goat2_host_diagnostics::storage_measure::{Measurement, ScanLimits, ScanStatus, scan};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use tokio::sync::Semaphore;

#[cfg(any(target_os = "linux", target_os = "macos"))]
// A real data folder holds about 270,000 files before cold storage packs its tool output; the time
// limit below still bounds a scan of a larger one.
const MAX_ENTRIES: usize = 1_000_000;
#[cfg(any(target_os = "linux", target_os = "macos"))]
const MAX_DEPTH: usize = 24;
#[cfg(any(target_os = "linux", target_os = "macos"))]
const MAX_ROWS: usize = 2_000;
// The scanner admits ASCII thread IDs up to 128 bytes; this bounds the JSON result as well.
#[cfg(any(target_os = "linux", target_os = "macos"))]
const MAX_RESULT_BYTES: usize = 512 * 1024;
#[cfg(any(target_os = "linux", target_os = "macos"))]
const MAX_DURATION: Duration = Duration::from_secs(5);
#[cfg(any(target_os = "linux", target_os = "macos"))]
static SCANS: OnceLock<Semaphore> = OnceLock::new();

pub(super) async fn measure(
    dir: Option<PathBuf>,
) -> Result<StorageMeasurement, crate::api::CommandError> {
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = dir;
        Ok(StorageMeasurement {
            status: StorageMeasurementStatus::Unsupported,
            categories: Default::default(),
            threads: Default::default(),
            total_bytes: None,
            recoverable_bytes: None,
        })
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    measure_supported(dir).await
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn measure_supported(
    dir: Option<PathBuf>,
) -> Result<StorageMeasurement, crate::api::CommandError> {
    let err = |message| crate::api::command_error(crate::api::Reason::NotAvailable, message);
    let dir = dir.ok_or_else(|| err("storage measurement is unavailable"))?;
    let deadline = Instant::now() + MAX_DURATION;
    run_blocking(
        SCANS.get_or_init(|| Semaphore::new(1)),
        deadline,
        move || {
            let root = {
                use std::os::unix::fs::OpenOptionsExt;
                std::fs::OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
                    .open(dir)
                    .map_err(|_| "cannot open storage root")?
            };
            let scan = scan(
                &root,
                ScanLimits {
                    max_entries: MAX_ENTRIES,
                    max_depth: MAX_DEPTH,
                    deadline,
                },
            );
            Ok(to_wire(scan))
        },
    )
    .await
    .map_err(err)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn run_blocking<T: Send + 'static>(
    scans: &'static Semaphore,
    deadline: Instant,
    work: impl FnOnce() -> Result<T, &'static str> + Send + 'static,
) -> Result<T, &'static str> {
    let permit = scans
        .try_acquire()
        .map_err(|_| "storage measurement is already running")?;
    let task = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work()
    });
    tokio::time::timeout_at(tokio::time::Instant::from_std(deadline), task)
        .await
        .map_err(|_| "storage measurement timed out; scan remains busy until its filesystem operation returns")?
        .map_err(|_| "storage measurement failed")?
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn to_wire(scan: Measurement) -> StorageMeasurement {
    const MAX_SAFE: u64 = 9_007_199_254_740_991;
    let total = scan.total_bytes();
    let mut status = match scan.status {
        ScanStatus::Complete => StorageMeasurementStatus::Complete,
        ScanStatus::Partial => StorageMeasurementStatus::Partial,
        ScanStatus::Unsupported => StorageMeasurementStatus::Unsupported,
    };
    let categories = scan
        .categories
        .into_iter()
        .filter_map(|(key, value)| {
            if value > MAX_SAFE {
                status = StorageMeasurementStatus::Partial;
                None
            } else {
                Some((key.as_str().to_owned(), value))
            }
        })
        .collect();
    let mut threads = std::collections::BTreeMap::new();
    let mut bytes = 4096usize;
    for (id, size) in scan.threads {
        let Some(id) = id.to_str() else {
            status = StorageMeasurementStatus::Partial;
            continue;
        };
        if size > MAX_SAFE {
            status = StorageMeasurementStatus::Partial;
            continue;
        }
        let cost = id.len().saturating_mul(6).saturating_add(32);
        if threads.len() >= MAX_ROWS || bytes.saturating_add(cost) > MAX_RESULT_BYTES {
            status = StorageMeasurementStatus::Partial;
            break;
        }
        bytes += cost;
        threads.insert(id.to_owned(), size);
    }
    let total_bytes = if total > MAX_SAFE {
        status = StorageMeasurementStatus::Partial;
        None
    } else if matches!(status, StorageMeasurementStatus::Unsupported) {
        None
    } else {
        Some(total)
    };
    let recoverable_bytes = scan.recoverable_bytes.filter(|&v| v <= MAX_SAFE);
    if scan.recoverable_bytes.is_some() && recoverable_bytes.is_none() {
        status = StorageMeasurementStatus::Partial;
    }
    StorageMeasurement {
        status,
        categories,
        threads,
        total_bytes,
        recoverable_bytes,
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[tokio::test]
    async fn timeout_keeps_permit_until_blocking_work_exits() {
        let scans: &'static Semaphore = Box::leak(Box::new(Semaphore::new(1)));
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(run_blocking(
            scans,
            Instant::now() + Duration::from_millis(200),
            move || {
                let _ = started_tx.send(());
                release_rx.recv().unwrap();
                let _ = done_tx.send(());
                Ok(())
            },
        ));
        started_rx.await.unwrap();
        assert!(task.await.unwrap().is_err());
        assert!(
            run_blocking(scans, Instant::now() + Duration::from_secs(1), || Ok(()))
                .await
                .is_err()
        );
        release_tx.send(()).unwrap();
        done_rx.await.unwrap();
        // The completion signal is sent immediately before the permit is dropped.
        let permit = tokio::time::timeout(Duration::from_secs(1), scans.acquire())
            .await
            .unwrap()
            .unwrap();
        drop(permit);
        assert!(
            run_blocking(scans, Instant::now() + Duration::from_secs(1), || Ok(()))
                .await
                .is_ok()
        );
    }

    #[test]
    fn unsafe_numbers_are_unknown_and_rows_are_bounded() {
        use goat2_host_diagnostics::storage_measure::{Category, Measurement};
        let limit = 9_007_199_254_740_991;
        let mut categories = std::collections::BTreeMap::new();
        categories.insert(Category::Logs, limit);
        categories.insert(Category::Assets, 1);
        let mut threads = std::collections::BTreeMap::new();
        for i in 0..=MAX_ROWS {
            threads.insert(format!("thread-{i:04}").into(), 1);
        }
        threads.insert("unsafe".into(), limit + 1);
        let make = || Measurement {
            status: ScanStatus::Complete,
            categories: categories.clone(),
            threads: threads.clone(),
            visited_entries: 0,
            recoverable_bytes: None,
        };
        let first = to_wire(make());
        let second = to_wire(make());
        assert_eq!(first, second);
        assert_eq!(first.status, StorageMeasurementStatus::Partial);
        assert_eq!(first.total_bytes, None);
        assert_eq!(first.categories["logs"], limit);
        assert_eq!(first.threads.len(), MAX_ROWS);
        assert!(!first.threads.contains_key("unsafe"));
        categories.insert(Category::Logs, limit + 1);
        let result = to_wire(Measurement {
            status: ScanStatus::Complete,
            categories,
            threads: [("unsafe".into(), limit + 1), ("safe".into(), limit)].into(),
            visited_entries: 0,
            recoverable_bytes: Some(limit + 1),
        });
        assert!(!result.categories.contains_key("logs"));
        assert!(!result.threads.contains_key("unsafe"));
        assert_eq!(result.threads["safe"], limit);
        assert_eq!(result.total_bytes, None);
        assert_eq!(result.recoverable_bytes, None);
    }

    #[tokio::test]
    async fn refuses_symlink_root() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target");
        std::fs::create_dir(&target).unwrap();
        let link = dir.path().join("link");
        symlink(&target, &link).unwrap();
        assert!(measure(Some(link)).await.is_err());
    }
}
