//! P3-C Go parity: the same cases through the Go relay (`pen/internal/relayserver`, built from this checkout) and the
//! Rust policy and accounting components, answers compared. The Go side is `p3c_oracle/oracle_test.go`, added to the
//! Go package for one `go test` run through `-overlay` (no file under `pen/` changes); it runs with a cleared
//! environment (PATH, HOME and the Go caches only).
//!
//! What is compared: entitlement verification (claims, errors with Go's text, scope flags) on hand-built tokens with
//! case-folded, repeated and `null` members, escapes and edge clocks; entitlement signing byte for byte; revocation and
//! owner-lineage JWTs both ways; the control-route bearer rules; `time.Time` JSON in and out; Go's float encoding;
//! `clientSourceKey`; the tunnel subprotocols and forbidden queries; and step sequences on one relay each: the
//! revocation push and stream (catch-up chunk), owner slots, WS tickets end to end, client and uplink admission,
//! entitlement revocations, metering with its state file, quotas and the traffic log. Random values are masked: the
//! revocation stream epoch (`EPOCH`) and minted tickets (`TICKET`).

#![cfg(unix)]

mod p3c_cases;
mod p3c_support;
mod recorded;

use std::path::{Path, PathBuf};
use std::process::Command;

use p3c_cases::steps::step_cases;
use p3c_cases::{ent_cases, jwt_cases, misc_cases};
use p3c_support::run;
use serde_json::{Value, json};

/// Integers compare exactly; a float on either side compares by value (Go writes 2097152 where Rust holds 2097152.0).
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            match (x.as_i64(), y.as_i64(), x.as_u64(), y.as_u64()) {
                (Some(p), Some(q), _, _) => p == q,
                (_, _, Some(p), Some(q)) => p == q,
                _ if x.is_f64() || y.is_f64() => x.as_f64() == y.as_f64(),
                _ => false,
            }
        }
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| same(p, q))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w)))
        }
        _ => a == b,
    }
}

/// Where Go wraps an `encoding/json` error the wording differs by design (meterstate.rs); everything else must match.
fn same_restore(go: &Value, rust: &Value) -> bool {
    let (Some(g), Some(r)) = (go.as_str(), rust.as_str()) else {
        return false;
    };
    if r == "meter state: invalid JSON" {
        return g.starts_with("meter state: ")
            && !g.starts_with("meter state: version")
            && !g.starts_with("meter state: account ")
            && !g.contains(" accounts, more than ")
            && !g.contains("restore after");
    }
    g == r
}

fn go_oracle(cases: &[Value]) -> Value {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = root.canonicalize().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("cases.json");
    let output = dir.path().join("out.json");
    std::fs::write(&input, serde_json::to_vec(cases).unwrap()).unwrap();
    let oracle = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/p3c_oracle/oracle_test.go");
    let target = root.join("pen/internal/relayserver/zz_p3c_oracle_test.go");
    let overlay = dir.path().join("overlay.json");
    std::fs::write(
        &overlay,
        serde_json::to_vec(
            &json!({"Replace": {target.to_str().unwrap(): oracle.to_str().unwrap()}}),
        )
        .unwrap(),
    )
    .unwrap();
    let mut cmd = Command::new("go");
    cmd.env_clear();
    for k in [
        "PATH",
        "HOME",
        "GOPATH",
        "GOMODCACHE",
        "GOCACHE",
        "GOTOOLCHAIN",
        "GOPROXY",
        "GOFLAGS",
        "TMPDIR",
    ] {
        if let Some(v) = std::env::var_os(k) {
            cmd.env(k, v);
        }
    }
    let out = cmd
        .current_dir(root.join("pen"))
        .args(["test", "-count=1", "-run", "^TestP3COracle$", "-overlay"])
        .arg(&overlay)
        .arg("./internal/relayserver")
        .env("P3C_CASES", &input)
        .env("P3C_OUT", &output)
        .output()
        .expect("go is required for the P3-C parity test");
    assert!(
        out.status.success(),
        "Go oracle failed:\n{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&std::fs::read(PathBuf::from(&output)).unwrap()).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn p3c_policy_and_accounting_match_go() {
    let mut cases = Vec::new();
    ent_cases(&mut cases);
    jwt_cases(&mut cases);
    misc_cases(&mut cases);
    step_cases(&mut cases);
    let go = go_oracle(&cases);
    let mut mismatches = Vec::new();
    for c in &cases {
        let id = c["id"].as_str().unwrap();
        let want = &go[id];
        recorded::record(
            "p3c_go_parity",
            id,
            json!(recorded::sha256(c.to_string().as_bytes())),
            want.clone(),
        );
        let got = run(c).await;
        let ok = if c["kind"] == "steps" {
            let (w, g) = (want.as_array().unwrap(), got.as_array().unwrap());
            w.len() == g.len()
                && c["steps"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .zip(w.iter().zip(g))
                    .all(|(st, (w, g))| {
                        if st["op"] == "restore" {
                            same_restore(w, g)
                        } else {
                            same(w, g)
                        }
                    })
        } else {
            same(want, &got)
        };
        if !ok {
            mismatches.push(format!("{id}:\n  go:   {want}\n  rust: {got}"));
        }
    }
    assert!(cases.len() > 150, "{} cases", cases.len());
    assert!(
        mismatches.is_empty(),
        "{} of {} cases differ from Go:\n{}",
        mismatches.len(),
        cases.len(),
        mismatches.join("\n")
    );
}
