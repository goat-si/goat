//! LAN discovery while the direct listener runs in lan mode: this node's mDNS record (`_pen._tcp.local.`, its LAN
//! addresses first, then its Tailscale addresses, only private ones), the peers of its own mesh it hears, and the
//! direct candidate URLs of a member (its signed addresses, then what mDNS found for it).
//!
//! mDNS starts with the listener and never in tailnet mode or on Windows; a node started with no listener holds no
//! UDP 5353. The record follows the node: every browse cycle re-reads the interfaces, a signed addrs change or a mesh
//! change re-announces it, and a record that loses its last address is withdrawn with a goodbye. The packet codec,
//! the advertiser, the browser and the mesh-filtered cache are `goat2-pen-discovery`'s.
//!
//! Owner: lane P2-F (discovery). Ports `pen/internal/daemon/mdns.go` (`mdnsRecord`, `startMDNS`, the address part of
//! `mdnsBrowseLoop`, `setMDNSRecord`, `refreshMDNS`, `startMDNSOnce`, `stopMDNS`, `MDNSPeers`,
//! `directURLsForMember`; `mdnsMux` and the browse schedule are `goat2_pen_discovery::mdns::Discovery`'s).

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use goat2_pen_discovery::mdns::{
    DEFAULT_TTL, Discovery, DiscoveryOptions as MdnsOptions, MAX_ADDRS_PER_PEER, MemoryTransport,
    MulticastTransport, Record, direct_candidate_urls, is_valid_peer_addr,
};
use goat2_pen_net::clock::Cancel;
use goat2_pen_proto::mesh::view::Member;

use super::direct::{Direct, Every};
use super::options::MdnsMode;
use super::rules::{dialable, direct_urls, lan_addrs, mdns_private_addr, tailnet_bind_ips};
use crate::runtime::Core;

/// The mDNS runtime on its transport.
enum Run {
    Multicast(Discovery<MulticastTransport>, Arc<MulticastTransport>),
    Memory(Discovery<MemoryTransport>, Arc<MemoryTransport>),
}

/// A running mDNS: the runtime, the cycle that keeps its record current, and the lock that orders record changes
/// (`update`), so a goodbye always withdraws the record peers last heard.
pub(crate) struct Mdns {
    run: Run,
    stop: Cancel,
    update: tokio::sync::Mutex<()>,
}

impl Mdns {
    fn current(&self) -> Record {
        match &self.run {
            Run::Multicast(d, _) => d.advertiser().current(),
            Run::Memory(d, _) => d.advertiser().current(),
        }
    }

    async fn set(&self, rec: Record, goodbye_first: bool) -> Result<(), String> {
        macro_rules! go {
            ($d:expr) => {{
                $d.cache().set_mesh_filter(&rec.mesh_id);
                if goodbye_first {
                    let _ = $d.advertiser().goodbye().await;
                }
                $d.advertiser()
                    .set_record(rec)
                    .await
                    .map_err(|e| e.to_string())
            }};
        }
        match &self.run {
            Run::Multicast(d, _) => go!(d),
            Run::Memory(d, _) => go!(d),
        }
    }

    fn peers(&self, node_id: &str, mesh: &str) -> Vec<Record> {
        match &self.run {
            Run::Multicast(d, _) => d.peers(node_id, mesh),
            Run::Memory(d, _) => d.peers(node_id, mesh),
        }
    }

    async fn shutdown(&self) {
        self.stop.cancel();
        match &self.run {
            Run::Multicast(d, t) => {
                let _ = d.stop().await;
                t.close();
            }
            Run::Memory(d, t) => {
                let _ = d.stop().await;
                t.close();
            }
        }
    }
}

impl Direct {
    /// `mdnsRecord`: this node's record now.
    pub(crate) fn mdns_record(&self, core: &Core) -> Record {
        let port = self.direct_addr().map_or(0, |a| a.port());
        let ifaces = self.interfaces();
        let mut addrs: Vec<IpAddr> = Vec::new();
        let mut add = |ip: IpAddr| {
            if addrs.len() < MAX_ADDRS_PER_PEER
                && is_valid_peer_addr(ip)
                && mdns_private_addr(ip)
                && !addrs.contains(&ip)
            {
                addrs.push(ip);
            }
        };
        for ip in lan_addrs(&ifaces, self.default_route()) {
            if port > 0 && self.lan_probe_failed(core, SocketAddr::new(ip, port)) {
                continue;
            }
            add(ip);
        }
        for ip in tailnet_bind_ips(&ifaces) {
            add(ip);
        }
        let caps = if port > 0 {
            vec!["direct", "relay"]
        } else {
            vec!["relay"]
        };
        let node = &self.keys().node_id;
        Record {
            instance: node.clone(),
            node_id: node.clone(),
            mesh_id: core.view().mesh_id.clone(),
            host_name: format!("{node}.local."),
            port,
            caps: caps.into_iter().map(str::to_owned).collect(),
            addresses: addrs,
            ttl: DEFAULT_TTL,
            ..Record::default()
        }
    }

    fn running_mdns(&self) -> Option<Arc<Mdns>> {
        self.mdns.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// `startMDNSOnce`: starts mDNS unless it runs, the run ended, or this is Windows (or mDNS is off). Its callers
    /// decide the mode: the startup only in lan mode, `direct.set` after a lan listener opened.
    pub(crate) async fn start_mdns_once(self: &Arc<Self>, core: &Arc<Core>, run: &Cancel) {
        if self.opts.windows || self.running_mdns().is_some() || run.is_cancelled() || self.ended()
        {
            return;
        }
        if self.direct_addr().is_none() {
            return;
        }
        // Building the record reads the interfaces, which may take a while: the run is checked again after it, the
        // socket opens under `mu` with the stop's check, and the start (its first announcement) races the run's end.
        let rec = self.mdns_record(core);
        let opts = MdnsOptions {
            browse_every: self.opts.mdns_browse_every,
            browse_window: self.opts.mdns_browse_window,
            ..MdnsOptions::default()
        };
        let ended = |me: &Self| me.ended() || run.is_cancelled() || me.lock().stopping;
        if ended(self) {
            return;
        }
        let started = match &self.opts.mdns {
            MdnsMode::Off => return,
            MdnsMode::Multicast => {
                let opened = {
                    let st = self.lock();
                    if st.stopping || run.is_cancelled() {
                        return;
                    }
                    MulticastTransport::listen_v4()
                };
                match opened {
                    Ok(t) => {
                        let t = Arc::new(t);
                        tokio::select! {
                            // the run's end wins over a start that is ready in the same poll
                            biased;
                            () = run.cancelled() => {
                                t.close();
                                return;
                            }
                            r = Discovery::start(Arc::clone(&t), rec, opts) => {
                                r.map(|d| Run::Multicast(d, Arc::clone(&t))).map_err(|e| e.to_string())
                            }
                        }
                    }
                    Err(e) => Err(format!("cannot open multicast transport: {e}")),
                }
            }
            MdnsMode::Memory(bus) => {
                let t = {
                    let st = self.lock();
                    if st.stopping || run.is_cancelled() {
                        return;
                    }
                    Arc::new(bus.join(&self.keys().node_id))
                };
                tokio::select! {
                    // the run's end wins over a start that is ready in the same poll
                    biased;
                    () = run.cancelled() => {
                        t.close();
                        return;
                    }
                    r = Discovery::start(Arc::clone(&t), rec, opts) => {
                        r.map(|d| Run::Memory(d, Arc::clone(&t))).map_err(|e| e.to_string())
                    }
                }
            }
        };
        let run_mdns = match started {
            Ok(r) => r,
            Err(e) => {
                core.log(&format!("mdns: {e}; continuing without LAN discovery"));
                return;
            }
        };
        let m = Arc::new(Mdns {
            run: run_mdns,
            stop: run.child(),
            update: tokio::sync::Mutex::new(()),
        });
        let placed = {
            let mut slot = self.mdns.lock().unwrap_or_else(|e| e.into_inner());
            let free = slot.is_none() && !run.is_cancelled() && !self.lock().stopping;
            if free {
                *slot = Some(Arc::clone(&m));
            }
            free
        };
        if !placed {
            m.shutdown().await;
            return;
        }
        // Interface addresses change without the signed addrs record changing: re-read them every browse cycle.
        let (me, core) = (Arc::clone(self), Arc::clone(core));
        let period = self.opts.mdns_browse_every + self.opts.mdns_browse_window;
        self.spawn(async move {
            let mut tick = Every::new(period);
            while tick.next(&m.stop).await {
                me.set_mdns_record(&core, &m, false).await;
            }
        });
    }

    /// `setMDNSRecord`: the one path that changes the advertised record and the cache's mesh filter; an unchanged
    /// record is left alone unless `force`.
    async fn set_mdns_record(&self, core: &Core, m: &Mdns, force: bool) {
        let _u = m.update.lock().await;
        let rec = self.mdns_record(core);
        let old = m.current();
        if !force
            && old.addresses == rec.addresses
            && old.port == rec.port
            && old.caps == rec.caps
            && old.mesh_id == rec.mesh_id
        {
            return;
        }
        let goodbye = rec.addresses.is_empty() && !old.addresses.is_empty();
        if let Err(e) = m.set(rec, goodbye).await {
            core.log(&format!("mdns: refresh failed: {e}"));
        }
    }

    /// `refreshMDNS`: re-announces the current record (a mesh switch, new direct addresses).
    pub(crate) async fn refresh_mdns(&self, core: &Core) {
        if let Some(m) = self.running_mdns() {
            self.set_mdns_record(core, &m, true).await;
        }
    }

    /// `stopMDNS` (must not block): the goodbye and the socket's close run in a task the drain waits for.
    pub(crate) fn stop_mdns(&self) {
        let m = self.mdns.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(m) = m {
            m.stop.cancel();
            self.keep_pending(tokio::spawn(async move { m.shutdown().await }));
        }
    }

    /// `MDNSPeers`: the live LAN peers of this node's mesh, without itself.
    pub fn mdns_peers(&self, core: &Core) -> Vec<Record> {
        match self.running_mdns() {
            Some(m) => m.peers(&self.keys().node_id, &core.view().mesh_id),
            None => Vec::new(),
        }
    }

    /// `directURLsForMember`: member `m`'s signed direct URLs, then the LAN endpoints mDNS found for it; at most 8.
    pub fn direct_urls_for_member(&self, core: &Core, m: &Member) -> Vec<String> {
        let loopback = self.opts.dial_loopback;
        let signed = direct_urls(m.addrs.as_deref().unwrap_or(&[]), loopback);
        let peers = if m.node_id.is_empty() {
            Vec::new()
        } else {
            self.mdns_peers(core)
        };
        direct_candidate_urls(&signed, &peers, &m.node_id, |ip| dialable(ip, loopback))
    }
}
