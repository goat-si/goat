//! `relay check` against the Rust relay served in this process, and against relays that are down, hold every message or show a
//! certificate that ends soon. Go's cases: `pen/internal/cli/relaycheck_test.go`.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_relay::serve::server::{ServeOptions, TlsMode, serve_on};
use goat2_pen_relay::{CoreRelayFactory, NoHooks};
use goat2_pen_store::Home;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

use super::super::Io;
use super::run_with;
use goat2_pen_net::socket::NetEnv;

/// Relays and proxies of one test, on their own runtime (the check makes its own).
struct Net(tokio::runtime::Runtime);

impl Net {
    fn new() -> Net {
        Net(tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap())
    }

    /// The relay on a free loopback port, listening before this returns; origin names it when a proxy stands before it.
    fn relay(&self, tls: TlsMode, origin: impl FnOnce(u16) -> String) -> u16 {
        self.0.block_on(async {
            let ln = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = ln.local_addr().unwrap().port();
            let mut opts = ServeOptions::new("127.0.0.1:0", tls);
            opts.config.transport.public_origin = origin(port);
            tokio::spawn(async move {
                let never = std::future::pending::<()>();
                serve_on(
                    opts,
                    ln,
                    never,
                    |_| {},
                    Arc::new(NoHooks),
                    &CoreRelayFactory,
                )
                .await
                .unwrap();
            });
            port
        })
    }

    fn plain(&self) -> String {
        let port = self.relay(TlsMode::Plain, |_| String::new());
        format!("http://127.0.0.1:{port}")
    }
}

struct Ran {
    code: i32,
    out: String,
    err: String,
}

fn scratch() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("relaycheck-")
        .tempdir()
        .unwrap()
}

fn open(dir: &Path) -> Result<Home, String> {
    Home::open_dir_with(ChannelTag::Release, &dir.join("pen"), Some(dir)).map_err(|e| e.to_string())
}

fn check_on(dir: &Path, net: NetEnv, args: &[&str]) -> Ran {
    let open = || open(dir);
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
    let mut io = Io {
        channel: ChannelTag::Release,
        open: &open,
        out: &mut out,
        err: &mut err,
    };
    let code = run_with(&args, &mut io, || net);
    Ran {
        code,
        out: String::from_utf8(out).unwrap(),
        err: String::from_utf8(err).unwrap(),
    }
}

fn check(dir: &Path, args: &[&str]) -> Ran {
    check_on(dir, NetEnv::system(), args)
}

#[test]
fn a_working_relay_moves_bytes_both_ways_and_the_check_keeps_one_node() {
    let net = Net::new();
    let url = net.plain();
    let dir = scratch();
    let r = check(dir.path(), &[&url]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    let lines: Vec<&str> = r.out.lines().collect();
    assert_eq!(lines.len(), 2, "{}", r.out);
    assert!(
        lines[0].starts_with("ok: healthz ") && lines[0].ends_with(" ms"),
        "{}",
        r.out
    );
    assert!(
        lines[1].starts_with("ok: the check node uplinked in "),
        "{}",
        r.out
    );
    assert!(
        lines[1].contains(" ms; 64 KiB each way through the relay in "),
        "{}",
        r.out
    );
    assert_eq!(r.err, "");
    // its own node: the machine's identity is never made or used, and the next check is the same node
    let pen = dir.path().join("pen");
    assert!(!pen.join("identity.json").exists());
    let id = std::fs::read(pen.join("relay-check/identity.json")).unwrap();
    let again = check(dir.path(), &["--timeout", "20s", &format!("{url}/")]);
    assert_eq!(again.code, 0, "{}{}", again.out, again.err);
    assert_eq!(
        std::fs::read(pen.join("relay-check/identity.json")).unwrap(),
        id
    );
}

#[test]
fn a_relay_that_is_down_fails_before_the_home_is_opened() {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let dir = scratch();
    let r = check(
        dir.path(),
        &["--timeout", "5s", &format!("http://127.0.0.1:{port}")],
    );
    assert_eq!((r.code, r.out.as_str()), (1, ""), "{}", r.err);
    let get = format!("FAIL: healthz: Get \"http://127.0.0.1:{port}/healthz\": ");
    assert!(r.err.starts_with(&get), "{}", r.err);
    assert!(!dir.path().join("pen").exists());
}

/// Serves one fixed HTTP answer to every connection.
fn fixed(net: &Net, answer: &'static str) -> String {
    net.0.block_on(async {
        let ln = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", ln.local_addr().unwrap());
        tokio::spawn(async move {
            let mut open = Vec::new();
            while let Ok((mut s, _)) = ln.accept().await {
                read_head(&mut s).await;
                s.write_all(answer.as_bytes()).await.unwrap();
                // every socket stays open, so nothing here ends an answer but the answer itself
                open.push(s);
            }
        });
        url
    })
}

#[test]
fn only_a_200_with_ok_true_is_a_healthy_relay() {
    let net = Net::new();
    let dir = scratch();
    for (answer, status) in [
        (
            "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 11\r\n\r\n{\"ok\":true}",
            503,
        ),
        (
            "HTTP/1.1 200 OK\r\nContent-Length: 12\r\n\r\n{\"ok\":false}",
            200,
        ),
        ("HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello", 200),
        (
            "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/\r\nContent-Length: 0\r\n\r\n",
            302,
        ),
    ] {
        let url = fixed(&net, answer);
        let r = check(dir.path(), &["--timeout", "5s", &url]);
        assert_eq!((r.code, r.out.as_str()), (1, ""), "{answer}");
        assert_eq!(
            r.err,
            format!(
                "FAIL: healthz: {url}/healthz answered HTTP {status} without {{\"ok\":true}}\n"
            )
        );
    }
}

/// The served certificate's end is the operator's renewal alarm, so the check fails while there is time to act.
#[test]
fn a_certificate_that_ends_soon_fails_the_check() {
    let mut params = rcgen::CertificateParams::new(vec!["127.0.0.1".to_owned()]).unwrap();
    let end = chrono::Utc::now() + chrono::Duration::days(5);
    use chrono::Datelike as _;
    params.not_after = rcgen::date_time_ymd(end.year(), end.month() as u8, end.day() as u8);
    let key = rcgen::KeyPair::generate().unwrap();
    let cert = params.self_signed(&key).unwrap();
    let dir = scratch();
    let (cert_file, key_file) = (dir.path().join("cert.pem"), dir.path().join("key.pem"));
    std::fs::write(&cert_file, cert.pem()).unwrap();
    std::fs::write(&key_file, key.serialize_pem()).unwrap();
    let mut roots = rustls::RootCertStore::empty();
    roots.add(cert.der().clone()).unwrap();
    #[allow(deprecated)] // as goat2_pen_net::socket::default_tls: GOAT 2 pins ring
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let env = NetEnv::system().with_tls(Arc::new(tls));

    let net = Net::new();
    let mode = TlsMode::Files {
        cert: cert_file,
        key: key_file,
    };
    let port = net.relay(mode, |port| format!("wss://127.0.0.1:{port}"));
    let url = format!("https://127.0.0.1:{port}");
    let r = check_on(dir.path(), env.clone(), &[&url]);
    assert_eq!(r.code, 1, "{}{}", r.out, r.err);
    let want = format!(
        "FAIL: the certificate expires in 4 days ({}); renewal is overdue, see the relay's journal\n",
        end.format("%Y-%m-%d")
    );
    assert_eq!(r.err, want);
    assert!(
        r.out.contains("64 KiB each way"),
        "the round trip still ran: {}",
        r.out
    );
    let r = check_on(dir.path(), env, &["--min-cert-days", "3", &url]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(
        r.out.contains(&format!(
            "ok: certificate valid until {} (4 days)\n",
            end.format("%Y-%m-%d")
        )),
        "{}",
        r.out
    );
    // a relay whose certificate no root vouches for is refused
    let r = check(dir.path(), &[&url]);
    assert_eq!((r.code, r.out.as_str()), (1, ""));
    assert!(r.err.starts_with("FAIL: healthz: "), "{}", r.err);
}

/// The bytes of one HTTP head, its blank line included.
async fn read_head(s: &mut TcpStream) -> Vec<u8> {
    let mut head = Vec::new();
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") && s.read(&mut b).await.is_ok_and(|n| n == 1) {
        head.push(b[0]);
    }
    head
}

/// A proxy before a relay that passes healthz and the uplink and, once a client socket is up, nothing more to that client.
fn holding(net: &Net) -> String {
    let ln = net.0.block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
    let addr = ln.local_addr().unwrap();
    let port = net.relay(TlsMode::Plain, |_| format!("ws://{addr}"));
    net.0.spawn(async move {
        while let Ok((mut near, _)) = ln.accept().await {
            tokio::spawn(async move {
                let mut far = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
                let head = read_head(&mut near).await;
                far.write_all(&head).await.unwrap();
                if head.starts_with(b"GET /v1/client/") {
                    let answer = read_head(&mut far).await;
                    near.write_all(&answer).await.unwrap();
                    let _ = tokio::io::copy(&mut near, &mut far).await;
                } else {
                    let _ = tokio::io::copy_bidirectional(&mut near, &mut far).await;
                }
            });
        }
    });
    format!("http://{addr}")
}

#[test]
fn a_relay_that_stops_forwarding_ends_the_check_at_its_timeout() {
    let net = Net::new();
    let url = holding(&net);
    let dir = scratch();
    let r = check(dir.path(), &["--timeout", "3s", &url]);
    assert_eq!(r.code, 1, "{}{}", r.out, r.err);
    assert_eq!(
        r.err,
        "FAIL: the relay stopped moving data before --timeout\n"
    );
}

/// Two checks of one machine share the check node, and an uplink of the second would replace the first's (4409): the
/// second waits for the first, up to its timeout.
#[test]
fn a_second_check_waits_for_the_first() {
    let net = Net::new();
    let url = net.plain();
    let dir = scratch();
    assert_eq!(check(dir.path(), &[&url]).code, 0);
    let hold = Home::open_dir_with(
        ChannelTag::Release,
        &dir.path().join("pen/relay-check/hold"),
        Some(dir.path()),
    )
    .unwrap();
    let held = hold.lock().unwrap();
    let r = check(dir.path(), &["--timeout", "1s", &url]);
    assert_eq!(r.code, 1, "{}", r.out);
    assert_eq!(
        r.err,
        "FAIL: another goat2-pen relay check on this machine held the check node, or its keys, until --timeout\n"
    );
    drop(held);
    // the check that gave up left no lock behind, and two at once both pass
    std::thread::scope(|s| {
        let both = [(); 2].map(|()| s.spawn(|| check(dir.path(), &["--timeout", "60s", &url])));
        for r in both.map(|h| h.join().unwrap()) {
            assert_eq!(r.code, 0, "{}{}", r.out, r.err);
        }
    });
}

#[test]
fn a_bad_command_line_is_exit_2_and_touches_nothing() {
    let usage = "usage: goat2-pen relay check [--timeout 30s] [--min-cert-days 14] <relay URL>\n";
    let dir = scratch();
    for args in [
        &[][..],
        &["a", "b"],
        &["https://a.example", "--timeout", "1s"],
    ] {
        let r = check(dir.path(), args);
        assert_eq!(
            (r.code, r.out.as_str(), r.err.as_str()),
            (2, "", usage),
            "{args:?}"
        );
    }
    let flags = "Usage of relay check:\n  -min-cert-days int\n    \tfail when the TLS certificate expires sooner (default 14)\n  -timeout duration\n    \tgive up after this long (default 30s)\n";
    let r = check(dir.path(), &["--timeout", "soon", "https://a.example"]);
    assert_eq!(r.code, 2);
    assert_eq!(
        r.err,
        format!("invalid value \"soon\" for flag -timeout: parse error\n{flags}{usage}")
    );
    let r = check(dir.path(), &["-h"]);
    assert_eq!((r.code, r.err), (2, format!("{flags}{usage}")));
    let r = check(dir.path(), &["ftp://a.example"]);
    assert_eq!(
        (r.code, r.err.as_str()),
        (2, "goat2-pen relay check: wire: relay URL scheme \"ftp\"\n")
    );
    assert!(!dir.path().join("pen").exists());
}

/// The default time a check has is long enough that no test above depends on it.
#[test]
fn the_default_timeout_is_thirty_seconds() {
    assert_eq!(super::DEFAULT_TIMEOUT, "30s");
    assert_eq!(
        super::super::goflag::parse_duration("30s"),
        Some(Duration::from_secs(30).as_nanos() as i64)
    );
}

/// The answer is judged once it is whole, though the relay keeps the connection and the body open.
#[test]
fn a_health_answer_that_never_ends_does_not_hold_the_check() {
    let net = Net::new();
    let dir = scratch();
    for (answer, want) in [
        (
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nb\r\n{\"ok\":false\r\n1\r\n}\r\n",
            "200",
        ),
        ("HTTP/1.1 503 Busy\r\nContent-Length: 99\r\n\r\nno", "503"),
    ] {
        let url = fixed(&net, answer);
        let r = check(dir.path(), &["--timeout", "60s", &url]);
        assert_eq!(
            r.err,
            format!("FAIL: healthz: {url}/healthz answered HTTP {want} without {{\"ok\":true}}\n")
        );
    }
}
