use super::sidecar::{SidecarConfig, WifiEndpoint};
use super::tests::{
    AGENT_TOKEN, OP_TOKEN, UDID, find_python310_for_test, spawn_test_app, test_http,
};
use super::*;
use serde_json::{Value, json};
use std::net::Ipv4Addr;
use std::sync::atomic::AtomicUsize;

const PHONE: &str = "100.70.1.2";

/// A tailnet that a test can change, and how often it was asked.
#[derive(Clone, Default)]
struct Tailnet {
    peers: Arc<StdMutex<Vec<Ipv4Addr>>>,
    asked: Arc<AtomicUsize>,
    /// The tailnet does not answer.
    silent: Arc<AtomicBool>,
}

impl Tailnet {
    fn with_phone() -> Self {
        let tailnet = Self::default();
        tailnet.phone_online(true);
        tailnet
    }
    fn phone_online(&self, online: bool) {
        let phone = PHONE.parse().unwrap();
        *self.peers.lock().unwrap() = online.then_some(phone).into_iter().collect();
    }
    fn gate(&self) -> TailnetGate {
        let this = self.clone();
        TailnetGate::reading(move || {
            this.asked.fetch_add(1, Ordering::SeqCst);
            let peers = this.peers.lock().unwrap().clone();
            (!this.silent.load(Ordering::SeqCst)).then_some(peers)
        })
    }
}

#[tokio::test]
async fn an_address_of_the_range_counts_only_with_the_word_of_the_tailnet() {
    let tailnet = Tailnet::with_phone();
    let gate = tailnet.gate();
    let host = VerifiedWifiHost::tailnet(PHONE, &gate).await.unwrap();
    assert!(host.is_tailnet() && host.host() == PHONE);
    // Another address of the range: a carrier, a cloud, or a laptop of the same tailnet.
    for bad in [
        "100.70.1.3",
        "100.100.100.100",
        "100.115.92.1",
        "100.63.255.255",
        "100.128.0.1",
        "192.168.1.5",
        "8.8.8.8",
        "fd7a:115c:a1e0::1",
        "phone.example",
        "",
    ] {
        tailnet.peers.lock().unwrap().extend(
            ["100.100.100.100", "100.115.92.1", "8.8.8.8"]
                .map(|ip| ip.parse::<Ipv4Addr>().unwrap()),
        );
        let refused = VerifiedWifiHost::tailnet(bad, &gate).await;
        assert!(
            matches!(refused, Err(PhysicalIosError::RemoteVpnBlocked)),
            "{bad}"
        );
    }
    // Pairing asks each time; a later use accepts an answer that is fresh enough.
    tailnet.phone_online(false);
    assert!(VerifiedWifiHost::tailnet(PHONE, &gate).await.is_err());
    tailnet.phone_online(true);
    let asked = tailnet.asked.load(Ordering::SeqCst);
    let ip = PHONE.parse().unwrap();
    assert!(!gate.admits(ip, Duration::from_secs(30)).await);
    assert_eq!(tailnet.asked.load(Ordering::SeqCst), asked);
    assert!(gate.admits(ip, Duration::ZERO).await);
    // No answer admits nothing and is not remembered.
    let gate = tailnet.gate();
    tailnet.silent.store(true, Ordering::SeqCst);
    assert!(!gate.admits(ip, Duration::from_secs(30)).await);
    tailnet.silent.store(false, Ordering::SeqCst);
    assert!(gate.admits(ip, Duration::from_secs(30)).await);
    // The local network needs no tailnet, and the tailnet's IPv6 block is not local.
    assert!(!VerifiedWifiHost::lan("fd00::1").unwrap().is_tailnet());
    assert!(VerifiedWifiHost::lan("fd7a:115c:a1e0::1").is_err());
}

/// A bridge that answers pairing the way "reply" says and keeps the address headers it gets.
fn fake_bridge(python: &str, dir: &std::path::Path, reply: &Value) -> SidecarConfig {
    let script = dir.join("bridge.py");
    let source = r#"
import http.server, json, os, sys
log = os.environ["FAKE_LOG"]
class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def go(self):
        body = self.rfile.read(int(self.headers.get("content-length", 0)))
        action = self.path.split("/")[-1]
        if self.path.startswith("/devices/"):
            with open(log, "a") as f:
                f.write(json.dumps([action, self.headers.get("x-goat-wifi-host"),
                    self.headers.get("x-goat-tailnet-port"), json.loads(body or b"null")]) + "\n")
        out = os.environ["FAKE_REPLY"] if action == "pair-wifi" else '{"ok":true,"apps":[]}'
        self.send_response(200); self.send_header("content-length", str(len(out))); self.end_headers()
        self.wfile.write(out.encode())
    do_GET = do_POST = go
s = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)
print(json.dumps({"v": 1, "ready": True, "port": s.server_port, "nonce": os.environ["GOAT_PHYSICAL_IOS_READY_NONCE"]}), flush=True)
s.serve_forever()
"#;
    std::fs::write(&script, source).unwrap();
    SidecarConfig {
        data_dir: dir.to_path_buf(),
        install_mjpeg_fallback: false,
        python_override: Some(python.into()),
        script_override: Some(script),
        extra_env: vec![
            (
                "FAKE_LOG".into(),
                dir.join("log").to_string_lossy().into_owned(),
            ),
            ("FAKE_REPLY".into(), reply.to_string()),
        ],
    }
}

fn requests(dir: &std::path::Path) -> Vec<Value> {
    let log = std::fs::read_to_string(dir.join("log")).unwrap_or_default();
    log.lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[tokio::test]
async fn a_verified_tailnet_address_travels_with_its_port_and_ends_with_the_peer() {
    let Some(python) = find_python310_for_test().await else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let paired = json!({"udid": UDID, "paired": true, "address": PHONE, "tailnetPort": 49210});
    let config = fake_bridge(python, dir.path(), &paired);
    let tailnet = Tailnet::with_phone();
    let backend = SidecarBackend::new(config)
        .unwrap()
        .with_tailnet(tailnet.gate());
    let host = VerifiedWifiHost::tailnet(PHONE, &tailnet.gate())
        .await
        .unwrap();
    backend
        .pair_verified_wifi(UDID, Some(&host), false)
        .await
        .unwrap();
    backend.list_apps(UDID).await.unwrap();
    let endpoint = backend.stream_ws_endpoint(UDID).await.unwrap();
    assert_eq!(endpoint.wifi_host.as_deref(), Some(PHONE));
    assert_eq!(endpoint.tailnet_port, Some(49210));
    // Red before: the port lived in the bridge only and was gone after it stopped.
    backend.stop_sidecar().await.unwrap();
    backend.list_apps(UDID).await.unwrap();
    let all = requests(dir.path());
    assert_eq!(all[0][3]["tailnet"], true);
    for request in &all[1..] {
        assert_eq!(
            json!([request[1], request[2]]),
            json!([PHONE, "49210"]),
            "{request}"
        );
    }

    // The phone left the tailnet: nothing goes to that address, and letting go still works.
    tailnet.phone_online(false);
    let away = backend.with_tailnet(tailnet.gate());
    let sent = requests(dir.path()).len();
    let refused = away.list_apps(UDID).await.err().unwrap();
    assert_eq!(refused.code(), "wifi_unavailable");
    assert!(away.stream_ws_endpoint(UDID).await.is_err());
    assert_eq!(requests(dir.path()).len(), sent);
    let asked = tailnet.asked.load(Ordering::SeqCst);
    away.close_tunnel(UDID).await.unwrap();
    assert_eq!(requests(dir.path()).pop().unwrap()[0], "close-tunnel");
    assert_eq!(
        tailnet.asked.load(Ordering::SeqCst),
        asked,
        "letting go does not wait for the tailnet"
    );

    // The person turned it off.
    assert!(away.forget_tailnet_host(UDID));
    away.list_apps(UDID).await.unwrap();
    assert_eq!(requests(dir.path()).pop().unwrap()[1], Value::Null);
    away.stop_sidecar().await.unwrap();
}

#[tokio::test]
async fn a_tailnet_address_is_kept_only_for_the_device_that_answered_there() {
    let Some(python) = find_python310_for_test().await else {
        return;
    };
    let tailnet = Tailnet::with_phone();
    let host = VerifiedWifiHost::tailnet(PHONE, &tailnet.gate())
        .await
        .unwrap();
    for reply in [
        json!({"udid": UDID, "paired": true, "address": PHONE}),
        json!({"udid": UDID, "paired": true, "address": null, "tailnetPort": 49210}),
        json!({"udid": UDID, "paired": true, "address": "100.70.1.3", "tailnetPort": 49210}),
        json!({"udid": UDID, "paired": false, "address": PHONE, "tailnetPort": 49210}),
        json!({"udid": "00008140-00FFFFFFFFFFFFFF", "paired": true, "address": PHONE, "tailnetPort": 1}),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let backend = SidecarBackend::new(fake_bridge(python, dir.path(), &reply)).unwrap();
        let answer = backend.pair_verified_wifi(UDID, Some(&host), false).await;
        assert!(answer.is_err(), "{reply}");
        assert_eq!(backend.get_wifi_host_for_test(UDID), None, "{reply}");
        backend.stop_sidecar().await.unwrap();
    }
}

#[tokio::test]
async fn only_a_person_who_allows_it_gets_a_tailnet_address() {
    let tailnet = Tailnet::with_phone();
    let backend = super::tests::FakePhysicalIosBackend::new();
    let (base, _, service, _, server) = spawn_test_app(backend).await;
    let pair = |token: &'static str, body: Value| {
        let url = format!("{base}/api/device/physical-ios/{UDID}/pair-wifi");
        async move {
            let response = test_http()
                .post(url)
                .header("Origin", "goat2://app")
                .bearer_auth(token)
                .json(&body)
                .send()
                .await
                .unwrap();
            response.json::<Value>().await.unwrap()["code"].clone()
        }
    };
    let allowed = json!({"wifiHost": PHONE, "allowTailnet": true});
    let agent = pair(AGENT_TOKEN, allowed.clone()).await;
    assert_eq!(agent, "operator_only");
    let renew = json!({"renewTrust": true});
    assert_eq!(pair(AGENT_TOKEN, renew).await, "operator_only");
    let silent = pair(OP_TOKEN, json!({"wifiHost": PHONE})).await;
    assert_eq!(silent, "remote_vpn_blocked");
    drop(service);
    server.abort();

    // A backend that knows the local network only refuses even a verified address.
    let backend = super::tests::FakePhysicalIosBackend::new();
    let service = PhysicalIosService::new(backend).with_tailnet(tailnet.gate());
    let request = PairWifiRequest {
        wifi_host: Some(PHONE.into()),
        allow_tailnet: true,
        renew_trust: false,
    };
    let refused = service.pair_wifi_as_asked(UDID, &request).await;
    assert_eq!(refused.err().unwrap().code(), "remote_vpn_blocked");
}

#[test]
fn turning_the_tailnet_off_keeps_a_local_address() {
    let mut hosts = BoundedWifiHosts::default();
    hosts.insert("A".into(), "192.168.1.5".into());
    let host = PHONE.to_owned();
    let tailnet_port = Some(49210);
    hosts.insert_endpoint("B".into(), WifiEndpoint { host, tailnet_port });
    assert!(!hosts.forget_tailnet("A"));
    assert!(hosts.forget_tailnet("B") && !hosts.forget_tailnet("B"));
    assert_eq!(hosts.get("A").as_deref(), Some("192.168.1.5"));
    assert_eq!((hosts.get("B"), hosts.len()), (None, 1));
}

#[cfg(feature = "native-rust-ios")]
#[tokio::test]
async fn the_native_helper_has_to_name_the_device_it_found_at_a_tailnet_address() {
    use super::native_backend_uds::parse_pair_wifi;
    let gate = Tailnet::with_phone().gate();
    let tailnet = VerifiedWifiHost::tailnet(PHONE, &gate).await.unwrap();
    let lan = VerifiedWifiHost::lan("192.168.1.5").unwrap();
    // The request sends "deviceId", so an answer that repeats it proves nothing.
    for echo in [json!({"udid": UDID}), json!({"deviceId": UDID}), json!({})] {
        assert!(parse_pair_wifi(UDID, &tailnet, &echo).is_err(), "{echo}");
    }
    assert!(parse_pair_wifi(UDID, &lan, &json!({"udid": UDID})).is_ok());
    let there = parse_pair_wifi(UDID, &tailnet, &json!({"verifiedUdid": UDID})).unwrap();
    assert_eq!(there.address.as_deref(), Some(PHONE));
    let elsewhere = json!({"verifiedUdid": UDID, "endpoint": "100.70.1.3"});
    assert!(parse_pair_wifi(UDID, &tailnet, &elsewhere).is_err());
}
