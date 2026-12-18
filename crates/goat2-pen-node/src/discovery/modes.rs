//! The modes of the direct listener and their changes: op `direct.set` (off, tailnet, lan), the tailnet listeners
//! that follow this machine's Tailscale addresses, and the tailnet watcher with its settle time and advertisement
//! budget.
//!
//! Owner: lane P2-F (discovery). Ports `pen/internal/daemon/direct.go` (`parseDirectMode`, `setDirect`,
//! `reconcileTailnetLocked`, `tailnetBound`, `startTailnetWatchLocked`, `stopTailnetWatchLocked`, `tailnetStep`,
//! `startLANTailnetLocked`, `forgetRelayWinners`, `directPort`).

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use goat2_pen_net::clock::Cancel;
use goat2_pen_proto::control::answers::DirectSetResult;
use goat2_pen_proto::control::go_quote;

use super::direct::{Direct, Every};
use super::listener::{
    ERR_CODE_NO_TAILNET, ERR_NO_TAILNET, ERR_RELAY_ONLY, ERR_WINDOWS_RELAY_ONLY, port_of,
    relay_only,
};
use super::rules::{tailnet_bind_ips, unmap};
use crate::runtime::Core;
use crate::runtime::direct::{DirectRequest, MODE_LAN, MODE_OFF, MODE_TAILNET};

/// `parseDirectMode`: the request's mode, else the v1.12 switch `lan` (absent: off).
pub fn parse_direct_mode(mode: &str, lan: bool) -> Result<&'static str, String> {
    match mode {
        "" if lan => Ok(MODE_LAN),
        "" => Ok(MODE_OFF),
        MODE_OFF => Ok(MODE_OFF),
        MODE_TAILNET => Ok(MODE_TAILNET),
        MODE_LAN => Ok(MODE_LAN),
        other => Err(format!(
            "direct.set: unknown mode {} (off, tailnet or lan)",
            go_quote(other.as_bytes())
        )),
    }
}

/// The tailnet watcher's debounce (`tailnetWatch`).
#[derive(Debug, Default)]
pub(crate) struct TailnetWatch {
    pending: Vec<IpAddr>,
    since: Option<SystemTime>,
}

fn now(core: &Core) -> SystemTime {
    (core.settings().now)()
}

impl Direct {
    /// The listen address `GOAT2_PEN_DIRECT` named, and whether it admits private peers only.
    fn listen_request(core: &Core) -> (String, bool) {
        match core.direct_request() {
            DirectRequest::Listen {
                addr,
                private_peers_only,
            } => (addr.clone(), *private_peers_only),
            _ => (String::new(), false),
        }
    }

    /// `directPort`: the configured address's port, else `DirectLAN`'s.
    fn direct_port(&self, core: &Core) -> Option<String> {
        let (addr, _) = Self::listen_request(core);
        let addr = if addr.is_empty() {
            self.opts.direct_lan.clone()
        } else {
            addr
        };
        port_of(&addr).map(str::to_owned)
    }

    /// `reconcileTailnetLocked` (`op` held): the tailnet listeners match `want` (one per address, private peers
    /// only); reports whether they changed. On Windows the backend sits behind tailscale serve.
    pub(crate) async fn reconcile_tailnet(
        self: &Arc<Self>,
        core: &Arc<Core>,
        run: &Cancel,
        want: &[IpAddr],
    ) -> bool {
        let Some(port) = self.direct_port(core) else {
            self.lock().fail(
                "no port for connections over the tailnet (GOAT2_PEN_DIRECT)",
                "",
            );
            return false;
        };
        if self.opts.windows {
            return self.reconcile_served(core, run, &port, want).await;
        }
        self.settle_tailnet(want);
        let current = self.lock().listeners.clone();
        let mut changed = false;
        let mut have = Vec::new();
        for bl in current {
            let ip = unmap(bl.addr.ip());
            if want.contains(&ip) {
                have.push(ip);
            } else {
                self.close_listener(&bl).await;
                changed = true;
            }
        }
        let mut failure = (String::new(), String::new());
        for ip in want.iter().filter(|ip| !have.contains(ip)) {
            let bind = match ip {
                IpAddr::V4(_) => format!("{ip}:{port}"),
                IpAddr::V6(_) => format!("[{ip}]:{port}"),
            };
            if self.open(core, run, &bind, true) {
                changed = true;
            } else {
                let st = self.lock();
                failure = (st.failed.clone(), st.failed_code.clone());
            }
        }
        let mut st = self.lock();
        if want.is_empty() {
            st.fail(ERR_NO_TAILNET, ERR_CODE_NO_TAILNET);
        } else if st.listeners.is_empty() {
            st.fail(&failure.0, &failure.1);
        } else {
            st.fail("", "");
        }
        changed
    }

    /// `tailnetBound`: what the tailnet listeners serve on (the serve route's frontends on Windows), sorted.
    fn tailnet_bound(&self) -> Vec<IpAddr> {
        let mut out: Vec<IpAddr> = self.reachable().iter().map(SocketAddr::ip).collect();
        out.sort();
        out
    }

    /// `startTailnetWatchLocked` (`op` held).
    pub(crate) fn start_tailnet_watch(self: &Arc<Self>, core: &Arc<Core>, run: &Cancel) {
        let stop = {
            let mut st = self.lock();
            if st.tailnet_stop.is_some() {
                return;
            }
            let c = run.child();
            st.tailnet_stop = Some(c.clone());
            c
        };
        let (me, core) = (Arc::clone(self), Arc::clone(core));
        let period = self.opts.tailnet_every;
        self.spawn(async move {
            let mut w = TailnetWatch::default();
            let mut tick = Every::new(period);
            while tick.next(&stop).await {
                me.tailnet_step(&core, &stop, &mut w).await;
            }
        });
    }

    /// `stopTailnetWatchLocked` (`op` held): a step under way changes nothing once its stop ended.
    pub(crate) fn stop_tailnet_watch(&self) {
        if let Some(c) = self.lock().tailnet_stop.take() {
            c.cancel();
        }
    }

    /// `startLANTailnetLocked`: lan mode's settled Tailscale set is what it serves now; the watcher follows it.
    pub(crate) fn start_lan_tailnet(self: &Arc<Self>, core: &Arc<Core>, run: &Cancel) {
        self.settle_tailnet(&tailnet_bind_ips(&self.interfaces()));
        self.start_tailnet_watch(core, run);
    }

    /// `tailnetStep`: one pass of the tailnet watcher.
    pub(crate) async fn tailnet_step(
        self: &Arc<Self>,
        core: &Arc<Core>,
        stop: &Cancel,
        w: &mut TailnetWatch,
    ) {
        let mode = self.mode();
        if mode != MODE_TAILNET && mode != MODE_LAN {
            return;
        }
        if mode == MODE_TAILNET && self.opts.windows && self.tailnet_serve_step(core, stop).await {
            return;
        }
        let want = tailnet_bind_ips(&self.interfaces());
        let have = if mode == MODE_LAN {
            self.settled_tailnet()
        } else {
            self.tailnet_bound()
        };
        if want == have {
            *w = TailnetWatch::default();
            return;
        }
        let t = now(core);
        if w.since.is_none() || w.pending != want {
            *w = TailnetWatch {
                pending: want,
                since: Some(t),
            };
            return;
        }
        let mut settle = self.opts.settle;
        // Dead Tailscale addresses go quickly when the interface disappears; additions and flaps wait the full time.
        let withdraw_all = want.is_empty() && !have.is_empty();
        if withdraw_all && settle > Duration::from_secs(2) {
            settle = Duration::from_secs(2);
        }
        let since = w.since.unwrap_or(t);
        if t.duration_since(since).unwrap_or_default() < settle {
            return;
        }
        let _op = self.op.lock().await;
        let (run, stopping, in_force) = self.run_state();
        let Some(run) = run.filter(|_| !stop.is_cancelled() && !stopping && in_force == mode)
        else {
            return;
        };
        if !withdraw_all && !self.lock().budget.take(t) {
            // Settled, but the budget is spent: stays pending until a token comes back.
            return;
        }
        *w = TailnetWatch::default();
        let changed = if mode == MODE_LAN {
            let serving = !self.backend().is_empty();
            if serving {
                self.settle_tailnet(&want);
            }
            serving
        } else {
            let before = self.backend().len();
            let changed = self.reconcile_tailnet(core, &run, &want).await;
            if changed && before == 0 && !self.backend().is_empty() {
                self.forget_relay_winners(core);
            }
            changed
        };
        if changed {
            self.kick_addrs(core, &run);
        }
        drop(_op);
        self.report(core);
    }

    /// `forgetRelayWinners`: direct connections just came on, so the next dial to every other member races the
    /// direct candidates first again (P2-D's winner cache, through [`super::DiscoveryOptions::forget_relay_winner`]).
    pub(crate) fn forget_relay_winners(&self, core: &Core) {
        let Some(forget) = &self.opts.forget_relay_winner else {
            return;
        };
        let me = &core.keys().node_id;
        for m in core.view().sorted_members() {
            if &m.node_id != me {
                forget(&m.node_id);
            }
        }
    }

    /// `setDirect`: op `direct.set`, the host's switch. lan opens the configured listener and starts mDNS with it;
    /// tailnet listens on the Tailscale addresses only (no mDNS) and follows them; off closes every listener and
    /// mDNS. The signed addrs record follows at once.
    pub async fn set_direct(
        self: &Arc<Self>,
        core: &Arc<Core>,
        mode: &'static str,
    ) -> Result<DirectSetResult, String> {
        let op = self.op.lock().await;
        let (run, stopping, prev) = self.run_state();
        let Some(run) = run.filter(|_| !stopping) else {
            return Err("direct.set while the daemon is not running".into());
        };
        let (mut addr, mut private_only) = Self::listen_request(core);
        if addr.is_empty() {
            (addr, private_only) = (self.opts.direct_lan.clone(), true);
        }
        if mode != MODE_OFF && addr.is_empty() {
            return Err("no address for direct connections (GOAT2_PEN_DIRECT)".into());
        }
        let before = self.backend().len();
        self.lock().controlled = true;
        let mut start_mdns = false;
        match mode {
            MODE_LAN => {
                self.stop_tailnet_watch();
                if prev == MODE_TAILNET {
                    self.close_direct(core).await;
                }
                if self.backend().is_empty() {
                    if relay_only(&addr, self.opts.windows) {
                        self.stop_mdns();
                        self.lock().fail(ERR_RELAY_ONLY, ERR_WINDOWS_RELAY_ONLY);
                    } else if self.open_named(core, &run, &addr, private_only).await {
                        start_mdns = true;
                    } else {
                        self.stop_mdns();
                    }
                }
            }
            MODE_TAILNET => {
                self.stop_mdns();
                self.stop_lan_watch();
                if prev != MODE_TAILNET {
                    self.stop_tailnet_watch();
                    self.close_direct(core).await;
                }
                let want = tailnet_bind_ips(&self.interfaces());
                self.reconcile_tailnet(core, &run, &want).await;
                self.start_tailnet_watch(core, &run);
            }
            _ => {
                self.stop_tailnet_watch();
                self.stop_lan_watch();
                self.stop_mdns();
                self.close_direct(core).await;
            }
        }
        {
            // The run may have ended while this op waited (listener closes, Tailscale): an ended op publishes no mode.
            let mut st = self.lock();
            if st.stopping || run.is_cancelled() {
                return Err("direct.set while the daemon is not running".into());
            }
            st.mode = mode;
        }
        if start_mdns {
            // After the mode is in force (a switch from tailnet included); Go's `startMDNSOnce` after the open.
            self.start_mdns_once(core, &run).await;
        }
        if mode == MODE_LAN && !self.backend().is_empty() {
            self.start_lan_watch(core, &run);
            self.start_lan_tailnet(core, &run);
        }
        if before == 0 && !self.backend().is_empty() {
            self.forget_relay_winners(core);
        }
        self.kick_addrs(core, &run);
        drop(op);
        self.report(core);
        let s = self.status();
        Ok(DirectSetResult {
            direct: s.state,
            direct_error: s.error,
            direct_error_code: s.error_code,
            direct_mode: s.mode,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_parse_as_go_does() {
        assert_eq!(parse_direct_mode("", true), Ok(MODE_LAN));
        assert_eq!(parse_direct_mode("", false), Ok(MODE_OFF));
        assert_eq!(parse_direct_mode("tailnet", true), Ok(MODE_TAILNET));
        assert_eq!(
            parse_direct_mode("LAN", false),
            Err("direct.set: unknown mode \"LAN\" (off, tailnet or lan)".into())
        );
    }
}
