//! Bounded, local-only measurement of the host's own data directory.
use std::{
    path::PathBuf,
    sync::OnceLock,
    time::{Duration, Instant},
};

use goat2_contracts::{StorageMeasurement, StorageMeasurementStatus};
use goat2_host_diagnostics::storage_measure::{ScanLimits, ScanStatus, scan};
use tokio::sync::Semaphore;

const MAX_ENTRIES: usize = 100_000;
const MAX_DEPTH: usize = 24;
const MAX_ROWS: usize = 2_000;
// The scanner admits ASCII thread IDs up to 128 bytes; this bounds the JSON result as well.
const MAX_RESULT_BYTES: usize = 512 * 1024;
const MAX_DURATION: Duration = Duration::from_secs(5);
static SCANS: OnceLock<Semaphore> = OnceLock::new();

pub(super) async fn measure(
    dir: Option<PathBuf>,
) -> Result<StorageMeasurement, crate::api::CommandError> {
    #[cfg(not(any(target_os = "linux", target_vendor = "apple")))]
    {
        let _ = dir;
        return Ok(StorageMeasurement {
            status: StorageMeasurementStatus::Unsupported,
            categories: Default::default(),
            threads: Default::default(),
            total_bytes: None,
            recoverable_bytes: None,
        });
    }
    #[cfg(any(target_os = "linux", target_vendor = "apple"))]
    measure_supported(dir).await
}

#[cfg(any(target_os = "linux", target_vendor = "apple"))]
async fn measure_supported(
    dir: Option<PathBuf>,
) -> Result<StorageMeasurement, crate::api::CommandError> {
    let err = |message| crate::api::command_error(crate::api::Reason::NotAvailable, message);
    let dir = dir.ok_or_else(|| err("storage measurement is unavailable"))?;
    let permit = SCANS
        .get_or_init(|| Semaphore::new(1))
        .try_acquire()
        .map_err(|_| err("storage measurement is already running"))?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        #[cfg(any(target_os = "linux", target_vendor = "apple"))]
        let root = {
            use std::os::unix::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open(dir)
                .map_err(|_| err("cannot open storage root"))?
        };
        let scan = scan(
            &root,
            ScanLimits {
                max_entries: MAX_ENTRIES,
                max_depth: MAX_DEPTH,
                deadline: Instant::now() + MAX_DURATION,
            },
        );
        let total = scan.total_bytes();
        let mut status = match scan.status {
            ScanStatus::Complete => StorageMeasurementStatus::Complete,
            ScanStatus::Partial => StorageMeasurementStatus::Partial,
            ScanStatus::Unsupported => StorageMeasurementStatus::Unsupported,
        };
        let categories = scan
            .categories
            .into_iter()
            .map(|(k, v)| (k.as_str().to_owned(), v))
            .collect();
        let mut threads = std::collections::BTreeMap::new();
        let mut bytes = 4096usize; // reserve for categories and the enclosing frame
        for (id, size) in scan.threads {
            let Some(id) = id.to_str() else {
                status = StorageMeasurementStatus::Partial;
                continue;
            };
            // Worst case JSON escaping plus a u64 and punctuation.
            let cost = id.len().saturating_mul(6).saturating_add(32);
            if threads.len() >= MAX_ROWS || bytes.saturating_add(cost) > MAX_RESULT_BYTES {
                status = StorageMeasurementStatus::Partial;
                break;
            }
            bytes += cost;
            threads.insert(id.to_owned(), size);
        }
        let total_bytes = if matches!(status, StorageMeasurementStatus::Unsupported) {
            None
        } else {
            Some(total)
        };
        Ok(StorageMeasurement {
            status,
            categories,
            threads,
            total_bytes,
            recoverable_bytes: scan.recoverable_bytes,
        })
    })
    .await
    .map_err(|_| err("storage measurement failed"))?
}

#[cfg(all(test, any(target_os = "linux", target_vendor = "apple")))]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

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
