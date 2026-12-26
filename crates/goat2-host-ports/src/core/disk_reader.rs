use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{Semaphore, watch};

pub type DiskReader = Arc<dyn Fn(&Path) -> Option<(u64, u64)> + Send + Sync>;
type VolumeReader =
    Arc<dyn Fn(&Path) -> Option<(goat2_fleet::probe::DiskVolumeKey, u64, u64)> + Send + Sync>;
type ResultValue = Option<(goat2_fleet::probe::DiskVolumeKey, u64, u64)>;
type PendingReads = HashMap<PathBuf, (u64, watch::Receiver<Option<ResultValue>>)>;
const MAX_READS: usize = 4;
const DEADLINE: Duration = Duration::from_secs(10);

#[derive(Clone)]
pub struct DiskService {
    reader: VolumeReader,
    slots: Arc<Semaphore>,
    deadline: Duration,
    sequence: Arc<std::sync::atomic::AtomicU64>,
    pending: Arc<Mutex<PendingReads>>,
}

impl DiskService {
    pub fn new(reader: Option<DiskReader>) -> Self {
        let reader: VolumeReader = match reader {
            Some(read) => Arc::new(move |path| {
                read(path).map(|(free, total)| {
                    (
                        goat2_fleet::probe::DiskVolumeKey::Path(path.to_owned()),
                        free,
                        total,
                    )
                })
            }),
            None => Arc::new(goat2_fleet::probe::read_disk_volume),
        };
        Self {
            reader,
            deadline: DEADLINE,
            sequence: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            slots: Arc::new(Semaphore::new(MAX_READS)),
            pending: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub async fn read(&self, path: &Path) -> (u64, ResultValue) {
        let (sequence, mut receiver) = {
            let mut pending = self.pending.lock().expect("disk pending");
            if let Some((sequence, receiver)) = pending.get(path) {
                (*sequence, receiver.clone())
            } else {
                let sequence = self
                    .sequence
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                    + 1;
                let Ok(permit) = self.slots.clone().try_acquire_owned() else {
                    return (sequence, None);
                };
                let (tx, rx) = watch::channel(None);
                pending.insert(path.to_owned(), (sequence, rx.clone()));
                let pending = self.pending.clone();
                let path = path.to_owned();
                let reader = self.reader.clone();
                let deadline = self.deadline;
                tokio::spawn(async move {
                    let started = tokio::time::Instant::now();
                    let result = tokio::task::spawn_blocking(move || {
                        let _permit = permit;
                        reader(&path)
                    });
                    // Keep the entry occupied until the blocking operation actually completes.
                    // The shared result's deadline starts with the operation, not each waiter.
                    let result = result.await.ok().flatten();
                    let result = if started.elapsed() <= deadline {
                        result
                    } else {
                        None
                    };
                    pending
                        .lock()
                        .expect("disk pending")
                        .retain(|_, (_, r)| !r.same_channel(&tx.subscribe()));
                    let _ = tx.send(Some(result));
                });
                (sequence, rx)
            }
        };
        let value = tokio::time::timeout(self.deadline, async {
            loop {
                if let Some(value) = receiver.borrow_and_update().clone() {
                    return value;
                }
                if receiver.changed().await.is_err() {
                    return None;
                }
            }
        })
        .await
        .unwrap_or(None);
        (sequence, value)
    }
}

/// How a volume (free, total) ranks for the pressure monitor: its level, then how full it is.
pub fn disk_rank(
    value: (u64, u64),
    settings: &goat2_host_kit::pressure::Settings,
) -> (goat2_host_kit::pressure::Level, u64) {
    let sample = goat2_host_kit::pressure::Sample {
        disk_available_bytes: Some(value.0),
        disk_total_bytes: Some(value.1),
        ..Default::default()
    };
    (
        goat2_host_kit::pressure::classify(&sample, settings, 1.0).0,
        u64::MAX
            - ((value.0 as u128 * u64::MAX as u128 / value.1 as u128).min(u64::MAX as u128) as u64),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn simultaneous_reads_share_one_job() {
        let count = Arc::new(AtomicUsize::new(0));
        let calls = count.clone();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let started = Mutex::new(Some(started_tx));
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let release = Mutex::new(release_rx);
        let service = DiskService::new(Some(Arc::new(move |_| {
            calls.fetch_add(1, Ordering::SeqCst);
            if let Some(tx) = started.lock().unwrap().take() {
                let _ = tx.send(());
            }
            release.lock().unwrap().recv().unwrap();
            Some((42, 100))
        })));
        let first = {
            let service = service.clone();
            tokio::spawn(async move { service.read(Path::new("/volume")).await })
        };
        started_rx.await.unwrap();
        let second = service.read(Path::new("/volume"));
        tokio::pin!(second);
        let polled = std::future::poll_fn(|cx| {
            std::task::Poll::Ready(std::future::Future::poll(second.as_mut(), cx))
        })
        .await;
        assert!(matches!(polled, std::task::Poll::Pending));
        release_tx.send(()).unwrap();
        assert_eq!(
            first.await.unwrap().1,
            Some((
                goat2_fleet::probe::DiskVolumeKey::Path(PathBuf::from("/volume")),
                42,
                100
            ))
        );
        assert_eq!(
            second.await.1,
            Some((
                goat2_fleet::probe::DiskVolumeKey::Path(PathBuf::from("/volume")),
                42,
                100
            ))
        );
        assert_eq!(count.load(Ordering::SeqCst), 1);
    }
    #[tokio::test]
    async fn timed_out_job_keeps_its_path_until_it_really_finishes() {
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        let ready = Mutex::new(Some(ready_tx));
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let release = Mutex::new(release_rx);
        let mut service = DiskService::new(Some(Arc::new(move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
            if let Some(tx) = ready.lock().unwrap().take() {
                let _ = tx.send(());
            }
            release.lock().unwrap().recv().unwrap();
            Some((2, 10))
        })));
        service.deadline = Duration::from_millis(40);
        let first = {
            let s = service.clone();
            tokio::spawn(async move { s.read(Path::new("/hung")).await })
        };
        ready_rx.await.unwrap();
        assert_eq!(first.await.unwrap().1, None);
        assert_eq!(service.read(Path::new("/hung")).await.1, None);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        release_tx.send(()).unwrap();
    }
}
