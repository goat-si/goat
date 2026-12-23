//! P2-F: op `direct.set` turns the direct listener on and off through `Daemon::install(&DiscoveryLane)` (lan,
//! off, tailnet, the v1.12 `lan` switch, an unknown mode, the verified-only gate), and the Windows rules: relay only
//! beyond loopback, and tailnet mode behind GOAT's `tailscale serve` route (added, named in `tailscale-serve.json`,
//! removed again; a port someone else serves is left alone). Every listener is checked over a real TCP socket.
#![cfg(unix)]

mod common;

use std::net::{SocketAddr, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::*;
use goat2_pen_node::StopReason;
use goat2_pen_node::discovery::rules::IfaceAddr;
use goat2_pen_node::discovery::{
    DiscoveryLane, DiscoveryOptions, ERR_NO_TAILNET, ERR_RELAY_ONLY, MdnsMode, SERVE_OWNER_FILE,
    probe_node,
};
use goat2_pen_proto::wire::ChannelTag;
use serde_json::{Value, json};

fn opts() -> DiscoveryOptions {
    let mut o = DiscoveryOptions::new(ChannelTag::Release);
    o.direct_lan = "127.0.0.1:0".into();
    o.mdns = MdnsMode::Off;
    o.windows = false;
    o.interfaces = Some(Arc::new(Vec::new));
    o.default_route = Some(Arc::new(|| None));
    o
}

fn parse(line: &[u8]) -> Value {
    serde_json::from_slice(line).unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(line)))
}

async fn set(sock: &std::path::Path, body: &str) -> Value {
    parse(&call_verified(sock, format!("{body}\n").as_bytes()).await)
}

fn refused(ap: SocketAddr) -> bool {
    TcpStream::connect_timeout(&ap, Duration::from_secs(1)).is_err()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn direct_set_turns_the_listener_on_and_off() {
    let s = scratch(&[]);
    let lane = DiscoveryLane::new(opts());
    let r = start(&s, s.options(), &[&lane]).await;
    let node = r.core.keys().node_id.clone();

    let st = set(&s.sock(), r#"{"op":"status"}"#).await;
    assert_eq!(
        (st["direct"].as_str(), st["directMode"].as_str()),
        (Some("off"), Some("off"))
    );
    let features: Vec<&str> = st["features"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f.as_str().unwrap())
        .collect();
    assert_eq!(features, ["direct.set/1", "direct.mode/1"]);
    // a client that skips the implementation check is served as well (Phase 4b)
    let off = call(&s.sock(), b"{\"op\":\"direct.set\",\"mode\":\"off\"}\n").await;
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&off).unwrap(),
        json!({"direct": "off", "directMode": "off"})
    );
    assert_eq!(r.core.direct().get().state, "off");

    let on = set(&s.sock(), r#"{"op":"direct.set","mode":"lan"}"#).await;
    let addr = on["direct"].as_str().unwrap().to_owned();
    assert!(addr.starts_with("127.0.0.1:"), "{on}");
    assert_eq!(on, json!({"direct": addr, "directMode": "lan"}));
    let ap: SocketAddr = addr.parse().unwrap();
    assert_eq!(probe_node(ap, &node).await, Ok(()));
    let st = set(&s.sock(), r#"{"op":"status"}"#).await;
    assert_eq!(st["direct"], json!(addr));
    let mut snap = Client::verified(&s.sock()).await;
    snap.send(b"{\"op\":\"watch.snapshot\"}\n").await;
    let frame = snap.json().await;
    assert_eq!(
        (frame["direct"].clone(), frame["directMode"].clone()),
        (json!(addr), json!("lan"))
    );
    // lan again keeps the listener that runs
    assert_eq!(
        set(&s.sock(), r#"{"op":"direct.set","mode":"lan"}"#).await["direct"],
        json!(addr)
    );

    let off = set(&s.sock(), r#"{"op":"direct.set","mode":"off"}"#).await;
    assert_eq!(off, json!({"direct": "off", "directMode": "off"}));
    assert!(refused(ap), "the listener closed before the answer");
    // snapshot watchers hear it
    let mut next = snap.json().await;
    while next["direct"] != "off" {
        next = snap.json().await;
    }
    assert_eq!(next["directMode"], "off");
    assert!(next["gen"].as_u64().unwrap() > frame["gen"].as_u64().unwrap());

    assert_eq!(
        set(&s.sock(), r#"{"op":"direct.set","mode":"bogus"}"#).await,
        json!({"error": "direct.set: unknown mode \"bogus\" (off, tailnet or lan)"})
    );
    let legacy = set(&s.sock(), r#"{"op":"direct.set","lan":true}"#).await;
    assert_eq!(legacy["directMode"], "lan");
    let ap2: SocketAddr = legacy["direct"].as_str().unwrap().parse().unwrap();
    assert_eq!(probe_node(ap2, &node).await, Ok(()));

    // tailnet: never the wildcard or LAN listener; with no Tailscale address it waits on its relays
    let tn = set(&s.sock(), r#"{"op":"direct.set","mode":"tailnet"}"#).await;
    assert_eq!(
        tn,
        json!({"direct": "failed", "directError": ERR_NO_TAILNET, "directErrorCode": "no_tailnet", "directMode": "tailnet"})
    );
    assert!(refused(ap2));

    assert_eq!(
        call_verified(&s.sock(), b"{\"op\":\"stop\"}\n").await,
        b"{\"ok\":true}\n"
    );
    let why = tokio::time::timeout(WAIT, r.task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(why, StopReason::Stopped);
}

/// A fake Tailscale CLI over one serve config.
#[derive(Clone, Default)]
struct FakeTailscale {
    config: Arc<Mutex<Value>>,
    calls: Arc<Mutex<Vec<Vec<String>>>>,
}

impl FakeTailscale {
    fn run(&self, args: &[String]) -> Result<Vec<u8>, String> {
        self.calls.lock().unwrap().push(args.to_vec());
        let mut c = self.config.lock().unwrap();
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        match a.as_slice() {
            ["serve", "status", "--json"] => Ok(serde_json::to_vec(&*c).unwrap()),
            ["serve", "--bg", tcp, to] => {
                let port = tcp.strip_prefix("--tcp=").unwrap();
                let target = to.strip_prefix("tcp://").unwrap();
                if !c.is_object() {
                    *c = json!({});
                }
                let tcp_map = c.as_object_mut().unwrap().entry("TCP").or_insert(json!({}));
                tcp_map[port] = json!({"TCPForward": target});
                Ok(Vec::new())
            }
            ["serve", tcp, "off"] => {
                let port = tcp.strip_prefix("--tcp=").unwrap();
                if let Some(m) = c.get_mut("TCP").and_then(Value::as_object_mut) {
                    m.remove(port);
                }
                Ok(Vec::new())
            }
            _ => Err(format!("unexpected tailscale call {a:?}")),
        }
    }

    fn handler(&self, port: u16) -> Value {
        self.config.lock().unwrap()["TCP"][port.to_string()].clone()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn windows_is_relay_only_and_tailnet_runs_behind_tailscale_serve() {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let fake = FakeTailscale::default();
    let mut o = opts();
    o.windows = true;
    o.direct_lan = format!(":{port}");
    o.interfaces = Some(Arc::new(|| {
        vec![
            IfaceAddr::new("Wi-Fi", 1500, "192.168.1.4".parse().unwrap()),
            IfaceAddr::new("Tailscale", 1280, "100.101.102.103".parse().unwrap()),
        ]
    }));
    let f = fake.clone();
    o.tailscale = Some(Arc::new(move |args| {
        let r = f.run(&args);
        Box::pin(async move { r })
    }));
    let s = scratch(&[]);
    let lane = DiscoveryLane::new(o);
    let r = start(&s, s.options(), &[&lane]).await;
    let st = set(&s.sock(), r#"{"op":"status"}"#).await;
    assert!(
        st["features"]
            .as_array()
            .unwrap()
            .contains(&json!("direct.serve/1"))
    );

    // lan on Windows: never beyond loopback
    let lan = set(&s.sock(), r#"{"op":"direct.set","mode":"lan"}"#).await;
    assert_eq!(
        lan,
        json!({"direct": "failed", "directError": ERR_RELAY_ONLY, "directErrorCode": "windows_relay_only", "directMode": "lan"})
    );
    let backend: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    assert!(refused(backend));

    // tailnet: a loopback backend fronted by GOAT's route on the Tailscale address
    let tn = set(&s.sock(), r#"{"op":"direct.set","mode":"tailnet"}"#).await;
    assert_eq!(
        tn,
        json!({"direct": format!("100.101.102.103:{port}"), "directMode": "tailnet"})
    );
    assert_eq!(
        fake.handler(port),
        json!({"TCPForward": format!("127.0.0.1:{port}")})
    );
    let owner = std::fs::read_to_string(s.path(SERVE_OWNER_FILE)).unwrap();
    assert!(owner.contains(&format!("\"port\": {port}")), "{owner}");
    assert_eq!(probe_node(backend, &r.core.keys().node_id).await, Ok(()));

    // off removes the route it added and closes the backend
    let off = set(&s.sock(), r#"{"op":"direct.set","mode":"off"}"#).await;
    assert_eq!(off, json!({"direct": "off", "directMode": "off"}));
    assert_eq!(fake.handler(port), Value::Null);
    assert!(!s.path(SERVE_OWNER_FILE).exists());
    assert!(refused(backend));

    // a port someone else serves: left as it is, nothing listens
    *fake.config.lock().unwrap() = json!({"TCP": {port.to_string(): {"HTTPS": true}}});
    let before = fake.calls.lock().unwrap().len();
    let taken = set(&s.sock(), r#"{"op":"direct.set","mode":"tailnet"}"#).await;
    assert_eq!(taken["direct"], "failed");
    assert_eq!(
        taken["directError"],
        json!(format!(
            "tailscale serve already has a handler on TCP port {port} that GOAT did not set up; GOAT left it as it is and this machine uses its relays"
        ))
    );
    assert_eq!(fake.handler(port), json!({"HTTPS": true}));
    assert!(refused(backend));
    let changes: Vec<Vec<String>> = fake.calls.lock().unwrap()[before..]
        .iter()
        .filter(|c| c[1] != "status")
        .cloned()
        .collect();
    assert!(
        changes.is_empty(),
        "GOAT changed a route it did not add: {changes:?}"
    );
    assert!(!s.path(SERVE_OWNER_FILE).exists());
    assert_eq!(
        call_verified(&s.sock(), b"{\"op\":\"stop\"}\n").await,
        b"{\"ok\":true}\n"
    );
    tokio::time::timeout(WAIT, r.task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}
