//! The Go-written discovery corpus (`tests/vectors/discovery-*.json`, from
//! `pen/conformance-vectors/host/discovery_test.go`) replayed against the Rust port: packets encode byte-equal,
//! decode and parse to equal values, the cache, advertiser, MagicDNS lookups and dials, TLS and `addrs` answers
//! behave as Go does.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_pen_discovery::directaddrs;
use goat2_pen_discovery::magicdns::{self, Dialer, Family, Resolver};
use goat2_pen_discovery::mdns::Transport as _;
use goat2_pen_discovery::mdns::{
    self, Advertiser, AdvertiserOptions, Cache, MemoryBus, PacketSource, Prefix, Record,
};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::time::Instant;
use tokio_rustls::rustls;

fn load(file: &str) -> Value {
    let path = format!("{}/tests/vectors/{file}", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{path}: {e}"))
}

// Count distinct Go inputs so repeated fuzz mutations cannot hide a missing packet.
fn distinct_packets(cases: &[Value]) -> usize {
    cases
        .iter()
        .map(|c| s(&c["hex"]))
        .collect::<BTreeSet<_>>()
        .len()
}

fn unhex(s: &str) -> Vec<u8> {
    assert!(s.len().is_multiple_of(2), "odd hex {s}");
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex"))
        .collect()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_else(|| panic!("not a string: {v}"))
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| a.iter().map(|x| s(x).to_owned()).collect())
        .unwrap_or_default()
}

fn record_in(v: &Value) -> Record {
    Record {
        instance: s(&v["instance"]).to_owned(),
        node_id: s(&v["node"]).to_owned(),
        mesh_id: s(&v["mesh"]).to_owned(),
        host_name: s(&v["host"]).to_owned(),
        port: v["port"].as_u64().unwrap() as u16,
        version: s(&v["ver"]).to_owned(),
        caps: strings(&v["caps"]),
        addresses: strings(&v["addrs"])
            .iter()
            .map(|a| a.parse().unwrap())
            .collect(),
        txt: v["txt"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, x)| (k.clone(), s(x).to_owned()))
            .collect(),
        ttl: v["ttl"].as_u64().unwrap() as u32,
        observed_at: None,
    }
}

fn record_out(r: &Record) -> Value {
    json!({
        "instance": r.instance, "node": r.node_id, "mesh": r.mesh_id, "host": r.host_name, "port": r.port,
        "ver": r.version, "caps": r.caps, "addrs": r.addresses.iter().map(ToString::to_string).collect::<Vec<_>>(),
        "txt": r.txt.iter().collect::<BTreeMap<_, _>>(), "ttl": r.ttl,
    })
}

fn rrs_out(rrs: &[mdns::ResourceRecord]) -> Value {
    Value::Array(
        rrs.iter()
            .map(|rr| {
                json!({
                    "name": rr.name, "type": rr.rtype, "class": rr.class, "ttl": rr.ttl, "rdata": hex(&rr.rdata),
                    "target": rr.target,
                    "srv": rr.srv.as_ref().map(|s| json!({"priority": s.priority, "weight": s.weight, "port": s.port, "target": s.target})),
                    "txt": rr.txt.iter().map(|t| hex(t)).collect::<Vec<_>>(),
                    "addr": rr.addr.map(|a| a.to_string()).unwrap_or_default(),
                })
            })
            .collect(),
    )
}

fn message_out(m: &mdns::Message) -> Value {
    let h = m.header;
    json!({
        "header": [h.id, h.flags, h.qd_count, h.an_count, h.ns_count, h.ar_count],
        "questions": m.questions.iter().map(|q| json!({"name": q.name, "type": q.qtype, "class": q.class})).collect::<Vec<_>>(),
        "answers": rrs_out(&m.answers), "authorities": rrs_out(&m.authorities), "additionals": rrs_out(&m.additionals),
    })
}

#[test]
fn mdns_names_addresses_and_sources() {
    let v = load("discovery-mdns.json");
    for c in v["normalize"].as_array().unwrap() {
        assert_eq!(
            mdns::normalize_name(s(&c["in"])),
            s(&c["out"]),
            "normalize {c}"
        );
    }
    for c in v["full_instance"].as_array().unwrap() {
        assert_eq!(
            mdns::full_instance_name(s(&c["in"]), s(&c["arg"])),
            s(&c["out"]),
            "full instance {c}"
        );
    }
    for c in v["encode_name"].as_array().unwrap() {
        match mdns::encode_name(s(&c["in"])) {
            Ok(b) => assert_eq!(hex(&b), s(&c["out"]), "encode name {c}"),
            Err(e) => assert_eq!(e.go_name(), s(&c["err"]), "encode name {c}"),
        }
    }
    for c in v["peer_addr"].as_array().unwrap() {
        let ip: IpAddr = s(&c["in"]).parse().unwrap();
        assert_eq!(
            mdns::is_valid_peer_addr(ip),
            c["out"].as_bool().unwrap(),
            "peer addr {c}"
        );
    }
    for c in v["on_link_source"].as_array().unwrap() {
        let prefixes: Vec<Prefix> = strings(&c["prefixes"])
            .iter()
            .map(|p| p.parse().unwrap())
            .collect();
        let src = match s(&c["in"]) {
            "mem" => PacketSource::Other("mem".into()),
            a => PacketSource::Udp(a.parse().unwrap()),
        };
        assert_eq!(
            mdns::is_valid_on_link_source(&src, &prefixes),
            c["out"].as_bool().unwrap(),
            "on-link {c}"
        );
    }
}

#[test]
fn mdns_packets_encode_byte_equal() {
    let v = load("discovery-mdns.json");
    let builds = v["build"].as_array().unwrap();
    assert!(builds.len() >= 40);
    for c in builds {
        let rec = record_in(&c["record"]);
        let service = s(&c["service"]);
        let questions: Vec<mdns::Question> = c["questions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|q| mdns::Question {
                name: s(&q["name"]).to_owned(),
                qtype: q["type"].as_u64().unwrap() as u16,
                class: q["class"].as_u64().unwrap() as u16,
            })
            .collect();
        let ttl = c["ttl"].as_u64().unwrap() as u32;
        let got = match s(&c["kind"]) {
            "announce" => mdns::build_announcement(&rec, service, ttl),
            "goodbye" => mdns::build_goodbye(&rec, service),
            "legacy" => mdns::build_legacy_unicast_reply(
                c["query_id"].as_u64().unwrap() as u16,
                &questions,
                &rec,
                service,
                ttl,
            ),
            "query" => mdns::build_query(service),
            k => panic!("kind {k}"),
        };
        match got {
            Ok(b) => assert_eq!(hex(&b), s(&c["hex"]), "build {c}"),
            Err(e) => assert_eq!(e.go_name(), s(&c["err"]), "build {c}"),
        }
    }
}

#[test]
fn mdns_corpus_decodes_and_parses_equal() {
    let v = load("discovery-mdns.json");
    let msgs = v["messages"].as_array().unwrap();
    assert!(distinct_packets(msgs) >= 398);
    let now = Instant::now();
    let mut failures = Vec::new();
    for c in msgs {
        let pkt = unhex(s(&c["hex"]));
        let name = s(&c["name"]);
        match mdns::decode_message(&pkt) {
            Ok(m) => {
                if message_out(&m) != c["decoded"] {
                    failures.push(format!(
                        "{name}: decoded {} != {}",
                        message_out(&m),
                        c["decoded"]
                    ));
                }
                // Re-encoding a decoded message keeps every record's bytes: Go and Rust write RData as received.
                if c["err"] != "" {
                    failures.push(format!("{name}: Go failed with {}", c["err"]));
                }
            }
            Err(e) => {
                if e.go_name() != s(&c["err"]) {
                    failures.push(format!(
                        "{name}: decode error {} != {}",
                        e.go_name(),
                        c["err"]
                    ));
                }
            }
        }
        match mdns::parse_response(&pkt, "", now) {
            Ok(rs) => {
                let got = Value::Array(rs.iter().map(record_out).collect());
                if got != c["records"] {
                    failures.push(format!("{name}: records {got} != {}", c["records"]));
                }
            }
            Err(e) => {
                if e.go_name() != s(&c["parse_err"]) {
                    failures.push(format!(
                        "{name}: parse error {} != {}",
                        e.go_name(),
                        c["parse_err"]
                    ));
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} mismatches:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn mdns_re_encoding_decoded_packets_is_byte_equal() {
    // Packets Go itself wrote (announcements, goodbyes, legacy replies) round-trip through decode and encode.
    let v = load("discovery-mdns.json");
    for c in v["build"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["hex"] != "")
    {
        let pkt = unhex(s(&c["hex"]));
        let m = mdns::decode_message(&pkt).unwrap();
        assert_eq!(
            hex(&mdns::encode_message(&m).unwrap()),
            s(&c["hex"]),
            "round trip {c}"
        );
    }
}

#[test]
fn mdns_cache_scenarios_match_go() {
    let v = load("discovery-cache.json");
    for sc in v["scenarios"].as_array().unwrap() {
        let cache = Cache::with_mesh_filter(s(&sc["mesh_filter"]));
        let t0 = Instant::now();
        let at = |op: &Value| t0 + Duration::from_millis(op["at_ms"].as_u64().unwrap());
        for (i, op) in sc["ops"].as_array().unwrap().iter().enumerate() {
            let got = match s(&op["op"]) {
                "upsert" => json!(cache.upsert(&record_in(&op["record"]), at(op))),
                "peers" => Value::Array(
                    cache
                        .peers(at(op), s(&op["mesh"]))
                        .iter()
                        .map(record_out)
                        .collect(),
                ),
                "prune" => json!(cache.prune(at(op))),
                "take_requery" => json!(cache.take_requery_needed()),
                "set_mesh_filter" => {
                    cache.set_mesh_filter(s(&op["mesh"]));
                    Value::Null
                }
                "len" => json!(cache.len()),
                o => panic!("op {o}"),
            };
            assert_eq!(got, op["out"], "scenario {:?} op {i}: {op}", sc["name"]);
        }
    }
}

fn udp_or_mem(src: &str) -> PacketSource {
    match src {
        "mem" => PacketSource::Other("querier".into()),
        a => PacketSource::Udp(a.parse().unwrap()),
    }
}

/// The first packet the advertiser sent that is already in tr's inbox.
fn from_advertiser(tr: &mdns::MemoryTransport) -> Option<Vec<u8>> {
    while let Some((data, from)) = tr.try_recv() {
        if from == PacketSource::Other("advertiser".into()) {
            return Some(data);
        }
    }
    None
}

#[tokio::test]
async fn mdns_advertiser_replies_match_go() {
    let v = load("discovery-advertiser.json");
    let probe_src: SocketAddr = "10.255.0.250:40999".parse().unwrap();
    let probe_query = mdns::encode_message(&mdns::Message {
        header: mdns::Header {
            id: 0xABCD,
            ..Default::default()
        },
        questions: vec![mdns::Question {
            name: mdns::SERVICE_TYPE.into(),
            qtype: mdns::TYPE_PTR,
            class: 1,
        }],
        ..Default::default()
    })
    .unwrap();
    for c in v["cases"].as_array().unwrap() {
        let rec = record_in(&c["record"]);
        let bus = MemoryBus::new();
        let adv_t = Arc::new(bus.join("advertiser"));
        let clock = Arc::new(Mutex::new(Instant::now()));
        let opts = AdvertiserOptions {
            reannounce_interval: Duration::from_secs(3600),
            local_prefixes: strings(&c["prefixes"])
                .iter()
                .map(|p| p.parse().unwrap())
                .collect(),
            now: Some(Arc::new(move || {
                let mut g = clock.lock().unwrap();
                *g += Duration::from_secs(3600);
                *g
            })),
            ..Default::default()
        };
        let adv = Advertiser::new(rec.clone(), Arc::clone(&adv_t), opts).unwrap();
        adv.start().await.unwrap();
        let listener = bus.join("listener");
        let q = bus.join_with_addr(udp_or_mem(s(&c["src"])));
        let probe = bus.join_with_addr(PacketSource::Udp(probe_src));
        q.send_to(&unhex(s(&c["query"])), None).await.unwrap();
        // An advertiser never sends a record without an address, so then no reply can come at all; otherwise the
        // probe's reply proves the case's packet was handled first.
        if !rec.addresses.is_empty() {
            probe.send_to(&probe_query, None).await.unwrap();
            let mut buf = vec![0u8; 4096];
            tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    let (n, _) = probe.recv_from(&mut buf).await.unwrap();
                    if n >= 2 && buf[..2] == [0xAB, 0xCD] {
                        break;
                    }
                }
            })
            .await
            .expect("probe reply");
        }
        let (to, reply) = match from_advertiser(&q) {
            None => ("", Vec::new()),
            Some(got) => {
                if from_advertiser(&listener).as_ref() == Some(&got) {
                    ("multicast", got)
                } else {
                    ("unicast", got)
                }
            }
        };
        assert_eq!(to, s(&c["reply_to"]), "case {:?}", c["name"]);
        assert_eq!(hex(&reply), s(&c["reply"]), "case {:?}", c["name"]);
        adv.stop().await.unwrap();
    }
}

#[test]
fn magicdns_names_tailnet_and_queries() {
    let v = load("discovery-magicdns.json");
    for c in v["names"].as_array().unwrap() {
        let input = s(&c["in"]);
        let valid = magicdns::valid_name(input);
        assert_eq!(valid.is_some(), c["valid"].as_bool().unwrap(), "valid {c}");
        assert_eq!(valid.unwrap_or_default(), s(&c["valid_name"]), "valid {c}");
        match magicdns::split_host_port(input) {
            Ok((name, port)) => {
                assert!(c["split_ok"].as_bool().unwrap(), "split {c}");
                assert_eq!(
                    (name.as_str(), u64::from(port)),
                    (s(&c["split_name"]), c["split_port"].as_u64().unwrap())
                );
            }
            Err(_) => assert!(!c["split_ok"].as_bool().unwrap(), "split {c}"),
        }
    }
    for c in v["tailnet"].as_array().unwrap() {
        assert_eq!(
            magicdns::tailnet(s(&c["in"]).parse().unwrap()),
            c["out"].as_bool().unwrap(),
            "tailnet {c}"
        );
    }
    for c in v["queries"].as_array().unwrap() {
        let q = magicdns::build_query(
            s(&c["name"]),
            c["type"].as_u64().unwrap() as u16,
            c["id"].as_u64().unwrap() as u16,
        )
        .unwrap();
        assert_eq!(hex(&q), s(&c["hex"]), "query {c}");
    }
}

fn magic_kind(e: &magicdns::Error) -> &'static str {
    match e {
        magicdns::Error::InvalidName => "invalid_name",
        magicdns::Error::NotTailnet(_) => "not_tailnet",
        magicdns::Error::NotFound => "not_found",
        magicdns::Error::Timeout => "timeout",
        _ => "error",
    }
}

fn family(name: &str) -> Family {
    match name {
        "any" => Family::Any,
        "v4" => Family::V4,
        "v6" => Family::V6,
        f => panic!("family {f}"),
    }
}

/// The scripted resolver of the vectors: per query type, UDP replies in order and one TCP reply, ids set to the
/// query's, or to its bitwise complement with wrong_id (so a wrong id never collides with the drawn one).
async fn dns_server(plans: Value) -> SocketAddr {
    let (udp, tcp) = loop {
        let udp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        if let Ok(tcp) = TcpListener::bind(udp.local_addr().unwrap()).await {
            break (udp, tcp);
        }
    };
    let addr = udp.local_addr().unwrap();
    let plans = Arc::new(plans);
    fn qtype(q: &[u8]) -> &'static str {
        let mut i = 12;
        while let Some(&l) = q.get(i) {
            if l == 0 {
                break;
            }
            i += 1 + l as usize;
        }
        match q.get(i + 1..i + 3) {
            Some([0, 1]) => "A",
            Some([0, 28]) => "AAAA",
            _ => "",
        }
    }
    fn reply(q: &[u8], r: &Value) -> Vec<u8> {
        let mut b = unhex(s(&r["hex"]));
        if b.len() >= 2 && q.len() >= 2 {
            b[..2].copy_from_slice(&q[..2]);
            if r["wrong_id"].as_bool().unwrap_or(false) {
                b[0] = !q[0];
                b[1] = !q[1];
            }
        }
        b
    }
    let p = Arc::clone(&plans);
    tokio::spawn(async move {
        let mut buf = vec![0u8; 65535];
        while let Ok((n, from)) = udp.recv_from(&mut buf).await {
            let q = buf[..n].to_vec();
            if let Some(list) = p[qtype(&q)]["udp"].as_array() {
                for r in list {
                    let _ = udp.send_to(&reply(&q, r), from).await;
                }
            }
        }
    });
    tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        while let Ok((mut c, _)) = tcp.accept().await {
            let p = Arc::clone(&plans);
            tokio::spawn(async move {
                let mut lb = [0u8; 2];
                if c.read_exact(&mut lb).await.is_err() {
                    return;
                }
                let mut q = vec![0u8; u16::from_be_bytes(lb) as usize];
                if c.read_exact(&mut q).await.is_err() {
                    return;
                }
                let r = &p[qtype(&q)]["tcp"];
                if !r.is_null() {
                    let b = reply(&q, r);
                    let mut framed = (b.len() as u16).to_be_bytes().to_vec();
                    framed.extend_from_slice(&b);
                    let _ = c.write_all(&framed).await;
                }
            });
        }
    });
    addr
}

#[tokio::test]
async fn magicdns_lookups_match_go() {
    let v = load("discovery-magicdns.json");
    for c in v["lookups"].as_array().unwrap() {
        let server = dns_server(c["plans"].clone()).await;
        let resolver = Resolver {
            server: Some(server),
            timeout: Duration::from_millis(c["timeout_ms"].as_u64().unwrap()),
            retry: Duration::from_millis(100),
        };
        let res = resolver
            .lookup(s(&c["query"]), family(s(&c["family"])))
            .await;
        let (addrs, err) = match &res {
            Ok(a) => (a.iter().map(ToString::to_string).collect::<Vec<_>>(), ""),
            Err(e) => (Vec::new(), magic_kind(e)),
        };
        assert_eq!(
            addrs,
            strings(&c["addrs"]),
            "lookup {:?}: {res:?}",
            c["name"]
        );
        assert_eq!(err, s(&c["err"]), "lookup {:?}: {res:?}", c["name"]);
    }
}

#[tokio::test]
async fn magicdns_dials_match_go() {
    let v = load("discovery-magicdns.json");
    let sink = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let sink_addr = sink.local_addr().unwrap();
    tokio::spawn(async move { while sink.accept().await.is_ok() {} });
    for c in v["dials"].as_array().unwrap() {
        let lookup_addrs: Vec<IpAddr> = strings(&c["lookup"])
            .iter()
            .map(|a| a.parse().unwrap())
            .collect();
        let lookup_err = s(&c["lookup_err"]).to_owned();
        let attempts = Arc::new(Mutex::new(Vec::<String>::new()));
        let succeed_at = c["succeed_at"].as_i64().unwrap();
        let la = lookup_addrs.clone();
        let at = Arc::clone(&attempts);
        let dialer = Dialer {
            lookup: Some(Arc::new(move |_name, _family| {
                let la = la.clone();
                let err = lookup_err.clone();
                Box::pin(async move {
                    if err.is_empty() {
                        Ok(la)
                    } else {
                        Err(magicdns::Error::NotFound)
                    }
                })
            })),
            connect: Some(Arc::new(move |fam, addr| {
                let net = match fam {
                    Family::Any => "tcp",
                    Family::V4 => "tcp4",
                    Family::V6 => "tcp6",
                };
                let mut g = at.lock().unwrap();
                g.push(format!("{net} {}", directaddrs::canonical(addr)));
                let ok = g.len() as i64 - 1 == succeed_at;
                Box::pin(async move {
                    if ok {
                        TcpStream::connect(sink_addr).await
                    } else {
                        Err(io::Error::new(io::ErrorKind::ConnectionRefused, "refused"))
                    }
                })
            })),
            connect_timeout: Duration::ZERO,
        };
        let (addrs, err) = match s(&c["mode"]) {
            "resolve" => match dialer
                .resolve(s(&c["address"]), family(s(&c["family"])))
                .await
            {
                Ok(a) => (a.iter().map(ToString::to_string).collect(), String::new()),
                Err(e) => (Vec::new(), magic_kind(&e).to_owned()),
            },
            "dial" => match dialer.dial(s(&c["network"]), s(&c["address"])).await {
                Ok(_) => (Vec::new(), String::new()),
                Err(e) => (Vec::new(), magic_kind(&e).to_owned()),
            },
            "pinned" => {
                let pin = dialer.pinned(
                    s(&c["pin_name"]),
                    c["pin_port"].as_u64().unwrap() as u16,
                    &lookup_addrs,
                );
                match pin.dial(s(&c["network"]), s(&c["address"])).await {
                    Ok(_) => (Vec::new(), String::new()),
                    Err(e) => (Vec::new(), magic_kind(&e).to_owned()),
                }
            }
            m => panic!("mode {m}"),
        };
        assert_eq!(
            *attempts.lock().unwrap(),
            strings(&c["attempts"]),
            "dial {:?}",
            c["name"]
        );
        assert_eq!(addrs, strings(&c["addrs"]), "dial {:?}", c["name"]);
        assert_eq!(err, s(&c["err"]), "dial {:?}", c["name"]);
    }
}

#[tokio::test]
async fn magicdns_tls_dial_matches_go() {
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
    let v = load("discovery-tls.json");
    #[allow(deprecated)]
    // rustls 0.23.48+ deprecates ring::default_provider for lack of PQ; GOAT 2 pins ring.
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let leaf = CertificateDer::from(unhex(s(&v["leaf_der"])));
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(unhex(s(&v["leaf_pkcs8"]))));
    let server_cfg = rustls::ServerConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![leaf], key)
        .unwrap();
    let server_cfg = Arc::new(server_cfg);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = listener.local_addr().unwrap();
    // Every ClientHello's SNI, in arrival order, read before the handshake goes on.
    let (sni_tx, mut sni_rx) = tokio::sync::mpsc::unbounded_channel::<Option<String>>();
    tokio::spawn(async move {
        while let Ok((c, _)) = listener.accept().await {
            let (cfg, tx) = (Arc::clone(&server_cfg), sni_tx.clone());
            tokio::spawn(async move {
                let acceptor =
                    tokio_rustls::LazyConfigAcceptor::new(rustls::server::Acceptor::default(), c);
                if let Ok(start) = acceptor.await {
                    let _ = tx.send(start.client_hello().server_name().map(str::to_owned));
                    let _ = start.into_stream(cfg).await;
                }
            });
        }
    });
    let mut roots = rustls::RootCertStore::empty();
    roots
        .add(CertificateDer::from(unhex(s(&v["ca_der"]))))
        .unwrap();
    let test_ca = Arc::new(
        rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth(),
    );
    let dialer = Dialer {
        lookup: Some(Arc::new(|_, _| {
            Box::pin(async { Ok(vec!["100.64.0.9".parse().unwrap()]) })
        })),
        connect: Some(Arc::new(move |_, _| Box::pin(TcpStream::connect(server)))),
        connect_timeout: Duration::ZERO,
    };
    type Case<'a> = (&'a str, Option<Arc<rustls::ClientConfig>>, Option<&'a str>);
    let test_ca_again = Arc::clone(&test_ca);
    let cases: [Case; 4] = [
        ("test_ca", Some(Arc::clone(&test_ca)), None),
        (
            "test_ca_same_sni",
            Some(Arc::clone(&test_ca)),
            Some("NODE.tailnet.ts.net."),
        ),
        (
            "test_ca_other",
            Some(Arc::clone(&test_ca)),
            Some("other.tailnet.ts.net"),
        ),
        ("default_roots", None, None),
    ];
    for (name, cfg, sni) in cases {
        let res = dialer
            .dial_tls("tcp", "node.tailnet.ts.net:443", cfg, sni)
            .await;
        let got = if res.is_ok() { "ok" } else { "error" };
        assert_eq!(got, s(&v["results"][name]), "tls {name}: {:?}", res.err());
        // Every case but the other-name one (refused before any dial) reaches the server and names the MagicDNS
        // name, never the IP.
        if name != "test_ca_other" {
            assert_eq!(
                next_sni(&mut sni_rx).await.as_deref(),
                Some("node.tailnet.ts.net"),
                "tls {name}"
            );
        }
    }
    // A caller config with SNI turned off still sends the name, as Go always does.
    let mut no_sni = (*test_ca_again).clone();
    no_sni.enable_sni = false;
    let res = dialer
        .dial_tls(
            "tcp",
            "node.tailnet.ts.net:443",
            Some(Arc::new(no_sni)),
            None,
        )
        .await;
    assert!(res.is_ok(), "{:?}", res.err());
    assert_eq!(
        next_sni(&mut sni_rx).await.as_deref(),
        Some("node.tailnet.ts.net")
    );
}

/// The SNI of the next ClientHello the TLS test server read, within a bound.
async fn next_sni(rx: &mut tokio::sync::mpsc::UnboundedReceiver<Option<String>>) -> Option<String> {
    tokio::time::timeout(Duration::from_secs(10), rx.recv())
        .await
        .expect("a ClientHello")
        .expect("the server task")
}

fn addrs_kind(e: &directaddrs::Error) -> &'static str {
    match e {
        directaddrs::Error::TooMany(_) => "too_many",
        directaddrs::Error::NotCanonical(_) => "not_canonical",
        directaddrs::Error::OverBound => "over_bound",
        directaddrs::Error::NotOneLine => "not_one_line",
        directaddrs::Error::Json(_) => "json",
        directaddrs::Error::Version(_) => "version",
        directaddrs::Error::NoAddrs => "no_addrs",
        directaddrs::Error::BadAddr(_) => "bad_addr",
    }
}

#[test]
fn directaddrs_match_go() {
    let v = load("discovery-directaddrs.json");
    for c in v["valid_addr"].as_array().unwrap() {
        assert_eq!(
            directaddrs::valid_addr(s(&c["in"])),
            c["out"].as_bool().unwrap(),
            "valid {c}"
        );
    }
    for c in v["encode"].as_array().unwrap() {
        match directaddrs::encode_with_relays(&strings(&c["addrs"]), &strings(&c["relays"])) {
            Ok(b) => assert_eq!(hex(&b), s(&c["hex"]), "encode {c}"),
            Err(e) => assert_eq!(addrs_kind(&e), s(&c["err"]), "encode {c}"),
        }
    }
    let dec = v["decode"].as_array().unwrap();
    assert!(distinct_packets(dec) >= 462);
    let mut failures = Vec::new();
    for c in dec {
        let rec = unhex(s(&c["hex"]));
        let shown = String::from_utf8_lossy(&rec);
        match directaddrs::decode_with_relays(&rec) {
            Ok((addrs, relays)) => {
                let want_relays = if c["relays"].is_null() {
                    None
                } else {
                    Some(strings(&c["relays"]))
                };
                if c["err"] != "" || addrs != strings(&c["addrs"]) || relays != want_relays {
                    failures.push(format!("{shown:?}: got {addrs:?} {relays:?}, Go {c}"));
                }
            }
            Err(e) => {
                if addrs_kind(&e) != s(&c["err"]) {
                    failures.push(format!("{shown:?}: got {e}, Go {}", c["err"]));
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} mismatches:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
