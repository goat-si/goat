//! The entitlement keys' reload signal (`relaycmd_sighup_unix.go`, `relaycmd_sighup_other.go`): SIGHUP on unix;
//! nothing elsewhere, where the file is still reloaded when it changes.

use std::future::Future;

/// `watchReloadSignal`: calls `on_reload` on every SIGHUP until `stop` completes. Off unix it only waits for
/// `stop`. The handler is installed before this returns its future's first poll, as Go's `signal.Notify`.
pub async fn watch_reload_signal(stop: impl Future<Output = ()>, mut on_reload: impl FnMut()) {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let Ok(mut hup) = signal(SignalKind::hangup()) else {
            stop.await;
            return;
        };
        tokio::pin!(stop);
        loop {
            tokio::select! {
                () = &mut stop => return,
                got = hup.recv() => match got {
                    Some(()) => on_reload(),
                    None => {
                        (&mut stop).await;
                        return;
                    }
                },
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = &mut on_reload;
        stop.await;
    }
}
