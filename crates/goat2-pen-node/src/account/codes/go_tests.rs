//! Go versus Rust for the bound-invite lines (`pen/internal/daemon/boundinvite_test.go` as a differential): one home
//! founded by the Go oracle and a copy of it served by a Rust node with the account lane and the test port; the same
//! lines on both, answers compared byte for byte after masking what is random (tokens, invite ids, the commands that
//! carry the token) and the expiry an answer computes from its own clock. Then offers.json goes Go -> Rust -> Go on one
//! home: the Go daemon reads back, through `invite.status`, the book the Rust node wrote.

use std::path::Path;

use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::Home;
use serde_json::{Value, json};

use super::harness::*;

const RELAY: &str = "https://relay.example";

fn capture_home(root: &Path) -> Value {
    let mut files = serde_json::Map::new();
    for f in [
        "channel",
        "identity.json",
        "config.json",
        "mesh.json",
        "offers.json",
    ] {
        if let Ok(contents) = std::fs::read_to_string(root.join("pen").join(f)) {
            files.insert(f.into(), contents.into());
        }
    }
    files.into()
}

fn restore_home(root: &Path, files: &Value) {
    use std::os::unix::fs::PermissionsExt as _;
    let pen = root.join("pen");
    std::fs::create_dir_all(&pen).unwrap();
    std::fs::set_permissions(&pen, std::fs::Permissions::from_mode(0o700)).unwrap();
    for (name, contents) in files.as_object().unwrap() {
        let path = pen.join(name);
        std::fs::write(&path, contents.as_str().unwrap()).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
}

fn path(suite: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/go_recorded")
        .join(format!("codes_{suite}.json"))
}

fn previous(suite: &str) -> Option<Value> {
    std::env::var_os("PEN_GO_RECORD")?;
    std::fs::read(path(suite))
        .ok()
        .map(|bytes| serde_json::from_slice(&bytes).unwrap())
}

fn save(suite: &str, value: Value) {
    if std::env::var_os("PEN_GO_RECORD").is_some() {
        std::fs::write(path(suite), serde_json::to_vec_pretty(&value).unwrap()).unwrap();
    }
}

fn now_ms() -> i64 {
    i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}

fn subject(id: &PenIdentity, name: &str) -> String {
    format!(
        "{{\"signPub\":\"{}\",\"noisePub\":\"{}\",\"name\":\"{name}\"}}",
        id.sign_pub_b64(),
        id.noise_pub_b64()
    )
}

/// An answer with what is random masked, and `ids` (this side's invite ids) named.
fn norm(b: &[u8], ids: &[(String, &str)]) -> String {
    let mut s = String::from_utf8(b.to_vec()).unwrap();
    for (id, name) in ids {
        if !id.is_empty() {
            s = s.replace(id.as_str(), name);
        }
    }
    for k in ["token", "command", "windowsCommand"] {
        s = mask_str(&s, k);
    }
    s
}

fn id_of(b: &[u8]) -> String {
    let v: serde_json::Value = serde_json::from_slice(b).unwrap();
    v["id"].as_str().unwrap_or_default().to_owned()
}

/// Both sides: Go answers, Rust answers, their ids.
struct Pair<'a> {
    go: &'a Path,
    rs: &'a Path,
    go_ids: Vec<(String, &'static str)>,
    rs_ids: Vec<(String, &'static str)>,
    answers: Vec<Value>,
    ordinary: usize,
}

impl Pair<'_> {
    /// The same line on both; the normalized answers must match.
    async fn same(&mut self, line: &str) -> String {
        let go = ask_go(self.go, line.as_bytes());
        let rs = call(self.rs, line.as_bytes()).await;
        let (g, r) = (norm(&go, &self.go_ids), norm(&rs, &self.rs_ids));
        assert_eq!(r, g, "line {line}");
        self.answers.push(json!([line, g]));
        self.ordinary += 1;
        g
    }

    /// A line naming each side's invite `name` by its own id.
    async fn same_by_id(&mut self, line: &str, name: &str) -> String {
        let pick = |ids: &[(String, &str)]| ids.iter().find(|(_, n)| *n == name).unwrap().0.clone();
        let (gid, rid) = (pick(&self.go_ids), pick(&self.rs_ids));
        let go = ask_go(self.go, line.replace("ID", &gid).as_bytes());
        let rs = call(self.rs, line.replace("ID", &rid).as_bytes()).await;
        let (g, r) = (norm(&go, &self.go_ids), norm(&rs, &self.rs_ids));
        assert_eq!(r, g, "line {line}");
        self.answers.push(json!([line, g]));
        g
    }

    /// A create on both; the new ids are recorded under `name`.
    async fn create(&mut self, line: &str, name: &'static str) -> String {
        let go = ask_go(self.go, line.as_bytes());
        let rs = call(self.rs, line.as_bytes()).await;
        self.go_ids.push((id_of(&go), name));
        self.rs_ids.push((id_of(&rs), name));
        let (mut g, mut r) = (norm(&go, &self.go_ids), norm(&rs, &self.rs_ids));
        if line.contains("ttlMs") {
            // computed from each node's own clock
            (g, r) = (mask_num(&g, "expiresAt"), mask_num(&r, "expiresAt"));
        }
        assert_eq!(r, g, "line {line}");
        self.answers.push(json!([line, g]));
        g
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bound_invite_lines_answer_as_go_does() {
    let g = tempfile::Builder::new()
        .prefix("p2g-go-")
        .tempdir_in("/tmp")
        .unwrap();
    let seed = previous("bound");
    if let Some(seed) = &seed {
        restore_home(g.path(), &seed["home"]);
    }
    let _go = GoChild::daemon(g.path(), &["--name", "node-a", "--relay", RELAY]);
    let home = capture_home(g.path());
    let s = open(g.path());
    let rust = start(&s, Setup::default()).await;
    let gsock = g.path().join("pen/control.sock");
    let j = PenIdentity::from_seeds([32; 32], [33; 32]).unwrap();
    let sub = subject(&j, "j");
    let mut p = Pair {
        go: &gsock,
        rs: &rust.sock,
        go_ids: Vec::new(),
        rs_ids: Vec::new(),
        answers: Vec::new(),
        ordinary: 0,
    };
    let at = seed
        .as_ref()
        .map_or_else(now_ms, |v| v["at"].as_i64().unwrap());
    let soon = at + 3_600_000;
    // a subject on a ttl invite: the answer carries the id; its expiry is each node's own clock
    let a = p
        .create(
            &format!("{{\"op\":\"invite\",\"ttlMs\":60000,\"subject\":{sub}}}\n"),
            "ttl",
        )
        .await;
    assert!(a.contains("\"id\":\"ttl\""), "{a}");
    // malformed subjects and members make nothing
    let x = "x".repeat(43);
    for line in [
        "{\"op\":\"invite\",\"subject\":{\"signPub\":\"x\",\"noisePub\":\"y\",\"name\":\"j\"}}\n"
            .to_owned(),
        format!(
            "{{\"op\":\"invite\",\"subject\":{},\"extra\":1}}}}\n",
            &sub[..sub.len() - 1]
        ),
        format!("{{\"op\":\"invite\",\"subject\":{sub},\"mintid\":\"m\"}}\n"),
        format!(
            "{{\"op\":\"invite\",\"subject\":{}}}\n",
            subject(&j, "Not A Name")
        ),
        format!(
            "{{\"op\":\"invite\",\"subject\":{{\"signPub\":\"{x}\",\"noisePub\":\"{x}\",\"name\":\"j\"}}}}\n"
        ),
        "{\"op\":\"invite\",\"subject\":null}\n".into(),
        "{\"op\":\"invite\",\"subject\":\"x\"}\n".into(),
        "{\"op\":\"invite\",\"ttlMs\":60000,\"subject\":\"\"}\n".into(),
    ] {
        let a = p.same(&line).await;
        assert!(a.starts_with("{\"error\":"), "{line} answered {a}");
    }
    // a mint with an absolute expiry, followed by status, cancel and ack
    let m1 =
        format!("{{\"op\":\"invite\",\"mintId\":\"m1\",\"expiresAt\":{soon},\"subject\":{sub}}}\n");
    let a = p.create(&m1, "m1").await;
    assert!(
        a.contains(&format!("\"expiresAt\":{soon}")) && a.contains("\"mintId\":\"m1\""),
        "{a}"
    );
    assert_eq!(
        p.same(&m1).await,
        "{\"error\":\"this mintId already made an invite\"}\n"
    );
    let a = p
        .same("{\"op\":\"invite.status\",\"mintId\":\"m1\"}\n")
        .await;
    assert_eq!(
        a,
        format!(
            "{{\"t\":\"invite-status\",\"inviteId\":\"m1\",\"mintId\":\"m1\",\"state\":\"live\",\"expiresAt\":{soon}}}\n"
        )
    );
    p.same_by_id("{\"op\":\"invite.status\",\"inviteId\":\"ID\"}\n", "m1")
        .await;
    assert_eq!(
        p.same("{\"op\":\"invite.ack\",\"mintId\":\"m1\"}\n").await,
        "{\"error\":\"the invite is live; cancel it first\"}\n"
    );
    assert_eq!(
        p.same("{\"op\":\"invite.cancel\",\"mintId\":\"m1\"}\n")
            .await,
        "{\"t\":\"invite-cancel\",\"mintId\":\"m1\",\"state\":\"cancelled\"}\n"
    );
    p.same_by_id("{\"op\":\"invite.cancel\",\"inviteId\":\"ID\"}\n", "m1")
        .await;
    p.same("{\"op\":\"invite.status\",\"mintId\":\"m1\"}\n")
        .await;
    assert_eq!(
        p.same("{\"op\":\"invite.ack\",\"mintId\":\"m1\"}\n").await,
        "{\"t\":\"invite-ack\",\"mintId\":\"m1\",\"state\":\"acked\"}\n"
    );
    for line in [
        "{\"op\":\"invite.ack\",\"mintId\":\"m1\"}\n",
        "{\"op\":\"invite.status\",\"mintId\":\"m1\"}\n",
        "{\"op\":\"invite.cancel\",\"inviteId\":\"AAAAAAAAAAAAAAAA\"}\n",
        "{\"op\":\"invite.status\",\"inviteId\":\"AAAAAAAAAAAAAAAA\"}\n",
        // a fence: cancelled before its invite, which is then refused, until acknowledged
        "{\"op\":\"invite.cancel\",\"mintId\":\"m2\"}\n",
        "{\"op\":\"invite.cancel\",\"mintId\":\"m2\"}\n",
        "{\"op\":\"invite.status\",\"mintId\":\"m2\"}\n",
    ] {
        p.same(line).await;
    }
    let m2 =
        format!("{{\"op\":\"invite\",\"mintId\":\"m2\",\"expiresAt\":{soon},\"subject\":{sub}}}\n");
    assert_eq!(
        p.same(&m2).await,
        "{\"error\":\"this mintId was cancelled before its invite was made\"}\n"
    );
    p.same("{\"op\":\"invite.ack\",\"mintId\":\"m2\"}\n").await;
    p.create(&m2, "m2").await;
    // every refusal of boundExpiry and the references, making and fencing nothing
    let now = at;
    let far = now + 25 * 3600 * 1000;
    for line in [
        format!("{{\"op\":\"invite\",\"mintId\":\"m3\",\"expiresAt\":{now},\"subject\":{sub}}}\n"),
        format!("{{\"op\":\"invite\",\"mintId\":\"m4\",\"expiresAt\":{far},\"subject\":{sub}}}\n"),
        format!("{{\"op\":\"invite\",\"mintId\":\"m5\",\"subject\":{sub}}}\n"),
        format!(
            "{{\"op\":\"invite\",\"mintId\":\"m6\",\"expiresAt\":{soon},\"ttlMs\":60000,\"subject\":{sub}}}\n"
        ),
        format!("{{\"op\":\"invite\",\"mintId\":\"m7\",\"expiresAt\":{soon}}}\n"),
        format!(
            "{{\"op\":\"invite\",\"mintId\":\"m8\",\"expiresAt\":{soon},\"ttlMs\":0,\"subject\":{sub}}}\n"
        ),
        format!(
            "{{\"op\":\"invite\",\"mintId\":\"m9\",\"expiresAt\":{soon},\"ttlMs\":null,\"subject\":{sub}}}\n"
        ),
        format!(
            "{{\"op\":\"invite\",\"mintId\":\"m10\",\"expiresAt\":null,\"ttlMs\":60000,\"subject\":{sub}}}\n"
        ),
        format!("{{\"op\":\"invite\",\"mintId\":\"m11\",\"expiresAt\":0,\"subject\":{sub}}}\n"),
        format!("{{\"op\":\"invite\",\"expiresAt\":null,\"subject\":{sub}}}\n"),
        format!("{{\"op\":\"invite\",\"expiresAt\":0,\"subject\":{sub}}}\n"),
        format!("{{\"op\":\"invite\",\"mintId\":\"\",\"expiresAt\":{soon},\"subject\":{sub}}}\n"),
        format!(
            "{{\"op\":\"invite\",\"mintId\":\"bad mint\",\"expiresAt\":{soon},\"subject\":{sub}}}\n"
        ),
        format!(
            "{{\"op\":\"invite\",\"mintId\":\"m12\",\"expiresAt\":\"soon\",\"subject\":{sub}}}\n"
        ),
        "{\"op\":\"invite.cancel\"}\n".into(),
        "{\"op\":\"invite.cancel\",\"inviteId\":\"short\"}\n".into(),
        "{\"op\":\"invite.cancel\",\"inviteId\":\"AAAAAAAAAAAAAAAA\",\"mintId\":\"m3\"}\n".into(),
        "{\"op\":\"invite.cancel\",\"mintId\":\"fresh\",\"inviteId\":\"\"}\n".into(),
        "{\"op\":\"invite.status\",\"inviteId\":\"\"}\n".into(),
        "{\"op\":\"invite.ack\",\"mintId\":\"\"}\n".into(),
        "{\"op\":\"invite.ack\",\"mintId\":null}\n".into(),
        "{\"op\":\"invite.status\",\"mintId\":\"m2\",\"extra\":true}\n".into(),
    ] {
        let a = p.same(&line).await;
        assert!(a.starts_with("{\"error\":"), "{line} answered {a}");
    }
    for m in [
        "m3", "m4", "m5", "m6", "m7", "m8", "m9", "m10", "m11", "fresh",
    ] {
        let a = p
            .same(&format!(
                "{{\"op\":\"invite.status\",\"mintId\":\"{m}\"}}\n"
            ))
            .await;
        assert!(a.contains("\"state\":\"absent\""), "{m}: {a}");
    }
    // a wait ends with the cancel of its invite
    let wait_line =
        format!("{{\"op\":\"invite\",\"wait\":true,\"ttlMs\":60000,\"subject\":{sub}}}\n");
    let mut gw = GoConn::open(&gsock, wait_line.as_bytes());
    let mut rw = Client::verified(&rust.sock).await;
    rw.send(wait_line.as_bytes()).await;
    let (gfirst, rfirst) = (gw.line(), rw.line().await);
    p.go_ids.push((id_of(&gfirst), "w"));
    p.rs_ids.push((id_of(&rfirst), "w"));
    assert_eq!(
        mask_num(&norm(&rfirst, &p.rs_ids), "expiresAt"),
        mask_num(&norm(&gfirst, &p.go_ids), "expiresAt")
    );
    p.answers.push(json!([
        wait_line,
        mask_num(&norm(&gfirst, &p.go_ids), "expiresAt")
    ]));
    p.same_by_id("{\"op\":\"invite.cancel\",\"inviteId\":\"ID\"}\n", "w")
        .await;
    let cancelled = gw.line();
    assert_eq!(rw.line().await, cancelled);
    p.answers.push(json!([
        "cancelled wait",
        String::from_utf8(cancelled).unwrap()
    ]));
    // a wait past its expiry answers expired
    let short = format!("{{\"op\":\"invite\",\"wait\":true,\"ttlMs\":1500,\"subject\":{sub}}}\n");
    let mut gw = GoConn::open(&gsock, short.as_bytes());
    let mut rw = Client::verified(&rust.sock).await;
    rw.send(short.as_bytes()).await;
    let (_, _) = (gw.line(), rw.line().await);
    let (g, r) = (gw.line(), rw.line().await);
    assert_eq!(r, g);
    assert_eq!(g, b"{\"t\":\"expired\"}\n");
    p.answers
        .push(json!([short, String::from_utf8(g).unwrap()]));
    // the features the status answer names
    let status = call(&rust.sock, b"{\"op\":\"status\"}\n").await;
    let st: serde_json::Value = serde_json::from_slice(&status).unwrap();
    let features: Vec<&str> = st["features"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f.as_str())
        .collect();
    for f in super::BOUND_FEATURES
        .iter()
        .chain([&super::CODE_JOIN_MAGICDNS_FEATURE])
    {
        assert!(features.contains(f), "{f} in {features:?}");
    }
    assert!(
        !features.contains(&super::CODE_JOIN_RELAY_FEATURE),
        "no sessions lane, no rendezvous"
    );
    assert!(p.ordinary > 50);
    save(
        "bound",
        json!({"home": home, "at": at, "answers": p.answers}),
    );
}

/// offers.json Go -> Rust -> Go on one home.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn offers_round_trip_go_rust_go() {
    let g = tempfile::Builder::new()
        .prefix("p2g-rt-")
        .tempdir_in("/tmp")
        .unwrap();
    let sock = g.path().join("pen/control.sock");
    let seed = previous("offers");
    let j = PenIdentity::from_seeds([32; 32], [33; 32]).unwrap();
    let sub = subject(&j, "j");
    let at = seed
        .as_ref()
        .map_or_else(now_ms, |v| v["at"].as_i64().unwrap());
    let soon = at + 3_600_000;
    let mint = |m: &str| {
        format!("{{\"op\":\"invite\",\"mintId\":\"{m}\",\"expiresAt\":{soon},\"subject\":{sub}}}\n")
    };
    let status = |m: &str| format!("{{\"op\":\"invite.status\",\"mintId\":\"{m}\"}}\n");
    let refs = ["g1", "g2", "g3", "r1"];
    // Go writes a live mint, a cancelled one and a fence
    if let Some(seed) = &seed {
        restore_home(g.path(), &seed["home"]);
    }
    let mut go = GoChild::daemon(g.path(), &["--name", "node-a", "--relay", RELAY]);
    if seed.is_none() {
        assert!(ask_go(&sock, mint("g1").as_bytes()).starts_with(b"{\"token\""));
        assert!(ask_go(&sock, mint("g2").as_bytes()).starts_with(b"{\"token\""));
        ask_go(&sock, b"{\"op\":\"invite.cancel\",\"mintId\":\"g2\"}\n");
        ask_go(&sock, b"{\"op\":\"invite.cancel\",\"mintId\":\"g3\"}\n");
    }
    let go_said: Vec<Vec<u8>> = refs
        .iter()
        .map(|m| ask_go(&sock, status(m).as_bytes()))
        .collect();
    ask_go(&sock, b"{\"op\":\"stop\"}\n");
    assert_eq!(go.wait_end(), Some(0));
    let initial = capture_home(g.path());
    // Rust serves the same home: it reads Go's book as Go answered it, then changes it
    let home =
        Home::open_dir_with(ChannelTag::Release, &g.path().join("pen"), Some(g.path())).unwrap();
    let id = home.load_identity().unwrap().unwrap();
    let s = Scratch {
        dir: tempfile::Builder::new()
            .prefix("p2g-unused-")
            .tempdir_in("/tmp")
            .unwrap(),
        home,
        id,
    };
    let rust = start(&s, Setup::default()).await;
    for (m, said) in refs.iter().zip(&go_said) {
        assert_eq!(&call(&rust.sock, status(m).as_bytes()).await, said, "{m}");
    }
    assert!(
        call(&rust.sock, mint("r1").as_bytes())
            .await
            .starts_with(b"{\"token\"")
    );
    call(
        &rust.sock,
        b"{\"op\":\"invite.cancel\",\"mintId\":\"g1\"}\n",
    )
    .await;
    call(&rust.sock, b"{\"op\":\"invite.ack\",\"mintId\":\"g2\"}\n").await;
    let mut rust_said = Vec::new();
    for m in refs {
        rust_said.push(call(&rust.sock, status(m).as_bytes()).await);
    }
    assert!(String::from_utf8_lossy(&rust_said[0]).contains("cancelled"));
    assert!(String::from_utf8_lossy(&rust_said[1]).contains("absent"));
    assert!(String::from_utf8_lossy(&rust_said[3]).contains("live"));
    rust.stop().await;
    // Go reads the book Rust wrote
    let _go = GoChild::daemon(g.path(), &[]);
    let mut after = Vec::new();
    for (m, said) in refs.iter().zip(&rust_said) {
        let got = ask_go(&sock, status(m).as_bytes());
        assert_eq!(
            String::from_utf8_lossy(&got),
            String::from_utf8_lossy(said),
            "{m}"
        );
        let got = String::from_utf8(got).unwrap();
        after.push(if *m == "r1" {
            mask_str(&got, "inviteId")
        } else {
            got
        });
    }
    save(
        "offers",
        json!({"home": initial, "at": at, "before": go_said.into_iter().map(|b| String::from_utf8(b).unwrap()).collect::<Vec<_>>(), "after": after}),
    );
}

/// `join.code`'s refusals (every address of Go's blocked table, a bad name or rendezvous), `join.code.watch`'s first
/// line, `join.code.answer` of nothing and `join.code.relay` without relays, on Go and Rust.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn code_join_ops_answer_as_go_does() {
    let g = tempfile::Builder::new()
        .prefix("p2g-go-")
        .tempdir_in("/tmp")
        .unwrap();
    if let Some(seed) = previous("join_ops") {
        restore_home(g.path(), &seed["home"]);
    }
    let _go = GoChild::daemon(g.path(), &["--name", "node-a"]);
    let initial = capture_home(g.path());
    let s = open(g.path());
    let rust = start(
        &s,
        Setup {
            sessions: true,
            strict: true,
            ..Setup::default()
        },
    )
    .await;
    let gsock = g.path().join("pen/control.sock");
    let mut lines: Vec<String> = super::validate::BLOCKED
        .iter()
        .map(|a| format!("{{\"op\":\"join.code\",\"address\":\"{a}\"}}\n"))
        .collect();
    lines.extend(
        [
            "{\"op\":\"join.code\",\"address\":\"10.0.0.1:1\",\"name\":\"Bad Name\"}\n",
            "{\"op\":\"join.code\",\"address\":\"10.0.0.1:1\",\"rendezvous\":\"has space\"}\n",
            "{\"op\":\"join.code\",\"address\":\"\"}\n",
            "{\"op\":\"join.code\"}\n",
            "{\"op\":\"join.code.answer\",\"id\":\"nope\",\"accept\":true}\n",
            "{\"op\":\"join.code.answer\"}\n",
            "{\"op\":\"join.code.relay\",\"label\":\"\"}\n",
            "{\"op\":\"join.code.relay\",\"label\":\"has space\"}\n",
            "{\"op\":\"join.code.relay\",\"label\":\"tail1234.ts.net/100.101.1.2\"}\n",
            "{\"op\":\"join.code.watch\"}\n",
        ]
        .map(str::to_owned),
    );
    let mut answers = Vec::new();
    for line in &lines {
        let go = ask_go(&gsock, line.as_bytes());
        let rs = call(&rust.sock, line.as_bytes()).await;
        assert_eq!(
            String::from_utf8_lossy(&rs),
            String::from_utf8_lossy(&go),
            "line {line}"
        );
        answers.push(json!([line, String::from_utf8(go).unwrap()]));
    }
    save("join_ops", json!({"home": initial, "answers": answers}));
    rust.stop().await;
}
