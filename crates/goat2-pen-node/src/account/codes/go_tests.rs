//! Bound-invite and code-join replies recorded from Go `pen/` at `2b747c0bf5`.
//! The Rust node replays the operations and waits on the recorded homes, including Go's offers book.
use std::path::Path;

use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::Home;
use serde_json::{Value, json};

use super::harness::*;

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

fn home_from(recorded: &Value) -> Scratch {
    let scratch = short_tempdir("p2g-golden-");
    restore_home(scratch.path(), &recorded["home"]);
    let home = Home::open_dir_with(
        ChannelTag::Release,
        &scratch.path().join("pen"),
        Some(scratch.path()),
    )
    .unwrap();
    let id = home.load_identity().unwrap().unwrap();
    Scratch {
        dir: scratch,
        home,
        id,
    }
}

fn clock_at(at: i64) -> crate::runtime::options::Clock {
    let start = std::time::Instant::now();
    let at = std::time::UNIX_EPOCH + std::time::Duration::from_millis(u64::try_from(at).unwrap());
    std::sync::Arc::new(move || at + start.elapsed())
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

/// Rust control responses compared with Go's recorded responses in request order.
struct Replay<'a> {
    sock: &'a Path,
    ids: Vec<(String, &'static str)>,
    expected: std::slice::Iter<'a, Value>,
    ordinary: usize,
}

impl Replay<'_> {
    fn check(&mut self, line: &str, reply: String) -> String {
        let expected = self.expected.next().expect("Go recorded this operation");
        assert_eq!(json!([line, reply]), *expected, "{line}");
        reply
    }

    async fn same(&mut self, line: &str) -> String {
        let reply = call(self.sock, line.as_bytes()).await;
        self.ordinary += 1;
        self.check(line, norm(&reply, &self.ids))
    }

    async fn same_by_id(&mut self, line: &str, name: &str) -> String {
        let id = &self.ids.iter().find(|(_, n)| *n == name).unwrap().0;
        let reply = call(self.sock, line.replace("ID", id).as_bytes()).await;
        self.check(line, norm(&reply, &self.ids))
    }

    async fn create(&mut self, line: &str, name: &'static str) -> String {
        let reply = call(self.sock, line.as_bytes()).await;
        self.ids.push((id_of(&reply), name));
        let reply = norm(&reply, &self.ids);
        let reply = if line.contains("ttlMs") {
            mask_num(&reply, "expiresAt")
        } else {
            reply
        };
        self.check(line, reply)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bound_invite_lines_answer_as_go_does() {
    let recorded: Value =
        serde_json::from_str(include_str!("../../../tests/go_recorded/codes_bound.json")).unwrap();
    let s = home_from(&recorded);
    let at = recorded["at"].as_i64().unwrap();
    let rust = start(
        &s,
        Setup {
            now: Some(clock_at(at)),
            ..Setup::default()
        },
    )
    .await;
    let j = PenIdentity::from_seeds([32; 32], [33; 32]).unwrap();
    let sub = subject(&j, "j");
    let mut p = Replay {
        sock: &rust.sock,
        ids: Vec::new(),
        expected: recorded["answers"].as_array().unwrap().iter(),
        ordinary: 0,
    };
    let soon = at + 60_000;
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
    let mut rw = Client::verified(&rust.sock).await;
    rw.send(wait_line.as_bytes()).await;
    let first = rw.line().await;
    p.ids.push((id_of(&first), "w"));
    p.check(&wait_line, mask_num(&norm(&first, &p.ids), "expiresAt"));
    p.same_by_id("{\"op\":\"invite.cancel\",\"inviteId\":\"ID\"}\n", "w")
        .await;
    p.check(
        "cancelled wait",
        String::from_utf8(rw.line().await).unwrap(),
    );

    // A wait past its expiry answers expired, on the advancing clock from the recording.
    let short = format!("{{\"op\":\"invite\",\"wait\":true,\"ttlMs\":1500,\"subject\":{sub}}}\n");
    let mut rw = Client::verified(&rust.sock).await;
    rw.send(short.as_bytes()).await;
    let _ = rw.line().await;
    let expired = rw.line().await;
    assert_eq!(expired, b"{\"t\":\"expired\"}\n");
    p.check(&short, String::from_utf8(expired).unwrap());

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
    assert!(p.expected.next().is_none());
    rust.stop().await;
}

/// Rust reads a book Go wrote, then compares both the live answers and the reopened book with Go's answers.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn offers_round_trip_matches_recorded_go() {
    let recorded: Value =
        serde_json::from_str(include_str!("../../../tests/go_recorded/codes_offers.json")).unwrap();
    let s = home_from(&recorded);
    let at = recorded["at"].as_i64().unwrap();
    let j = PenIdentity::from_seeds([32; 32], [33; 32]).unwrap();
    let sub = subject(&j, "j");
    let soon = at + 3_600_000;
    let mint = |m: &str| {
        format!("{{\"op\":\"invite\",\"mintId\":\"{m}\",\"expiresAt\":{soon},\"subject\":{sub}}}\n")
    };
    let status = |m: &str| format!("{{\"op\":\"invite.status\",\"mintId\":\"{m}\"}}\n");
    let refs = ["g1", "g2", "g3", "r1"];
    for said in ["before", "after"] {
        assert_eq!(recorded[said].as_array().unwrap().len(), refs.len());
    }
    let rust = start(
        &s,
        Setup {
            now: Some(clock_at(at)),
            ..Setup::default()
        },
    )
    .await;
    for (m, expected) in refs.iter().zip(recorded["before"].as_array().unwrap()) {
        let answer = call(&rust.sock, status(m).as_bytes()).await;
        assert_eq!(answer, expected.as_str().unwrap().as_bytes(), "{m}");
    }
    let minted = call(&rust.sock, mint("r1").as_bytes()).await;
    assert!(minted.starts_with(b"{\"token\""));
    let id = id_of(&minted);
    assert!(!id.is_empty());
    call(
        &rust.sock,
        b"{\"op\":\"invite.cancel\",\"mintId\":\"g1\"}\n",
    )
    .await;
    call(&rust.sock, b"{\"op\":\"invite.ack\",\"mintId\":\"g2\"}\n").await;
    let compare = |m, answer: Vec<u8>, expected: &Value| {
        let answer = String::from_utf8(answer).unwrap();
        if m == "r1" {
            let row: Value = serde_json::from_str(&answer).unwrap();
            assert_eq!(row["inviteId"], id, "the same mint ID survives restart");
            assert!(answer.contains("live"));
            assert_eq!(mask_str(&answer, "inviteId"), *expected, "{m}");
        } else {
            assert_eq!(answer, *expected, "{m}");
        }
    };
    for (m, expected) in refs.iter().zip(recorded["after"].as_array().unwrap()) {
        compare(*m, call(&rust.sock, status(m).as_bytes()).await, expected);
    }
    rust.stop().await;
    // The book Rust leaves is the one it left when this was recorded, which Go then opened and gave the "after" answers
    // from; only the new invite's id and secret and the time of the cancel are this run's.
    let book = |text: &str| {
        let rows: Value = serde_json::from_str(text).unwrap();
        let mut text = text.to_owned();
        for row in rows.as_array().unwrap() {
            if row["mintId"] == "r1" {
                for (field, len) in [("id", 16), ("boundSecret", 44)] {
                    let random = row[field].as_str().unwrap();
                    assert_eq!(random.len(), len, "{field}");
                    text = text.replace(random, field);
                }
            } else if row["mintId"] == "g1" {
                text = text.replace(&row["at"].to_string(), "at");
            }
        }
        text
    };
    let left = std::fs::read_to_string(s.home.path("offers.json")).unwrap();
    assert_eq!(book(&left), book(recorded["rustBook"].as_str().unwrap()));
    let reopened = start(
        &s,
        Setup {
            now: Some(clock_at(at)),
            ..Setup::default()
        },
    )
    .await;
    for (m, expected) in refs.iter().zip(recorded["after"].as_array().unwrap()) {
        compare(
            *m,
            call(&reopened.sock, status(m).as_bytes()).await,
            expected,
        );
    }
    reopened.stop().await;
}

/// `join.code`'s refusals (every address of Go's blocked table, a bad name or rendezvous), `join.code.watch`'s first
/// line, `join.code.answer` of nothing and `join.code.relay` without relays, on Go and Rust.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn code_join_ops_answer_as_go_does() {
    let recorded: Value = serde_json::from_str(include_str!(
        "../../../tests/go_recorded/codes_join_ops.json"
    ))
    .unwrap();
    let s = home_from(&recorded);
    let rust = start(
        &s,
        Setup {
            sessions: true,
            strict: true,
            ..Setup::default()
        },
    )
    .await;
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
    let answers = recorded["answers"].as_array().unwrap();
    assert_eq!(lines.len(), answers.len());
    for (line, expected) in lines.iter().zip(answers) {
        let rs = call(&rust.sock, line.as_bytes()).await;
        let reply = String::from_utf8(rs).unwrap();
        assert_eq!(json!([line, reply]), *expected, "{line}");
    }
    rust.stop().await;
}
