//! tailnet_peers_list: candidate selection, the health answer, member addresses, and the whole list against fixed
//! probes, a scripted Pen control socket and a real loopback health listener.

use std::collections::HashSet;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};

use goat2_contracts::TailscaleState;
use goat2_fleet::naming::{TailnetDevice, TailscaleRead};
use serde_json::json;
#[cfg(unix)]
use tokio::io::{AsyncBufReadExt as _, BufReader};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use super::*;
use crate::identity::IdentityProbes;

fn device(name: &str, ips: &[&str], online: bool) -> TailnetDevice {
    TailnetDevice {
        host_name: name.into(),
        dns_name: None,
        ips: ips.iter().map(|ip| ip.parse().unwrap()).collect(),
        online,
        os: String::new(),
    }
}

fn device_with_dns(name: &str, dns: Option<&str>, ips: &[&str], online: bool) -> TailnetDevice {
    TailnetDevice {
        host_name: name.into(),
        dns_name: dns.map(str::to_owned),
        ips: ips.iter().map(|ip| ip.parse().unwrap()).collect(),
        online,
        os: "macOS".into(),
    }
}

fn ip(s: &str) -> IpAddr {
    s.parse().unwrap()
}

#[test]
fn candidates_are_online_non_members_with_an_ipv4_first_sorted_and_capped() {
    let devices = vec![
        device("office-mac", &["fd7a:115c:a1e0::5", "100.64.0.5"], true),
        device("asleep", &["100.64.0.6"], false),
        device("member-box", &["100.64.0.7", "fd7a:115c:a1e0::7"], true),
        device("v6-only", &["fd7a:115c:a1e0::8"], true),
        device("no-address", &[], true),
        device("  ", &["100.64.0.9"], true),
        device("Build", &["100.64.0.10"], true),
    ];
    let members = HashSet::from([ip("fd7a:115c:a1e0::7")]);
    assert_eq!(
        candidates(&devices, &members),
        vec![
            ("100.64.0.9".to_owned(), ip("100.64.0.9")),
            ("Build".to_owned(), ip("100.64.0.10")),
            ("office-mac".to_owned(), ip("100.64.0.5")),
            ("v6-only".to_owned(), ip("fd7a:115c:a1e0::8")),
        ]
    );
    let many: Vec<TailnetDevice> = (0..100)
        .map(|i| device(&format!("m{i:03}"), &[&format!("100.64.1.{i}")], true))
        .collect();
    let picked = candidates(&many, &HashSet::new());
    assert_eq!(picked.len(), MAX_TAILNET_PEERS);
    assert_eq!(picked[0].0, "m000");
}

#[test]
fn only_pens_health_line_with_status_200_is_goat() {
    let ok = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 25\r\n\r\n{\"ok\":true,\"direct\":true}\n";
    assert!(healthz_says_goat(ok));
    for bad in [
        &b"HTTP/1.1 404 Not Found\r\n\r\n{\"ok\":true,\"direct\":true}"[..],
        b"HTTP/1.1 200 OK\r\n\r\n{\"ok\":true}",
        b"HTTP/1.1 200 OK\r\n\r\n<html>ok</html>",
        b"HTTP/1.1 200 OK\r\n\r\n{\"ok\":\"true\",\"direct\":true}",
        b"{\"ok\":true,\"direct\":true}",
        b"",
    ] {
        assert!(!healthz_says_goat(bad), "{}", String::from_utf8_lossy(bad));
    }
}

#[test]
fn member_addresses_come_from_every_members_addrs_record() {
    let ls = json!({"members": [
        {"nodeId": "a", "addrs": ["100.64.0.7:47021", "[fd7a:115c:a1e0::7]:47021"]},
        {"nodeId": "b"},
        {"nodeId": "c", "addrs": ["not an address", 5]},
    ]});
    assert_eq!(
        member_addresses(&ls),
        HashSet::from([ip("100.64.0.7"), ip("fd7a:115c:a1e0::7")])
    );
}

struct Tailnet(TailscaleRead);
impl IdentityProbes for Tailnet {
    fn tailscale(&self) -> TailscaleRead {
        self.0.clone()
    }
    fn system_full_name(&self) -> Option<String> {
        None
    }
    fn machine_label(&self) -> String {
        String::new()
    }
}

/// Answers yes at the given addresses and records every address asked.
struct GoatAt(HashSet<SocketAddr>, Arc<Mutex<Vec<SocketAddr>>>);
impl GoatProbe for GoatAt {
    fn goat_at(&self, addr: SocketAddr) -> Pin<Box<dyn Future<Output = bool> + Send>> {
        self.1.lock().unwrap().push(addr);
        let yes = self.0.contains(&addr);
        Box::pin(async move { yes })
    }
}

fn running(peers: Vec<TailnetDevice>) -> TailscaleRead {
    TailscaleRead {
        state: TailscaleState::Running,
        status_reason: goat2_fleet::naming::TailscaleStatusReason::Running,
        self_ipv4: None,
        magic_dns: None,
        https_serve_enabled: false,
        user_display_name: None,
        peer_host_names: peers.iter().map(|p| p.host_name.clone()).collect(),
        peers,
    }
}

/// A release Pen node whose `ls` names one other member with the given addrs record.
#[cfg(unix)]
fn pen_with_member(addrs: &[&str]) -> tempfile::TempDir {
    // A Unix socket path is short (SUN_LEN): this socket's folder is under /tmp (the AGENTS.md exception for sockets).
    let dir = tempfile::Builder::new()
        .prefix("p10tn")
        .tempdir_in("/tmp")
        .unwrap();
    std::fs::create_dir_all(dir.path().join("pen")).unwrap();
    std::fs::write(dir.path().join("pen/channel"), "release\n").unwrap();
    let listener = tokio::net::UnixListener::bind(dir.path().join("pen/control.sock")).unwrap();
    let addrs: Vec<String> = addrs.iter().map(|a| (*a).to_owned()).collect();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let addrs = addrs.clone();
            tokio::spawn(async move {
                let mut r = BufReader::new(stream);
                let mut line = String::new();
                if r.read_line(&mut line).await.is_err() {
                    return;
                }
                let answer = if line.contains("\"ls\"") {
                    json!({"self": "n1", "members": [
                        {"nodeId": "n1", "name": "here", "self": true},
                        {"nodeId": "n2", "name": "office", "self": false, "addrs": addrs},
                    ]})
                } else {
                    json!({"error": "unknown op"})
                };
                let mut w = r.into_inner();
                let mut bytes = serde_json::to_vec(&answer).unwrap();
                bytes.push(b'\n');
                let _ = w.write_all(&bytes).await;
            });
        }
    });
    dir
}

#[cfg(unix)]
#[tokio::test]
async fn the_list_offers_non_members_goat_first_and_probes_each_on_the_channels_port() {
    let pen = pen_with_member(&["100.64.0.7:47021"]);
    let asked = Arc::new(Mutex::new(Vec::new()));
    let goat = Arc::new(GoatAt(
        HashSet::from(["100.64.0.20:47021".parse().unwrap()]),
        asked.clone(),
    ));
    let probes = Arc::new(Tailnet(running(vec![
        device("aardvark-nas", &["100.64.0.30"], true),
        device("office", &["100.64.0.7"], true),
        device("studio", &["100.64.0.20", "fd7a:115c:a1e0::20"], true),
        device("phone", &["100.64.0.40"], false),
    ])));
    let got = list(pen.path(), probes, goat).await;
    assert_eq!(got.tailscale, TailscaleState::Running);
    let rows: Vec<(&str, &str, bool)> = got
        .peers
        .iter()
        .map(|p| (p.name.as_str(), p.address.as_str(), p.goat))
        .collect();
    assert_eq!(
        rows,
        vec![
            ("studio", "100.64.0.20", true),
            ("aardvark-nas", "100.64.0.30", false),
        ]
    );
    let mut asked = asked.lock().unwrap().clone();
    asked.sort();
    assert_eq!(
        asked,
        vec![
            "100.64.0.20:47021".parse::<SocketAddr>().unwrap(),
            "100.64.0.30:47021".parse().unwrap(),
        ]
    );
}

#[tokio::test]
async fn tailscale_off_lists_nothing_and_probes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let asked = Arc::new(Mutex::new(Vec::new()));
    for state in [TailscaleState::Stopped, TailscaleState::Missing] {
        let mut read = running(vec![device("studio", &["100.64.0.20"], true)]);
        read.state = state;
        let got = list(
            dir.path(),
            Arc::new(Tailnet(read)),
            Arc::new(GoatAt(HashSet::new(), asked.clone())),
        )
        .await;
        assert_eq!(got.tailscale, state);
        assert!(got.peers.is_empty());
    }
    assert!(asked.lock().unwrap().is_empty());
}

/// The real probe against a loopback listener: Pen's health line is GOAT, anything else (or nothing) is not.
#[tokio::test]
async fn the_health_probe_reads_pens_answer() {
    async fn serve(answer: &'static [u8]) -> SocketAddr {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let mut req = [0u8; 512];
                let n = s.read(&mut req).await.unwrap_or(0);
                assert!(req[..n].starts_with(b"GET /healthz HTTP/1.1\r\n"));
                let _ = s.write_all(answer).await;
            }
        });
        addr
    }
    let pen = serve(b"HTTP/1.1 200 OK\r\nContent-Length: 25\r\nConnection: close\r\n\r\n{\"ok\":true,\"direct\":true}").await;
    let other = serve(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nhi").await;
    let closed = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap()
    };
    assert!(HealthzProbe.goat_at(pen).await);
    assert!(!HealthzProbe.goat_at(other).await);
    assert!(!HealthzProbe.goat_at(closed).await);
}

#[test]
fn fleet_matcher_uses_4_tiers_excludes_self_and_fails_closed() {
    let self_peer = device_with_dns(
        "Workstation",
        Some("laptop.tail1.ts.net"),
        &["100.64.0.10"],
        true,
    );
    let by_ip = device_with_dns(
        "Localized Studio",
        Some("other.tail1.ts.net"),
        &["100.64.0.11"],
        true,
    );
    let by_dns = device_with_dns(
        "Localized Mini",
        Some("mini.tail1.ts.net"),
        &["100.64.0.12"],
        true,
    );
    let by_ssh = device_with_dns(
        "Localized Air",
        Some("air-box.tail1.ts.net"),
        &["100.64.0.13"],
        true,
    );
    let by_host = device_with_dns("DESKTOP-ABC", None, &["100.64.0.14"], true);
    let disagree = device_with_dns(
        "desktop-abc",
        Some("mini.tail1.ts.net"),
        &["100.64.0.15"],
        true,
    );
    let dup_a = device_with_dns("dup-node", None, &["100.64.0.16"], true);
    let dup_b = device_with_dns("dup-node", None, &["100.64.0.17"], true);
    let pen_name_collision =
        device_with_dns("lab", Some("lab.tail1.ts.net"), &["100.64.0.18"], true);

    let hints = vec![
        // Self must be excluded even if included in hints.
        FleetMemberMatchHint {
            device_id: "self-id".into(),
            pen_name: "laptop".into(),
            tailscale_ips: vec![ip("100.64.0.10")],
            tailscale_dns_name: Some("laptop.tail1.ts.net".into()),
            ssh_hostnames: vec![],
        },
        FleetMemberMatchHint {
            device_id: "dev-studio".into(),
            pen_name: "studio".into(),
            tailscale_ips: vec![ip("100.64.0.11")],
            tailscale_dns_name: None,
            ssh_hostnames: vec![],
        },
        FleetMemberMatchHint {
            device_id: "dev-mini".into(),
            pen_name: "mini".into(),
            tailscale_ips: vec![],
            tailscale_dns_name: None,
            ssh_hostnames: vec![],
        },
        FleetMemberMatchHint {
            device_id: "dev-air".into(),
            pen_name: "air".into(),
            tailscale_ips: vec![],
            tailscale_dns_name: None,
            ssh_hostnames: vec!["100.64.0.13".into()],
        },
        FleetMemberMatchHint {
            device_id: "dev-win".into(),
            pen_name: "desktop-abc".into(),
            tailscale_ips: vec![],
            tailscale_dns_name: None,
            ssh_hostnames: vec![],
        },
        FleetMemberMatchHint {
            device_id: "dev-dup".into(),
            pen_name: "dup-node".into(),
            tailscale_ips: vec![],
            tailscale_dns_name: None,
            ssh_hostnames: vec![],
        },
        // Member whose own MagicDNS differs from its Pen name must not tag an unjoined peer
        // that happens to share the Pen name.
        FleetMemberMatchHint {
            device_id: "dev-lab".into(),
            pen_name: "lab".into(),
            tailscale_ips: vec![],
            tailscale_dns_name: Some("workstation-lab.tail1.ts.net".into()),
            ssh_hostnames: vec![],
        },
    ];

    let matched = match_fleet_members(
        &[
            Some(&self_peer),
            Some(&by_ip),
            Some(&by_dns),
            Some(&by_ssh),
            Some(&by_host),
            Some(&disagree),
            Some(&dup_a),
            Some(&dup_b),
            Some(&pen_name_collision),
        ],
        Some("self-id"),
        &hints,
    );
    assert_eq!(
        matched,
        vec![
            None,                      // self excluded!
            Some("dev-studio".into()), // tier 1 IP
            Some("dev-mini".into()),   // tier 2 MagicDNS
            Some("dev-air".into()),    // tier 3 SSH HostName
            Some("dev-win".into()),    // tier 4 normalized HostName
            None, // tier 2 (dev-mini) vs tier 4 (dev-win) disagreed -> fail closed
            None, // 2-to-1 peer collision on dev-dup -> fail closed
            None, // 2-to-1 peer collision on dev-dup -> fail closed
            None, // dev-lab has its own distinct MagicDNS -> do not match by pen_name
        ]
    );
}
