//! Discovery: the direct listener on and off (`direct.set`), LAN addresses and the LAN advice, tailnet serve,
//! mDNS candidates over `goat2-pen-discovery`, and the signed `addrs` record and answer.
//!
//! Ports: `pen/internal/daemon/direct.go`, `addrs.go`, `directaddrs.go`, `lanaddrs.go`, `lanadvice.go`,
//! `serve.go`, `mdns.go`, `hidewindow_unix.go`, `hidewindow_windows.go`.
//!
//! [`DiscoveryLane`] attaches through P2-A's [`Lane`] / [`Install`]: the direct driver (started before the control
//! socket serves, stopped at shutdown and in the D7a fail-closed state), op `direct.set` (verified connections only),
//! the `direct.set/1` and `direct.mode/1` features (`direct.serve/1` on Windows), and one task that checks the addrs
//! record (at the start, every hour, after a mesh change), runs the LAN advice and, when the daemon stops, waits for
//! every listener and the work the stop left. Every listener registers with [`Core::admit`], so the fail-closed
//! state, a revoke of this node (its `leave`) and the shutdown end it at once; no network wait holds a view lock.
//! Sessions the listeners answer go to the lane's accept queue ([`DiscoveryLane::accept_queue`]), which the sessions
//! lane (P2-D) drains.
//!
//! Owner: lane P2-F (discovery). Devlog: `docs/design/devlog/2026-12-18-pen-host-rust-migration-p2-f-discovery.md`.
//!
//! [`Lane`]: crate::runtime::Lane
//! [`Install`]: crate::runtime::Install
//! [`Core::admit`]: crate::runtime::Core::admit

mod addrs;
mod advice;
mod direct;
pub mod ifaces;
mod lan;
mod listener;
mod mdns;
mod modes;
mod options;
pub mod rules;
mod serve;

use std::sync::Arc;

use goat2_pen_net::uplink::AcceptQueue;
use goat2_pen_proto::control::error_line;
use goat2_pen_proto::control::goencode::json_line;
use tokio::sync::broadcast::error::RecvError;

pub use self::addrs::{ADDRS_FILE, SignedAddrs};
pub use self::direct::Direct;
pub use self::lan::{LAN_PROBE_TTL, MAX_LAN_PROBES, probe_node};
pub use self::listener::{
    ERR_ADDRESS_UNAVAILABLE, ERR_CODE_NO_TAILNET, ERR_LAN_NO_ADDRESS, ERR_LAN_UNREACHABLE,
    ERR_LISTEN_FAILED, ERR_NO_TAILNET, ERR_PORT_FORBIDDEN, ERR_PORT_IN_USE, ERR_RELAY_ONLY,
    ERR_WINDOWS_RELAY_ONLY,
};
pub use self::modes::parse_direct_mode;
pub use self::options::{
    DiscoveryOptions, ForgetWinnerFn, IfacesFn, ListenFn, MdnsMode, ProbeFn, RouteFn, TailscaleFn,
    parse_direct_addrs,
};
pub use self::serve::SERVE_OWNER_FILE;
use crate::control::{OpCall, OpFuture};
use crate::runtime::{Core, Event, Install, Lane};

/// `direct.set/1`: op `direct.set` and the `direct` and `lanAdvice` fields.
pub const FEATURE_DIRECT_SET: &str = "direct.set/1";
/// `direct.mode/1`: the op's `mode` and `directMode`.
pub const FEATURE_DIRECT_MODE: &str = "direct.mode/1";
/// `direct.serve/1`: tailnet mode behind tailscale serve (Windows).
pub const FEATURE_DIRECT_SERVE: &str = "direct.serve/1";

/// The discovery lane.
#[derive(Debug, Clone)]
pub struct DiscoveryLane {
    inner: Arc<Direct>,
}

impl DiscoveryLane {
    /// A lane with its own accept queue.
    pub fn new(opts: DiscoveryOptions) -> Self {
        Self::with_accept(opts, AcceptQueue::new())
    }

    /// A lane whose listeners hand their sessions to `accept` (the queue the uplinks share, P2-D).
    pub fn with_accept(opts: DiscoveryOptions, accept: Arc<AcceptQueue>) -> Self {
        DiscoveryLane {
            inner: Arc::new(Direct::new(opts, accept)),
        }
    }

    /// Where answered direct sessions go.
    pub fn accept_queue(&self) -> &Arc<AcceptQueue> {
        &self.inner.accept
    }

    /// The listeners' state, the addrs record, the candidates and mDNS (for the other lanes and tests).
    pub fn direct(&self) -> &Arc<Direct> {
        &self.inner
    }
}

fn direct_set(lane: Arc<Direct>) -> impl Fn(OpCall) -> OpFuture + Send + Sync {
    move |call: OpCall| {
        let lane = Arc::clone(&lane);
        Box::pin(async move {
            let mut conn = call.conn;
            let answer = match parse_direct_mode(&call.request.mode, call.request.lan) {
                Ok(mode) => match lane.set_direct(&call.core, mode).await {
                    Ok(r) => json_line(&r),
                    Err(e) => error_line(&e),
                },
                Err(e) => error_line(&e),
            };
            let _ = conn.write(&answer).await;
        })
    }
}

/// The lane's task: the addrs record (now, every `addrs_every`, after a mesh change), the LAN advice, and on stop
/// the drain of every listener and of the work the stop left.
async fn run_task(lane: Arc<Direct>, core: Arc<Core>) {
    let mut stop = core.stop_signal();
    let mut events = core.bus().subscribe();
    let advice = tokio::spawn(advice::advice_loop(
        Arc::clone(&core),
        lane.opts.lan_advice_window,
    ));
    let mut mesh = core.view().mesh_id.clone();
    // The startup holds `op` from before this task runs until its listeners are open (tailnet ones included), so
    // the first check signs what the node serves, never a withdrawal of addresses it is still opening.
    drop(lane.op.lock().await);
    let mut t = tokio::time::interval(lane.opts.addrs_every);
    t.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = t.tick() => {
                lane.check_addrs(&core).await;
            }
            e = events.recv() => match e {
                Ok(Event::ViewChanged { .. }) | Err(RecvError::Lagged(_)) => {
                    let now = core.view().mesh_id.clone();
                    if now != mesh {
                        // `join` / `adopt`: this node's addresses belong in the new mesh too.
                        mesh = now;
                        lane.refresh_mdns(&core).await;
                        lane.check_addrs(&core).await;
                    }
                }
                Ok(_) => {}
                Err(RecvError::Closed) => break,
            },
            _ = stop.stopped() => break,
        }
    }
    let _ = advice.await;
    lane.drain().await;
}

impl Lane for DiscoveryLane {
    fn name(&self) -> &'static str {
        "discovery"
    }

    fn install(&self, at: &mut Install<'_>) -> Result<(), String> {
        let core = Arc::clone(at.core());
        let id = core
            .home()
            .load_identity()
            .map_err(|e| format!("discovery: {e}"))?
            .ok_or("discovery: no identity in this state directory")?;
        let k = core.keys();
        let keys = direct::Keys {
            node_id: k.node_id.clone(),
            noise_pub: k.noise_pub.clone(),
            sign_pub: k.sign_pub.clone(),
            id: Some(Arc::new(id)),
        };
        if self.inner.keys.set(keys).is_err() {
            return Err("discovery: this lane is already installed".into());
        }
        at.direct(Arc::new(direct::Driver(Arc::clone(&self.inner))))?;
        at.op("direct.set", Arc::new(direct_set(Arc::clone(&self.inner))))?;
        at.advertise(FEATURE_DIRECT_SET);
        at.advertise(FEATURE_DIRECT_MODE);
        if self.inner.opts.windows {
            at.advertise(FEATURE_DIRECT_SERVE);
        }
        let lane = Arc::clone(&self.inner);
        at.task(Box::new(move |core, _stop| Box::pin(run_task(lane, core))));
        Ok(())
    }
}
