//! The forward's supervision while the link is attached: restarts with backoff after it ends, gives up after
//! [super::ChildLinkConfig::max_quick_failures] quick failures in a row, and stops it once the owner loses its place
//! in this machine's mesh or the host stops.

use std::sync::Arc;

use super::{ChildLinkConfig, LinkOwner, OwnerCheck, Shared, forward, set};

pub(super) struct Watch {
    pub state: Shared,
    pub config: ChildLinkConfig,
    pub spec: forward::ForwardSpec,
    pub owner: LinkOwner,
    pub check: Arc<dyn OwnerCheck>,
    pub closing: tokio::sync::watch::Receiver<bool>,
}

enum Ended {
    /// Asked to stop (detach or host shutdown).
    Stopped,
    /// The owner lost its place.
    Revoked,
    /// The forward ended, or did not start, by itself; how long it had run.
    Failed(std::time::Duration),
}

pub(super) async fn run(
    mut w: Watch,
    mut current: Option<forward::Forward>,
    mut stop: tokio::sync::watch::Receiver<bool>,
) {
    let mut quick_failures = 0u32;
    let mut up_since = tokio::time::Instant::now();
    let mut owner_tick = tokio::time::interval_at(
        tokio::time::Instant::now() + w.config.owner_check_every,
        w.config.owner_check_every,
    );
    loop {
        let ended = if *stop.borrow() || *w.closing.borrow() {
            Ended::Stopped
        } else if let Some(fwd) = current.as_mut() {
            tokio::select! {
                _ = stop.changed() => Ended::Stopped,
                () = fwd.wait() => Ended::Failed(up_since.elapsed()),
                _ = owner_tick.tick() => {
                    if w.check.still_owner(&w.owner) {
                        continue;
                    }
                    Ended::Revoked
                }
            }
        } else if !w.check.still_owner(&w.owner) {
            Ended::Revoked
        } else {
            let start = forward::start(&w.spec, &w.config, w.closing.clone());
            tokio::select! {
                _ = stop.changed() => Ended::Stopped,
                started = start => match started {
                    Ok(fwd) => {
                        let pid = fwd.pid;
                        current = Some(fwd);
                        up_since = tokio::time::Instant::now();
                        set(&w.state, |s| {
                            s.forward_running = true;
                            s.forward_pid = pid;
                        });
                        continue;
                    }
                    Err(()) => Ended::Failed(std::time::Duration::ZERO),
                }
            }
        };
        if let Some(fwd) = current.take() {
            fwd.stop(w.config.stop_grace).await;
        }
        set(&w.state, |s| {
            s.forward_running = false;
            s.forward_pid = None;
        });
        let ran = match ended {
            Ended::Stopped => return,
            Ended::Revoked => {
                set(&w.state, |s| s.failed = Some("owner_revoked"));
                return;
            }
            Ended::Failed(ran) => ran,
        };
        quick_failures = if ran >= w.config.healthy_after {
            1
        } else {
            quick_failures + 1
        };
        set(&w.state, |s| s.restarts = s.restarts.saturating_add(1));
        if quick_failures > w.config.max_quick_failures {
            set(&w.state, |s| s.failed = Some("forward_failed"));
            tracing::warn!(
                tunnel_port = w.spec.tunnel_port,
                "goat2-pen forward kept failing: not restarted again"
            );
            return;
        }
        let backoff = w
            .config
            .backoff_base
            .saturating_mul(1u32 << quick_failures.saturating_sub(1).min(16))
            .min(w.config.backoff_max);
        tokio::select! {
            _ = stop.changed() => return,
            _ = w.closing.changed() => return,
            () = tokio::time::sleep(backoff) => {}
        }
    }
}
