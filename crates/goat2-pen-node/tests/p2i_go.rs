//! Go versus Rust for the dashboard: one home founded by the Go oracle (built from this checkout's `pen/`) and a copy
//! of it served by a Rust node in this process with the membership and dashboard lanes. Ops `dashboard` and
//! `dashboard-stop` and the same HTTP requests go to both pages; status codes, Go's headers and bodies are compared
//! byte for byte after the port, the one-time token, the home folder and the clock are masked. The served files are
//! compared whole. The state answer is compared member by member, leaving out only what differs between two running
//! nodes (the clock, the pid, relay uplink states and presence).
#![cfg(unix)]

mod common;
#[path = "p2i_support.rs"]
mod p2i_support;

use std::path::Path;
use std::sync::Arc;

use common::*;
use goat2_pen_node::dashboard::{DashboardLane, DashboardOptions};
use goat2_pen_node::membership::{MembershipLane, MembershipOptions};
use goat2_pen_node::runtime::ports::{LinkDriver, RelayPlan};
use goat2_pen_node::{Core, Install, Lane};
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::Home;
use p2i_support::*;
use serde_json::{Value, json};

const RELAY: &str = "https://relay.example";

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

/// The headers compared on every answer (and whether `X-Pen-Server` is there).
const HEADERS: &[&str] = &[
    "content-type",
    "cache-control",
    "content-security-policy",
    "x-content-type-options",
    "x-frame-options",
    "referrer-policy",
    "cross-origin-opener-policy",
    "cross-origin-resource-policy",
    "connection",
    "allow",
    "access-control-allow-origin",
];

/// One page as the test reaches it.
struct Page {
    port: u16,
    token: String,
    root: String,
}

impl Page {
    fn mask(&self, b: &[u8]) -> String {
        String::from_utf8_lossy(b)
            .replace(&self.port.to_string(), "PORT")
            .replace(&self.token, "TOKEN")
            .replace(&self.root, "ROOT")
    }
}

fn shape(r: &Reply, p: &Page) -> (u16, Vec<(String, String)>, bool, String) {
    let hs = HEADERS
        .iter()
        .map(|h| ((*h).to_owned(), p.mask(r.header(h).as_bytes())))
        .collect();
    let body = p.mask(&r.body);
    // a served file is compared whole below; here its length and start keep a failure readable
    let body = if body.len() > 600 {
        format!(
            "{} bytes: {}",
            r.body.len(),
            body.chars().take(120).collect::<String>()
        )
    } else {
        body
    };
    (r.code, hs, !r.header("x-pen-server").is_empty(), body)
}

/// `mask` for a JSON member: digits after `"<key>":` become 0.
fn zero(b: &str, key: &str) -> String {
    let pat = format!("\"{key}\":");
    let (mut out, mut rest) = (String::new(), b);
    while let Some(i) = rest.find(&pat) {
        out.push_str(&rest[..i + pat.len()]);
        rest = &rest[i + pat.len()..];
        let n = rest.bytes().take_while(u8::is_ascii_digit).count();
        out.push('0');
        rest = &rest[n..];
    }
    out.push_str(rest);
    out
}

/// The state with what differs between two running nodes removed.
fn steady(mut v: Value) -> Value {
    let o = v.as_object_mut().unwrap();
    for k in ["now", "uplink", "relays"] {
        o.remove(k);
    }
    let s = o.get_mut("self").unwrap().as_object_mut().unwrap();
    for k in ["pid", "relays", "uplink"] {
        s.remove(k);
    }
    for m in o.get_mut("members").unwrap().as_array_mut().unwrap() {
        let m = m.as_object_mut().unwrap();
        m.remove("online");
        m.remove("lastSeen");
    }
    v
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_dashboard_answers_as_go_does() {
    let g = tempfile::Builder::new()
        .prefix("p2i-go-")
        .tempdir_in("/tmp")
        .unwrap();
    let r = tempfile::Builder::new()
        .prefix("p2i-rs-")
        .tempdir_in("/tmp")
        .unwrap();
    let suite = "p2i_dashboard";
    if let Some(seed) = previous_recording(suite) {
        restore_home(&g.path().join("pen"), &seed["home"]);
    }
    let _go = GoDaemon::start(g.path(), &["--name", "t3node", "--relay", RELAY], &[]);
    let mut recording = json!({"home": capture_home(&g.path().join("pen"))});
    std::fs::create_dir_all(r.path().join("pen")).unwrap();
    for f in ["channel", "identity.json", "config.json", "mesh.json"] {
        std::fs::copy(g.path().join("pen").join(f), r.path().join("pen").join(f)).unwrap();
    }
    let home =
        Home::open_dir_with(ChannelTag::Release, &r.path().join("pen"), Some(r.path())).unwrap();
    let id = home.load_identity().unwrap().unwrap();
    let s = Scratch { dir: r, home, id };
    let (members, dash) = (
        MembershipLane::new(MembershipOptions::default()),
        DashboardLane::new(DashboardOptions::new()),
    );
    let rust = start(&s, s.options(), &[&NoLinks, &members, &dash]).await;
    let gsock = g.path().join("pen/control.sock");

    // the ops: the same answers once the port, token, folder and clock are masked
    let stop = b"{\"op\":\"dashboard-stop\"}\n";
    let stopped = ask_go(&gsock, stop);
    assert_eq!(stopped, call_verified(&s.sock(), stop).await);
    recording["stopBeforeOpen"] = String::from_utf8(stopped).unwrap().into();
    let open = b"{\"op\":\"dashboard\"}\n";
    let (ga, ra) = (ask_go(&gsock, open), call_verified(&s.sock(), open).await);
    let page = |a: &[u8], root: &Path| {
        let v: Value = serde_json::from_slice(a).unwrap();
        let (port, token) = port_and_token(v["url"].as_str().unwrap());
        Page {
            port,
            token,
            root: root.to_str().unwrap().to_owned(),
        }
    };
    let (gp, rp) = (page(&ga, g.path()), page(&ra, s.dir.path()));
    assert_eq!(
        zero(&rp.mask(&ra), "expiresAt"),
        zero(&gp.mask(&ga), "expiresAt")
    );
    assert_eq!(
        zero(&gp.mask(&ga), "expiresAt"),
        "{\"url\":\"http://127.0.0.1:PORT/#t=TOKEN\",\"file\":\"ROOT/pen/dashboard.html\",\"expiresAt\":0}\n"
    );
    assert_eq!(
        gp.mask(&std::fs::read(g.path().join("pen/dashboard.html")).unwrap()),
        rp.mask(&std::fs::read(s.path("dashboard.html")).unwrap()),
        "the redirect page"
    );

    recording["open"] = zero(&gp.mask(&ga), "expiresAt").into();
    recording["redirect"] = gp
        .mask(&std::fs::read(g.path().join("pen/dashboard.html")).unwrap())
        .into();

    // requests before a session
    let before: Vec<Req<'_>> = vec![
        Req::get("/"),
        Req::get("/app.js"),
        Req::get("/style.css"),
        Req::get("/style.css?v=1"),
        Req {
            method: "HEAD",
            path: "/app.js",
            headers: Vec::new(),
            body: None,
        },
        Req::get("/nope"),
        Req::post("/app.js", ""),
        Req::get("/api/lock"),
        Req::post("/api/state", "{}"),
        Req::get("/api/state"),
        Req::get("/api/state").bearer("unknown"),
        Req::get("/").header("Host", "evil.example:1"),
        Req::get("/").header("Host", "localhost:PORT"),
        Req::post("/api/session", r#"{"token":"x"}"#).header("Origin", "http://evil.example"),
        Req::post("/api/session", r#"{"token":"wrong"}"#),
        Req::post("/api/session", r#"{"token":1}"#),
        Req::post("/api/session", r#"{"tok":"x"}"#),
        Req::post("/api/session", r#"{"token":"a","token":"b"}"#),
        Req::post("/api/session", r#"{"token":"a"}  {}"#),
        Req::post("/api/session", "[]"),
        Req::post("/api/session", ""),
        Req::post("/api/session", "token=x")
            .header("Content-Type", "application/x-www-form-urlencoded"),
        Req::post("/api/session", r#"{"token":"x"}"#)
            .header("Content-Type", "application/json; charset=utf-8"),
    ];
    let mut before_answers = Vec::new();
    for req in before {
        let what = format!("{} {} {:?}", req.method, req.path, req.headers);
        fn fix<'a>(req: &Req<'a>, port: u16) -> Req<'a> {
            Req {
                method: req.method,
                path: req.path,
                headers: req
                    .headers
                    .iter()
                    .map(|(k, v)| (*k, v.replace("PORT", &port.to_string())))
                    .collect(),
                body: req.body.clone(),
            }
        }
        let (gr, rr) = (
            http(gp.port, fix(&req, gp.port)).await,
            http(rp.port, fix(&req, rp.port)).await,
        );
        assert_eq!(shape(&rr, &rp), shape(&gr, &gp), "{what}");
        before_answers.push(json!([
            req.method,
            req.path,
            req.headers,
            req.body,
            shape(&gr, &gp)
        ]));
    }
    recording["before"] = json!(before_answers);
    let mut files = serde_json::Map::new();
    // the served files are Go's, byte for byte
    for path in ["/", "/app.js", "/style.css"] {
        let (gr, rr) = (
            http(gp.port, Req::get(path)).await,
            http(rp.port, Req::get(path)).await,
        );
        assert_eq!(rr.body, gr.body, "{path}");
        assert!(gr.body.len() > 1000, "{path}");
        use sha2::{Digest as _, Sha256};
        files.insert(
            path.to_owned(),
            format!("{:x}", Sha256::digest(&gr.body)).into(),
        );
    }

    recording["fileSha256"] = files.into();

    // a session on each
    let (gb, gs) = login(gp.port, &gp.token).await;
    let (rb, rs) = login(rp.port, &rp.token).await;
    assert_eq!((rb.len(), rs.len()), (gb.len(), gs.len()));
    assert!(!g.path().join("pen/dashboard.html").exists() && !s.path("dashboard.html").exists());
    let (gst, rst) = (
        http(gp.port, Req::get("/api/state").bearer(&gb)).await,
        http(rp.port, Req::get("/api/state").bearer(&rb)).await,
    );
    assert_eq!((rst.code, rst.header("x-pen-server")), (200, rs.clone()));
    assert_eq!(steady(rst.json()), steady(gst.json()));
    let keys = |r: &Reply| {
        r.json()
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(keys(&rst), keys(&gst), "the same members");

    recording["sessionLengths"] = json!([gb.len(), gs.len()]);
    recording["state"] = steady(gst.json());
    recording["stateKeys"] = json!(keys(&gst));

    // actions: refusals and the ops both pages run
    let ttl = r#"{"ttlMs":120000}"#;
    let actions: Vec<(&str, String)> = vec![
        ("/api/lock", r#"{"on":true,"x":1}"#.into()),
        ("/api/lock", r#"{"on":"yes"}"#.into()),
        ("/api/lock", "{}".into()),
        ("/api/lock", r#"{"on":false}"#.into()),
        ("/api/invite", r#"{"ttlMs":1000}"#.into()),
        ("/api/invite", r#"{"ttlMs":1.5}"#.into()),
        ("/api/invite", r#"{"ttlMs":"60000"}"#.into()),
        ("/api/approve", r#"{"fingerprint":"ABCD1234"}"#.into()),
        (
            "/api/revoke",
            r#"{"nodeId":"x","compromised":false,"confirmName":"x"}"#.into(),
        ),
        (
            "/api/revoke",
            r#"{"nodeId":"x","compromised":"no","confirmName":"x"}"#.into(),
        ),
        (
            "/api/revoke",
            format!(
                r#"{{"nodeId":"{}","compromised":false,"confirmName":"wrong"}}"#,
                rust.core.keys().node_id
            ),
        ),
        (
            "/api/relays",
            format!(r#"{{"relays":["{}"]}}"#, "a".repeat(17 << 10)),
        ),
        ("/api/relays", r#"{"relays":["a",1]}"#.into()),
        ("/api/relays", r#"{"relays":{}}"#.into()),
    ];
    let mut action_answers = Vec::new();
    for (path, body) in &actions {
        let (gr, rr) = (
            http(gp.port, Req::post(path, body).bearer(&gb)).await,
            http(rp.port, Req::post(path, body).bearer(&rb)).await,
        );
        let cut = body.len().min(80);
        assert_eq!(shape(&rr, &rp), shape(&gr, &gp), "{path} {}", &body[..cut]);
        use sha2::{Digest as _, Sha256};
        action_answers.push(json!([
            path,
            format!("{:x}", Sha256::digest(body)),
            shape(&gr, &gp)
        ]));
    }
    recording["actions"] = json!(action_answers);
    let (gi, ri) = (
        http(gp.port, Req::post("/api/invite", ttl).bearer(&gb)).await,
        http(rp.port, Req::post("/api/invite", ttl).bearer(&rb)).await,
    );
    assert_eq!(
        (ri.code, gi.code),
        (200, 200),
        "{} / {}",
        ri.text(),
        gi.text()
    );
    let token = |r: &Reply| r.json()["token"].as_str().unwrap().to_owned();
    let (gt, rt) = (token(&gi), token(&ri));
    assert_eq!(
        zero(&ri.text().replace(&rt, "T"), "expiresAt"),
        zero(&gi.text().replace(&gt, "T"), "expiresAt")
    );

    recording["invite"] = json!([gi.code, zero(&gi.text().replace(&gt, "T"), "expiresAt")]);

    // logout, then the stop op closes both pages
    let (gl, rl) = (
        http(gp.port, Req::post("/api/logout", "").bearer(&gb)).await,
        http(rp.port, Req::post("/api/logout", "").bearer(&rb)).await,
    );
    assert_eq!(shape(&rl, &rp), shape(&gl, &gp));
    assert_eq!(rl.json(), json!({"ok": true}));
    recording["logout"] = json!(shape(&gl, &gp));
    let stopped = ask_go(&gsock, stop);
    assert_eq!(stopped, b"{\"stopped\":true}\n");
    recording["stopAfterLogout"] = String::from_utf8(stopped).unwrap().into();
    save_recording(suite, &recording);
    assert_eq!(
        call_verified(&s.sock(), stop).await,
        b"{\"stopped\":true}\n"
    );
    rust.core.stop(goat2_pen_node::StopReason::Signal);
}
