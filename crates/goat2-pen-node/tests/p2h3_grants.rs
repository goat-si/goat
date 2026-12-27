//! Go `decodeLine`, `rekeyOf` and initiator results recorded from `pen/` at `2b747c0bf5`.
//! The Rust initiator sends those same raw grant lines to a node whose clock and home match the recording.
#![cfg(unix)]

#[path = "p2h_support.rs"]
mod support;

use goat2_pen_node::clients::grant::{TEMP_WEB_SCOPE, transcript};
use goat2_pen_proto::identity::{PenIdentity, encode_b64url};
use goat2_pen_proto::login::TempWebGrantV1;
use goat2_pen_proto::noise::{KIND_SESSION, SessionPayload};
use serde_json::{Value, json};
use support::*;

fn grant(h: &H, phone: &PenIdentity, browser: &PenIdentity, n: usize) -> TempWebGrantV1 {
    let now = u64::try_from(h.node.core.now_ms()).unwrap();
    let mut g = TempWebGrantV1 {
        v: 1,
        grant_id: format!("g-{n}"),
        account_id: ACCOUNT.into(),
        mesh_id: h.node.mesh_id(),
        target_node_id: h.node.core.keys().node_id.clone(),
        session_id: format!("s-{n}"),
        nonce: format!("n-{n}"),
        origin: "https://app.trygoat.ai".into(),
        web_sign_pub: browser.sign_pub_b64(),
        web_noise_pub: browser.noise_pub_b64(),
        scope: TEMP_WEB_SCOPE.into(),
        issued_at_ms: now,
        expires_at_ms: now + 3_600_000,
        idle_timeout_ms: 300_000,
        approver_phone_id: H::entry(phone).id,
        approver_sign_pub: phone.sign_pub_b64(),
        browser_label: "Firefox".into(),
        ..TempWebGrantV1::default()
    };
    g.sig = encode_b64url(&phone.sign_ed25519(&transcript(&g).unwrap()).unwrap());
    g
}

/// What the Rust node does with a line.
#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    /// Admitted: the program got the temporary web identity line of this session id.
    Admitted(String),
    Closed(u64),
}

/// How Go reads a line, next to this node's decoding of it.
#[derive(Debug, PartialEq, Eq)]
enum Go {
    /// Go admits on the payload this node parsed.
    Alike,
    /// Go closes 4400 before admission.
    Refuses,
    /// Go admits on other values (or this node's decoder refuses the line).
    Other,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn grant_lines_go_admits_reach_the_desk_and_lines_go_refuses_close_4400() {
    let h = H::start_seeded([88; 32], 1_782_000_000_000).await;
    let phone = PenIdentity::from_phone_noise_key([75; 32]).unwrap();
    h.regs.list(vec![H::entry(&phone)]);
    type Shape = fn(&str) -> String;
    let shapes: [(&str, Shape, Go, Outcome); 8] = [
        (
            "Go's own line",
            |g| g.to_owned(),
            Go::Alike,
            Outcome::Admitted(String::new()),
        ),
        (
            "a repeated grant member, the signed value last",
            |g| g.replacen(r#"{"v":1,"#, r#"{"idleTimeoutMs":1,"v":1,"#, 1),
            Go::Alike,
            Outcome::Admitted(String::new()),
        ),
        (
            "a repeated grant member, a forged value last",
            |g| format!(r#"{},"idleTimeoutMs":600000}}"#, &g[..g.len() - 1]),
            Go::Alike,
            Outcome::Closed(4401),
        ),
        (
            "a sparse grant and a case-variant V 2 (X-2 decision 8)",
            |g| format!(r#"{},"V":2"#, g.replacen(r#"{"v":1,"#, "{", 1)),
            Go::Refuses,
            Outcome::Closed(4400),
        ),
        (
            "a case-variant grant member of the wrong type",
            |g| format!(r#"{},"Nonce":5}}"#, &g[..g.len() - 1]),
            Go::Refuses,
            Outcome::Closed(4400),
        ),
        (
            "a case-variant grant member Go reads last (P1-A-D3: Go's signature check refuses it 4401)",
            |g| format!(r#"{},"GrantId":"zz"}}"#, &g[..g.len() - 1]),
            Go::Other,
            Outcome::Closed(4400),
        ),
        (
            "a case-variant grant of the wrong type, a case-variant null, then the grant (Go keeps the first error)",
            |g| format!(r#"{{"nonce":5}},"TEMPWEBGRANT":null,"tempWebGrant":{g}"#),
            Go::Refuses,
            Outcome::Closed(4400),
        ),
        (
            "a repeated top-level member (P1-A-D3: this node's decoder refuses it)",
            |g| g.to_owned(),
            Go::Other,
            Outcome::Closed(4400),
        ),
    ];
    let mut lines = Vec::new();
    let mut browsers = Vec::new();
    for (n, (name, shape, _, _)) in shapes.iter().enumerate() {
        let k = [u8::try_from(10 + n).unwrap(); 32];
        let browser = PenIdentity::from_phone_noise_key(k).unwrap();
        let g = serde_json::to_string(&grant(&h, &phone, &browser, n)).unwrap();
        // The earlier grant of the review's shape is a case variant, so this node's decoder reads only the last one.
        let member = if name.starts_with("a case-variant grant of the wrong type") {
            "TempWebGrant"
        } else {
            "tempWebGrant"
        };
        let mut line = format!(
            r#"{{"v":1,"stream":"service","name":"goat2","refusal":1,"{member}":{}}}"#,
            shape(&g)
        );
        if name.starts_with("a repeated top-level") {
            line = line.replacen(
                r#""stream":"service","#,
                r#""stream":"x","stream":"service","#,
                1,
            );
        }
        lines.push(line + "\n");
        browsers.push((k, browser));
    }
    let recording: Value =
        serde_json::from_str(include_str!("go_recorded/p2h3_grants.json")).unwrap();
    assert_eq!(
        json!(lines),
        recording["lines"],
        "the exact lines fed to Go"
    );
    let verdicts = recording["verdicts"].as_array().unwrap();
    let results = recording["results"].as_array().unwrap();
    assert_eq!(verdicts.len(), lines.len());
    assert_eq!(results.len(), lines.len());
    let mut admitted = 0;
    // Every case runs, and every mismatch is reported together.
    let mut wrong = Vec::new();
    for (index, (((name, _, go, want), line), ((k, browser), verdict))) in shapes
        .iter()
        .zip(&lines)
        .zip(browsers.iter().zip(verdicts))
        .enumerate()
    {
        let parsed = serde_json::from_str::<SessionPayload>(line.trim_end()).ok();
        let read = match verdict["out"].as_str() {
            None => Go::Refuses,
            Some(out) => match (
                serde_json::from_str::<SessionPayload>(out.trim_end()),
                &parsed,
            ) {
                (Ok(o), Some(p)) if o == *p => Go::Alike,
                _ => Go::Other,
            },
        };
        if read != *go {
            wrong.push(format!("Go read {name} as {read:?}: {verdict:?}"));
        }

        let case = case(&h, KIND_SESSION, json!({}), None);
        let local = PenIdentity::from_phone_noise_key(*k).unwrap();
        let p = p2d::TestInitiator::start(&case, local, Some(line));
        assert_eq!(p.noise_pub, *browser.noise_pub(), "{name}");
        assert!(h.node.sessions.accept_queue().put(p.conn.clone()).await);
        let r = p.result().await;
        p2d::check_result(&r, &results[index]);
        let got = if r["ok"] == true {
            let j = h.program.line(admitted).await;
            admitted += 1;
            assert_eq!(
                j["tempWeb"]["noisePub"],
                browser.noise_pub_b64().as_str(),
                "{j}"
            );
            Outcome::Admitted(j["tempWeb"]["sessionId"].as_str().unwrap().to_owned())
        } else {
            Outcome::Closed(r["code"].as_u64().unwrap_or_default())
        };
        let want = match want {
            Outcome::Admitted(_) => Outcome::Admitted(
                parsed
                    .as_ref()
                    .unwrap()
                    .temp_web_grant
                    .as_ref()
                    .unwrap()
                    .session_id
                    .clone(),
            ),
            Outcome::Closed(c) => Outcome::Closed(*c),
        };
        if got != want {
            wrong.push(format!("{name}: {got:?}, want {want:?} ({r})"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    h.node.stop().await;
}
