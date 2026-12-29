//! Unix reloads keys on SIGHUP. File changes work everywhere (`relaycmd_sighup_unix.go`,
//! `relaycmd_sighup_other.go`).

use std::future::Future;

/// Install before the first poll returns and handle SIGHUP until `stop`. Off Unix only await `stop`.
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
