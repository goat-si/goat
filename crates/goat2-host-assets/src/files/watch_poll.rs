//! Bounded non-recursive polling backend and `EMFILE`/`ENOSPC` watch-limit detection used by
//! [`super::watch::WatchHub`] when native OS watchers cannot allocate instances or watches.

use std::io;
use std::path::Path;

use super::watch::{BackendFactory, RawEvent, Sink, WatchBackend, classify};

/// Polling interval used when OS watch resources (`EMFILE`/`ENOSPC`) are exhausted and the hub
/// degrades to bounded non-recursive polling.
pub const DEGRADED_POLL_INTERVAL: std::time::Duration = if cfg!(any(test, feature = "test-support"))
{
    std::time::Duration::from_millis(100)
} else {
    std::time::Duration::from_secs(2)
};

/// Converts a `notify::Error` into an `io::Error` while preserving OS errno values (`EMFILE`,
/// `ENOSPC`) needed to detect inotify/watch exhaustion.
pub(super) fn notify_err_to_io(err: notify::Error) -> io::Error {
    match err.kind {
        notify::ErrorKind::Io(io_err) => io_err,
        notify::ErrorKind::MaxFilesWatch => {
            #[cfg(unix)]
            {
                io::Error::from_raw_os_error(libc::ENOSPC)
            }
            #[cfg(not(unix))]
            {
                io::Error::other(err)
            }
        }
        _ => io::Error::other(err),
    }
}

/// True when `err` indicates OS watcher instance/watch exhaustion (`EMFILE` / `ENOSPC`).
pub fn is_watch_limit_error(err: &io::Error) -> bool {
    #[cfg(unix)]
    if matches!(err.raw_os_error(), Some(libc::EMFILE | libc::ENOSPC)) {
        return true;
    }
    let msg = err.to_string().to_ascii_lowercase();
    msg.contains("max files watch")
        || msg.contains("too many open files")
        || msg.contains("no space left on device")
        || msg.contains("inotify")
}

/// Bounded non-recursive polling backend used when OS native watches fail with `EMFILE`/`ENOSPC`.
pub struct PollBackend(notify::PollWatcher);

impl PollBackend {
    pub fn factory() -> BackendFactory {
        Self::factory_with_interval(DEGRADED_POLL_INTERVAL)
    }

    pub fn factory_with_interval(interval: std::time::Duration) -> BackendFactory {
        Box::new(move |sink: Sink| {
            let config = notify::Config::default()
                .with_poll_interval(interval)
                .with_compare_contents(false)
                .with_follow_symlinks(false);
            let watcher = notify::PollWatcher::new(
                move |res: notify::Result<notify::Event>| {
                    if let Ok(event) = res {
                        let raw = classify_poll_event(event);
                        if matches!(&raw, RawEvent::Paths { paths, .. } if paths.is_empty()) {
                            return;
                        }
                        sink(raw);
                    } else {
                        sink(RawEvent::Overflow);
                    }
                },
                config,
            )
            .map_err(notify_err_to_io)?;
            Ok(Box::new(PollBackend(watcher)) as Box<dyn WatchBackend>)
        })
    }
}

/// With `compare_contents(false)`, `notify::PollWatcher` reports file edits as
/// `Modify(Metadata(WriteTime))`. Promote `WriteTime` to `PathChange::Content` so open viewers
/// and git status colours observe edits/appends under degraded polling.
fn classify_poll_event(event: notify::Event) -> RawEvent {
    let is_write_time = matches!(
        event.kind,
        notify::EventKind::Modify(notify::event::ModifyKind::Metadata(
            notify::event::MetadataKind::WriteTime
        ))
    );
    match classify(event) {
        RawEvent::Paths { paths, .. } if is_write_time => RawEvent::Paths {
            paths,
            kind: super::watch::PathChange::Content,
        },
        other => other,
    }
}

impl WatchBackend for PollBackend {
    fn watch(&mut self, dir: &Path) -> io::Result<()> {
        use notify::Watcher;
        if std::fs::canonicalize(dir)?.as_path() != dir {
            return Err(io::Error::other(
                "the folder moved or is no longer canonical",
            ));
        }
        self.0
            .watch(dir, notify::RecursiveMode::NonRecursive)
            .map_err(notify_err_to_io)
    }

    fn unwatch(&mut self, dir: &Path) -> io::Result<()> {
        use notify::Watcher;
        self.0.unwatch(dir).map_err(notify_err_to_io)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use super::*;
    use crate::files::watch::{Change, WatchHub};

    #[cfg(unix)]
    fn emfile() -> io::Error {
        io::Error::from_raw_os_error(libc::EMFILE)
    }
    #[cfg(not(unix))]
    fn emfile() -> io::Error {
        io::Error::other("too many open files")
    }
    #[cfg(unix)]
    fn enospc() -> io::Error {
        io::Error::from_raw_os_error(libc::ENOSPC)
    }
    #[cfg(not(unix))]
    fn enospc() -> io::Error {
        io::Error::other("no space left on device")
    }

    struct FailSecond(Arc<AtomicUsize>);
    impl WatchBackend for FailSecond {
        fn watch(&mut self, _: &Path) -> io::Result<()> {
            if self.0.fetch_add(1, Ordering::SeqCst) >= 1 {
                return Err(enospc());
            }
            Ok(())
        }
        fn unwatch(&mut self, _: &Path) -> io::Result<()> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn emfile_and_enospc_degrade_to_polling_and_non_limit_errors_stay_failed() {
        assert!(is_watch_limit_error(&emfile()) && is_watch_limit_error(&enospc()));
        assert!(!is_watch_limit_error(&io::Error::other("other")));
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let (a, b) = (root.join("a"), root.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();

        let poll = || PollBackend::factory_with_interval(Duration::from_millis(50));
        let hub = WatchHub::new_with_fallback(Box::new(|_| Err(emfile())), poll());
        let (mut sub, mut rx) = hub.subscribe();
        let (added, failed) = sub.set(HashMap::from([(String::new(), root.clone())]));
        assert!(added == [String::new()] && failed.is_empty());
        assert!(hub.is_degraded_polling() && hub.watch_count() == 1);
        let file = root.join("hello.txt");
        std::fs::write(&file, "hi").unwrap();
        let ev = tokio::time::timeout(Duration::from_secs(3), async {
            while let Some(c) = rx.recv().await {
                if matches!(&c, Change::Dirs(d) if d.contains(&String::new())) {
                    return c;
                }
            }
            panic!("watch channel closed")
        })
        .await
        .expect("degraded polling should emit Change::Dirs on create");
        assert_eq!(ev, Change::Dirs(vec![String::new()]));
        assert!(matches!(
            classify_poll_event(notify::Event {
                kind: notify::EventKind::Modify(notify::event::ModifyKind::Metadata(
                    notify::event::MetadataKind::WriteTime,
                )),
                paths: vec![file],
                attrs: Default::default(),
            }),
            RawEvent::Paths {
                kind: crate::files::watch::PathChange::Content,
                ..
            }
        ));
        drop(sub);
        assert!(hub.watch_count() == 0 && !hub.is_degraded_polling());

        let calls = Arc::new(AtomicUsize::new(0));
        let hub2 = WatchHub::new_with_fallback(
            Box::new(move |_| Ok(Box::new(FailSecond(calls.clone())) as Box<dyn WatchBackend>)),
            poll(),
        );
        let (mut sub2, _rx2) = hub2.subscribe();
        assert_eq!(sub2.set(HashMap::from([("a".into(), a.clone())])).0, ["a"]);
        let (added2, failed2) = sub2.set(HashMap::from([("a".into(), a), ("b".into(), b)]));
        assert!(added2 == ["b"] && failed2.is_empty());
        assert!(hub2.is_degraded_polling() && hub2.watch_count() == 2);

        let hub3 =
            WatchHub::new_with_fallback(Box::new(|_| Err(io::Error::other("other"))), poll());
        let (mut sub3, _rx3) = hub3.subscribe();
        assert_eq!(sub3.set(HashMap::from([(String::new(), root)])).1, [""]);
        assert!(!hub3.is_degraded_polling());
    }
}
