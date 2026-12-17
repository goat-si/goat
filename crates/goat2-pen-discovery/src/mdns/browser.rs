//! The browser (`pen/internal/mdns/discovery.go:1360-1473`) and the daemon's browse schedule and candidate rules
//! (`pen/internal/daemon/mdns.go`: a 2 s burst every 30 s, passive listening in between, a 250 ms requery gap after a
//! goodbye, at most 8 direct candidate URLs per member).

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use tokio::time::Instant;

use super::Error;
use super::advertiser::NowFn;
use super::cache::Cache;
use super::record::{Record, is_valid_peer_addr, parse_response};
use super::source::{PacketSource, Prefix, is_valid_on_link_source};
use super::transport::{RECV_ERROR_BACKOFF, Transport};
use super::wire::{SERVICE_TYPE, build_query};
use crate::directaddrs;

/// How long a browse collects answers after its query (`daemon/mdns.go:20`).
pub const BROWSE_WINDOW: Duration = Duration::from_secs(2);
/// The passive listening time between two browses (`daemon/mdns.go:19`).
pub const BROWSE_EVERY: Duration = Duration::from_secs(30);
/// The least time between two requeries a goodbye triggers, in a browse (`discovery.go:32`) and while passive
/// (`daemon/mdns.go:21`).
pub const REQUERY_MIN_GAP: Duration = Duration::from_millis(250);
/// The most direct candidate URLs per member, signed and discovered together (`daemon/mdns.go:22`).
pub const MAX_DIRECT_CANDIDATE_URLS: usize = 8;

/// Browser settings (the public fields of Go's `Browser`).
#[derive(Clone, Default)]
pub struct BrowserOptions {
    /// The DNS-SD service; blank is `SERVICE_TYPE`.
    pub service_type: String,
    /// When non-empty, replaces the host's interface prefixes for on-link source checks (tests).
    pub local_prefixes: Vec<Prefix>,
    /// Replaces `Instant::now` for the cache's clock (tests).
    pub now: Option<NowFn>,
}

impl std::fmt::Debug for BrowserOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrowserOptions")
            .field("service_type", &self.service_type)
            .field("local_prefixes", &self.local_prefixes)
            .field("now", &self.now.is_some())
            .finish()
    }
}

/// Queries for Pen 2 LAN peers and keeps a `Cache` of the answers.
pub struct Browser<T: Transport> {
    transport: Arc<T>,
    cache: Arc<Cache>,
    opts: BrowserOptions,
}

impl<T: Transport> std::fmt::Debug for Browser<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Browser")
            .field("opts", &self.opts)
            .finish_non_exhaustive()
    }
}

impl<T: Transport> Browser<T> {
    /// A browser on transport that keeps its answers in cache.
    pub fn new(transport: Arc<T>, cache: Arc<Cache>, opts: BrowserOptions) -> Self {
        Self {
            transport,
            cache,
            opts,
        }
    }

    /// The cache this browser fills.
    pub fn cache(&self) -> &Arc<Cache> {
        &self.cache
    }

    fn service(&self) -> &str {
        if self.opts.service_type.trim().is_empty() {
            SERVICE_TYPE
        } else {
            &self.opts.service_type
        }
    }

    fn now(&self) -> Instant {
        self.opts.now.as_ref().map_or_else(Instant::now, |f| f())
    }

    /// Multicasts one PTR query for the service.
    pub async fn query_once(&self) -> Result<(), Error> {
        let pkt = build_query(self.service())?;
        self.transport.send_to(&pkt, None).await?;
        Ok(())
    }

    /// Takes one received packet: from a valid on-link source, its records go into the cache (a goodbye starts the
    /// hold), and a goodbye triggers one requery at most every `REQUERY_MIN_GAP`.
    pub(crate) async fn handle_response(
        &self,
        pkt: &[u8],
        src: &PacketSource,
        last_requery: &mut Option<Instant>,
    ) {
        if !is_valid_on_link_source(src, &self.opts.local_prefixes) {
            return;
        }
        let Ok(records) = parse_response(pkt, self.service(), self.now()) else {
            return;
        };
        let now = self.now();
        for rec in &records {
            self.cache.upsert(rec, now);
        }
        if self.cache.take_requery_needed()
            && last_requery.is_none_or(|t| t.elapsed() >= REQUERY_MIN_GAP)
        {
            let _ = self.query_once().await;
            *last_requery = Some(Instant::now());
        }
    }

    /// Sends a PTR query, collects answers for window, and returns the live peers (only mesh_filter's when it is
    /// non-empty) (`discovery.go:1424`).
    pub async fn browse(&self, window: Duration, mesh_filter: &str) -> Result<Vec<Record>, Error> {
        self.query_once().await?;
        let deadline = Instant::now() + window;
        let mut buf = vec![0u8; 4096];
        let mut last_requery = None;
        loop {
            tokio::select! {
                _ = tokio::time::sleep_until(deadline) => break,
                r = self.transport.recv_from(&mut buf) => match r {
                    Ok((n, src)) => {
                        let pkt = buf[..n].to_vec();
                        self.handle_response(&pkt, &src, &mut last_requery).await;
                    }
                    Err(e) if e.kind() == io::ErrorKind::ConnectionAborted => break,
                    Err(_) => tokio::time::sleep(RECV_ERROR_BACKOFF).await,
                },
            }
        }
        Ok(self.cache.peers(self.now(), mesh_filter))
    }
}

/// The peers that are not this node: neither its node id nor, for a record without one, its node id as instance
/// (`daemon/mdns.go:514`).
pub fn exclude_self(peers: Vec<Record>, self_node_id: &str) -> Vec<Record> {
    peers
        .into_iter()
        .filter(|r| {
            !(!r.node_id.is_empty() && r.node_id == self_node_id
                || r.node_id.is_empty() && r.instance == self_node_id)
        })
        .collect()
}

/// A member's direct candidate URLs: its signed ones first, then `ws://ip:port` for the LAN addresses mDNS found
/// for node_id, deduplicated and capped at `MAX_DIRECT_CANDIDATE_URLS` (`daemon/mdns.go:534`). `dialable` is the
/// daemon's address policy for the discovered IPs.
pub fn direct_candidate_urls(
    signed: &[String],
    peers: &[Record],
    node_id: &str,
    dialable: impl Fn(IpAddr) -> bool,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(signed.len().min(MAX_DIRECT_CANDIDATE_URLS));
    for u in signed {
        if out.contains(u) {
            continue;
        }
        out.push(u.clone());
        if out.len() >= MAX_DIRECT_CANDIDATE_URLS {
            return out;
        }
    }
    if node_id.is_empty() {
        return out;
    }
    for peer in peers.iter().filter(|p| p.node_id == node_id && p.port != 0) {
        for addr in &peer.addresses {
            let ip = addr.to_canonical();
            if !is_valid_peer_addr(ip) || !dialable(ip) {
                continue;
            }
            let ap = directaddrs::canonical(SocketAddr::new(ip, peer.port));
            if !directaddrs::valid_addr(&ap) {
                continue;
            }
            let u = format!("ws://{ap}");
            if out.contains(&u) {
                continue;
            }
            out.push(u);
            if out.len() >= MAX_DIRECT_CANDIDATE_URLS {
                return out;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peer(node: &str, port: u16, addrs: &[&str]) -> Record {
        Record {
            node_id: node.into(),
            port,
            addresses: addrs.iter().map(|a| a.parse().unwrap()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn signed_first_then_lan_deduplicated_and_capped() {
        let signed = vec![
            "ws://1.1.1.1:1".to_owned(),
            "ws://1.1.1.1:1".to_owned(),
            "ws://2.2.2.2:2".to_owned(),
        ];
        let peers = [
            peer("other", 7000, &["10.0.0.9"]),
            peer("n", 0, &["10.0.0.8"]),
            peer(
                "n",
                7000,
                &[
                    "10.0.0.1",
                    "127.0.0.1",
                    "fe80::1",
                    "fd00::1",
                    "::ffff:10.0.0.1",
                    "10.0.0.2",
                ],
            ),
        ];
        let not_link_local =
            |ip: IpAddr| !matches!(ip, IpAddr::V6(v6) if v6.segments()[0] == 0xfe80);
        assert_eq!(
            direct_candidate_urls(&signed, &peers, "n", not_link_local),
            [
                "ws://1.1.1.1:1",
                "ws://2.2.2.2:2",
                "ws://10.0.0.1:7000",
                "ws://[fd00::1]:7000",
                "ws://10.0.0.2:7000"
            ]
        );
        assert_eq!(
            direct_candidate_urls(&signed, &peers, "", |_| true),
            ["ws://1.1.1.1:1", "ws://2.2.2.2:2"]
        );
        let many: Vec<String> = (0..10).map(|i| format!("ws://10.1.0.{i}:1")).collect();
        assert_eq!(
            direct_candidate_urls(&many, &peers, "n", |_| true).len(),
            MAX_DIRECT_CANDIDATE_URLS
        );
        let lan: Vec<String> = (0..12).map(|i| format!("10.2.0.{i}")).collect();
        let lan: Vec<&str> = lan.iter().map(String::as_str).collect();
        let urls = direct_candidate_urls(&signed[..1], &[peer("n", 9, &lan)], "n", |_| true);
        assert_eq!(urls.len(), MAX_DIRECT_CANDIDATE_URLS);
        assert_eq!(urls[7], "ws://10.2.0.6:9");
    }

    #[test]
    fn exclude_self_by_node_or_instance() {
        let peers = vec![
            Record {
                node_id: "me".into(),
                ..Default::default()
            },
            Record {
                instance: "me".into(),
                ..Default::default()
            },
            Record {
                instance: "me".into(),
                node_id: "you".into(),
                ..Default::default()
            },
        ];
        let left = exclude_self(peers, "me");
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].node_id, "you");
    }
}
