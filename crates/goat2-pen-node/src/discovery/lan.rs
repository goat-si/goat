//! LAN address hygiene: before a LAN address is handed out (the addrs answer, mDNS), this node asks its own listener
//! for `/v1/node` on it and expects its own node id (the self-probe), and lan mode diagnoses its LAN addresses every
//! 30 s (`lan_no_address`, `lan_unreachable`) for `status` and snapshots.
//!
//! The probe proves the listener serves that address (another program bound beside a wildcard listener, or an address
//! that left the machine, fails it); it cannot prove an inbound firewall lets other machines in. Verdicts are cached
//! for 45 s per address and port; a closed listener drops the cache, and a probe that was under way then stores
//! nothing (the epoch).
//!
//! Owner: lane P2-F (discovery). Ports `pen/internal/daemon/lanaddrs.go` (`lanProbes`, `probeNode`, `probeLAN`,
//! `lanProbeFailed`, `forgetLANProbes`, `verifiedLAN`, `firewallHint`, `diagnoseLAN`, `startLANWatchLocked`,
//! `stopLANWatchLocked`, `lanCheckStep`) and `directaddrs.go` (`directCandidates`, the answer of `serveAddrs`).

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use goat2_pen_discovery::directaddrs;
use goat2_pen_net::clock::Cancel;
use http_body_util::{BodyExt as _, Empty, Limited};
use hyper_util::rt::TokioIo;

use super::direct::{Direct, Every, LanIssue};
use super::listener::{ERR_LAN_NO_ADDRESS, ERR_LAN_UNREACHABLE};
use super::rules::{lan_addrs, serving, skipped_lan};
use crate::runtime::Core;
use crate::runtime::direct::MODE_LAN;

/// One probe's bound.
pub const LAN_PROBE_TIMEOUT: Duration = Duration::from_secs(1);
/// How long a verdict is kept.
pub const LAN_PROBE_TTL: Duration = Duration::from_secs(45);
/// The LAN addresses one diagnosis or answer probes.
pub const MAX_LAN_PROBES: usize = 16;

/// The verdict cache (`lanProbes`).
#[derive(Debug, Default)]
pub(crate) struct Probes {
    m: HashMap<SocketAddr, (Option<String>, SystemTime)>,
    epoch: u64,
}

fn fresh(at: SystemTime, now: SystemTime) -> bool {
    at <= now && now.duration_since(at).unwrap_or_default() < LAN_PROBE_TTL
}

/// `probeNode`: asks the listener at `ap` for `/v1/node` (no proxy, no redirect) and checks it answers `node_id`.
pub async fn probe_node(ap: SocketAddr, node_id: &str) -> Result<(), String> {
    let url = format!("http://{ap}/v1/node");
    let ask = async {
        let tcp = tokio::net::TcpStream::connect(ap)
            .await
            .map_err(|e| format!("Get \"{url}\": {e}"))?;
        let (mut send, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tcp))
            .await
            .map_err(|e| format!("Get \"{url}\": {e}"))?;
        let conn = tokio::spawn(conn);
        let req = hyper::Request::get("/v1/node")
            .header(hyper::header::HOST, ap.to_string())
            .header(hyper::header::CONNECTION, "close")
            .body(Empty::<Bytes>::new())
            .map_err(|e| e.to_string())?;
        let resp = send
            .send_request(req)
            .await
            .map_err(|e| format!("Get \"{url}\": {e}"))?;
        let status = resp.status();
        let body = Limited::new(resp.into_body(), 4096).collect().await;
        conn.abort();
        if status != hyper::StatusCode::OK {
            return Err(format!("another program answered HTTP {}", status.as_u16()));
        }
        let node = body
            .ok()
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b.to_bytes()).ok())
            .and_then(|v| v.get("node").and_then(|n| n.as_str()).map(str::to_owned))
            .unwrap_or_default();
        if node.is_empty() {
            return Err("another program answered".into());
        }
        if node != node_id {
            return Err("another Pen node answered".into());
        }
        Ok(())
    };
    tokio::time::timeout(LAN_PROBE_TIMEOUT, ask)
        .await
        .unwrap_or_else(|_| Err(format!("Get \"{url}\": context deadline exceeded")))
}

/// `firewallHint`: what to check on this OS when the listener does not answer on its LAN address.
fn firewall_hint(port: u16, windows: bool) -> String {
    if windows {
        String::new()
    } else if cfg!(target_os = "macos") {
        "; check System Settings › Network › Firewall allows goat2-pen".into()
    } else if cfg!(target_os = "linux") {
        format!("; check the firewall (ufw, firewalld or nftables) accepts TCP {port}")
    } else {
        String::new()
    }
}

impl Direct {
    fn now(core: &Core) -> SystemTime {
        (core.settings().now)()
    }

    /// `probeLAN`: the verdict for each of `aps`: a fresh cached one, else a new probe (all at once).
    async fn probe_lan(
        &self,
        core: &Core,
        run: &Cancel,
        aps: &[SocketAddr],
    ) -> Vec<Option<String>> {
        let now = Self::now(core);
        let mut out: Vec<Option<String>> = vec![None; aps.len()];
        let mut todo = Vec::new();
        let epoch = {
            let p = self.probes.lock().unwrap_or_else(|e| e.into_inner());
            for (i, ap) in aps.iter().enumerate() {
                match p.m.get(ap) {
                    Some((v, at)) if fresh(*at, now) => out[i].clone_from(v),
                    _ => todo.push(i),
                }
            }
            p.epoch
        };
        if todo.is_empty() {
            return out;
        }
        let node_id = self.keys().node_id.clone();
        let probes = todo.iter().map(|&i| {
            let ap = aps[i];
            let probe = self.opts.probe.clone();
            let node_id = node_id.clone();
            async move {
                match probe {
                    Some(f) => f(ap).await,
                    None => probe_node(ap, &node_id).await,
                }
            }
        });
        let got = tokio::select! {
            g = futures_util::future::join_all(probes) => g,
            () = run.cancelled() => {
                // A probe the run's end cut short proved nothing: it counts as failed and is not kept.
                for &i in &todo {
                    out[i] = Some("the probe was cancelled".into());
                }
                return out;
            }
        };
        for (&i, r) in todo.iter().zip(got) {
            out[i] = r.err();
        }
        let mut p = self.probes.lock().unwrap_or_else(|e| e.into_inner());
        if p.epoch == epoch && !run.is_cancelled() {
            for &i in &todo {
                p.m.insert(aps[i], (out[i].clone(), now));
            }
        }
        out
    }

    /// `lanProbeFailed`: a fresh failed verdict for `ap` (mDNS leaves that address out without probing).
    pub(crate) fn lan_probe_failed(&self, core: &Core, ap: SocketAddr) -> bool {
        let now = Self::now(core);
        let p = self.probes.lock().unwrap_or_else(|e| e.into_inner());
        p.m.get(&ap)
            .is_some_and(|(v, at)| v.is_some() && fresh(*at, now))
    }

    /// `forgetLANProbes`.
    pub(crate) fn forget_lan_probes(&self) {
        let mut p = self.probes.lock().unwrap_or_else(|e| e.into_inner());
        p.m.clear();
        p.epoch += 1;
    }

    /// `verifiedLAN`: the LAN candidates a listener serves, with its port, that passed the self-probe (at most
    /// `max`, in `lanAddrs`' order), and the ones that did not, with why.
    pub(crate) async fn verified_lan(
        &self,
        core: &Core,
        run: &Cancel,
        listeners: &[SocketAddr],
        max: usize,
    ) -> (Vec<SocketAddr>, Vec<(SocketAddr, String)>) {
        let ifaces = self.interfaces();
        let aps: Vec<SocketAddr> = lan_addrs(&ifaces, self.default_route())
            .into_iter()
            .filter_map(|ip| serving(listeners, ip))
            .take(max)
            .collect();
        let verdicts = self.probe_lan(core, run, &aps).await;
        let mut ok = Vec::new();
        let mut failed = Vec::new();
        for (ap, v) in aps.into_iter().zip(verdicts) {
            match v {
                None => ok.push(ap),
                Some(e) => failed.push((ap, e)),
            }
        }
        (ok, failed)
    }

    /// `diagnoseLAN`: none unless lan mode runs a wildcard listener; else `lan_no_address` (naming what was
    /// skipped), `lan_unreachable`, or none when one address passed.
    pub(crate) async fn diagnose_lan(&self, core: &Core, run: &Cancel) -> LanIssue {
        if self.mode() != MODE_LAN {
            return LanIssue::default();
        }
        let listeners = self.backend();
        if !listeners.iter().any(|l| l.ip().is_unspecified()) {
            return LanIssue::default();
        }
        let (ok, failed) = self
            .verified_lan(core, run, &listeners, MAX_LAN_PROBES)
            .await;
        if !ok.is_empty() {
            return LanIssue::default();
        }
        let Some((ap, err)) = failed.first() else {
            let mut msg = "no Wi-Fi or Ethernet address on a private network, so phones and computers on this network cannot reach this machine directly and use its relays".to_owned();
            let s = skipped_lan(&self.interfaces());
            if !s.is_empty() {
                msg.push_str("; skipped ");
                msg.push_str(&s.join(", "));
            }
            return LanIssue {
                msg,
                code: ERR_LAN_NO_ADDRESS.into(),
            };
        };
        LanIssue {
            msg: format!(
                "this machine's listener on port {} does not answer on {} ({err}): another program may hold that address, or a firewall on this machine blocks it{}",
                ap.port(),
                ap.ip(),
                firewall_hint(ap.port(), self.opts.windows)
            ),
            code: ERR_LAN_UNREACHABLE.into(),
        }
    }

    /// `startLANWatchLocked` (`op` held): diagnoses now and then every 30 s while the listener runs.
    pub(crate) fn start_lan_watch(self: &Arc<Self>, core: &Arc<Core>, run: &Cancel) {
        let (stop, generation) = {
            let mut st = self.lock();
            if st.lan_stop.is_some() {
                return;
            }
            let c = run.child();
            st.lan_stop = Some(c.clone());
            st.lan_gen += 1;
            (c, st.lan_gen)
        };
        let (me, core) = (Arc::clone(self), Arc::clone(core));
        let period = self.opts.lan_check_every;
        self.spawn(async move {
            me.lan_check_step(&core, &stop, generation).await;
            let mut tick = Every::new(period);
            while tick.next(&stop).await {
                me.lan_check_step(&core, &stop, generation).await;
            }
        });
    }

    /// `stopLANWatchLocked` (`op` held): ends the diagnosis and clears it; a step under way changes nothing.
    pub(crate) fn stop_lan_watch(&self) {
        let stop = {
            let mut st = self.lock();
            st.lan_gen += 1;
            st.lan = LanIssue::default();
            st.lan_stop.take()
        };
        if let Some(c) = stop {
            c.cancel();
        }
        self.forget_lan_probes();
    }

    /// `lanCheckStep`: diagnoses once and, when that changed, logs it and tells snapshot watchers.
    async fn lan_check_step(&self, core: &Core, stop: &Cancel, generation: u64) {
        let issue = self.diagnose_lan(core, stop).await;
        if stop.is_cancelled() {
            return;
        }
        let changed = {
            let mut st = self.lock();
            let changed = st.lan_gen == generation && st.lan != issue;
            if changed {
                st.lan = issue.clone();
            }
            changed
        };
        if !changed {
            return;
        }
        if issue.code.is_empty() {
            core.log("direct: this machine's listener answers on its LAN address");
        } else {
            core.log(&format!("direct: {}: {}", issue.code, issue.msg));
        }
        self.report(core);
    }

    /// `directCandidates`: what a paired phone may dial: the addrs record's addresses (sorted), then the LAN
    /// addresses a listener serves that passed the self-probe; canonical, at most 16; none without a listener.
    pub async fn direct_candidates(&self, core: &Core) -> Vec<String> {
        let (listeners, identity) = (self.reachable(), self.listener_identity());
        if listeners.is_empty() {
            return Vec::new();
        }
        let mut out: Vec<String> = Vec::new();
        let add = |out: &mut Vec<String>, s: String| {
            if directaddrs::valid_addr(&s) && !out.contains(&s) {
                out.push(s);
            }
        };
        for s in self.advertised_endpoints() {
            add(&mut out, s);
        }
        out.sort();
        let Some(run) = self.lock().run.clone() else {
            return Vec::new();
        };
        let (lan, _) = self
            .verified_lan(core, &run, &listeners, MAX_LAN_PROBES)
            .await;
        if run.is_cancelled() || self.listener_identity() != identity {
            // The listeners changed (or the run ended) while probing: the verdicts are about sockets that are gone.
            return Vec::new();
        }
        for ap in lan {
            add(&mut out, directaddrs::canonical(ap));
        }
        out.truncate(directaddrs::MAX_ADDRS);
        out
    }

    /// The record `serveAddrs` sends to a confirmed addrs session: the direct candidates and the relays a phone may
    /// dial (P2-C's allowed list), one line. Admission of the session is P2-E's and P2-H's.
    pub async fn addrs_answer(
        &self,
        core: &Core,
        relays: &[String],
    ) -> Result<Vec<u8>, directaddrs::Error> {
        directaddrs::encode_with_relays(&self.direct_candidates(core).await, relays)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_probe_names_who_answered() {
        let ln = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ap = ln.local_addr().unwrap();
        let serve = tokio::spawn(async move {
            for body in [r#"{"node":"me"}"#, r#"{"node":"other"}"#, "nope"] {
                let (mut s, _) = ln.accept().await.unwrap();
                let mut buf = [0u8; 1024];
                let _ = tokio::io::AsyncReadExt::read(&mut s, &mut buf).await;
                let r = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                tokio::io::AsyncWriteExt::write_all(&mut s, r.as_bytes())
                    .await
                    .unwrap();
            }
        });
        assert_eq!(probe_node(ap, "me").await, Ok(()));
        assert_eq!(
            probe_node(ap, "me").await,
            Err("another Pen node answered".into())
        );
        assert_eq!(
            probe_node(ap, "me").await,
            Err("another program answered".into())
        );
        serve.await.unwrap();
    }
}
