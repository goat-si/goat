//! Linux memory event hints. Registration is a snapshot: membership, limits and mounts are
//! rediscovered only when the watcher is restarted. Periodic sampling remains authoritative.
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    sync::Arc,
};
use tokio::{
    io::{Interest, unix::AsyncFd},
    sync::{Notify, watch},
    task::JoinSet,
};

const TRIGGERS: [&str; 2] = ["some 200000 2000000\n", "full 400000 2000000\n"];

#[derive(Clone, Copy)]
enum Kind {
    Psi,
    Events,
}

fn register(path: &Path, kind: Kind, trigger: Option<&str>) -> io::Result<AsyncFd<File>> {
    let mut file = OpenOptions::new()
        .read(true)
        .write(trigger.is_some())
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    if let Some(trigger) = trigger {
        file.write_all(trigger.as_bytes())?;
    }
    if matches!(kind, Kind::Events) {
        acknowledge(&mut file)?;
    }
    // SAFETY: File owns a stable descriptor for the lifetime of AsyncFd.
    Ok(unsafe { AsyncFd::register_with_interest(file, Interest::PRIORITY) }?)
}

fn acknowledge(file: &mut File) -> io::Result<()> {
    file.seek(SeekFrom::Start(0))?;
    let mut buf = [0; 4096];
    // One bounded read is sufficient to clear kernfs notification state.
    if file.read(&mut buf)? == 0 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "empty memory.events",
        ));
    }
    Ok(())
}

async fn monitor(mut fd: AsyncFd<File>, kind: Kind, notify: Arc<Notify>) {
    loop {
        let mut ready = match fd.ready_mut(Interest::PRIORITY).await {
            Ok(ready) => ready,
            Err(_) => break,
        };
        let state = ready.ready();
        if state.is_priority() {
            if matches!(kind, Kind::Events) && acknowledge(ready.get_inner_mut()).is_err() {
                break;
            }
            // PSI's poll operation consumes its event; memory.events is cleared by the read above.
            ready.clear_ready();
            notify.notify_one();
        } else {
            // A hangup or an error without an event cannot be acknowledged safely.
            break;
        }
    }
}

/// Watch system and current leaf and constrained cgroup PSI and cgroup memory events. Missing or
/// inaccessible sources are nonfatal. Dropping this future aborts all monitors and closes fds.
pub async fn watch(notify: Arc<Notify>, coverage: watch::Sender<crate::PressureEventCoverage>) {
    let mut tasks = JoinSet::new();
    let mut failures = 0usize;
    let mut add =
        |path: &Path, kind: Kind, trigger: Option<&str>| match register(path, kind, trigger) {
            Ok(fd) => {
                tasks.spawn(monitor(fd, kind, notify.clone()));
            }
            Err(_) => failures += 1,
        };
    for trigger in TRIGGERS {
        add(Path::new("/proc/pressure/memory"), Kind::Psi, Some(trigger));
    }
    for dir in goat2_fleet::memory::current_cgroup_pressure_dirs() {
        for trigger in TRIGGERS {
            add(&dir.join("memory.pressure"), Kind::Psi, Some(trigger));
        }
        add(&dir.join("memory.events"), Kind::Events, None);
    }
    if failures > 0 {
        tracing::debug!(failures, "some Linux memory event sources unavailable");
    }
    // Linux samples sysfs power at each maintenance tick; no native power event is required.
    coverage.send_replace(crate::PressureEventCoverage {
        essential: failures == 0,
        power: true,
    });
    watch_tasks(tasks, notify, coverage).await;
}

async fn watch_tasks(
    mut tasks: JoinSet<()>,
    notify: Arc<Notify>,
    coverage: watch::Sender<crate::PressureEventCoverage>,
) {
    while tasks.join_next().await.is_some() {
        tracing::debug!("Linux memory event source stopped");
        coverage.send_replace(crate::PressureEventCoverage::default());
        notify.notify_one();
    }
    std::future::pending::<()>().await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        os::fd::{AsRawFd, OwnedFd},
        os::unix::net::UnixStream,
        time::Duration,
    };

    #[tokio::test]
    async fn exceptional_event_notifies_and_drop_closes_descriptor() {
        let (watched, peer) = UnixStream::pair().unwrap();
        watched.set_nonblocking(true).unwrap();
        let owned: OwnedFd = watched.into();
        // SAFETY: File owns a stable descriptor for the lifetime of AsyncFd.
        let fd = unsafe { AsyncFd::register_with_interest(File::from(owned), Interest::PRIORITY) }
            .unwrap();
        let notify = Arc::new(Notify::new());
        let mut tasks = JoinSet::new();
        tasks.spawn(monitor(fd, Kind::Psi, notify.clone()));
        // SAFETY: peer is a live socket and the one-byte buffer is valid.
        assert_eq!(
            unsafe { libc::send(peer.as_raw_fd(), b"x".as_ptr().cast(), 1, libc::MSG_OOB) },
            1
        );
        tokio::time::timeout(Duration::from_secs(2), notify.notified())
            .await
            .unwrap();
        drop(tasks);
        tokio::task::yield_now().await;
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut byte = [0];
        match (&peer).read(&mut byte) {
            Ok(0) => {}
            Err(error) if error.kind() == io::ErrorKind::ConnectionReset => {}
            result => panic!("expected closed peer, got {result:?}"),
        }
    }

    #[tokio::test]
    async fn unavailable_sources_are_nonfatal_and_regular_files_can_be_acknowledged() {
        assert!(
            register(
                Path::new("/nonexistent/goat-pressure-test"),
                Kind::Psi,
                Some("some 200000 2000000\n")
            )
            .is_err()
        );
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(b"high 1\noom 0\n").unwrap();
        acknowledge(&mut file).unwrap();
        assert!(file.stream_position().unwrap() > 0);
        acknowledge(&mut file).unwrap();
        assert!(file.stream_position().unwrap() > 0);
    }

    #[tokio::test]
    async fn lost_registration_disables_coverage_and_wakes_sampler() {
        let notify = Arc::new(Notify::new());
        let (tx, mut rx) = watch::channel(crate::PressureEventCoverage {
            essential: true,
            power: true,
        });
        let (end, wait) = tokio::sync::oneshot::channel::<()>();
        let mut tasks = JoinSet::new();
        tasks.spawn(async move {
            let _ = wait.await;
        });
        let watcher = tokio::spawn(watch_tasks(tasks, notify.clone(), tx));
        end.send(()).unwrap();
        rx.changed().await.unwrap();
        assert!(!rx.borrow().essential);
        tokio::time::timeout(Duration::from_secs(2), notify.notified())
            .await
            .unwrap();
        watcher.abort();
    }

    #[test]
    fn trigger_bytes_include_kernel_required_terminator() {
        assert_eq!(TRIGGERS, ["some 200000 2000000\n", "full 400000 2000000\n"]);
    }

    #[tokio::test]
    async fn native_registration_and_teardown_smoke() {
        let notify = Arc::new(Notify::new());
        let (coverage, _) = watch::channel(crate::PressureEventCoverage::default());
        let task = tokio::spawn(watch(notify, coverage));
        tokio::task::yield_now().await;
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
    }
}
