//! P2-I: the dashboard on a live Rust node, over real sockets: op `dashboard` and the one-time token, the guard (Host,
//! Origin, bearer, refusals that close their connection), Go's body checks, the actions through the node's own control
//! socket (with and without the lane that serves the op), the state answer, the server id on every answer to a bearer,
//! the 16-connection cap and the idle timeout, `dashboard-stop`, and the close on the D7a fail-closed state and on the
//! daemon's stop. Every home is a scratch folder; the daemon's ready callback is awaited before any deadline.
#![cfg(unix)]

mod common;
#[path = "p2i_support.rs"]
mod p2i_support;

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use common::*;
use goat2_pen_node::control::fail_closed_line;
use goat2_pen_node::dashboard::{DASHBOARD_FILE, DashPending, DashboardLane, DashboardOptions};
use goat2_pen_node::membership::{LOCK_ON_REFUSED, MembershipLane, MembershipOptions};
use goat2_pen_node::runtime::ports::{LinkDriver, RelayPlan};
use goat2_pen_node::{Core, Install, Lane};
use p2i_support::*;
use serde_json::{Value, json};
use tokio::net::TcpStream;

async fn op(s: &Scratch, line: &str) -> Value {
    let l = call_verified(&s.sock(), format!("{line}\n").as_bytes()).await;
    serde_json::from_slice(&l).unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&l)))
}

/// Opens the dashboard: its port, token and the op's answer.
async fn open(s: &Scratch) -> (u16, String, Value) {
    let a = op(s, r#"{"op":"dashboard"}"#).await;
    let (port, tok) = port_and_token(a["url"].as_str().unwrap_or_else(|| panic!("{a}")));
    (port, tok, a)
}

async fn refused(port: u16) -> bool {
    TcpStream::connect(("127.0.0.1", port)).await.is_err()
}

/// Uplinks that never connect: a node with a live invite needs a link driver, or it fails closed (D7a).
struct NoLinks;
impl LinkDriver for NoLinks {
    fn start(&self, _: &Arc<Core>, _: &RelayPlan) {}
    fn stop(&self, _: &Arc<Core>, _: &str) {}
}
impl Lane for NoLinks {
    fn name(&self) -> &'static str {
        "nolinks"
    }
    fn install(&self, at: &mut Install<'_>) -> Result<(), String> {
        at.links(Arc::new(NoLinks))
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_token_trades_once_for_a_bearer_and_the_link_file_goes() {
    let s = scratch(&[]);
    let lane = DashboardLane::new(DashboardOptions::new());
    let r = start(&s, s.options(), &[&lane]).await;
    // lane ops run on verified connections only (P2-A's gate)
    assert_eq!(
        call(&s.sock(), b"{\"op\":\"dashboard\"}\n").await,
        UNVERIFIED
    );
    assert_eq!(lane.port(), None);
    let (port, tok, a) = open(&s).await;
    assert_eq!(lane.port(), Some(port));
    let file = s.path(DASHBOARD_FILE);
    assert_eq!(a["file"], json!(file.to_str().unwrap()));
    let now = r.core.now_ms();
    let exp = a["expiresAt"].as_i64().unwrap();
    assert!((now + 590_000..=now + 600_000).contains(&exp), "{a}");
    let page = std::fs::read_to_string(&file).unwrap();
    assert!(
        page.contains(&format!("url=http://127.0.0.1:{port}/#t={tok}\"")),
        "{page}"
    );
    use std::os::unix::fs::PermissionsExt as _;
    assert_eq!(
        std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(tok.len(), 43);

    let (bearer, server) = login(port, &tok).await;
    assert_eq!((bearer.len(), server.len()), (43, 43));
    assert!(!file.exists(), "the link goes once used");
    let again = http(
        port,
        Req::post("/api/session", &format!(r#"{{"token":"{tok}"}}"#)),
    )
    .await;
    assert_eq!(again.code, 401);
    assert_eq!(
        again.json(),
        json!({"error": "this link was already used or has expired; run goat2-pen dashboard for a new one"})
    );
    // a second op mints a new token on the same server; the old one stays spent
    let (port2, tok2, _) = open(&s).await;
    assert_eq!(port2, port);
    let (b2, s2) = login(port, &tok2).await;
    assert_ne!((b2, s2), (bearer.clone(), server));
    let st = http(port, Req::get("/api/state").bearer(&bearer)).await;
    assert_eq!(st.code, 200, "{}", st.text());
    r.core.stop(goat2_pen_node::StopReason::Signal);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_guard_refuses_foreign_hosts_origins_and_missing_bearers() {
    let s = scratch(&[]);
    let lane = DashboardLane::new(DashboardOptions::new());
    let r = start(&s, s.options(), &[&lane]).await;
    let (port, tok, _) = open(&s).await;
    let (bearer, _) = login(port, &tok).await;

    let foreign = http(
        port,
        Req::get("/").header("Host", format!("evil.example:{port}")),
    )
    .await;
    assert_eq!(foreign.code, 403);
    assert_eq!(
        foreign.json(),
        json!({"error": "this address does not serve the goat2-pen dashboard"})
    );
    assert_eq!(foreign.header("connection"), "close");
    let local = http(
        port,
        Req::get("/").header("Host", format!("localhost:{port}")),
    )
    .await;
    assert_eq!(local.code, 200);
    let cross = http(
        port,
        Req::post("/api/logout", "{}")
            .bearer(&bearer)
            .header("Origin", "http://evil.example"),
    )
    .await;
    assert_eq!(cross.code, 403);
    assert_eq!(
        cross.json(),
        json!({"error": "cross-origin request refused"})
    );
    let no_origin = http(
        port,
        Req::post("/api/logout", "{}")
            .bearer(&bearer)
            .header("Origin", ""),
    )
    .await;
    assert_eq!(no_origin.code, 403);
    let cookie = http(
        port,
        Req::get("/api/state").header("Cookie", format!("bearer={bearer}")),
    )
    .await;
    assert_eq!(cookie.code, 401);
    assert_eq!(
        cookie.json(),
        json!({"error": "no session; run goat2-pen dashboard"})
    );
    assert_eq!(
        http(port, Req::get("/api/state").bearer("nope")).await.code,
        401
    );

    // every answer carries Go's headers, and no CORS header
    let page = http(port, Req::get("/")).await;
    for (k, v) in [
        ("cache-control", "no-store"),
        (
            "content-security-policy",
            "default-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'",
        ),
        ("x-content-type-options", "nosniff"),
        ("x-frame-options", "DENY"),
        ("referrer-policy", "no-referrer"),
        ("cross-origin-opener-policy", "same-origin"),
        ("cross-origin-resource-policy", "same-origin"),
        ("content-type", "text/html; charset=utf-8"),
    ] {
        assert_eq!(page.header(k), v, "{k}");
    }
    assert_eq!(page.header("access-control-allow-origin"), "");
    assert!(page.text().contains("goat2-pen"));

    // refusals give their connection back
    for (host, path, code) in [
        (format!("evil.example:{port}"), "/", 403),
        (format!("127.0.0.1:{port}"), "/api/state", 401),
    ] {
        let mut c = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let res = http_on(&mut c, port, Req::get(path).header("Host", host)).await;
        assert_eq!(res.code, code);
        assert_eq!(res.header("connection"), "close");
        assert!(reads_eof(&mut c).await, "the refused connection stays open");
    }
    r.core.stop(goat2_pen_node::StopReason::Signal);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bodies_routes_and_methods_are_checked_as_go_checks_them() {
    let s = scratch(&[]);
    let lane = DashboardLane::new(DashboardOptions::new());
    let r = start(&s, s.options(), &[&lane]).await;
    let (port, tok, _) = open(&s).await;
    let (bearer, _) = login(port, &tok).await;
    let post = |path: &'static str, body: String| Req::post(path, &body).bearer(&bearer);
    let big = format!(r#"{{"relays":["{}"]}}"#, "a".repeat(17 << 10));
    let cases: Vec<(Req<'_>, u16, Value)> = vec![
        (
            post("/api/lock", r#"{"on":true,"x":1}"#.into()),
            400,
            json!({"error": "bad request: unknown member \"x\""}),
        ),
        (
            post("/api/lock", r#"{"on":1}"#.into()),
            400,
            json!({"error": "bad request: json: cannot unmarshal number into Go struct field .on of type bool"}),
        ),
        (
            post("/api/lock", "{}".into()),
            400,
            json!({"error": "say on true or false"}),
        ),
        (
            post("/api/lock", String::new()),
            400,
            json!({"error": "bad request: EOF"}),
        ),
        (
            post("/api/relays", big),
            413,
            json!({"error": "request body over 16 KiB"}),
        ),
        (
            post("/api/lock", "on=true".into())
                .header("Content-Type", "application/x-www-form-urlencoded"),
            415,
            json!({"error": "send application/json"}),
        ),
        (
            post("/api/invite", r#"{"ttlMs":1000}"#.into()),
            400,
            json!({"error": "an invite lasts 1 minute to 24 hours"}),
        ),
        (
            post("/api/approve", r#"{"fingerprint":"ABCD1234"}"#.into()),
            400,
            json!({"error": "paste the whole fingerprint (10 groups of 4) as the new machine's terminal shows it; the request id is not enough here"}),
        ),
        (
            post(
                "/api/revoke",
                r#"{"nodeId":"x","compromised":false,"confirmName":"x"}"#.into(),
            ),
            409,
            json!({"error": "not a current member"}),
        ),
        (
            post("/api/session", r#"{"token":1}"#.into()),
            400,
            json!({"error": "bad request: json: cannot unmarshal number into Go struct field .token of type string"}),
        ),
    ];
    for (req, code, want) in cases {
        let what = format!("{} {}", req.method, req.path);
        let res = http(port, req).await;
        assert_eq!((res.code, res.json()), (code, want), "{what}");
        assert_eq!(res.header("connection"), "close", "{what}");
    }
    let nf = http(port, Req::get("/nope")).await;
    assert_eq!((nf.code, nf.text().as_str()), (404, "404 page not found\n"));
    let na = http(port, Req::post("/app.js", "")).await;
    assert_eq!(
        (na.code, na.header("allow"), na.text().as_str()),
        (405, "GET, HEAD".into(), "Method Not Allowed\n")
    );
    let na = http(port, Req::get("/api/lock")).await;
    assert_eq!((na.code, na.header("allow")), (405, "POST".into()));
    let head = http(
        port,
        Req {
            method: "HEAD",
            path: "/app.js",
            headers: Vec::new(),
            body: None,
        },
    )
    .await;
    assert_eq!((head.code, head.body.len()), (200, 0));
    assert_eq!(
        head.header("content-type"),
        "text/javascript; charset=utf-8"
    );
    r.core.stop(goat2_pen_node::StopReason::Signal);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn actions_run_the_daemon_ops_through_the_control_socket() {
    let s = scratch(&["https://relay.example"]);
    let lane = DashboardLane::new(DashboardOptions::new());
    let members = MembershipLane::new(MembershipOptions::default());
    let r = start(&s, s.options(), &[&NoLinks, &members, &lane]).await;
    let (port, tok, _) = open(&s).await;
    let (bearer, _) = login(port, &tok).await;
    let post = |path: &'static str, body: &str| Req::post(path, body).bearer(&bearer);

    // lock off is the membership lane's op, answered as the CLI gets it; lock on is refused there (D7a)
    let off = http(port, post("/api/lock", r#"{"on":false}"#)).await;
    let want = call_verified(&s.sock(), b"{\"op\":\"lock\"}\n").await;
    assert_eq!((off.code, off.body.clone()), (200, want));
    let on = http(port, post("/api/lock", r#"{"on":true}"#)).await;
    assert_eq!(
        (on.code, on.json()),
        (409, json!({"error": LOCK_ON_REFUSED}))
    );
    // an invite through the page is the plain invite op
    let inv = http(port, post("/api/invite", r#"{"ttlMs":120000}"#)).await;
    assert_eq!(inv.code, 200, "{}", inv.text());
    assert!(
        inv.json()["token"].as_str().is_some_and(|t| !t.is_empty()),
        "{}",
        inv.text()
    );
    // ops no installed lane serves answer as the control socket does
    let fp = "ABCD ".repeat(10);
    let ap = http(
        port,
        post("/api/approve", &format!(r#"{{"fingerprint":"{fp}"}}"#)),
    )
    .await;
    assert_eq!(
        (ap.code, ap.json()),
        (409, json!({"error": "unknown op \"approve\""}))
    );
    let rl = http(port, post("/api/relays", r#"{"relays":[]}"#)).await;
    assert_eq!(
        (rl.code, rl.json()),
        (409, json!({"error": "unknown op \"relays\""}))
    );
    // revoke wants the member's exact name
    let me = r.core.keys().node_id.clone();
    let wrong = http(
        port,
        post(
            "/api/revoke",
            &format!(r#"{{"nodeId":"{me}","compromised":false,"confirmName":"x"}}"#),
        ),
    )
    .await;
    assert_eq!(
        (wrong.code, wrong.json()),
        (
            400,
            json!({"error": "type the member's name exactly to confirm"})
        )
    );
    r.core.stop(goat2_pen_node::StopReason::Signal);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn state_shows_the_mesh_in_go_shape_with_the_hooks_of_other_lanes() {
    let s = scratch(&["https://relay.example"]);
    let syncs = Arc::new(AtomicUsize::new(0));
    let n = Arc::clone(&syncs);
    let opts = DashboardOptions::new()
        .presence(Arc::new(move || {
            n.fetch_add(1, Ordering::SeqCst);
        }))
        .pending(Arc::new(|| {
            vec![DashPending {
                id: "ABCD1234".into(),
                name: "new".into(),
                node_id: "n".into(),
                email: String::new(),
                at: 7,
            }]
        }));
    let lane = DashboardLane::new(opts);
    let r = start(&s, s.options(), &[&lane]).await;
    let (port, tok, _) = open(&s).await;
    let (bearer, _) = login(port, &tok).await;
    let st = http(port, Req::get("/api/state").bearer(&bearer)).await;
    assert_eq!(st.code, 200);
    assert_eq!(
        syncs.load(Ordering::SeqCst),
        1,
        "the state answer starts a presence sync"
    );
    let text = st.text();
    let order = [
        "\"self\":",
        "\"uplink\":",
        "\"members\":",
        "\"account\":null",
        "\"locked\":",
        "\"relays\":",
        "\"pending\":",
        "\"events\":",
        "\"downloadRelay\":",
        "\"loginCommand\":",
        "\"loginCommandWindows\":",
        "\"unforgotten\":[]",
        "\"full\":false",
        "\"approveQuestion\":",
        "\"now\":",
        "\"relays24h\":[]",
    ];
    // each member after the one before it, as Go's struct order writes them
    let mut from = 0;
    for k in order {
        from += text[from..]
            .find(k)
            .unwrap_or_else(|| panic!("{k} after byte {from} in {text}"))
            + k.len();
    }
    assert!(!text.contains("\"saveError\""), "{text}");
    let v = st.json();
    assert_eq!(
        v["pending"],
        json!([{"id": "ABCD1234", "name": "new", "nodeId": "n", "email": "", "at": 7}])
    );
    assert_eq!(
        v["events"],
        json!([{"at": 1_700_000_000_000_i64, "kind": "found", "who": ["node-a"], "by": "node-a"}])
    );
    assert_eq!(v["members"][0]["name"], json!("node-a"));
    assert_eq!(v["members"][0]["self"], json!(true));
    assert_eq!(v["self"]["nodeId"], json!(r.core.keys().node_id));
    assert!(
        v["self"].get("impl").is_none(),
        "self is d.status(), without impl"
    );
    assert_eq!(
        v["approveQuestion"],
        json!("Approve this machine? It gets full access to every machine in the mesh.")
    );
    assert_eq!(v["relays"][0]["url"], json!("https://relay.example"));
    assert!(
        v["loginCommand"].as_str().unwrap().contains("--login"),
        "{}",
        v["loginCommand"]
    );
    r.core.stop(goat2_pen_node::StopReason::Signal);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_answer_to_a_bearer_names_its_server_id_and_logout_ends_the_session() {
    let s = scratch(&[]);
    let lane = DashboardLane::new(DashboardOptions::new());
    let r = start(&s, s.options(), &[&lane]).await;
    let (port, tok, _) = open(&s).await;
    let (bearer, server) = login(port, &tok).await;
    let check = |res: &Reply, code: u16| {
        assert_eq!(res.code, code, "{}", res.text());
        assert_eq!(res.header("x-pen-server"), server);
    };
    check(
        &http(port, Req::get("/api/state").bearer(&bearer)).await,
        200,
    );
    check(
        &http(
            port,
            Req::post("/api/lock", r#"{"on":true,"x":1}"#).bearer(&bearer),
        )
        .await,
        400,
    );
    check(
        &http(
            port,
            Req::get("/api/state")
                .bearer(&bearer)
                .header("Host", format!("evil.example:{port}")),
        )
        .await,
        403,
    );
    check(
        &http(port, Req::post("/api/logout", "").bearer(&bearer)).await,
        200,
    );
    check(
        &http(port, Req::get("/api/state").bearer(&bearer)).await,
        401,
    );
    let anon = http(port, Req::get("/api/state")).await;
    assert_eq!(
        (anon.code, anon.header("x-pen-server")),
        (401, String::new())
    );
    r.core.stop(goat2_pen_node::StopReason::Signal);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn idle_connections_do_not_lock_the_page_out() {
    let s = scratch(&[]);
    let mut opts = DashboardOptions::new();
    opts.idle_timeout = Duration::from_millis(300);
    let lane = DashboardLane::new(opts);
    let r = start(&s, s.options(), &[&lane]).await;
    let (port, _, _) = open(&s).await;
    let mut held = Vec::new();
    for _ in 0..16 {
        let mut c = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let res = http_on(&mut c, port, Req::get("/")).await;
        assert_eq!(res.code, 200);
        assert_ne!(res.header("connection"), "close");
        held.push(c);
    }
    let mut extra = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    // a request on it gets no answer: the cap closes it unread, it never reaches the HTTP server
    let _ = tokio::io::AsyncWriteExt::write_all(
        &mut extra,
        format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").as_bytes(),
    )
    .await;
    assert!(
        reads_eof(&mut extra).await,
        "a 17th connection was served while 16 were held"
    );
    for c in &mut held {
        assert!(
            reads_eof(c).await,
            "an idle connection outlived the idle timeout"
        );
    }
    let mut c = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    assert_eq!(http_on(&mut c, port, Req::get("/")).await.code, 200);
    r.core.stop(goat2_pen_node::StopReason::Signal);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dashboard_stop_closes_the_port_and_every_session() {
    let s = scratch(&[]);
    let lane = DashboardLane::new(DashboardOptions::new());
    let r = start(&s, s.options(), &[&lane]).await;
    assert_eq!(
        op(&s, r#"{"op":"dashboard-stop"}"#).await,
        json!({"stopped": false})
    );
    let (port, tok, _) = open(&s).await;
    let (bearer, _) = login(port, &tok).await;
    let (_, _, _) = open(&s).await;
    assert!(s.path(DASHBOARD_FILE).exists());
    let line = call_verified(&s.sock(), b"{\"op\":\"dashboard-stop\"}\n").await;
    assert_eq!(line, b"{\"stopped\":true}\n");
    assert!(
        refused(port).await,
        "the port is closed when the op answers"
    );
    assert!(!s.path(DASHBOARD_FILE).exists(), "the unused link goes too");
    assert_eq!(lane.port(), None);
    // a new dashboard knows no old session, and the old one's close never takes the new link
    let (port2, _, _) = open(&s).await;
    assert!(s.path(DASHBOARD_FILE).exists());
    assert_eq!(
        http(port2, Req::get("/api/state").bearer(&bearer))
            .await
            .code,
        401
    );
    // two stops at once: both answer only once the port is closed
    let sock = s.sock();
    let (a, b) = tokio::join!(
        call_verified(&sock, b"{\"op\":\"dashboard-stop\"}\n"),
        call_verified(&sock, b"{\"op\":\"dashboard-stop\"}\n"),
    );
    let mut answers = [a, b];
    answers.sort();
    assert_eq!(
        answers,
        [
            b"{\"stopped\":false}\n".to_vec(),
            b"{\"stopped\":true}\n".to_vec()
        ]
    );
    assert!(refused(port2).await);
    r.core.stop(goat2_pen_node::StopReason::Signal);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_fail_closed_state_and_the_daemon_stop_close_the_dashboard() {
    let s = scratch(&[]);
    let lane = DashboardLane::new(DashboardOptions::new());
    let r = start(&s, s.options(), &[&lane]).await;
    let (port, tok, _) = open(&s).await;
    r.core.enter_fail_closed("test: account state");
    // the admission gate closed it synchronously; its port and connections are gone once it drained
    assert_eq!(lane.port(), None);
    tokio::time::timeout(WAIT, lane.closed()).await.unwrap();
    assert!(
        refused(port).await,
        "the fail-closed state closes the page at once"
    );
    assert!(!s.path(DASHBOARD_FILE).exists());
    let again = call_verified(&s.sock(), b"{\"op\":\"dashboard\"}\n").await;
    assert_eq!(again, fail_closed_line("test: account state"));
    drop(tok);
    r.core.stop(goat2_pen_node::StopReason::Signal);

    let s = scratch(&[]);
    let lane = DashboardLane::new(DashboardOptions::new());
    let r = start(&s, s.options(), &[&lane]).await;
    let (port, _, _) = open(&s).await;
    r.core.stop(goat2_pen_node::StopReason::Signal);
    let ended = tokio::time::timeout(WAIT, r.task).await.unwrap().unwrap();
    assert_eq!(ended, Ok(goat2_pen_node::StopReason::Signal));
    assert!(refused(port).await, "the daemon's stop closes the page");
    assert!(!s.path(DASHBOARD_FILE).exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn links_expire_by_the_daemon_clock_and_by_their_timer() {
    let s = scratch(&[]);
    let skew = Arc::new(AtomicI64::new(0));
    let k = Arc::clone(&skew);
    let mut o = s.options();
    o.now = Arc::new(move || {
        let ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64
            + k.load(Ordering::SeqCst);
        UNIX_EPOCH + Duration::from_millis(ms as u64)
    });
    let mut opts = DashboardOptions::new();
    opts.token_ttl = Duration::from_millis(400);
    let lane = DashboardLane::new(opts);
    let r = start(&s, o, &[&lane]).await;
    let (port, tok, _) = open(&s).await;
    skew.store(1_000, Ordering::SeqCst);
    let late = http(
        port,
        Req::post("/api/session", &format!(r#"{{"token":"{tok}"}}"#)),
    )
    .await;
    assert_eq!(late.code, 401, "a link past its expiry trades for nothing");
    skew.store(0, Ordering::SeqCst);
    let (_, _, _) = open(&s).await;
    until(|| !s.path(DASHBOARD_FILE).exists()).await;
    r.core.stop(goat2_pen_node::StopReason::Signal);
}
