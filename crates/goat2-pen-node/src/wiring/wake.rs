//! Wake wiring: follows [`crate::links::Links::wakes`] so waking from sleep resets offline memory, forgets relay
//! winners and direct dial memory, and kicks direct address re-signing (matching Go `pen/internal/daemon/wake.go:31-43`;
//! uplink redials live in `links/wake.rs` and entitlement refresh pokes in `account/local/entitlement.rs`).

use std::sync::Arc;

use tokio::sync::watch;

use super::Shared;
use crate::runtime::Core;
use crate::runtime::bus::StopSignal;

/// Runs the cross-lane wake actions for every wake event emitted by the links lane until `stop`.
pub(super) async fn wake_loop(
    shared: Arc<Shared>,
    core: Arc<Core>,
    mut stop: StopSignal,
    mut wakes: watch::Receiver<u64>,
) {
    loop {
        tokio::select! {
            biased;
            _ = stop.stopped() => break,
            r = wakes.changed() => {
                if r.is_err() {
                    break;
                }
                on_wake(&shared, &core, &mut stop).await;
            }
        }
    }
}

/// Executes the node-wide wake resets and direct-address check for one wake event.
async fn on_wake(shared: &Shared, core: &Arc<Core>, stop: &mut StopSignal) {
    shared.sessions.offline_memory().reset();
    shared.sessions.winners().forget_all();
    shared.sessions.dial_memory().forget_all();
    let _op = tokio::select! {
        biased;
        _ = stop.stopped() => return,
        g = shared.direct.op.lock() => g,
    };
    let (run, stopping, _) = shared.direct.run_state();
    if let Some(run) = run
        && !stopping
    {
        shared.direct.kick_addrs(core, &run);
    }
}
