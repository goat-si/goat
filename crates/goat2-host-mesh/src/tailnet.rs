//! "tailnet_peers_list" (Part 10 done condition 2: find the first Mac in the tailnet's device list): the online devices
//! on this machine's tailnet that are not members of this fleet, each with whether GOAT 2 answers there. GOAT 1 had no
//! tailnet peer list (`packages/tailscale/src/tailscale.ts:210-235` @ 916b5ccc1b2 reads only this machine), so this
//! follows the PRD, kept minimal (lane goat2_pen_connection_path_join slice 2). Tailscale is read as for
//! "identity_read" ([crate::identity::IdentityProbes]); "GOAT answers" means the device's Pen node answers its direct
//! listener's `GET /healthz` on this channel's port (pen/protocol/CONTRACT.md "Direct listener"), which every GOAT 2
//! machine runs by default and admits from tailnet addresses; a member is a device holding an address some member of
//! this mesh published in its `addrs` record (Pen `ls`).

use std::collections::HashSet;
use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{MAX_TAILNET_PEERS, TailnetOs, TailnetPeer, TailnetPeerList, TailscaleState};
use goat2_fleet::naming::{TailnetDevice, TailscaleRead};
use goat2_mesh::pen::PenChannel;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

/// One device's whole probe: connect, ask, read the answer.
pub const PROBE_TIMEOUT: Duration = Duration::from_millis(1500);
const HEALTHZ_ANSWER_CAP: u64 = 4096;

/// Pen's direct listener port for a channel (pen/internal/cli/common.go: `:47021`, Dev `:47022`).
pub fn direct_port(channel: PenChannel) -> u16 {
    match channel {
        PenChannel::Release => 47021,
        PenChannel::Dev => 47022,
    }
}

/// Whether GOAT 2 answers at an address (tests replace it; production asks Pen's direct listener).
pub trait GoatProbe: Send + Sync {
    fn goat_at(&self, addr: SocketAddr) -> Pin<Box<dyn Future<Output = bool> + Send>>;
}

/// `GET /healthz` on the device's Pen direct listener: `{"ok":true,"direct":true}` with status 200 is a GOAT 2 machine.
pub struct HealthzProbe;

impl GoatProbe for HealthzProbe {
    fn goat_at(&self, addr: SocketAddr) -> Pin<Box<dyn Future<Output = bool> + Send>> {
        Box::pin(async move {
            tokio::time::timeout(PROBE_TIMEOUT, healthz(addr))
                .await
                .unwrap_or(false)
        })
    }
}

async fn healthz(addr: SocketAddr) -> bool {
    let Ok(mut stream) = tokio::net::TcpStream::connect(addr).await else {
        return false;
    };
    let request = format!("GET /healthz HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    if stream.write_all(request.as_bytes()).await.is_err() {
        return false;
    }
    let mut answer = Vec::new();
    if (&mut stream)
        .take(HEALTHZ_ANSWER_CAP)
        .read_to_end(&mut answer)
        .await
        .is_err()
    {
        return false;
    }
    healthz_says_goat(&answer)
}

/// A 200 answer whose body is Pen's direct listener health line.
pub fn healthz_says_goat(answer: &[u8]) -> bool {
    let Some(split) = answer.windows(4).position(|w| w == b"\r\n\r\n") else {
        return false;
    };
    let (head, body) = (&answer[..split], &answer[split + 4..]);
    let status_ok = std::str::from_utf8(head)
        .ok()
        .and_then(|h| h.lines().next())
        .is_some_and(|line| {
            let mut words = line.split(' ');
            matches!(words.next(), Some("HTTP/1.1" | "HTTP/1.0")) && words.next() == Some("200")
        });
    let Ok(body) = serde_json::from_slice::<Value>(body.trim_ascii()) else {
        return false;
    };
    status_ok && body["ok"] == json!(true) && body["direct"] == json!(true)
}

/// The addresses this mesh's members published (Pen `ls`: each member's `addrs`, `ip:port` texts).
pub fn member_addresses(ls: &Value) -> HashSet<IpAddr> {
    ls.get("members")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|m| m.get("addrs").and_then(Value::as_array))
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(|a| a.parse::<SocketAddr>().ok())
        .map(|a| a.ip())
        .collect()
}

/// The devices to offer, before probing: online, not holding a member's address, with a usable name and address
/// (IPv4 first), at most [MAX_TAILNET_PEERS] (the first by name), as `(name, address)`.
pub fn candidates(devices: &[TailnetDevice], members: &HashSet<IpAddr>) -> Vec<(String, IpAddr)> {
    let mut out: Vec<(String, IpAddr)> = devices
        .iter()
        .filter(|d| d.online && !d.ips.iter().any(|ip| members.contains(ip)))
        .filter_map(|d| {
            let ip = d
                .ips
                .iter()
                .find(|ip| ip.is_ipv4())
                .or_else(|| d.ips.first())
                .copied()?;
            let name = clean_name(&d.host_name).unwrap_or_else(|| ip.to_string());
            Some((name, ip))
        })
        .collect();
    out.sort_by(|a, b| {
        a.0.to_lowercase()
            .cmp(&b.0.to_lowercase())
            .then(a.1.cmp(&b.1))
    });
    out.dedup_by(|a, b| a.1 == b.1);
    out.truncate(MAX_TAILNET_PEERS);
    out
}

fn clean_name(name: &str) -> Option<String> {
    let name = name.trim();
    (!name.is_empty()
        && name.chars().count() <= 256
        && !name
            .chars()
            .any(|c| c.is_control() || c == '\u{2028}' || c == '\u{2029}'))
    .then(|| name.to_owned())
}

/// "tailnet_peers_list": Tailscale's online peers that are not in this mesh, probed for GOAT 2 all at once (each
/// bounded by [PROBE_TIMEOUT]), GOAT machines first, then by name. Pen not running here: no member is known, so every
/// online peer is offered.
pub async fn list(
    data_dir: &Path,
    probes: Arc<dyn crate::identity::IdentityProbes>,
    goat: Arc<dyn GoatProbe>,
) -> TailnetPeerList {
    let read = tokio::task::spawn_blocking(move || probes.tailscale())
        .await
        .unwrap_or_else(|_| TailscaleRead::missing());
    if read.state != TailscaleState::Running {
        return TailnetPeerList {
            tailscale: read.state,
            peers: Vec::new(),
        };
    }
    let members = crate::identity::pen_ls(data_dir)
        .await
        .map(|ls| member_addresses(&ls))
        .unwrap_or_default();
    let port = direct_port(goat2_host_peer::pen::pen_node(data_dir).channel);
    let found = candidates(&read.peers, &members);
    // Each address's operating system, so code join can tell a computer that may answer once its person opens Add a
    // machine from a Windows one that never takes a code join (docs/design/pen-lan-off.md rule 4).
    let os_of = |ip: &IpAddr| {
        read.peers
            .iter()
            .find(|d| d.ips.contains(ip))
            .filter(|d| !d.os.is_empty())
            .map(|d| TailnetOs::from_tailscale(&d.os))
    };
    let answers = futures_util::future::join_all(
        found
            .iter()
            .map(|(_, ip)| goat.goat_at(SocketAddr::new(*ip, port))),
    )
    .await;
    let mut peers: Vec<TailnetPeer> = found
        .into_iter()
        .zip(answers)
        .map(|((name, ip), goat)| TailnetPeer {
            os: os_of(&ip),
            name,
            address: ip.to_string(),
            goat,
        })
        .collect();
    peers.sort_by(|a, b| {
        b.goat
            .cmp(&a.goat)
            .then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then(a.address.cmp(&b.address))
    });
    TailnetPeerList {
        tailscale: TailscaleState::Running,
        peers,
    }
}

#[cfg(test)]
#[path = "tailnet_tests.rs"]
mod tests;
