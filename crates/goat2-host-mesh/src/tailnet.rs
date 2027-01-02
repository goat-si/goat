//! "tailnet_peers_list" (Part 10 done condition 2: find the first Mac in the tailnet's device list): the online devices
//! on this machine's tailnet that are not members of this fleet, each with whether GOAT 2 answers there, plus
//! fail-closed 1:1 host-side fleet-member tagging for `DirectMode::Off` members that publish no Pen `addrs`.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{MAX_TAILNET_PEERS, TailnetOs, TailnetPeer, TailnetPeerList, TailscaleState};
use goat2_fleet::naming::{TailnetDevice, TailscaleRead};
use goat2_mesh::pen::{
    DialCandidate, DirectFailureReason, PenChannel, ProbeRacePolicy, execute_probe_race,
    plan_probe_race,
};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

/// One device's whole probe: connect, ask, read the answer.
pub const PROBE_TIMEOUT: Duration = Duration::from_millis(1500);
const HEALTHZ_ANSWER_CAP: u64 = 4096;

/// Remote fleet member metadata used strictly inside the host to tag already-connected tailnet peers
/// in `DirectMode::Off` with their authoritative `fleet_node_id`. Never contains this machine (self)
/// and never leaks SSH target addresses onto `TailnetPeer`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FleetMemberMatchHint {
    pub device_id: String,
    pub pen_name: String,
    pub tailscale_ips: Vec<IpAddr>,
    pub tailscale_dns_name: Option<String>,
    pub ssh_hostnames: Vec<String>,
}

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

fn first_label(s: &str) -> &str {
    s.trim().split('.').next().unwrap_or("")
}

fn name_key(name: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in name.trim().to_lowercase().chars() {
        if ch == '\'' || ch == '\u{2019}' {
            continue;
        }
        if ch.is_alphanumeric() {
            out.push(ch);
            prev_dash = false;
        } else if !out.is_empty() && !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TierOutcome {
    None,
    One(String),
    Ambiguous,
}

fn collapse_ids(ids: impl Iterator<Item = String>) -> TierOutcome {
    let mut unique: HashSet<String> = HashSet::new();
    for id in ids {
        unique.insert(id);
        if unique.len() > 1 {
            return TierOutcome::Ambiguous;
        }
    }
    match unique.into_iter().next() {
        Some(id) => TierOutcome::One(id),
        None => TierOutcome::None,
    }
}

fn match_single_device(
    device: &TailnetDevice,
    remote_members: &[&FleetMemberMatchHint],
) -> Option<String> {
    if remote_members.is_empty() {
        return None;
    }
    // Tier 1: Authoritative IP match (PeerHostStatus.tailscale_ipv4).
    let tier_ip = collapse_ids(
        remote_members
            .iter()
            .filter(|m| device.ips.iter().any(|ip| m.tailscale_ips.contains(ip)))
            .map(|m| m.device_id.clone()),
    );

    // Tier 2: MagicDNS name match. When a member already reports its own authoritative
    // Tailscale DNS name (or Tailscale IPs), never fall back to a heuristic `pen_name` match
    // against a different peer's MagicDNS label.
    let tier_dns = match device.dns_name.as_deref() {
        Some(dns) => {
            let dns_label = name_key(first_label(dns));
            collapse_ids(
                remote_members
                    .iter()
                    .filter(|m| {
                        let ip_ok = m.tailscale_ips.is_empty()
                            || device.ips.is_empty()
                            || device.ips.iter().any(|ip| m.tailscale_ips.contains(ip));
                        if !ip_ok {
                            return false;
                        }
                        match m.tailscale_dns_name.as_deref() {
                            Some(m_dns) => {
                                m_dns == dns
                                    || (!dns_label.is_empty()
                                        && name_key(first_label(m_dns)) == dns_label)
                            }
                            None => {
                                m.tailscale_ips.is_empty()
                                    && !dns_label.is_empty()
                                    && name_key(&m.pen_name) == dns_label
                            }
                        }
                    })
                    .map(|m| m.device_id.clone()),
            )
        }
        None => TierOutcome::None,
    };

    // Tier 3: Local ~/.ssh/config literal Host <pen_name> -> HostName resolving to peer IP or MagicDNS.
    let ip_strings: Vec<String> = device.ips.iter().map(ToString::to_string).collect();
    let tier_ssh = collapse_ids(
        remote_members
            .iter()
            .filter(|m| {
                m.ssh_hostnames.iter().any(|target| {
                    ip_strings.iter().any(|ip| ip == target)
                        || device.dns_name.as_deref().is_some_and(|dns| {
                            dns == target
                                || (!target.contains('.')
                                    && first_label(dns).eq_ignore_ascii_case(target))
                        })
                })
            })
            .map(|m| m.device_id.clone()),
    );

    // Tier 4: Unambiguous normalized HostName first-label match (only for members lacking
    // authoritative Tailscale IP / MagicDNS identity so a known different peer is never mis-tagged).
    let host_key = name_key(first_label(&device.host_name));
    let tier_host = if host_key.is_empty() {
        TierOutcome::None
    } else {
        collapse_ids(
            remote_members
                .iter()
                .filter(|m| {
                    m.tailscale_ips.is_empty()
                        && m.tailscale_dns_name.is_none()
                        && name_key(&m.pen_name) == host_key
                })
                .map(|m| m.device_id.clone()),
        )
    };

    // Fail-closed: if any tier matched multiple members ambiguously, or if two tiers disagree on
    // which member this peer belongs to, return None so we never suppress Connect on a guess.
    let mut chosen: Option<String> = None;
    for outcome in [tier_ip, tier_dns, tier_ssh, tier_host] {
        match outcome {
            TierOutcome::None => {}
            TierOutcome::Ambiguous => return None,
            TierOutcome::One(id) => match &chosen {
                None => chosen = Some(id),
                Some(prev) if prev == &id => {}
                Some(_) => return None,
            },
        }
    }
    chosen
}

/// Fail-closed 1:1 matching from selected tailnet candidates to remote fleet members (strictly
/// excluding `self_device_id`). If two distinct tailnet peers match the same `device_id`, both are
/// cleared to `None`.
pub fn match_fleet_members(
    devices: &[Option<&TailnetDevice>],
    self_device_id: Option<&str>,
    fleet_members: &[FleetMemberMatchHint],
) -> Vec<Option<String>> {
    let remote_members: Vec<&FleetMemberMatchHint> = fleet_members
        .iter()
        .filter(|m| !m.device_id.is_empty() && self_device_id != Some(m.device_id.as_str()))
        .collect();
    let mut matched: Vec<Option<String>> = devices
        .iter()
        .map(|d| d.and_then(|dev| match_single_device(dev, &remote_members)))
        .collect();
    let mut counts: HashMap<String, usize> = HashMap::new();
    for id in matched.iter().flatten() {
        *counts.entry(id.clone()).or_insert(0) += 1;
    }
    for slot in &mut matched {
        if let Some(id) = slot
            && counts.get(id).copied().unwrap_or(0) > 1
        {
            *slot = None;
        }
    }
    matched
}

/// "tailnet_peers_list": Tailscale's online peers that are not in this mesh, probed for GOAT 2 all at once (each
/// bounded by [PROBE_TIMEOUT]), GOAT machines first, then by name. Pen not running here: no member is known, so every
/// online peer is offered.
pub async fn list(
    data_dir: &Path,
    probes: Arc<dyn crate::identity::IdentityProbes>,
    goat: Arc<dyn GoatProbe>,
) -> TailnetPeerList {
    list_with_fleet(data_dir, probes, goat, None, &[]).await
}

/// Same as [list], additionally tagging already-connected remote fleet members (`DirectMode::Off`)
/// with their authoritative `fleet_node_id` via fail-closed 1:1 matching (never matching self).
pub async fn list_with_fleet(
    data_dir: &Path,
    probes: Arc<dyn crate::identity::IdentityProbes>,
    goat: Arc<dyn GoatProbe>,
    self_device_id: Option<&str>,
    fleet_members: &[FleetMemberMatchHint],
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
    let device_for: Vec<Option<&TailnetDevice>> = found
        .iter()
        .map(|(_, ip)| read.peers.iter().find(|d| d.ips.contains(ip)))
        .collect();
    let matched_ids = match_fleet_members(&device_for, self_device_id, fleet_members);
    let answers = futures_util::future::join_all(
        found
            .iter()
            .zip(device_for.iter())
            .zip(matched_ids.iter())
            .map(|(((_, primary_ip), device), fleet_node_id)| {
                let goat = goat.clone();
                let primary_ip = *primary_ip;
                let ips: Vec<IpAddr> = device
                    .map(|d| d.ips.clone())
                    .filter(|list| !list.is_empty())
                    .unwrap_or_else(|| vec![primary_ip]);
                let skip = fleet_node_id.is_some();
                async move {
                    if skip {
                        return (primary_ip, false);
                    }
                    let dial_candidates: Vec<DialCandidate> = ips
                        .iter()
                        .filter_map(|ip| {
                            let addr = SocketAddr::new(*ip, port);
                            DialCandidate::direct(&addr.to_string(), true)
                        })
                        .collect();
                    if dial_candidates.is_empty() {
                        let addr = SocketAddr::new(primary_ip, port);
                        return (primary_ip, goat.goat_at(addr).await);
                    }
                    let plan = plan_probe_race(
                        &dial_candidates,
                        ProbeRacePolicy {
                            max_parallel_direct: 1,
                            direct_head_start: Duration::ZERO,
                            direct_wave_stagger: Duration::from_millis(150),
                        },
                    );
                    let (winner, _) = execute_probe_race(plan, move |cand| {
                        let goat = Arc::clone(&goat);
                        async move {
                            let addr = cand
                                .endpoint
                                .strip_prefix("ws://")
                                .unwrap_or(&cand.endpoint)
                                .parse::<SocketAddr>()
                                .map_err(|_| DirectFailureReason::ProtocolError)?;
                            if goat.goat_at(addr).await {
                                Ok(addr.ip())
                            } else {
                                Err(DirectFailureReason::DialFailed)
                            }
                        }
                    })
                    .await;
                    match winner {
                        Some((_, ip)) => (ip, true),
                        None => (primary_ip, false),
                    }
                }
            }),
    )
    .await;
    let mut peers: Vec<TailnetPeer> = found
        .into_iter()
        .zip(device_for)
        .zip(matched_ids)
        .zip(answers)
        .map(
            |((((name, _primary_ip), device), fleet_node_id), (ip, goat))| TailnetPeer {
                os: device
                    .filter(|d| !d.os.is_empty())
                    .map(|d| TailnetOs::from_tailscale(&d.os)),
                dns_name: device.and_then(|d| d.dns_name.clone()),
                fleet_node_id,
                name,
                address: ip.to_string(),
                goat,
            },
        )
        .collect();
    peers.sort_by(|a, b| {
        a.fleet_node_id
            .is_some()
            .cmp(&b.fleet_node_id.is_some())
            .then(b.goat.cmp(&a.goat))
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
