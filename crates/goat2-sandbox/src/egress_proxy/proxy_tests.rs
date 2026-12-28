use std::io::{BufRead, BufReader};
use std::net::{IpAddr, SocketAddr};
use std::sync::Mutex;

use super::*;
use crate::policy::NetworkPolicy;

fn rules(hosts: &[&str], ports: &[u16]) -> EgressRules {
    EgressRules::from_policy(&NetworkPolicy::Allowlist {
        hosts: hosts.iter().map(|host| (*host).to_owned()).collect(),
        ports: ports.to_vec(),
    })
    .unwrap()
}

fn start(rules: EgressRules, dialer: Dialer) -> EgressProxy {
    EgressProxy::run(ProxyServer::with_dialer(
        rules,
        ProxyToken::random().unwrap(),
        dialer,
    ))
    .unwrap()
}

fn credential(proxy: &EgressProxy) -> String {
    format!(
        "Proxy-Authorization: Basic {}\r\n",
        String::from_utf8(proxy.server.token.basic.clone()).unwrap()
    )
}

/// Send "raw" and read until the proxy closes.
fn talk(proxy: &EgressProxy, raw: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", proxy.port())).unwrap();
    stream.write_all(raw.as_bytes()).unwrap();
    let mut said = Vec::new();
    let _ = stream.read_to_end(&mut said);
    String::from_utf8_lossy(&said).into_owned()
}

fn status(proxy: &EgressProxy, raw: &str) -> String {
    talk(proxy, raw)
        .split(' ')
        .nth(1)
        .unwrap_or("none")
        .to_owned()
}

/// A server that answers each connection with what it received up to the first empty line and "body" bytes.
fn echo(body: usize) -> (SocketAddr, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(&stream);
            let mut got = String::new();
            while reader.read_line(&mut got).is_ok_and(|n| n > 2) {}
            let mut rest = vec![0; body];
            reader.read_exact(&mut rest).unwrap();
            got.push_str(&String::from_utf8(rest).unwrap());
            // Anything the proxy wrongly forwards behind the body shows up here.
            stream
                .set_read_timeout(Some(Duration::from_millis(100)))
                .unwrap();
            let mut more = Vec::new();
            let _ = reader.read_to_end(&mut more);
            got.push_str(&String::from_utf8_lossy(&more));
            log.lock().unwrap().push(got);
            let _ = write!(&stream, "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nhi");
        }
    });
    (address, seen)
}

#[test]
fn a_tunnel_and_a_plain_request_reach_a_listed_host() {
    let (address, seen) = echo(3);
    let port = address.port();
    let proxy = start(
        rules(&["ok.test"], &[port]),
        Dialer::for_tests(
            move |name, _| {
                assert_eq!(name, "ok.test");
                Ok(vec![address])
            },
            |_| true,
        ),
    );
    let auth = credential(&proxy);
    let answer = talk(
        &proxy,
        &format!(
            "CONNECT ok.test:{port} HTTP/1.1\r\nHost: ok.test:{port}\r\n{auth}\r\nPOST / HTTP/1.1\r\nHost: ok.test:{port}\r\nContent-Length: 3\r\n\r\nabc"
        ),
    );
    assert!(
        answer.starts_with("HTTP/1.1 200 Connection established\r\n\r\nHTTP/1.1 200 OK"),
        "{answer}"
    );
    let answer = talk(
        &proxy,
        &format!(
            "POST http://ok.test:{port}/x HTTP/1.1\r\nHost: ok.test:{port}\r\n{auth}Content-Length: 3\r\n\r\nabcGET http://evil.test/ HTTP/1.1\r\n\r\n"
        ),
    );
    assert!(answer.ends_with("hi"), "{answer}");
    let seen = seen.lock().unwrap();
    assert_eq!(
        seen[0],
        format!("POST / HTTP/1.1\r\nHost: ok.test:{port}\r\nContent-Length: 3\r\n\r\nabc")
    );
    assert_eq!(
        seen[1],
        format!(
            "POST /x HTTP/1.1\r\nHost: ok.test:{port}\r\ncontent-length: 3\r\nconnection: close\r\n\r\nabc"
        ),
        "only the one checked request may travel on, without the credential"
    );
}

#[test]
fn refusals_come_before_any_lookup() {
    let lookups = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&lookups);
    let proxy = start(
        rules(&["ok.test"], &[443]),
        Dialer::for_tests(
            move |_, _| {
                count.fetch_add(1, Ordering::SeqCst);
                Ok(Vec::new())
            },
            |_| true,
        ),
    );
    let auth = credential(&proxy);
    for (raw, wanted) in [
        ("CONNECT ok.test:443 HTTP/1.1\r\n\r\n".to_owned(), "407"),
        (
            "CONNECT ok.test:443 HTTP/1.1\r\nProxy-Authorization: Basic Z29hdDp4\r\n\r\n"
                .to_owned(),
            "407",
        ),
        (
            format!("CONNECT evil.test:443 HTTP/1.1\r\nHost: evil.test:443\r\n{auth}\r\n"),
            "403",
        ),
        (
            format!("CONNECT ok.test:22 HTTP/1.1\r\nHost: ok.test:22\r\n{auth}\r\n"),
            "403",
        ),
        (
            format!("GET http://ok.test/ HTTP/1.1\r\nHost: ok.test\r\n{auth}\r\n"),
            "403",
        ),
        (
            format!("GET http://ok.test:22/ HTTP/1.1\r\nHost: ok.test:22\r\n{auth}\r\n"),
            "403",
        ),
        (
            format!("CONNECT 127.0.0.1:443 HTTP/1.1\r\nHost: 127.0.0.1:443\r\n{auth}\r\n"),
            "403",
        ),
        (
            format!(
                "GET http://ok.test:443/ HTTP/1.1\r\nHost: ok.test:443\r\n{auth}Transfer-Encoding: chunked\r\n\r\n"
            ),
            "400",
        ),
        (
            format!(
                "GET / HTTP/1.1\r\n{auth}X: {}\r\n\r\n",
                "a".repeat(MAX_HEAD_BYTES)
            ),
            "400",
        ),
    ] {
        assert_eq!(
            status(&proxy, &raw),
            wanted,
            "{}",
            &raw[..raw.len().min(90)]
        );
    }
    assert_eq!(lookups.load(Ordering::SeqCst), 0);
    assert_eq!(
        status(
            &proxy,
            &format!("CONNECT ok.test:443 HTTP/1.1\r\nHost: ok.test:443\r\n{auth}\r\n")
        ),
        "502"
    );
    assert_eq!(lookups.load(Ordering::SeqCst), 1);
}

#[test]
fn rebinding_answers_are_refused() {
    let (inside, seen) = echo(0);
    let port = inside.port();
    // The first lookup is mixed, later ones are private: neither may be connected to.
    let answers: Arc<Mutex<Vec<Vec<IpAddr>>>> = Arc::new(Mutex::new(vec![
        vec!["127.0.0.1".parse().unwrap()],
        vec!["::ffff:127.0.0.1".parse().unwrap()],
        vec!["1.1.1.1".parse().unwrap(), "127.0.0.1".parse().unwrap()],
    ]));
    let proxy = start(
        rules(&["ok.test"], &[port]),
        Dialer::for_tests(
            move |_, port| {
                let next = answers.lock().unwrap().pop().unwrap();
                Ok(next
                    .into_iter()
                    .map(|ip| SocketAddr::new(ip, port))
                    .collect())
            },
            is_public_address,
        ),
    );
    let auth = credential(&proxy);
    for _ in 0..3 {
        assert_eq!(
            status(
                &proxy,
                &format!("CONNECT ok.test:{port} HTTP/1.1\r\nHost: ok.test:{port}\r\n{auth}\r\n")
            ),
            "403"
        );
    }
    assert!(seen.lock().unwrap().is_empty());
}

#[test]
fn a_name_is_looked_up_once_and_the_checked_address_is_used() {
    let (address, _) = echo(0);
    let lookups = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&lookups);
    let proxy = start(
        rules(&["ok.test"], &[address.port()]),
        Dialer::for_tests(
            move |_, _| {
                // A second lookup would lead somewhere else.
                Ok(match count.fetch_add(1, Ordering::SeqCst) {
                    0 => vec![address],
                    _ => vec!["127.0.0.1:1".parse().unwrap()],
                })
            },
            |_| true,
        ),
    );
    let auth = credential(&proxy);
    let answer = talk(
        &proxy,
        &format!(
            "GET http://ok.test:{0}/ HTTP/1.1\r\nHost: ok.test:{0}\r\n{auth}\r\n",
            address.port()
        ),
    );
    assert!(answer.ends_with("hi"), "{answer}");
    assert_eq!(lookups.load(Ordering::SeqCst), 1);
}

#[test]
fn this_machines_own_addresses_are_refused() {
    let proxy = start(rules(&["localhost"], &[443]), Dialer::system());
    let auth = credential(&proxy);
    assert_eq!(
        status(
            &proxy,
            &format!("CONNECT localhost:443 HTTP/1.1\r\nHost: localhost:443\r\n{auth}\r\n")
        ),
        "403"
    );
}

#[test]
fn one_client_too_many_waits_for_its_turn() {
    let proxy = start(
        rules(&["ok.test"], &[443]),
        Dialer::for_tests(|_, _| Ok(Vec::new()), |_| true),
    );
    let idle: Vec<TcpStream> = (0..MAX_WAITING)
        .map(|_| TcpStream::connect(("127.0.0.1", proxy.port())).unwrap())
        .collect();
    let until = Instant::now() + Duration::from_secs(10);
    while proxy.server.active() < MAX_WAITING && Instant::now() < until {
        // discipline-allow: test-fixed-sleep one step of a bounded poll
        std::thread::sleep(Duration::from_millis(10));
    }
    let auth = credential(&proxy);
    let ask = format!("CONNECT ok.test:443 HTTP/1.1\r\nHost: ok.test:443\r\n{auth}\r\n");
    std::thread::scope(|scope| {
        let late = scope.spawn(|| status(&proxy, &ask));
        // discipline-allow: test-fixed-sleep a window in which the late client must not be served
        std::thread::sleep(Duration::from_millis(200));
        assert!(!late.is_finished());
        assert_eq!(proxy.server.active(), MAX_WAITING);
        drop(idle);
        assert_eq!(late.join().unwrap(), "502");
    });
}

#[test]
fn a_dropped_proxy_stops_listening() {
    let proxy = start(rules(&["ok.test"], &[443]), Dialer::system());
    let port = proxy.port();
    assert!(
        proxy.url().starts_with("http://goat:")
            && proxy.url().ends_with(&format!("@127.0.0.1:{port}"))
    );
    assert!(!format!("{proxy:?}").contains(&proxy.server.token.hex));
    drop(proxy);
    let gone = (0..100).any(|_| {
        // discipline-allow: test-fixed-sleep one step of a bounded poll
        std::thread::sleep(Duration::from_millis(20));
        TcpStream::connect(("127.0.0.1", port)).is_err()
    });
    assert!(gone);
}

#[test]
fn base64_matches_the_standard_vectors() {
    for (plain, coded) in [
        ("", ""),
        ("f", "Zg=="),
        ("fo", "Zm8="),
        ("foo", "Zm9v"),
        ("foobar", "Zm9vYmFy"),
    ] {
        assert_eq!(base64(plain.as_bytes()), coded);
    }
}

/// The connection that is already there. On macOS it takes over that the listener does not wait.
fn accept_waiting(listener: &TcpListener) -> TcpStream {
    listener.set_nonblocking(true).unwrap();
    let (stream, _) = listener.accept().unwrap();
    stream.set_nonblocking(false).unwrap();
    stream
}

#[test]
fn tunnel_checks_every_head_including_early_bytes() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let port = address.port();
    let proxy = start(
        rules(&["ok.test"], &[port]),
        Dialer::for_tests(move |_, _| Ok(vec![address]), |_| true),
    );
    let mut client = TcpStream::connect(("127.0.0.1", proxy.port())).unwrap();
    let valid = format!(
        "POST / HTTP/1.1\r\nHost: ok.test:{port}\r\nContent-Length: 3\r\n\r\nabcGET /two HTTP/1.1\r\nHost: ok.test:{port}\r\n\r\n"
    );
    write!(client,"CONNECT ok.test:{port} HTTP/1.1\r\nHost: ok.test:{port}\r\n{}\r\n{valid}GET /three HTTP/1.1\r\nHost: other.test\r\n\r\n",credential(&proxy)).unwrap();
    client.shutdown(Shutdown::Write).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut response = [0; 12];
    client.read_exact(&mut response).unwrap();
    assert_eq!(&response, b"HTTP/1.1 200");
    let mut upstream = accept_waiting(&listener);
    upstream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut got = String::new();
    upstream.read_to_string(&mut got).unwrap();
    assert_eq!(got, valid);
}

#[test]
fn ending_the_launch_revokes_established_plaintext_tunnel() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let port = address.port();
    let proxy = start(
        rules(&["ok.test"], &[port]),
        Dialer::for_tests(move |_, _| Ok(vec![address]), |_| true),
    );
    let mut client = TcpStream::connect(("127.0.0.1", proxy.port())).unwrap();
    let get = format!("GET / HTTP/1.1\r\nHost: ok.test:{port}\r\n\r\n");
    write!(
        client,
        "CONNECT ok.test:{port} HTTP/1.1\r\nHost: ok.test:{port}\r\n{}\r\n{get}",
        credential(&proxy)
    )
    .unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut response = [0; 12];
    client.read_exact(&mut response).unwrap();
    assert_eq!(&response, b"HTTP/1.1 200");
    let mut upstream = accept_waiting(&listener);
    upstream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut got = vec![0; get.len()];
    upstream.read_exact(&mut got).unwrap();
    assert_eq!(got, get.as_bytes());
    drop(proxy);
    client.write_all(get.as_bytes()).unwrap();
    assert_eq!(upstream.read(&mut got).unwrap(), 0);
}

fn tunnel_upload(payload: &[u8]) -> Vec<u8> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let port = address.port();
    let proxy = start(
        rules(&["ok.test"], &[port]),
        Dialer::for_tests(move |_, _| Ok(vec![address]), |_| true),
    );
    let mut client = TcpStream::connect(("127.0.0.1", proxy.port())).unwrap();
    write!(
        client,
        "CONNECT ok.test:{port} HTTP/1.1\r\nHost: ok.test:{port}\r\n{}\r\n",
        credential(&proxy)
    )
    .unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut response = [0; 12];
    client.read_exact(&mut response).unwrap();
    assert_eq!(&response, b"HTTP/1.1 200");
    let mut upstream = accept_waiting(&listener);
    upstream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    client.write_all(payload).unwrap();
    client.shutdown(Shutdown::Write).unwrap();
    let mut got = Vec::new();
    upstream.read_to_end(&mut got).unwrap();
    got
}

#[test]
fn a_short_record_prefix_never_enables_opaque_copy() {
    assert!(
        tunnel_upload(b"\x16\x03\x01\x00\x01\x01GET / HTTP/1.1\r\nHost: other.test\r\n\r\n")
            .is_empty()
    );
}

#[test]
fn a_client_hello_is_followed_only_by_framed_records() {
    let mut records = vec![22, 3, 1, 0, 45, 1, 0, 0, 41, 3, 3];
    records.extend([0; 32]);
    records.extend([0, 0, 2, 0, 47, 1, 0]);
    records.extend([23, 3, 3, 0, 3, 1, 2, 3]);
    assert_eq!(tunnel_upload(&records), records);
    let mut invalid = records.clone();
    invalid.extend(b"GET / HTTP/1.1\r\nHost: other.test\r\n\r\n");
    assert_eq!(tunnel_upload(&invalid), records);
}

#[test]
fn failed_launch_revokes_and_joins_the_listener_threads() {
    let server = ProxyServer::new(rules(&["ok.test"], &[443]), ProxyToken::random().unwrap());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let failed_launch = || -> Result<(), SandboxError> {
        let _guard = EgressProxy::with_listeners(Arc::clone(&server), vec![listener])?;
        Err(SandboxError::InvalidNetworkPolicy("launch refused".into()))
    };
    assert!(failed_launch().is_err());
    assert!(server.stopped.load(Ordering::SeqCst));
    assert_eq!(Arc::strong_count(&server), 1);
    assert!(TcpListener::bind(address).is_ok());
}
