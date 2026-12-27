//! Gate G2b for temporary web grants, from Go's side. Go's own `decodeLine` and `rekeyOf` (a `go test -overlay` file in
//! `pen/internal/session`; no file under `pen/` changes) read each message 1 line, and the Go reference initiator
//! (P2-H's Go phone, sending the line as its raw payload) offers the same line to the Rust node. A line Go reads into
//! this node's payload reaches the clients desk, whose decision stands (admitted with the temporary web identity line,
//! or refused 4401); a line Go refuses closes 4400 before admission, as Go's `respond` does (`session.go:503-508`).
//! Two shapes Go reads and this node does not follow are pinned as they are (P1-A-D3): a case-variant member that
//! changes a value, and a repeated top-level member.
#![cfg(unix)]

#[path = "p2h_support.rs"]
mod support;

use std::process::Command;
use std::sync::OnceLock;

use goat2_pen_node::clients::grant::{TEMP_WEB_SCOPE, transcript};
use goat2_pen_proto::identity::{PenIdentity, encode_b64url};
use goat2_pen_proto::login::TempWebGrantV1;
use goat2_pen_proto::noise::{KIND_SESSION, SessionPayload};
use serde_json::{Value, json};
use support::*;

const GO_ORACLE: &str = r#"package session

import (
	"encoding/json"
	"fmt"
	"os"
	"testing"
)

func TestZZP2H3(t *testing.T) {
	var lines []string
	if err := json.Unmarshal([]byte(os.Getenv("P2H3_LINES")), &lines); err != nil {
		t.Fatal(err)
	}
	out := []map[string]any{}
	for _, l := range lines {
		var p Payload
		r := map[string]any{"ok": false}
		err := decodeLine([]byte(l), &p)
		_, badRekey := rekeyOf([]byte(l))
		if err != nil {
			r["error"] = err.Error()
		} else if p.V != 1 {
			r["error"] = fmt.Sprintf("v %d", p.V)
		} else if badRekey {
			r["error"] = "rekey"
		} else if b, err := EncodePayload(p); err != nil {
			r["error"] = err.Error()
		} else {
			r["ok"] = true
			r["out"] = string(b)
		}
		out = append(out, r)
	}
	b, _ := json.Marshal(out)
	fmt.Printf("P2H3-RESULT %s\n", b)
}
"#;

/// Go's verdict on each line: `None` when Go's respond closes 4400 before admission, else the payload Go admits on,
/// written by Go's `EncodePayload`.
fn go_reads(lines: &[String]) -> Vec<Option<String>> {
    static OVERLAY: OnceLock<std::path::PathBuf> = OnceLock::new();
    let overlay = OVERLAY.get_or_init(|| {
        let tmp = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        let src = tmp.join("p2h3_zz_oracle_test.go");
        std::fs::write(&src, GO_ORACLE).unwrap();
        let target = support::p2d::pen_dir()
            .canonicalize()
            .unwrap()
            .join("internal/session/zz_p2h3_test.go");
        let overlay = tmp.join("p2h3_overlay.json");
        std::fs::write(
            &overlay,
            json!({"Replace": {target.to_str().unwrap(): src.to_str().unwrap()}}).to_string(),
        )
        .unwrap();
        overlay
    });
    let mut cmd = Command::new("go");
    cmd.current_dir(support::p2d::pen_dir()).args([
        "test",
        "-count=1",
        &format!("-overlay={}", overlay.display()),
        "-run",
        "TestZZP2H3",
        "-v",
        "./internal/session/",
    ]);
    goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
    cmd.env("P2H3_LINES", serde_json::to_string(lines).unwrap());
    let out = cmd.output().expect("invoke go test");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let result = stdout
        .lines()
        .find_map(|l| l.strip_prefix("P2H3-RESULT "))
        .unwrap_or_else(|| panic!("Go oracle output: {stdout}"));
    let rows: Vec<Value> = serde_json::from_str(result).unwrap();
    if let Some(path) = std::env::var_os("PEN_GO_RECORD") {
        let recording = json!({"lines": lines, "verdicts": rows});
        std::fs::write(
            std::path::PathBuf::from(path).with_extension("verdicts.json"),
            serde_json::to_vec_pretty(&recording).unwrap(),
        )
        .unwrap();
    }
    rows.into_iter()
        .map(|r| r["out"].as_str().map(str::to_owned))
        .collect()
}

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
    let verdicts = go_reads(&lines);
    let mut admitted = 0;
    // Every case runs, and every mismatch is reported together.
    let mut wrong = Vec::new();
    for (((name, _, go, want), line), ((k, browser), verdict)) in shapes
        .iter()
        .zip(&lines)
        .zip(browsers.iter().zip(&verdicts))
    {
        let parsed = serde_json::from_str::<SessionPayload>(line.trim_end()).ok();
        let read = match verdict {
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

        let mut case = case(&h, KIND_SESSION, json!({}), None);
        case.as_object_mut().unwrap().remove("payload");
        let case = case.to_string();
        let spec = format!(
            r#"{},"rawPayload":{}}}"#,
            &case[..case.len() - 1],
            line.trim_end()
        );
        let p = GoPhone::spawn("client", k, &json!({}), &[("P2H_CASE", spec.as_str())]);
        assert_eq!(p.noise_pub, *browser.noise_pub(), "{name}");
        assert!(h.node.sessions.accept_queue().put(p.conn.clone()).await);
        let r = p.result().await;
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
