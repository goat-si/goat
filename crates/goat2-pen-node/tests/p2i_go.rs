//! Dashboard control and HTTP answers recorded from Go `pen/` at `2b747c0bf5`.
//! Rust serves the recorded home. The original masks cover the port, token, home and clock.
//! Full asset bytes are checked by SHA-256. The state comparison retains the original presence and relay masks.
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
use sha2::{Digest as _, Sha256};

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
    let recorded: Value =
        serde_json::from_str(include_str!("go_recorded/p2i_dashboard.json")).unwrap();
    let r = tempfile::Builder::new()
        .prefix("p2i-rs-")
        .tempdir_in("/tmp")
        .unwrap();
    restore_home(&r.path().join("pen"), &recorded["home"]);
    let home =
        Home::open_dir_with(ChannelTag::Release, &r.path().join("pen"), Some(r.path())).unwrap();
    let id = home.load_identity().unwrap().unwrap();
    let s = Scratch { dir: r, home, id };
    let (members, dash) = (
        MembershipLane::new(MembershipOptions::default()),
        DashboardLane::new(DashboardOptions::new()),
    );
    let rust = start(&s, s.options(), &[&NoLinks, &members, &dash]).await;
    // the ops: the same answers once the port, token, folder and clock are masked
    let stop = b"{\"op\":\"dashboard-stop\"}\n";
    assert_eq!(
        call_verified(&s.sock(), stop).await,
        recorded["stopBeforeOpen"].as_str().unwrap().as_bytes()
    );
    let open = b"{\"op\":\"dashboard\"}\n";
    let ra = call_verified(&s.sock(), open).await;
    let page = |a: &[u8], root: &Path| {
        let v: Value = serde_json::from_slice(a).unwrap();
        let (port, token) = port_and_token(v["url"].as_str().unwrap());
        Page {
            port,
            token,
            root: root.to_str().unwrap().to_owned(),
        }
    };
    let rp = page(&ra, s.dir.path());
    let opened = zero(&rp.mask(&ra), "expiresAt");
    assert_eq!(opened, recorded["open"]);
    assert_eq!(
        opened,
        "{\"url\":\"http://127.0.0.1:PORT/#t=TOKEN\",\"file\":\"ROOT/pen/dashboard.html\",\"expiresAt\":0}\n"
    );
    assert_eq!(
        rp.mask(&std::fs::read(s.path("dashboard.html")).unwrap()),
        recorded["redirect"]
    );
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
    assert_eq!(before.len(), recorded["before"].as_array().unwrap().len());
    for (req, expected) in before
        .into_iter()
        .zip(recorded["before"].as_array().unwrap())
    {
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
        let rr = http(rp.port, fix(&req, rp.port)).await;
        assert_eq!(
            json!([req.method, req.path, req.headers, req.body, shape(&rr, &rp)]),
            *expected,
            "{what}"
        );
    }
    for path in ["/", "/app.js", "/style.css"] {
        let rr = http(rp.port, Req::get(path)).await;
        assert_eq!(
            format!("{:x}", Sha256::digest(&rr.body)),
            recorded["fileSha256"][path],
            "{path}"
        );
        assert!(rr.body.len() > 1000, "{path}");
    }

    let (rb, rs) = login(rp.port, &rp.token).await;
    assert_eq!(json!([rb.len(), rs.len()]), recorded["sessionLengths"]);
    assert!(!s.path("dashboard.html").exists());
    let rst = http(rp.port, Req::get("/api/state").bearer(&rb)).await;
    assert_eq!((rst.code, rst.header("x-pen-server")), (200, rs.clone()));
    assert_eq!(steady(rst.json()), recorded["state"]);
    let keys = |r: &Reply| {
        r.json()
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(json!(keys(&rst)), recorded["stateKeys"], "the same members");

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
    assert_eq!(actions.len(), recorded["actions"].as_array().unwrap().len());
    for ((path, body), expected) in actions.iter().zip(recorded["actions"].as_array().unwrap()) {
        let rr = http(rp.port, Req::post(path, body).bearer(&rb)).await;
        let cut = body.len().min(80);
        assert_eq!(
            json!([path, format!("{:x}", Sha256::digest(body)), shape(&rr, &rp)]),
            *expected,
            "{path} {}",
            &body[..cut],
        );
    }
    let invite = http(rp.port, Req::post("/api/invite", ttl).bearer(&rb)).await;
    assert_eq!(invite.code, 200, "{}", invite.text());
    let rt = invite.json()["token"].as_str().unwrap().to_owned();
    assert_eq!(
        json!([
            invite.code,
            zero(&invite.text().replace(&rt, "T"), "expiresAt")
        ]),
        recorded["invite"]
    );

    let logout = http(rp.port, Req::post("/api/logout", "").bearer(&rb)).await;
    assert_eq!(json!(shape(&logout, &rp)), recorded["logout"]);
    assert_eq!(logout.json(), json!({"ok": true}));
    let stopped = call_verified(&s.sock(), stop).await;
    assert_eq!(
        stopped,
        recorded["stopAfterLogout"].as_str().unwrap().as_bytes()
    );
    assert_eq!(stopped, b"{\"stopped\":true}\n");
    rust.core.stop(goat2_pen_node::StopReason::Signal);
}
